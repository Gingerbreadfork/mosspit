//! Passing a bot's reply on to the other bots it is addressed to.

use super::*;

impl Engine {
    /// The bots a turn may pass its work to. A turn the person started may pass to every bot
    /// tagged in their messages, found among `bots`. One another bot started may also pass
    /// to that bot and to every bot its turn could, but to none it has passed to already for
    /// this request. Never the bot itself, and never from a trial or a Hermes section
    /// conversation.
    pub(super) fn pass_set(
        record: &SessionRecord,
        from: Option<&Sender>,
        person: &[&str],
        bots: &[(BotId, String)],
    ) -> Vec<BotId> {
        let Some(own) = record
            .bot
            .as_ref()
            .filter(|_| !record.trial && !record.section)
        else {
            return Vec::new();
        };
        let mut set = Vec::new();
        if let Some(from) = from {
            set.extend(from.may_pass_to.iter().cloned());
            set.push(from.bot.clone());
        }
        for text in person {
            set.extend(mention::tagged(text, bots));
        }
        let done = |to: &BotId| {
            from.is_some_and(|from| from.passed.iter().any(|(by, got)| by == own && got == to))
        };
        let mut out: Vec<BotId> = Vec::new();
        for bot in set {
            if &bot != own && !done(&bot) && !out.contains(&bot) {
                out.push(bot);
            }
        }
        out
    }

    /// The bots of `set` that still exist, in its order.
    pub(super) fn peers_of(&self, set: &[BotId]) -> Result<Vec<BotRecord>, EngineError> {
        if set.is_empty() {
            return Ok(Vec::new());
        }
        let bots = self.inner.store.bots()?;
        Ok(set
            .iter()
            .filter_map(|id| bots.iter().find(|bot| &bot.id == id).cloned())
            .collect())
    }

    /// What the backend of the bot called `me` is sent for another bot's reply that starts a
    /// turn. `peers` are the bots the turn may pass to.
    pub(super) fn passed_text(
        &self,
        from: &Sender,
        me: &str,
        reply: &str,
        peers: &[BotRecord],
    ) -> Result<String, EngineError> {
        let role = self
            .inner
            .store
            .bot(&from.bot)?
            .map(|bot| bot.role)
            .unwrap_or_default();
        let others: Vec<BotRecord> = peers
            .iter()
            .filter(|bot| bot.id != from.bot)
            .cloned()
            .collect();
        let sender = Peer {
            name: &from.name,
            role: &role,
        };
        let can_answer = peers.iter().any(|bot| bot.id == from.bot);
        Ok(pass::from_bot(
            sender,
            me,
            reply,
            can_answer,
            &peer_list(&others),
        ))
    }

