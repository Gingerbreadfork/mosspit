//! Bots passing their replies to other bots the person tagged.

use super::tests::{Feed, Rig, Stub, at, done, rig, rig_with, stub, text};
use super::*;
use crate::thread::Tone;

const POEM: &str = "Goats on the hill, goats in the hay.\n@Fern please tighten the rhythm.";
const REED_ROLE: &str = "Fixes flaky tests";
const FERN_ROLE: &str = "Writes release notes";

impl Rig {
    /// Adds a bot with a role on a scripted backend of its own.
    fn stub_bot_with_role(
        &self,
        stub: Arc<Stub>,
        backend: &str,
        name: &str,
        role: &str,
    ) -> SessionId {
        let id = self.stub_backend(stub, backend);
        self.engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: id,
                name: name.into(),
                model: None,
                density: Density::Desk,
                role: role.into(),
                instructions: String::new(),
                look: String::new(),
                codex: None,
                agent: None,
                group: None,
            })
            .unwrap()
            .conversation
    }

    /// The conversation's items as stored, without marking anything as read.
    fn stored_items(&self, session: &SessionId) -> Vec<ThreadItem> {
        let events = self
            .engine
            .inner
            .store
            .events_after(session, 0, usize::MAX)
            .unwrap();
        project(&events).items().to_vec()
    }

    /// The bots a conversation's turn passed its reply to, with whether each waits.
    fn passes(&self, session: &SessionId) -> Vec<(String, bool)> {
        self.stored_items(session)
            .into_iter()
            .filter_map(|item| match item {
                ThreadItem::Passed { to, held, .. } => Some((to.name, held)),
                _ => None,
            })
            .collect()
    }

    /// The quiet notes in a conversation.
    fn notes(&self, session: &SessionId) -> Vec<String> {
        self.stored_items(session)
            .into_iter()
            .filter_map(|item| match item {
                ThreadItem::Note {
                    tone: Tone::Quiet,
                    text,
                    ..
                } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// The messages other bots passed into a conversation, as sender and text.
    fn received(&self, session: &SessionId) -> Vec<(String, String)> {
        self.stored_items(session)
            .into_iter()
            .filter_map(|item| match item {
                ThreadItem::Message {
                    from: Some(from),
                    text,
                    ..
                } => Some((from.name, text)),
                _ => None,
            })
            .collect()
    }

    fn waiting_from(&self, session: &SessionId) -> Vec<(Option<String>, String, WaitingState)> {
        self.engine
            .open(session)
            .unwrap()
            .waiting
            .into_iter()
            .map(|w| (w.from.map(|from| from.name), w.text, w.state))
            .collect()
    }

    /// Whether a conversation's last turn has ended, as stored.
    fn ended(&self, session: &SessionId) -> bool {
        let events = self
            .engine
            .inner
            .store
            .events_after(session, 0, usize::MAX)
            .unwrap();
        project(&events)
            .last_turn()
            .is_some_and(|turn| turn.outcome != TurnOutcome::Open)
    }
}

/// What a stub was sent as each turn's message, oldest first.
fn sent(stub: &Stub) -> Vec<String> {
    lock(&stub.requests)
        .iter()
        .map(|request| request.text.clone())
        .collect()
}

/// Waits until `check` holds.
async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{what} never happened");
}

/// Long enough for anything wrongly started to have shown up.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// Feeds a whole reply into a stream.
fn answer(feed: &Feed, reply: &str) {
    feed.send(at(0, text(reply))).unwrap();
    feed.send(at(1, done())).unwrap();
}

/// Reed and Fern on backends of their own, with `reed` and `fern` streams to hand out.
fn reed_and_fern(rig: &Rig, reed: usize, fern: usize) -> Bots {
    let (reed_stub, reed_feeds) = stub(reed);
    let (fern_stub, fern_feeds) = stub(fern);
    let reed = rig.stub_bot_with_role(reed_stub.clone(), "stub-r", "Reed", REED_ROLE);
    let fern = rig.stub_bot_with_role(fern_stub.clone(), "stub-f", "Fern", FERN_ROLE);
    Bots {
        reed,
        fern,
        reed_stub,
        fern_stub,
        reed_feeds,
        fern_feeds,
    }
}

struct Bots {
    reed: SessionId,
    fern: SessionId,
    reed_stub: Arc<Stub>,
    fern_stub: Arc<Stub>,
    reed_feeds: Vec<Feed>,
    fern_feeds: Vec<Feed>,
}

#[tokio::test]
async fn a_reply_addressed_to_a_tagged_bot_starts_a_turn_for_it() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 1);
    let asked = "Write a poem about goats and have @Fern edit it after";

    rig.engine.send(&bots.reed, asked).await.unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("Fern's turn", || sent(&bots.fern_stub).len() == 1).await;
    until("the pass", || !rig.passes(&bots.reed).is_empty()).await;

    assert_eq!(rig.passes(&bots.reed), [("Fern".to_owned(), false)]);
    assert_eq!(
        rig.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
    // The person's message carries the note for a tagged bot.
    assert_eq!(
        sent(&bots.reed_stub)[0],
        format!(
            "{asked}\n\n{}",
            pass::tagged_note(&[Peer {
                name: "Fern",
                role: FERN_ROLE
            }])
        )
    );
    assert!(sent(&bots.reed_stub)[0].ends_with("need it.\n@Fern: Writes release notes.]"));
    // Fern is told who the message is from, with Reed's role, and given the reply.
    let fern_sent = &sent(&bots.fern_stub)[0];
    assert!(fern_sent.starts_with(
        "[Mosspit: the message below is from Reed, another bot here, not from the person. Reed's role: Fixes flaky tests."
    ));
    assert!(fern_sent.contains(&format!(
        "]\n\n{POEM}\n\n[Mosspit: that is the end of Reed's message."
    )));
    // The receiving message keeps the person as its author and is not stored with the note.
    let first = rig.stored_items(&bots.fern).remove(0);
    assert!(matches!(
        first,
        ThreadItem::Message { author: Author::You, text, from: Some(_), .. } if text == POEM
    ));
    rig.wait_for(&bots.fern, RunState::Thinking).await;

    // Fern's conversation takes its title from Reed's message.
    answer(&bots.fern_feeds[0], "Tightened.");
    rig.wait_for(&bots.fern, RunState::Done).await;
    let fern_row = rig
        .engine
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.conversation == bots.fern)
        .unwrap();
    assert_eq!(fern_row.title, "Goats on the hill, goats in the hay.");
    // Fern's reply addresses nobody, so it stays with Fern.
    settle().await;
    assert!(rig.received(&bots.reed).is_empty());
    rig.assert_patches_match_items(&bots.fern);
    rig.assert_patches_match_items(&bots.reed);
}

