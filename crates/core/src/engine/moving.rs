//! Moving a bot to another backend or model: when it may move, the line that marks the move,
//! and how its conversations follow it.

use super::*;
use crate::adapters::acp;

impl Engine {
    /// Refuses with one sentence while any of a bot's conversations is not at rest.
    pub(super) fn ensure_movable(&self, bot: &BotRecord) -> Result<(), EngineError> {
        match unmovable(&lock(&self.inner.live), bot) {
            Some(reason) => Err(EngineError::Occupied(reason)),
            None => Ok(()),
        }
    }

    /// Refuses a move to an agent whose terms keep it from running on a schedule while the
    /// bot has schedules.
    pub(super) fn check_schedules_allowed(
        &self,
        bot: &BotRecord,
        backend: &BackendRecord,
    ) -> Result<(), EngineError> {
        if backend.kind != BackendKind::Acp {
            return Ok(());
        }
        let Some(agent) = acp::agent(&backend.agent).filter(|named| !named.schedules) else {
            return Ok(());
        };
        let scheduled = self
            .inner
            .store
            .schedules()?
            .iter()
            .any(|schedule| schedule.bot == bot.id);
        if !scheduled {
            return Ok(());
        }
        Err(EngineError::Invalid(format!(
            "{}'s terms allow it to run only for a person at the keyboard, so {} can't move there while it has schedules. Delete its schedules first.",
            agent.name, bot.name
        )))
    }

    /// Brings a conversation to where its bot now runs. A move to another backend or Hermes
    /// bot starts a new session there, and a conversation that holds messages gets a line
    /// that says where it is now. With `remodelled` a change of model alone gets the line too.
    pub(super) fn carry_over(
        &self,
        session: &SessionId,
        bot: &BotRecord,
        remodelled: bool,
    ) -> Result<(), EngineError> {
        let mut record = self.session_record(session)?;
        let moved = record.backend != bot.backend || record.handle != bot.handle;
        if !moved && !remodelled {
            return Ok(());
        }
        let old_backend = record.backend.clone();
        let old_remote = record.remote_id.clone();
        if moved {
            record.backend = bot.backend.clone();
            record.handle = bot.handle.clone();
            record.remote_id = None;
            self.inner.store.save_session(&record)?;
        }
        let kind = self.backend_record(&bot.backend)?.kind;
        if let Some(state) = lock(&self.inner.live).get_mut(session) {
            state.kind = kind;
            state.steer = (!steers_by_default(kind)).then_some(false);
            state.adapter = None;
        }
        if !self.inner.store.events_after(session, 0, 1)?.is_empty() {
            let to = self.whereabouts(bot)?;
            self.ingest(session, &BackendEvent::Moved { to, fresh: moved })?;
        }
        if moved && let Some(remote) = old_remote {
            self.let_go(&old_backend, remote);
        }
        Ok(())
    }

    /// Brings a bot's conversation held where the bot no longer runs to where it does, before
    /// a message is sent in it. Only its current conversation or a schedule's run moves, and
    /// only while at rest.
    pub(super) fn follow_bot(&self, session: &SessionId) -> Result<(), EngineError> {
        let _switching = lock(&self.inner.switching);
        let record = self.session_record(session)?;
        let Some(owner) = record
            .bot
            .as_ref()
            .filter(|_| !record.trial && !record.section)
        else {
            return Ok(());
        };
        let bot = self.bot_record(owner)?;
        let current = bot.current.as_ref() == Some(session);
        let placed = record.backend == bot.backend && record.handle == bot.handle;
        if placed || (record.schedule.is_empty() && !current) {
            return Ok(());
        }
        self.ensure_live(session)?;
        let busy = lock(&self.inner.live)
            .get(session)
            .is_some_and(|state| state.tracker.active() || state.carry);
        if busy {
            return Ok(());
        }
        self.carry_over(session, &bot, false)
    }

    /// Brings every bot's conversation still held on a backend to where its bot now runs.
    pub(super) fn move_off(&self, backend: &BackendId) -> Result<(), EngineError> {
        let left: Vec<SessionRecord> = self
            .inner
            .store
            .sessions()?
            .into_iter()
            .filter(|record| &record.backend == backend && !record.trial && !record.section)
            .collect();
        for record in left {
            let Some(owner) = &record.bot else { continue };
            let bot = self.bot_record(owner)?;
            if &bot.backend != backend {
                self.carry_over(&record.id, &bot, false)?;
            }
        }
        Ok(())
    }

    /// Where a bot runs, in words: its backend, the Hermes bot it runs as, and its model.
    fn whereabouts(&self, bot: &BotRecord) -> Result<String, EngineError> {
        let backend = self.backend_record(&bot.backend)?;
        let place = if bot.handle.is_empty() {
            backend.label.clone()
        } else {
            format!("{} on {}", bot.handle, backend.label)
        };
        let model = bot.model.as_deref().map(|model| {
            let named = (backend.kind == BackendKind::ClaudeCode)
                .then(|| lock(&self.inner.claude).get(&backend.id).cloned())
                .flatten()
                .and_then(|claude| {
                    claude
                        .known()
                        .models
                        .into_iter()
                        .find(|known| known.id == model)
                        .map(|known| known.name)
                });
            named.unwrap_or_else(|| model.to_owned())
        });
        Ok(match model {
            Some(model) => format!("{place} with {model}"),
            None => place,
        })
    }

    /// Stops a process Claude Code kept running only for a conversation that has moved away.
    fn let_go(&self, backend: &BackendId, remote: String) {
        let Some(claude) = lock(&self.inner.claude).get(backend).cloned() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { claude.let_go(&remote).await });
        }
    }
}

/// Why a bot's backend and model can't change now, in one sentence, or none when they can.
pub(super) fn unmovable(live: &HashMap<SessionId, Live>, bot: &BotRecord) -> Option<String> {
    let name = &bot.name;
    if let Some(state) = bot.current.as_ref().and_then(|current| live.get(current)) {
        let waiting = state.carry || !state.waiting.is_empty();
        if state.tracker.active() && state.tracker.state() == RunState::Waiting {
            return Some(format!(
                "{name} is waiting on you, so its backend and model can't change until you answer."
            ));
        }
        if waiting {
            return Some(format!(
                "{name} has a message waiting to be sent, so its backend and model can't change until it goes."
            ));
        }
        if state.tracker.active() {
            return Some(format!(
                "{name} is working, so its backend and model can't change until it finishes."
            ));
        }
    }
    let running = live.iter().any(|(session, state)| {
        state.owner.as_ref() == Some(&bot.id)
            && bot.current.as_ref() != Some(session)
            && (state.tracker.active() || state.carry)
    });
    running.then(|| {
        format!(
            "{name} is working on a schedule's run, so its backend and model can't change until it finishes."
        )
    })
}