    /// Passes the reply of a turn that has just completed to each bot it is addressed to
    /// that the turn may pass to, and notes in the conversation what became of it. Nothing
    /// here fails the turn.
    /// Boxed because the turns it starts run this again when they end.
    pub(super) fn pass_on<'a>(
        &'a self,
        session: &'a SessionId,
    ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        // Only the store can fail here, and then there is nowhere to note it.
        Box::pin(async move {
            let _ = self.try_pass_on(session).await;
        })
    }

    async fn try_pass_on(&self, session: &SessionId) -> Result<(), EngineError> {
        let record = self.session_record(session)?;
        let Some(own) = record
            .bot
            .clone()
            .filter(|_| !record.trial && !record.section)
        else {
            return Ok(());
        };
        let Some((from, person, reply, told)) = self.ended_turn(session) else {
            return Ok(());
        };
        if reply.trim().is_empty() {
            return Ok(());
        }
        // A bot deleted during the turn is still found by the name the turn was told.
        let mut names = self.named_bots()?;
        for (bot, name) in told {
            if !names.iter().any(|(id, _)| *id == bot) {
                names.push((bot, name));
            }
        }
        let person: Vec<&str> = person.iter().map(String::as_str).collect();
        let set = Self::pass_set(&record, from.as_ref(), &person, &names);
        if set.is_empty() {
            return Ok(());
        }
        let addressed: Vec<BotId> = mention::addressed(&reply, &names)
            .into_iter()
            .filter(|bot| set.contains(bot))
            .collect();
        if addressed.is_empty() {
            return Ok(());
        }
        let passes = from.as_ref().map_or(0, |from| from.passes) + 1;
        if passes > MAX_PASSES {
            let why = NotPassed::Limit { passes: MAX_PASSES };
            return self.ingest(session, &BackendEvent::NotPassed { why });
        }
        let me = self.bot_record(&own)?;
        let mut passed = from.map(|from| from.passed).unwrap_or_default();
        passed.extend(addressed.iter().map(|to| (own.clone(), to.clone())));
        let sender = Sender {
            bot: own,
            look: look_of(&me.look, &me.name),
            name: me.name,
            passes,
            may_pass_to: set,
            passed,
        };
        for to in addressed {
            let event = match self.inner.store.bot(&to)? {
                None => {
                    let name = names
                        .iter()
                        .find(|(id, _)| *id == to)
                        .map(|(_, name)| name.clone())
                        .unwrap_or_default();
                    BackendEvent::NotPassed {
                        why: NotPassed::Gone { name },
                    }
                }
                Some(bot) => match self.pass_to(&bot, &reply, &sender).await {
                    Ok(held) => BackendEvent::Passed {
                        to: bot.id.clone(),
                        look: look_of(&bot.look, &bot.name),
                        name: bot.name,
                        held,
                    },
                    Err(error) => BackendEvent::NotPassed {
                        why: NotPassed::Failed {
                            name: bot.name,
                            reason: error.to_string(),
                        },
                    },
                },
            };
            self.ingest(session, &event)?;
        }
        Ok(())
    }

    /// The last turn of a session when it completed: the message that started it when another
    /// bot sent it, the person's messages in it, its last reply, and the bots it was told it
    /// may pass to.
    fn ended_turn(&self, session: &SessionId) -> Option<EndedTurn> {
        let live = lock(&self.inner.live);
        let state = live.get(session)?;
        let turn = state.thread.last_turn()?;
        if turn.outcome != TurnOutcome::Completed {
            return None;
        }
        let items: Vec<&ThreadItem> = state
            .thread
            .items()
            .iter()
            .filter(|item| item_seq(id_of(item)).is_some_and(|seq| seq >= turn.start))
            .collect();
        let person = items
            .iter()
            .filter_map(|item| match item {
                ThreadItem::Message {
                    author: Author::You,
                    from: None,
                    text,
                    ..
                } => Some(text.clone()),
                _ => None,
            })
            .collect();
        Some((
            turn.from.clone(),
            person,
            last_reply(&items),
            state.told.clone(),
        ))
    }

    /// Sends another bot's reply to `bot`'s current conversation as `send` would, without
    /// touching its draft. Says whether it waits for a turn there to end.
    pub(super) async fn pass_to(
        &self,
        bot: &BotRecord,
        text: &str,
        from: &Sender,
    ) -> Result<bool, EngineError> {
        let session = bot.current.clone().ok_or_else(|| {
            EngineError::NotFound(format!("the current conversation of bot {}", bot.id))
        })?;
        self.follow_bot(&session)?;
        let (record, request) = match self.begin_turn(&session, Outgoing::Passed(text, from))? {
            Begun::Turn(turn) => *turn,
            Begun::Waiting { .. } | Begun::Nothing => return Ok(true),
        };
        match self.session_backend(&record).await {
            Ok(backend) => {
                tokio::spawn(self.clone().run_turn(session, backend, request));
            }
            Err(error) => self.fail_turn(&session, &error.to_string(), Failure::of_engine(&error)),
        }
        Ok(false)
    }

    pub(super) fn named_bots(&self) -> Result<Vec<(BotId, String)>, EngineError> {
        Ok(self
            .inner
            .store
            .bots()?
            .into_iter()
            .map(|bot| (bot.id, bot.name))
            .collect())
    }
}

/// What `ended_turn` finds.
type EndedTurn = (Option<Sender>, Vec<String>, String, Vec<(BotId, String)>);

/// Bots as the model is told of them.
pub(super) fn peer_list(bots: &[BotRecord]) -> Vec<Peer<'_>> {
    bots.iter()
        .map(|bot| Peer {
            name: &bot.name,
            role: &bot.role,
        })
        .collect()
}

/// The bot's text after its last tool call in a turn's items, its messages a paragraph apart.
fn last_reply(items: &[&ThreadItem]) -> String {
    let after = items
        .iter()
        .rposition(|item| matches!(item, ThreadItem::Tools { .. }))
        .map_or(0, |at| at + 1);
    items[after..]
        .iter()
        .filter_map(|item| match item {
            ThreadItem::Message {
                author: Author::Bot,
                text,
                ..
            } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