impl Rig {
    /// Asserts that the thread the UI built from patches is the stored one.
    fn assert_patches_match_items(&self, session: &SessionId) {
        assert_eq!(self.sink.replay(session).0, self.stored_items(session));
    }
}

#[tokio::test]
async fn a_tag_mid_line_or_a_bot_the_person_did_not_tag_is_passed_nothing() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 1);
    let (wren_stub, _wren_feeds) = stub(1);
    rig.stub_bot_with_role(wren_stub.clone(), "stub-w", "Wren", "");

    rig.engine
        .send(&bots.reed, "Write a poem and have @Fern edit it")
        .await
        .unwrap();
    answer(
        &bots.reed_feeds[0],
        "Here it is. I'll ask @Fern to look.\n@Wren please summarise it.",
    );
    rig.wait_for(&bots.reed, RunState::Done).await;
    settle().await;

    assert!(sent(&bots.fern_stub).is_empty());
    assert!(sent(&wren_stub).is_empty());
    assert!(rig.passes(&bots.reed).is_empty());
    assert!(rig.notes(&bots.reed).is_empty());
}

#[tokio::test]
async fn a_bot_passes_to_another_only_once_for_a_request() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 2, 1);
    answer(&bots.reed_feeds[0], "Draft ready.\n@Fern your turn.");
    answer(&bots.fern_feeds[0], "Edited.\n@Reed back to you.");
    answer(&bots.reed_feeds[1], "Thanks.\n@Fern looks good.");

    rig.engine
        .send(&bots.reed, "Draft something with @Fern")
        .await
        .unwrap();
    until("Reed's second turn", || {
        sent(&bots.reed_stub).len() == 2 && rig.ended(&bots.reed)
    })
    .await;
    settle().await;

    // Fern's answer came back to Reed, and Reed's second reply went nowhere.
    assert_eq!(sent(&bots.fern_stub).len(), 1);
    assert_eq!(rig.passes(&bots.reed), [("Fern".to_owned(), false)]);
    assert_eq!(rig.passes(&bots.fern), [("Reed".to_owned(), false)]);
    assert_eq!(rig.received(&bots.fern).len(), 1);
    assert_eq!(rig.received(&bots.reed).len(), 1);
    assert!(rig.notes(&bots.reed).is_empty());
    // Fern is told Reed may be answered. Reed is told Fern won't see what it says next.
    assert!(sent(&bots.fern_stub)[0].contains("start a line of it with @Reed"));
    let back = &sent(&bots.reed_stub)[1];
    assert!(back.starts_with("[Mosspit: the message below is from Fern"));
    assert!(back.ends_with("Fern won't see your reply.]"));
}

