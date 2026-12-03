//! Moving a bot to another backend or model: the conversation carries on, the earlier
//! conversation is handed over once to a backend that starts a new session, and a bot at work
//! can't move.

use std::path::Path;

use super::conversation_tests::invalid;
use super::tests::{Feed, Rig, Stub, at, done, reply, rig, rig_with, stub, text};
use super::*;
use crate::adapters::codex::Access;
use crate::event::RequestKind;
use crate::schedule::{CatchUp, Repeat};
use crate::testkit::FakeServer;

const HANDED: &str = "[Sent by Mosspit, the app the person uses to talk to you.";
const LEFT_OUT: &str = "[Earlier messages were left out";

impl Rig {
    /// Adds a backend of `kind` whose turns go to a scripted stub, with no bot on it.
    pub(super) fn stub_on(
        &self,
        kind: BackendKind,
        id: &str,
        label: &str,
        stub: Arc<Stub>,
    ) -> BackendId {
        self.stub_as(kind, id, label, "", stub)
    }

    fn stub_as(
        &self,
        kind: BackendKind,
        id: &str,
        label: &str,
        agent: &str,
        stub: Arc<Stub>,
    ) -> BackendId {
        let id = BackendId::new(id);
        self.engine
            .inner
            .store
            .save_backend(&BackendRecord {
                id: id.clone(),
                kind,
                label: label.into(),
                base_url: "http://stub".into(),
                key_ref: None,
                capabilities: None,
                note_on: true,
                note: None,
                agent: agent.into(),
                command: None,
            })
            .unwrap();
        lock(&self.engine.inner.backends).insert((id.clone(), String::new()), stub);
        id
    }

    /// Sends a message and feeds the stub a whole reply to it.
    pub(super) async fn talk(&self, session: &SessionId, feed: &Feed, message: &str, answer: &str) {
        self.engine.send(session, message).await.unwrap();
        feed.send(at(0, text(answer))).unwrap();
        feed.send(at(1, done())).unwrap();
        self.wait_for(session, RunState::Done).await;
    }

