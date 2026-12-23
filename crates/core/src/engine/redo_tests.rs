//! Trying the last reply again and editing the last message, on both kinds of backend.

use serde_json::{Value, json};

use super::conversation_tests::{
    bodies, created, event, hermes_instructions, hermes_run, invalid, remote_id, system,
};
use super::tests::{Rig, at, done, reply, rig, rig_with, stub, text};
use super::waiting_tests::slow_chat;
use super::*;
use crate::testkit::{FakeServer, Reply, Step};
use crate::thread::{LastTurn, TurnOutcome, TurnSummary};

fn allows(try_again: bool, edit: bool, tools: u32) -> LastTurn {
    LastTurn {
        try_again,
        edit,
        tools,
        start: None,
    }
}

impl Rig {
    /// What the last turn allows, as a fresh open returns it and as the patches last said.
    /// Which message started it is left out, for comparing with `allows`.
    fn last_turn(&self, session: &SessionId) -> LastTurn {
        let opened = self.engine.open(session).unwrap().last_turn;
        if let Some(sent) = self.sink.last_turn(session) {
            assert_eq!(sent, opened, "the UI was told something else");
        }
        LastTurn {
            start: None,
            ..opened
        }
    }

    /// Asserts that the thread the UI built from patches is the one a fresh open returns.
    fn assert_replay_matches(&self, session: &SessionId) {
        let view = self.engine.open(session).unwrap();
        assert_eq!(self.sink.replay(session).0, view.items);
    }
}

fn user(content: &str) -> Value {
    json!({ "role": "user", "content": content })
}

fn assistant(content: &str) -> Value {
    json!({ "role": "assistant", "content": content })
}

fn run_body(input: &str, session: Option<&str>) -> Value {
    let mut body = json!({ "input": input, "instructions": hermes_instructions() });
    if let Some(session) = session {
        body["session_id"] = json!(session);
    }
    body
}

fn last_body(server: &FakeServer, path: &str) -> Value {
    bodies(server, path).pop().expect("a request was sent")
}

/// A chat reply that sends a little text, then nothing for a long time.
fn slow_reply() -> Reply {
    Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Part"}}]}"#),
        Step::Wait(Duration::from_secs(5)),
    ])
}

fn tool_started(id: &str) -> BackendEvent {
    BackendEvent::ToolStarted {
        id: id.into(),
        name: "terminal".into(),
        input: format!("run {id}"),
    }
}

fn stopped() -> BackendEvent {
    BackendEvent::TurnEnded {
        reason: EndReason::Stopped,
    }
}

// Chat backends

#[tokio::test]
async fn trying_again_on_a_chat_backend_leaves_the_old_reply_out_of_the_history() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    rig.chat(&server, &session, "First", "One").await;
    rig.chat(&server, &session, "Second", "Two").await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));

    server.enqueue(reply("Two again", 1, 1));
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: First",
            "Bot: One",
            "usage",
            "You: Second",
            "Bot: Two again",
            "usage"
        ]
    );
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([system(), user("First"), assistant("One"), user("Second")])
    );
    // The reply taken back still counts.
    assert_eq!(rig.engine.usage(&session).unwrap().len(), 3);
    assert_eq!(rig.engine.session_spend(&session).unwrap().unknown_turns, 3);
    rig.assert_replay_matches(&session);
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));
}

#[tokio::test]
async fn editing_on_a_chat_backend_sends_the_new_text_in_place_of_the_old() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    rig.chat(&server, &session, "First", "One").await;
    rig.chat(&server, &session, "Second", "Two").await;

    rig.engine.set_draft(&session, "half a thought").unwrap();

    server.enqueue(reply("Short", 1, 1));
    rig.engine
        .redo(&session, Some("  Second, shorter "))
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    // The draft set aside while editing is still there.
    assert_eq!(rig.engine.open(&session).unwrap().draft, "half a thought");

    assert_eq!(
        rig.texts(&session),
        [
            "You: First",
            "Bot: One",
            "usage",
            "You: Second, shorter",
            "Bot: Short",
            "usage"
        ]
    );
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([
            system(),
            user("First"),
            assistant("One"),
            user("Second, shorter")
        ])
    );
    // Only the first message names the conversation.
    assert_eq!(rig.engine.bots().unwrap()[0].title, "First");
    rig.assert_replay_matches(&session);
}