#[tokio::test]
async fn passing_stops_at_the_limit_with_a_note() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 0, 1);
    let stored = rig.engine.inner.store.bots().unwrap();
    let bot = |name: &str| stored.iter().find(|bot| bot.name == name).unwrap().clone();
    // A message that has already been passed as often as Mosspit allows reaches Fern.
    let from = Sender {
        bot: bot("Reed").id,
        name: "Reed".into(),
        look: "Reed".into(),
        passes: MAX_PASSES,
        may_pass_to: Vec::new(),
        passed: Vec::new(),
    };
    answer(&bots.fern_feeds[0], "Looked.\n@Reed here you go.");

    let held = rig
        .engine
        .pass_to(&bot("Fern"), "One more look?", &from)
        .await
        .unwrap();
    assert!(!held);
    until("the limit's note", || !rig.notes(&bots.fern).is_empty()).await;

    assert_eq!(
        rig.notes(&bots.fern),
        ["Mosspit stopped here: this has been passed between bots 8 times."]
    );
    assert!(rig.passes(&bots.fern).is_empty());
    assert!(rig.received(&bots.reed).is_empty());
}

#[tokio::test]
async fn a_busy_bot_gets_the_message_after_its_turn_and_never_during_it() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 2);
    rig.engine
        .send(&bots.fern, "Draft the changelog")
        .await
        .unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&bots.fern, "Bot: Working").await;

    rig.engine
        .send(&bots.reed, "Write a poem and have @Fern edit it")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !rig.passes(&bots.reed).is_empty()).await;

    assert_eq!(rig.passes(&bots.reed), [("Fern".to_owned(), true)]);
    assert_eq!(
        rig.waiting_from(&bots.fern),
        [(Some("Reed".to_owned()), POEM.to_owned(), WaitingState::Held)]
    );
    let stored = rig.engine.inner.store.waiting(&bots.fern).unwrap();
    assert_eq!(stored[0].stage, WaitingStage::Held);
    assert_eq!(stored[0].from.as_ref().unwrap().name, "Reed");
    settle().await;
    // Nothing reached the running turn.
    assert_eq!(sent(&bots.fern_stub).len(), 1);
    assert!(rig.received(&bots.fern).is_empty());
    assert!(
        rig.engine
            .inner
            .store
            .draft(&bots.fern)
            .unwrap()
            .unwrap_or_default()
            .is_empty()
    );

    bots.fern_feeds[0].send(at(1, done())).unwrap();
    until("the message's turn", || sent(&bots.fern_stub).len() == 2).await;
    assert!(sent(&bots.fern_stub)[1].starts_with("[Mosspit: the message below is from Reed"));
    assert_eq!(
        rig.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
    assert!(rig.waiting_from(&bots.fern).is_empty());
}

#[tokio::test]
async fn a_waiting_message_from_a_bot_can_be_removed() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 2);
    rig.engine.send(&bots.fern, "Draft it").await.unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&bots.fern, "Bot: Working").await;
    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !rig.passes(&bots.reed).is_empty()).await;

    let id = rig.engine.open(&bots.fern).unwrap().waiting[0].id.clone();
    rig.engine.remove_waiting(&bots.fern, &id).unwrap();
    assert!(rig.waiting_from(&bots.fern).is_empty());
    assert!(
        rig.engine
            .inner
            .store
            .waiting(&bots.fern)
            .unwrap()
            .is_empty()
    );

    bots.fern_feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&bots.fern, RunState::Done).await;
    settle().await;
    assert_eq!(sent(&bots.fern_stub).len(), 1);
}