    /// Waits until no turn runs, whether or not its result was read.
    async fn wait_at_rest(&self, session: &SessionId) {
        for _ in 0..400 {
            if matches!(self.state(session), RunState::Done | RunState::Idle) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the turn never ended");
    }

    fn record(&self, session: &SessionId) -> SessionRecord {
        self.engine.inner.store.session(session).unwrap().unwrap()
    }

    pub(super) fn bot_record(&self, bot: &BotId) -> BotRecord {
        self.engine.inner.store.bot(bot).unwrap().unwrap()
    }
}

/// A move to `backend` with `model`, working in `folder` where the backend needs one.
fn moving(
    rig: &Rig,
    bot: &BotId,
    backend: &BackendId,
    model: Option<&str>,
    folder: &Path,
) -> EditBot {
    let saved = rig.bot_record(bot);
    EditBot {
        backend: Some(backend.clone()),
        handle: String::new(),
        name: saved.name,
        model: model.map(Into::into),
        role: saved.role,
        instructions: saved.instructions,
        look: saved.look,
        codex: Some(CodexSettings {
            folder: folder.display().to_string(),
            access: Access::Read,
            effort: String::new(),
        }),
        agent: Some(AgentSettings {
            folder: folder.display().to_string(),
            options: std::collections::BTreeMap::new(),
        }),
    }
}

pub(super) fn requests(stub: &Stub) -> Vec<TurnRequest> {
    lock(&stub.requests).clone()
}

fn moved_away(error: EngineError) -> String {
    match error {
        EngineError::Occupied(message) => message,
        other => panic!("expected a refusal while the bot works, got {other:?}"),
    }
}

#[tokio::test]
async fn a_move_between_backends_that_keep_sessions_hands_the_conversation_over_once() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, hermes_feeds) = stub(1);
    let (claude, claude_feeds) = stub(2);
    let session = rig.stub_bot_named(hermes.clone(), "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&session);
    rig.talk(&session, &hermes_feeds[0], "Hello", "Hi there")
        .await;

    let edit = moving(&rig, &bot, &claude_id, Some("haiku"), work.path());
    let view = rig.engine.edit_bot(&bot, edit).unwrap();
    assert_eq!(view.backend, claude_id);
    assert_eq!(
        view.conversation, session,
        "the bot carries on in the same conversation"
    );
    assert_eq!(
        rig.texts(&session).last().unwrap(),
        "Quiet note: Now on Claude Code with haiku."
    );
    assert_eq!(rig.record(&session).backend, claude_id);
    assert_eq!(rig.record(&session).remote_id, None);

    rig.talk(&session, &claude_feeds[0], "Next", "Carrying on")
        .await;
    rig.talk(&session, &claude_feeds[1], "Third", "Still here")
        .await;

    let sent = requests(&claude);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].session, None, "the first turn starts a new session");
    assert!(sent[0].text.starts_with(HANDED), "{}", sent[0].text);
    assert!(
        sent[0]
            .text
            .contains("The person: Hello\n\nYou: Hi there\n\n")
    );
    assert!(sent[0].text.ends_with("The new message follows.]\n\nNext"));
    assert_eq!(sent[0].text.matches("Hi there").count(), 1);
    assert!(
        !sent[0].text.contains("Now on"),
        "the line is Mosspit's, not the bot's"
    );
    assert_eq!(sent[0].model.as_deref(), Some("haiku"));
    let note = sent[0].instructions.clone().unwrap_or_default();
    assert!(note.contains("Mosspit starts the Claude Code"), "{note}");
    // Later turns carry on in that session with only the new message.
    assert_eq!(sent[1].session, Some(SessionId::new("remote-1")));
    assert_eq!(sent[1].text, "Third");
    assert_eq!(requests(&hermes).len(), 1);
    // The conversation shows only what the person wrote.
    assert_eq!(
        rig.texts(&session),
        [
            "You: Hello",
            "Bot: Hi there",
            "Quiet note: Now on Claude Code with haiku.",
            "You: Next",
            "Bot: Carrying on",
            "You: Third",
            "Bot: Still here",
        ]
    );
}

#[tokio::test]
async fn a_move_to_a_chat_server_sends_the_history_and_back_hands_it_over() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    let chat = rig.bot_record(&bot).backend;
    let (hermes, feeds) = stub(2);
    let hermes_id = rig.stub_on(BackendKind::Hermes, "hermes", "Home", hermes.clone());
    let work = tempfile::tempdir().unwrap();

    server.enqueue(reply("One", 1, 1));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    rig.engine
        .edit_bot(&bot, moving(&rig, &bot, &hermes_id, None, work.path()))
        .unwrap();
    assert_eq!(
        rig.texts(&session).last().unwrap(),
        "Quiet note: Now on Home."
    );
    assert_eq!(
        rig.engine.bots().unwrap()[0].model,
        None,
        "Hermes picks its own"
    );
    rig.talk(&session, &feeds[0], "Second", "Two").await;
    let sent = requests(&hermes);
    assert!(sent[0].history.is_empty());
    assert!(sent[0].text.contains("The person: First\n\nYou: One\n\n"));
    assert!(sent[0].text.ends_with("\n\nSecond"));

    rig.engine
        .move_bot(
            &bot,
            MoveBot {
                backend: chat.clone(),
                handle: None,
                model: Some("test-model".into()),
                options: None,
            },
        )
        .unwrap();
    assert_eq!(
        rig.texts(&session).last().unwrap(),
        "Quiet note: Now on Fake with test-model."
    );
    server.enqueue(reply("Three", 1, 1));
    rig.engine.send(&session, "Third").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    let body: serde_json::Value =
        serde_json::from_str(&server.requests().last().unwrap().body).unwrap();
    let sent: Vec<(&str, &str)> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["role"].as_str().unwrap(), m["content"].as_str().unwrap()))
        .filter(|(role, _)| *role != "system")
        .collect();
    // A chat server is sent the whole conversation every turn, so nothing is handed over.
    assert_eq!(
        sent,
        [
            ("user", "First"),
            ("assistant", "One"),
            ("user", "Second"),
            ("assistant", "Two"),
            ("user", "Third"),
        ]
    );

    // Back on Hermes, a new session there is handed everything said since.
    rig.engine
        .edit_bot(&bot, moving(&rig, &bot, &hermes_id, None, work.path()))
        .unwrap();
    rig.talk(&session, &feeds[1], "Fourth", "Four").await;
    let again = &requests(&hermes)[1];
    assert_eq!(again.session, None);
    assert!(
        again
            .text
            .contains("You: Two\n\nThe person: Third\n\nYou: Three\n\n")
    );
    assert!(again.text.ends_with("\n\nFourth"));
}