#[tokio::test]
async fn the_title_follows_an_edited_first_message() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let session = bot.conversation.clone();
    rig.chat(&server, &session, "Draft the notes\nfor Friday", "Done")
        .await;
    assert_eq!(rig.engine.bots().unwrap()[0].title, "Draft the notes");

    server.enqueue(reply("Written", 1, 1));
    rig.engine
        .redo(&session, Some("Write the release notes"))
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.engine.bots().unwrap()[0].title,
        "Write the release notes"
    );
    assert_eq!(
        rig.engine.conversations(&bot.id).unwrap()[0].title,
        "Write the release notes"
    );
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([system(), user("Write the release notes")])
    );
}

#[tokio::test]
async fn a_chat_reply_that_failed_or_was_stopped_can_be_tried_again_or_edited() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    rig.chat(&server, &session, "First", "One").await;

    server.enqueue(Reply::json(429, r#"{"error":{"message":"slow down"}}"#));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));

    server.enqueue(reply("Two", 1, 1));
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([system(), user("First"), assistant("One"), user("Second")])
    );

    server.enqueue(slow_reply());
    rig.engine.send(&session, "Third").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));

    server.enqueue(reply("Three", 1, 1));
    rig.engine
        .redo(&session, Some("Third, again"))
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: First",
            "Bot: One",
            "usage",
            "You: Second",
            "Bot: Two",
            "usage",
            "You: Third, again",
            "Bot: Three",
            "usage"
        ]
    );
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([
            system(),
            user("First"),
            assistant("One"),
            user("Second"),
            assistant("Two"),
            user("Third, again")
        ])
    );
    rig.assert_replay_matches(&session);
}

#[tokio::test]
async fn a_message_after_a_reply_that_failed_goes_out_with_the_unanswered_one() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    rig.chat(&server, &session, "First", "One").await;

    server.enqueue(Reply::json(429, r#"{"error":{"message":"slow down"}}"#));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;
    rig.chat(&server, &session, "Third", "Both").await;

    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([
            system(),
            user("First"),
            assistant("One"),
            user("Second\n\nThird")
        ])
    );
}

#[tokio::test]
async fn nothing_can_be_taken_back_before_a_message_or_while_the_bot_works() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    assert_eq!(rig.last_turn(&session), LastTurn::default());
    assert_eq!(
        invalid(rig.engine.redo(&session, None).await.unwrap_err()),
        "There is no message to send again yet."
    );
    assert_eq!(
        invalid(rig.engine.redo(&session, Some("Hi")).await.unwrap_err()),
        "There is no message to edit yet."
    );

    server.enqueue(slow_reply());
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    assert_eq!(rig.last_turn(&session), allows(false, false, 0));
    for text in [None, Some("Go on")] {
        assert!(matches!(
            rig.engine.redo(&session, text).await,
            Err(EngineError::Busy)
        ));
    }
    assert!(matches!(
        rig.engine.redo(&session, Some("   ")).await,
        Err(EngineError::Invalid(_))
    ));
    assert_eq!(rig.texts(&session), ["You: Go", "Bot: Part"]);
    assert_eq!(server.requests().len(), 1);

    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));
}

#[tokio::test]
async fn a_conversation_that_is_not_current_keeps_its_last_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    rig.engine.new_conversation(&bot.id).unwrap();

    let refused = rig.engine.redo(&first, None).await.unwrap_err();

    assert_eq!(
        invalid(refused),
        "This isn't Fern's current conversation. Open it to continue it."
    );
    assert_eq!(rig.texts(&first), ["You: First", "Bot: One", "usage"]);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_chat_turn_taken_back_stays_gone_after_a_restart() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    first.chat(&server, &session, "First", "One").await;
    first.chat(&server, &session, "Second", "Two").await;
    server.enqueue(reply("Better", 1, 1));
    first
        .engine
        .redo(&session, Some("Second, better"))
        .await
        .unwrap();
    first.wait_for(&session, RunState::Done).await;
    let before = first.texts(&session);
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    assert_eq!(second.texts(&session), before);
    assert_eq!(second.last_turn(&session), allows(true, true, 0));
    assert_eq!(second.engine.usage(&session).unwrap().len(), 3);

    second.chat(&server, &session, "Third", "Three").await;
    assert_eq!(
        last_body(&server, "/chat/completions")["messages"],
        json!([
            system(),
            user("First"),
            assistant("One"),
            user("Second, better"),
            assistant("Better"),
            user("Third")
        ])
    );
}

// Hermes