#[tokio::test]
async fn a_waiting_message_from_a_bot_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let bots = reed_and_fern(&first, 1, 1);
    first.engine.send(&bots.fern, "Draft it").await.unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    first.wait_for_text(&bots.fern, "Bot: Working").await;
    first
        .engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !first.passes(&bots.reed).is_empty()).await;
    // The first engine's turn never hears another event, as if the app had closed.
    let _kept = (first, bots.fern_feeds);

    let second = rig_with(Store::open(&path).unwrap());
    let (fern_stub, fern_feeds) = stub(2);
    lock(&second.engine.inner.backends)
        .insert((BackendId::new("stub-f"), String::new()), fern_stub.clone());
    second.engine.recover().await.unwrap();
    assert_eq!(
        second.waiting_from(&bots.fern),
        [(Some("Reed".to_owned()), POEM.to_owned(), WaitingState::Held)]
    );

    // The picked up turn replays what was stored, then ends.
    fern_feeds[0].send(at(0, text("Working"))).unwrap();
    fern_feeds[0].send(at(1, done())).unwrap();
    until("the message's turn", || sent(&fern_stub).len() == 1).await;
    assert!(sent(&fern_stub)[0].starts_with("[Mosspit: the message below is from Reed"));
    assert_eq!(
        second.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
    drop(fern_feeds);
}

#[tokio::test]
async fn a_reply_passed_on_while_mosspit_quits_waits_until_it_is_next_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let bots = reed_and_fern(&first, 1, 1);
    first
        .engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    until("Reed's turn", || sent(&bots.reed_stub).len() == 1).await;
    first.engine.shutdown().await;
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !first.passes(&bots.reed).is_empty()).await;
    settle().await;
    assert_eq!(first.passes(&bots.reed), [("Fern".to_owned(), true)]);
    assert!(sent(&bots.fern_stub).is_empty());
    let _kept = (first, bots.fern_feeds);

    let second = rig_with(Store::open(&path).unwrap());
    let (fern_stub, _feeds) = stub(1);
    lock(&second.engine.inner.backends)
        .insert((BackendId::new("stub-f"), String::new()), fern_stub.clone());
    second.engine.recover().await.unwrap();
    second.engine.open(&bots.fern).unwrap();
    until("the message's turn", || sent(&fern_stub).len() == 1).await;
    assert_eq!(
        second.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
}

/// The window opens conversations from a thread with no runtime of its own.
#[tokio::test]
async fn opening_from_any_thread_carries_a_waiting_message_from_a_bot_on() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 0, 1);
    let from = Sender {
        bot: rig.bot_of(&bots.reed),
        name: "Reed".into(),
        look: "Reed".into(),
        passes: 1,
        may_pass_to: Vec::new(),
        passed: Vec::new(),
    };
    // As stored when Mosspit closes between the end of a turn and the start of the next.
    let store = &rig.engine.inner.store;
    store.add_passed(&bots.fern, POEM, &from, 1).unwrap();

    std::thread::scope(|scope| {
        scope.spawn(|| rig.engine.open(&bots.fern).unwrap());
    });
    until("the message's turn", || sent(&bots.fern_stub).len() == 1).await;
    assert_eq!(
        rig.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
}

#[tokio::test]
async fn a_stop_returns_the_persons_messages_but_never_a_bots() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 2);
    rig.engine.send(&bots.fern, "Draft it").await.unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&bots.fern, "Bot: Working").await;
    rig.engine.send(&bots.fern, "And the dates").await.unwrap();
    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !rig.passes(&bots.reed).is_empty()).await;

    rig.engine.stop(&bots.fern).await.unwrap();
    bots.fern_feeds[0]
        .send(at(
            1,
            BackendEvent::TurnEnded {
                reason: EndReason::Stopped,
            },
        ))
        .unwrap();
    // The person's message goes back to the composer; Reed's starts the next turn.
    until("the message's turn", || sent(&bots.fern_stub).len() == 2).await;
    assert!(sent(&bots.fern_stub)[1].starts_with("[Mosspit: the message below is from Reed"));
    let view = rig.engine.open(&bots.fern).unwrap();
    assert_eq!(view.draft, "And the dates");
    assert!(!view.draft.contains("Goats"));
    assert!(rig.returned().iter().all(|text| !text.contains("Goats")));
    assert!(view.waiting.is_empty());
    assert_eq!(
        rig.received(&bots.fern),
        [("Reed".to_owned(), POEM.to_owned())]
    );
}