#[tokio::test]
async fn a_change_of_model_alone_carries_on_in_the_same_session() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (claude, feeds) = stub(2);
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let view = rig
        .engine
        .new_bot(NewBot {
            backend: claude_id.clone(),
            handle: String::new(),
            name: "Reed".into(),
            model: Some("haiku".into()),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: Some(CodexSettings {
                folder: work.path().display().to_string(),
                access: Access::Change,
                effort: "high".into(),
            }),
            agent: None,
            group: None,
        })
        .unwrap();
    let session = view.conversation;
    rig.talk(&session, &feeds[0], "Hello", "Hi").await;

    let to = MoveBot {
        backend: claude_id.clone(),
        handle: None,
        model: Some("opus".into()),
        options: None,
    };
    let view = rig.engine.move_bot(&view.id, to).unwrap();
    assert_eq!(view.model.as_deref(), Some("opus"));
    let kept = view.codex.unwrap();
    assert_eq!(kept.folder, work.path().display().to_string());
    assert_eq!(kept.access, Access::Change, "what it may do stays");
    assert_eq!(
        kept.effort, "",
        "an effort chosen for another model starts on the default"
    );
    assert_eq!(
        rig.texts(&session).last().unwrap(),
        "Quiet note: Now on Claude Code with opus."
    );
    assert_eq!(rig.record(&session).remote_id.as_deref(), Some("remote-1"));

    rig.talk(&session, &feeds[1], "Again", "Sure").await;
    let sent = requests(&claude);
    assert_eq!(sent[1].session, Some(SessionId::new("remote-1")));
    assert_eq!(sent[1].text, "Again");
    assert_eq!(sent[1].model.as_deref(), Some("opus"));
}