#[tokio::test]
async fn a_first_hermes_message_is_tried_again_in_a_fresh_session() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    hermes_run(&server, "run_a", "One");
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));

    hermes_run(&server, "run_b", "One again");
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        rig.texts(&session),
        ["You: First", "Bot: One again", "usage"]
    );
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("run_b"));

    hermes_run(&server, "run_c", "Other");
    rig.engine
        .redo(&session, Some("Something else"))
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        bodies(&server, "/v1/runs"),
        [
            run_body("First", None),
            run_body("First", None),
            run_body("Something else", None),
        ],
        "each attempt starts its own session and none is continued"
    );
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("run_c"));
    assert_eq!(
        rig.texts(&session),
        ["You: Something else", "Bot: Other", "usage"]
    );
    assert_eq!(rig.engine.bots().unwrap()[0].title, "Something else");
    // No session is deleted on the server.
    assert!(server.requests().iter().all(|r| r.method != "DELETE"));
    assert_eq!(rig.engine.usage(&session).unwrap().len(), 3);
    rig.assert_replay_matches(&session);
}

#[tokio::test]
async fn a_hermes_turn_that_never_reached_the_server_is_replaced_in_the_same_session() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    hermes_run(&server, "run_a", "One");
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    server.enqueue(Reply::json(503, r#"{"error":{"message":"busy"}}"#));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;
    assert_eq!(rig.last_turn(&session), allows(true, true, 0));

    hermes_run(&server, "run_b", "Two");
    rig.engine
        .redo(&session, Some("Second, again"))
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        last_body(&server, "/v1/runs"),
        run_body("Second, again", Some("run_a"))
    );
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("run_a"));
    assert_eq!(
        rig.texts(&session),
        [
            "You: First",
            "Bot: One",
            "usage",
            "You: Second, again",
            "Bot: Two",
            "usage"
        ]
    );
    rig.assert_replay_matches(&session);
}

#[tokio::test]
async fn a_failed_hermes_turn_is_sent_again_in_the_same_session_and_kept() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    hermes_run(&server, "run_a", "One");
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    server.enqueue(created("run_b"));
    server.enqueue(Reply::Sse(vec![
        event(
            "run_b",
            0,
            json!({ "event": "message.delta", "delta": "Half" }),
        ),
        event(
            "run_b",
            1,
            json!({ "event": "run.failed", "error": "provider timed out" }),
        ),
    ]));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;
    assert_eq!(rig.last_turn(&session), allows(true, false, 0));

    let sent = server.requests().len();
    let refused = rig.engine.redo(&session, Some("Other")).await.unwrap_err();
    assert_eq!(invalid(refused), HERMES_KEEPS);
    assert_eq!(server.requests().len(), sent);

    hermes_run(&server, "run_c", "Two");
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        last_body(&server, "/v1/runs"),
        run_body("Second", Some("run_a"))
    );
    assert_eq!(
        rig.texts(&session),
        [
            "You: First",
            "Bot: One",
            "usage",
            "You: Second",
            "Bot: Half",
            "Stuck note: The backend couldn't finish the run. It said: provider timed out.",
            "You: Second",
            "Bot: Two",
            "usage"
        ]
    );
    assert_eq!(rig.last_turn(&session), allows(false, false, 0));
    rig.assert_replay_matches(&session);
}

#[tokio::test]
async fn a_stopped_hermes_turn_with_tools_is_sent_again_and_its_tools_are_counted() {
    let (stub, feeds) = stub(3);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Hi"))).unwrap();
    feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    rig.engine.send(&session, "Clean up").await.unwrap();
    feeds[1].send(at(0, tool_started("t1"))).unwrap();
    feeds[1]
        .send(at(
            1,
            BackendEvent::ToolFinished {
                id: "t1".into(),
                ok: true,
                summary: String::new(),
            },
        ))
        .unwrap();
    feeds[1].send(at(2, tool_started("t2"))).unwrap();
    rig.wait_for(&session, RunState::Tool).await;
    assert_eq!(rig.last_turn(&session), allows(false, false, 2));
    rig.engine.stop(&session).await.unwrap();
    feeds[1].send(at(3, stopped())).unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(rig.last_turn(&session), allows(true, false, 2));

    rig.engine.redo(&session, None).await.unwrap();
    feeds[2].send(at(0, text("Cleaned"))).unwrap();
    feeds[2].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let sent = lock(&stub.requests).pop().unwrap();
    assert_eq!(
        (sent.text.as_str(), sent.session),
        ("Clean up", Some(SessionId::new("remote-1")))
    );
    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Hi",
            "You: Clean up",
            "tools: 2",
            "Quiet note: Stopped.",
            "You: Clean up",
            "Bot: Cleaned"
        ]
    );
    assert_eq!(rig.last_turn(&session), allows(false, false, 0));
}