#[tokio::test]
async fn a_turn_that_fails_is_announced_although_a_bot_s_message_starts_the_next() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 2);
    let fern = rig.bot_of(&bots.fern);
    rig.engine.send(&bots.fern, "Draft it").await.unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&bots.fern, "Bot: Working").await;
    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the held pass", || !rig.passes(&bots.reed).is_empty()).await;

    let failed = BackendEvent::Error {
        message: "The model fell over.".into(),
        code: None,
    };
    bots.fern_feeds[0].send(at(1, failed)).unwrap();
    until("the message's turn", || sent(&bots.fern_stub).len() == 2).await;
    answer(&bots.fern_feeds[1], "Tightened.");
    rig.wait_for(&bots.fern, RunState::Done).await;
    settle().await;

    let moments: Vec<Moment> = rig
        .sink
        .moments()
        .into_iter()
        .filter(|moment| moment.bot() == &fern)
        .collect();
    // The next turn starts quietly, since a start takes the notification of the failure down.
    assert_eq!(
        moments,
        [
            Moment::TurnStarted { bot: fern.clone() },
            Moment::Stuck {
                bot: fern.clone(),
                name: "Fern".into(),
                message: "The model fell over.".into(),
                schedule: None,
            },
            Moment::TurnEnded {
                bot: fern,
                name: "Fern".into(),
                reason: EndReason::Completed,
                reply: "Tightened.".into(),
                schedule: None,
            },
        ]
    );
}

#[tokio::test]
async fn a_passed_message_leaves_the_draft_and_its_attachments_alone() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 1);
    rig.engine.set_draft(&bots.fern, "half a thought").unwrap();
    let file = rig
        .engine
        .attach(
            &bots.fern,
            "notes.txt",
            "text/plain",
            b"hello",
            AttachTo::Draft,
        )
        .unwrap();

    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("Fern's turn", || sent(&bots.fern_stub).len() == 1).await;

    let view = rig.engine.open(&bots.fern).unwrap();
    assert_eq!(view.draft, "half a thought");
    assert_eq!(view.draft_attachments, [file]);
    assert!(matches!(
        &view.items[0],
        ThreadItem::Message { attachments, from: Some(_), .. } if attachments.is_empty()
    ));
    assert!(!sent(&bots.fern_stub)[0].contains("hello"));
    assert!(lock(&bots.fern_stub.requests)[0].images.is_empty());
}

#[tokio::test]
async fn a_turn_that_ends_badly_passes_nothing() {
    let endings = [
        BackendEvent::TurnEnded {
            reason: EndReason::Stopped,
        },
        BackendEvent::TurnEnded {
            reason: EndReason::Truncated,
        },
        BackendEvent::Error {
            message: "The model fell over.".into(),
            code: None,
        },
    ];
    for ending in endings {
        let rig = rig();
        let bots = reed_and_fern(&rig, 1, 1);
        rig.engine
            .send(&bots.reed, "Ask @Fern after")
            .await
            .unwrap();
        bots.reed_feeds[0].send(at(0, text(POEM))).unwrap();
        bots.reed_feeds[0].send(at(1, ending.clone())).unwrap();
        until("the end", || rig.ended(&bots.reed)).await;
        settle().await;

        assert!(sent(&bots.fern_stub).is_empty(), "{ending:?}");
        assert!(rig.passes(&bots.reed).is_empty(), "{ending:?}");
        assert!(rig.received(&bots.fern).is_empty(), "{ending:?}");
    }
}

#[tokio::test]
async fn a_turn_a_bot_started_cannot_be_sent_again_or_edited() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 1);
    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("Fern's turn", || sent(&bots.fern_stub).len() == 1).await;
    answer(&bots.fern_feeds[0], "Tightened.");
    rig.wait_for(&bots.fern, RunState::Done).await;

    let last = rig.engine.open(&bots.fern).unwrap().last_turn;
    assert!(!last.try_again);
    assert!(!last.edit);
    let again = rig.engine.redo(&bots.fern, None).await.unwrap_err();
    assert_eq!(again.to_string(), PASSED_REDO);
    let edit = rig
        .engine
        .redo(&bots.fern, Some("Other"))
        .await
        .unwrap_err();
    assert_eq!(edit.to_string(), PASSED_REDO);
    assert_eq!(sent(&bots.fern_stub).len(), 1);
}