#[tokio::test]
async fn a_bot_at_work_can_not_move_and_nothing_changes() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, feeds) = stub(2);
    let (claude, _) = stub(0);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(BackendKind::ClaudeCode, "claude", "Claude Code", claude);
    let bot = rig.bot_of(&session);
    let try_move = || {
        rig.engine.edit_bot(
            &bot,
            moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
        )
    };
    let placed = |rig: &Rig| {
        let record = rig.record(&session);
        (
            rig.bot_record(&bot),
            record.backend,
            record.handle,
            record.remote_id,
        )
    };

    // In the middle of a reply.
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Working on it"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working on it").await;
    let before = placed(&rig);
    let working = "Reed is working, so its backend and model can't change until it finishes.";
    assert_eq!(moved_away(try_move().unwrap_err()), working);
    assert_eq!(
        rig.engine.bots().unwrap()[0].unmovable.as_deref(),
        Some(working)
    );
    let quick = MoveBot {
        backend: claude_id.clone(),
        handle: None,
        model: Some("haiku".into()),
        options: None,
    };
    assert_eq!(
        moved_away(rig.engine.move_bot(&bot, quick).unwrap_err()),
        working
    );
    // A rename alone still goes through.
    let mut rename = moving(&rig, &bot, &BackendId::new("hermes"), None, work.path());
    rename.name = "Reed".into();
    rig.engine.edit_bot(&bot, rename).unwrap();

    // With a message waiting to be sent.
    rig.engine.send(&session, "Also this").await.unwrap();
    let held = "Reed has a message waiting to be sent, so its backend and model can't change until it goes.";
    assert_eq!(moved_away(try_move().unwrap_err()), held);

    // While a request waits on the person.
    feeds[0]
        .send(at(
            1,
            BackendEvent::RequestOpened {
                id: RequestId::new("r1"),
                kind: RequestKind::Approval,
                summary: "Delete the cache".into(),
                command: Some("rm -r cache".into()),
                choices: vec!["once".into(), "deny".into()],
                flagged: false,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Waiting).await;
    let waiting = "Reed is waiting on you, so its backend and model can't change until you answer.";
    assert_eq!(moved_away(try_move().unwrap_err()), waiting);
    assert_eq!(placed(&rig), before, "nothing on disk changed");
    assert!(
        !rig.texts(&session)
            .iter()
            .any(|line| line.contains("Now on"))
    );

    // Once it is done, it moves.
    feeds[0]
        .send(at(
            2,
            BackendEvent::RequestClosed {
                id: RequestId::new("r1"),
                outcome: crate::event::RequestOutcome::Allowed,
            },
        ))
        .unwrap();
    feeds[0].send(at(3, done())).unwrap();
    feeds[1].send(at(0, text("Noted"))).unwrap();
    feeds[1].send(at(1, done())).unwrap();
    rig.wait_for_text(&session, "Bot: Noted").await;
    rig.wait_at_rest(&session).await;
    assert_eq!(rig.engine.bots().unwrap()[0].unmovable, None);
    try_move().unwrap();
}

#[tokio::test]
async fn a_conversation_from_history_follows_its_bot_when_next_sent_to() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, hermes_feeds) = stub(1);
    let (claude, claude_feeds) = stub(1);
    let old = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&old);
    rig.talk(&old, &hermes_feeds[0], "Plan the trip", "Here is a plan")
        .await;
    let fresh = rig.engine.new_conversation(&bot).unwrap().conversation;

    rig.engine
        .edit_bot(
            &bot,
            moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
        )
        .unwrap();
    // The empty current conversation moves with no line, and the old one stays as it was.
    assert_eq!(rig.record(&fresh).backend, claude_id);
    assert!(rig.texts(&fresh).is_empty());
    rig.engine.open_conversation(&bot, &old).unwrap();
    assert_eq!(rig.record(&old).backend, BackendId::new("hermes"));
    assert_eq!(
        rig.texts(&old),
        ["You: Plan the trip", "Bot: Here is a plan"]
    );

    rig.talk(&old, &claude_feeds[0], "Add a day", "Done").await;
    assert_eq!(rig.record(&old).backend, claude_id);
    let sent = requests(&claude);
    assert!(
        sent[0]
            .text
            .contains("The person: Plan the trip\n\nYou: Here is a plan")
    );
    assert!(sent[0].text.ends_with("\n\nAdd a day"));
    assert_eq!(
        rig.texts(&old),
        [
            "You: Plan the trip",
            "Bot: Here is a plan",
            "Quiet note: Now on Claude Code with haiku.",
            "You: Add a day",
            "Bot: Done",
        ]
    );
}