#[tokio::test]
async fn a_hermes_reply_that_finished_after_the_first_cannot_be_taken_back() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    hermes_run(&server, "run_a", "One");
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    hermes_run(&server, "run_b", "Two");
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.last_turn(&session), allows(false, false, 0));
    let before = rig.texts(&session);
    let sent = server.requests().len();

    for text in [None, Some("Second, again")] {
        let refused = rig.engine.redo(&session, text).await.unwrap_err();
        assert_eq!(invalid(refused), HERMES_KEEPS);
    }

    assert_eq!(server.requests().len(), sent);
    assert_eq!(rig.texts(&session), before);
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("run_a"));
}

#[tokio::test]
async fn requests_and_usage_of_a_turn_taken_back_are_kept() {
    let (stub, feeds) = stub(2);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());
    let request = RequestId::new("req-1");
    rig.engine.send(&session, "Push it").await.unwrap();
    feeds[0]
        .send(at(
            0,
            BackendEvent::RequestOpened {
                id: request.clone(),
                kind: RequestKind::Approval,
                summary: "Push to origin".into(),
                command: Some("git push".into()),
                choices: vec!["once".into(), "deny".into()],
                flagged: false,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Waiting).await;
    rig.engine
        .answer(&session, &request, Answer::AllowOnce)
        .await
        .unwrap();
    feeds[0]
        .send(at(
            1,
            BackendEvent::RequestClosed {
                id: request.clone(),
                outcome: RequestOutcome::Allowed,
            },
        ))
        .unwrap();
    feeds[0]
        .send(at(
            2,
            BackendEvent::Usage(Usage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                reasoning_tokens: None,
                cached_input_tokens: None,
            }),
        ))
        .unwrap();
    feeds[0].send(at(3, text("Pushed"))).unwrap();
    feeds[0].send(at(4, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("remote-1"));

    rig.engine
        .redo(&session, Some("Push it to the other remote"))
        .await
        .unwrap();
    feeds[1].send(at(0, text("Done"))).unwrap();
    feeds[1].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        ["You: Push it to the other remote", "Bot: Done"]
    );
    let log = rig.engine.request_log(&session).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].result_text, "Allowed once");
    assert_eq!(rig.engine.usage(&session).unwrap().len(), 1);
    // A first message starts over in a session of its own.
    let sent = lock(&stub.requests).pop().unwrap();
    assert_eq!(sent.session, None);
}

#[tokio::test]
async fn a_hermes_session_started_over_is_kept_after_a_restart() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    hermes_run(&server, "run_a", "One");
    first.engine.send(&session, "First").await.unwrap();
    first.wait_for(&session, RunState::Done).await;
    hermes_run(&server, "run_b", "One again");
    first.engine.redo(&session, None).await.unwrap();
    first.wait_for(&session, RunState::Done).await;
    let before = first.texts(&session);
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    assert_eq!(second.texts(&session), before);
    assert_eq!(second.last_turn(&session), allows(true, true, 0));

    hermes_run(&server, "run_c", "Two");
    second.engine.send(&session, "Next").await.unwrap();
    second.wait_for(&session, RunState::Done).await;
    assert_eq!(
        last_body(&server, "/v1/runs"),
        run_body("Next", Some("run_b"))
    );
    assert_eq!(second.last_turn(&session), allows(false, false, 0));
}

#[tokio::test]
async fn a_hermes_turn_cut_off_by_a_restart_can_be_tried_again_but_not_edited() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    hermes_run(&server, "run_a", "One");
    first.engine.send(&session, "First").await.unwrap();
    first.wait_for(&session, RunState::Done).await;
    server.enqueue(created("run_b"));
    server.enqueue(Reply::Sse(vec![
        event(
            "run_b",
            0,
            json!({ "event": "message.delta", "delta": "Work" }),
        ),
        Step::Wait(Duration::from_secs(30)),
    ]));
    first.engine.send(&session, "Second").await.unwrap();
    first.wait_for_text(&session, "Bot: Work").await;

    // The run can't be found again, so the second start ends the turn as an error.
    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    second.wait_for(&session, RunState::Error).await;
    assert_eq!(second.last_turn(&session), allows(true, false, 0));

    hermes_run(&server, "run_c", "Two");
    second.engine.redo(&session, None).await.unwrap();
    second.wait_for(&session, RunState::Done).await;
    assert_eq!(
        last_body(&server, "/v1/runs"),
        run_body("Second", Some("run_a"))
    );
    let texts = second.texts(&session);
    assert_eq!(&texts[3..5], ["You: Second", "Bot: Work"]);
    assert_eq!(&texts[6..], ["You: Second", "Bot: Two", "usage"]);
}