#[tokio::test]
async fn a_deleted_bot_is_noted_as_gone() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 1);
    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    bots.reed_feeds[0].send(at(0, text(POEM))).unwrap();
    rig.wait_for_text(&bots.reed, &format!("Bot: {POEM}")).await;
    rig.engine
        .delete_bot(&rig.bot_of(&bots.fern))
        .await
        .unwrap();
    bots.reed_feeds[0].send(at(1, done())).unwrap();
    until("the note", || !rig.notes(&bots.reed).is_empty()).await;

    assert_eq!(
        rig.notes(&bots.reed),
        ["Fern is gone, so this wasn't passed on."]
    );
    assert!(rig.passes(&bots.reed).is_empty());
}

#[tokio::test]
async fn trials_and_hermes_section_conversations_never_pass() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 2, 1);
    let backend = BackendId::new("stub-r");

    let trial = rig
        .engine
        .trial_open(&backend, "", None)
        .unwrap()
        .thread
        .session;
    let draft = TrialDraft {
        name: "Tester".into(),
        role: String::new(),
        instructions: String::new(),
        model: None,
        codex: None,
        agent: None,
    };
    rig.engine
        .trial_send(&trial, draft, "Write a poem and have @Fern edit it")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], POEM);
    until("the trial's end", || rig.ended(&trial)).await;

    let section = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    rig.engine
        .send(&section, "Write a poem and have @Fern edit it")
        .await
        .unwrap();
    answer(&bots.reed_feeds[1], POEM);
    until("the section's end", || rig.ended(&section)).await;
    settle().await;

    assert!(sent(&bots.fern_stub).is_empty());
    assert!(rig.passes(&trial).is_empty());
    assert!(rig.passes(&section).is_empty());
    // Neither is told it may pass anything on.
    for text in sent(&bots.reed_stub) {
        assert_eq!(text, "Write a poem and have @Fern edit it");
    }
}

#[tokio::test]
async fn messages_from_several_bots_go_one_turn_each_oldest_first() {
    let rig = rig();
    let bots = reed_and_fern(&rig, 1, 3);
    let (wren_stub, wren_feeds) = stub(1);
    let wren = rig.stub_bot_with_role(wren_stub, "stub-w", "Wren", "");
    rig.engine.send(&bots.fern, "Draft it").await.unwrap();
    bots.fern_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&bots.fern, "Bot: Working").await;

    rig.engine
        .send(&bots.reed, "Ask @Fern after")
        .await
        .unwrap();
    answer(&bots.reed_feeds[0], "From Reed.\n@Fern look.");
    until("Reed's pass", || !rig.passes(&bots.reed).is_empty()).await;
    rig.engine.send(&wren, "Ask @Fern too").await.unwrap();
    answer(&wren_feeds[0], "From Wren.\n@Fern look.");
    until("Wren's pass", || !rig.passes(&wren).is_empty()).await;
    assert_eq!(rig.waiting_from(&bots.fern).len(), 2);

    bots.fern_feeds[0].send(at(1, done())).unwrap();
    until("Reed's turn", || sent(&bots.fern_stub).len() == 2).await;
    assert!(sent(&bots.fern_stub)[1].contains("From Reed.\n@Fern look."));
    // Wren's waits for the end of Reed's turn.
    settle().await;
    assert_eq!(sent(&bots.fern_stub).len(), 2);
    assert_eq!(
        rig.waiting_from(&bots.fern),
        [(
            Some("Wren".to_owned()),
            "From Wren.\n@Fern look.".to_owned(),
            WaitingState::Held
        )]
    );

    answer(&bots.fern_feeds[1], "Done for Reed.");
    until("Wren's turn", || sent(&bots.fern_stub).len() == 3).await;
    assert!(sent(&bots.fern_stub)[2].starts_with("[Mosspit: the message below is from Wren"));
    assert_eq!(
        rig.received(&bots.fern),
        [
            ("Reed".to_owned(), "From Reed.\n@Fern look.".to_owned()),
            ("Wren".to_owned(), "From Wren.\n@Fern look.".to_owned()),
        ]
    );
}