#[tokio::test]
async fn the_conversation_is_handed_over_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let work = tempfile::tempdir().unwrap();
    let (session, bot) = {
        let rig = rig_with(Store::open(&path).unwrap());
        let (hermes, feeds) = stub(1);
        let (claude, _) = stub(0);
        let session = rig.stub_bot_named(hermes, "hermes", "Reed");
        let claude_id = rig.stub_on(BackendKind::ClaudeCode, "claude", "Claude Code", claude);
        let bot = rig.bot_of(&session);
        rig.talk(&session, &feeds[0], "Hello", "Hi there").await;
        rig.engine
            .edit_bot(
                &bot,
                moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
            )
            .unwrap();
        (session, bot)
    };

    let rig = rig_with(Store::open(&path).unwrap());
    let (claude, feeds) = stub(1);
    lock(&rig.engine.inner.backends)
        .insert((BackendId::new("claude"), String::new()), claude.clone());
    assert_eq!(rig.bot_of(&session), bot);
    rig.talk(&session, &feeds[0], "Next", "Carrying on").await;
    let sent = requests(&claude);
    assert_eq!(sent[0].session, None);
    assert!(sent[0].text.contains("The person: Hello\n\nYou: Hi there"));
    assert!(sent[0].text.ends_with("\n\nNext"));
}

#[tokio::test]
async fn a_long_conversation_is_handed_over_in_part() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, _) = stub(0);
    let (claude, feeds) = stub(1);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&session);
    let store = &rig.engine.inner.store;
    for n in 0..60 {
        let said = BackendEvent::UserMessage {
            text: format!("Question {n} {}", "q".repeat(1_500)),
            attachments: Vec::new(),
            from: None,
        };
        store.append_event(&session, None, &said, 1).unwrap();
        let answered = text(&format!("Answer {n} {}", "a".repeat(1_500)));
        store.append_event(&session, None, &answered, 1).unwrap();
        store.append_event(&session, None, &done(), 1).unwrap();
    }

    rig.engine
        .edit_bot(&bot, moving(&rig, &bot, &claude_id, None, work.path()))
        .unwrap();
    rig.talk(&session, &feeds[0], "Sum it up", "Done").await;
    let sent = &requests(&claude)[0].text;
    assert!(sent.starts_with(HANDED));
    assert!(sent.contains(LEFT_OUT));
    assert!(sent.contains("You: Answer 59 "));
    assert!(!sent.contains("Question 0 "));
    assert!(sent.chars().count() < handover::MOST + 1_000);
    assert!(sent.ends_with("\n\nSum it up"));
}

#[tokio::test]
async fn trying_the_first_message_after_a_move_again_hands_the_conversation_over_again() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, hermes_feeds) = stub(1);
    let (claude, claude_feeds) = stub(2);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&session);
    rig.talk(&session, &hermes_feeds[0], "Hello", "Hi there")
        .await;
    rig.engine
        .edit_bot(
            &bot,
            moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
        )
        .unwrap();
    rig.talk(&session, &claude_feeds[0], "Next", "Not quite")
        .await;
    assert!(rig.engine.open(&session).unwrap().last_turn.try_again);

    rig.engine.redo(&session, None).await.unwrap();
    claude_feeds[1].send(at(0, text("Better"))).unwrap();
    claude_feeds[1].send(at(1, done())).unwrap();
    rig.wait_for_text(&session, "Bot: Better").await;
    rig.wait_at_rest(&session).await;

    let sent = requests(&claude);
    assert_eq!(
        sent[1].session, None,
        "the reply is tried again in a new session"
    );
    assert!(
        sent[1]
            .text
            .contains("The person: Hello\n\nYou: Hi there\n\n")
    );
    assert!(!sent[1].text.contains("Not quite"));
    assert!(sent[1].text.ends_with("\n\nNext"));
    assert_eq!(
        rig.texts(&session),
        [
            "You: Hello",
            "Bot: Hi there",
            "Quiet note: Now on Claude Code with haiku.",
            "You: Next",
            "Bot: Better",
        ]
    );
}