#[test]
fn what_each_backend_allows_for_the_last_turn() {
    let turn = |accepted, outcome| TurnSummary {
        start: 7,
        text: "Hi".into(),
        attachments: Vec::new(),
        from: None,
        accepted,
        outcome,
        tools: 0,
    };
    let replace = |fresh_session| {
        Some(Redo {
            take_back: Some(7),
            first: false,
            fresh_session,
        })
    };
    let again = Some(Redo {
        take_back: None,
        first: false,
        fresh_session: false,
    });
    use BackendKind::{Hermes, OpenAi};
    use TurnOutcome::{Completed, Failed, Open};
    let cases = [
        (OpenAi, turn(true, Completed), false, replace(false)),
        (OpenAi, turn(true, Completed), true, replace(false)),
        (OpenAi, turn(false, Failed), true, replace(false)),
        (OpenAi, turn(true, Open), false, None),
        (Hermes, turn(false, Failed), false, replace(false)),
        (Hermes, turn(false, Failed), true, replace(false)),
        (Hermes, turn(true, Failed), false, again),
        (Hermes, turn(true, Failed), true, None),
        (Hermes, turn(true, Completed), false, None),
        (Hermes, turn(true, Completed), true, None),
        (Hermes, turn(true, Open), false, None),
    ];
    for (kind, turn, edit, expected) in cases {
        let plan = redo_plan(kind, &turn, false, edit).ok();
        assert_eq!(plan, expected, "{kind:?} {turn:?} edit {edit}");
    }
    for edit in [false, true] {
        let plan = redo_plan(Hermes, &turn(true, Completed), true, edit).unwrap();
        assert_eq!(
            plan,
            Redo {
                take_back: Some(7),
                first: true,
                fresh_session: true
            }
        );
    }
}

/// Messages held during a turn start the next one together, and trying that turn again sends
/// them all again as one message.
#[tokio::test]
async fn trying_again_a_turn_started_by_held_messages_keeps_every_message() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(slow_chat("Part one", " and two."));
    server.enqueue(reply("Noted.", 1, 1));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part one").await;
    rig.engine.send(&session, "Also this").await.unwrap();
    rig.engine.send(&session, "And that").await.unwrap();
    rig.wait_until_done(&session, "Bot: Noted.").await;
    assert!(rig.engine.open(&session).unwrap().last_turn.try_again);

    server.enqueue(reply("Noted again.", 1, 1));
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_until_done(&session, "Bot: Noted again.").await;

    let chats = bodies(&server, "/chat/completions");
    let sent = chats[2]["messages"].as_array().unwrap();
    assert_eq!(sent.last().unwrap(), &user("Also this\n\nAnd that"));
    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Part one and two.",
            "You: Also this",
            "You: And that",
            "Bot: Noted again.",
            "usage"
        ]
    );
}

/// A turn several held messages started can't be edited, and says why.
#[tokio::test]
async fn a_turn_held_messages_started_cannot_be_edited() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(slow_chat("Part one", " and two."));
    server.enqueue(reply("Noted.", 1, 1));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part one").await;
    rig.engine.send(&session, "Also this").await.unwrap();
    rig.engine.send(&session, "And that").await.unwrap();
    rig.wait_until_done(&session, "Bot: Noted.").await;

    let view = rig.engine.open(&session).unwrap();
    assert!(view.last_turn.try_again);
    assert!(!view.last_turn.edit);
    let refused = rig
        .engine
        .redo(&session, Some("Only this"))
        .await
        .unwrap_err();
    assert_eq!(
        invalid(refused),
        "This turn started from more than one message, so it can't be edited. Send a new message instead."
    );
    assert_eq!(
        rig.texts(&session)[2..4],
        ["You: Also this", "You: And that"]
    );
}