#[tokio::test]
async fn a_reply_from_before_a_move_can_be_tried_again_on_the_new_backend() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, hermes_feeds) = stub(2);
    let (claude, claude_feeds) = stub(1);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&session);
    rig.talk(&session, &hermes_feeds[0], "Hello", "Hi").await;
    rig.talk(&session, &hermes_feeds[1], "Write a poem", "Roses")
        .await;
    // Hermes keeps its own record, so its reply can't be taken back there.
    assert!(!rig.engine.open(&session).unwrap().last_turn.try_again);
    rig.engine
        .edit_bot(
            &bot,
            moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
        )
        .unwrap();
    assert!(rig.engine.open(&session).unwrap().last_turn.try_again);

    rig.engine.redo(&session, None).await.unwrap();
    claude_feeds[0].send(at(0, text("Violets"))).unwrap();
    claude_feeds[0].send(at(1, done())).unwrap();
    rig.wait_for_text(&session, "Bot: Violets").await;
    let sent = &requests(&claude)[0];
    assert!(sent.text.contains("The person: Hello\n\nYou: Hi\n\n"));
    assert!(!sent.text.contains("Roses"));
    assert!(sent.text.ends_with("\n\nWrite a poem"));
    assert_eq!(
        rig.texts(&session),
        [
            "You: Hello",
            "Bot: Hi",
            "Quiet note: Now on Claude Code with haiku.",
            "You: Write a poem",
            "Bot: Violets",
        ]
    );
}

#[tokio::test]
async fn a_message_held_for_the_next_turn_goes_alone_after_the_handover() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, hermes_feeds) = stub(1);
    let (claude, claude_feeds) = stub(2);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(
        BackendKind::ClaudeCode,
        "claude",
        "Claude Code",
        claude.clone(),
    );
    let bot = rig.bot_of(&session);
    rig.talk(&session, &hermes_feeds[0], "Hello", "Hi").await;
    rig.engine
        .edit_bot(
            &bot,
            moving(&rig, &bot, &claude_id, Some("haiku"), work.path()),
        )
        .unwrap();

    rig.engine.send(&session, "Next").await.unwrap();
    claude_feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working").await;
    rig.engine.send(&session, "Also this").await.unwrap();
    claude_feeds[0].send(at(1, done())).unwrap();
    claude_feeds[1].send(at(0, text("Got it"))).unwrap();
    claude_feeds[1].send(at(1, done())).unwrap();
    rig.wait_for_text(&session, "Bot: Got it").await;

    let sent = requests(&claude);
    assert!(sent[0].text.starts_with(HANDED));
    // The next turn is exactly the held message, as Claude Code remembers it.
    assert_eq!(sent[1].text, "Also this");
    assert_eq!(sent[1].session, Some(SessionId::new("remote-1")));
}

#[tokio::test]
async fn a_move_to_another_hermes_bot_carries_on_in_the_same_conversation() {
    let rig = rig();
    let (default, feeds) = stub(1);
    let (scout, scout_feeds) = stub(1);
    let session = rig.stub_bot_named(default, "hermes", "Reed");
    let backend = BackendId::new("hermes");
    let bot = rig.bot_of(&session);
    rig.engine
        .inner
        .store
        .add_hermes_bot(&backend, "scout", None, 1)
        .unwrap();
    lock(&rig.engine.inner.backends).insert((backend.clone(), "scout".into()), scout.clone());
    rig.talk(&session, &feeds[0], "Hello", "Hi").await;

    let mut edit = moving(&rig, &bot, &backend, None, Path::new("/"));
    edit.handle = "scout".into();
    let view = rig.engine.edit_bot(&bot, edit).unwrap();
    assert_eq!(view.conversation, session, "no new conversation starts");
    assert_eq!(
        rig.texts(&session).last().unwrap(),
        "Quiet note: Now on scout on Stub."
    );
    rig.talk(&session, &scout_feeds[0], "Next", "Sure").await;
    let sent = requests(&scout);
    assert_eq!(sent[0].session, None);
    assert!(sent[0].text.contains("The person: Hello\n\nYou: Hi"));
}

#[tokio::test]
async fn a_bot_with_schedules_can_not_move_to_an_agent_that_runs_only_for_a_person() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, _) = stub(0);
    let (agent, _) = stub(0);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let antigravity = rig.stub_as(BackendKind::Acp, "agy", "Antigravity", "antigravity", agent);
    let bot = rig.bot_of(&session);
    let schedule = rig
        .engine
        .new_schedule(super::ScheduleDraft {
            bot: bot.clone(),
            name: "Morning".into(),
            message: "Good morning".into(),
            repeat: Repeat::Minutes { every: 60 },
            catch_up: CatchUp::Skip,
        })
        .unwrap();
    let before = rig.bot_record(&bot);

    let refused = rig
        .engine
        .edit_bot(&bot, moving(&rig, &bot, &antigravity, None, work.path()))
        .unwrap_err();
    assert_eq!(
        invalid(refused),
        "Google Antigravity's terms allow it to run only for a person at the keyboard, so Reed can't move there while it has schedules. Delete its schedules first."
    );
    assert_eq!(rig.bot_record(&bot), before);

    rig.engine.delete_schedule(&schedule.id).await.unwrap();
    let view = rig
        .engine
        .edit_bot(&bot, moving(&rig, &bot, &antigravity, None, work.path()))
        .unwrap();
    assert_eq!(view.backend, antigravity);
}

#[tokio::test]
async fn a_move_refuses_what_making_a_bot_there_refuses() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    let chat = rig.bot_record(&bot).backend;
    let (claude, _) = stub(0);
    let claude_id = rig.stub_on(BackendKind::ClaudeCode, "claude", "Claude Code", claude);
    let (hermes, _) = stub(0);
    let hermes_id = rig.stub_on(BackendKind::Hermes, "hermes", "Home", hermes);
    rig.engine
        .edit_bot(&bot, moving(&rig, &bot, &hermes_id, None, Path::new("/")))
        .unwrap();
    let before = rig.bot_record(&bot);

    let no_model = moving(&rig, &bot, &chat, None, Path::new("/"));
    assert_eq!(
        invalid(rig.engine.edit_bot(&bot, no_model).unwrap_err()),
        "Choose a model for the bot."
    );
    let gone = moving(&rig, &bot, &claude_id, None, Path::new("/no/such/folder"));
    assert!(rig.engine.edit_bot(&bot, gone).is_err());
    let mut stranger = moving(&rig, &bot, &hermes_id, None, Path::new("/"));
    stranger.handle = "nobody".into();
    assert!(invalid(rig.engine.edit_bot(&bot, stranger).unwrap_err()).contains("no Hermes bot"));
    assert_eq!(rig.bot_record(&bot), before);
}

#[tokio::test]
async fn removing_a_backend_brings_the_conversations_left_on_it_along() {
    let rig = rig();
    let work = tempfile::tempdir().unwrap();
    let (hermes, feeds) = stub(1);
    let (claude, _) = stub(0);
    let old = rig.stub_bot_named(hermes, "hermes", "Reed");
    let claude_id = rig.stub_on(BackendKind::ClaudeCode, "claude", "Claude Code", claude);
    let bot = rig.bot_of(&old);
    rig.talk(&old, &feeds[0], "Hello", "Hi").await;
    rig.engine.new_conversation(&bot).unwrap();
    rig.engine
        .edit_bot(&bot, moving(&rig, &bot, &claude_id, None, work.path()))
        .unwrap();
    assert_eq!(rig.record(&old).backend, BackendId::new("hermes"));

    rig.engine
        .remove_backend(&BackendId::new("hermes"))
        .await
        .unwrap();
    assert_eq!(rig.record(&old).backend, claude_id);
    assert_eq!(
        rig.texts(&old).last().unwrap(),
        "Quiet note: Now on Claude Code."
    );
}
