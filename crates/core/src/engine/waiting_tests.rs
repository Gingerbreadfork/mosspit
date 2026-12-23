//! Messages sent while a bot works: sent to a running Hermes turn, or held for the next
//! turn on a chat backend, and what becomes of them when the turn ends.

use serde_json::{Value, json};

use super::conversation_tests::{bodies, created, event, invalid, system};
use super::tests::{Rig, reply, rig, rig_patient_with_stops, rig_with};
use super::*;
use crate::attachment::tests::png;
use crate::testkit::{FakeServer, Reply, Step};

pub(super) const RUN: &str = "run_one";
pub(super) const NEXT: &str = "run_two";

impl Rig {
    /// The waiting messages a fresh open returns, with their state.
    pub(super) fn waiting(&self, session: &SessionId) -> Vec<(String, WaitingState)> {
        self.engine
            .open(session)
            .unwrap()
            .waiting
            .into_iter()
            .map(|waiting| (waiting.text, waiting.state))
            .collect()
    }

    pub(super) async fn wait_for_waiting(
        &self,
        session: &SessionId,
        expected: &[(&str, WaitingState)],
    ) {
        let expected: Vec<(String, WaitingState)> = expected
            .iter()
            .map(|(text, state)| ((*text).to_owned(), *state))
            .collect();
        // A message on its way to the run shows as sent before the run has taken it, so the
        // stored stage is checked too.
        let stages: Vec<WaitingStage> = expected
            .iter()
            .map(|(_, state)| match state {
                WaitingState::Sent => WaitingStage::Sent,
                WaitingState::Held => WaitingStage::Held,
            })
            .collect();
        for _ in 0..400 {
            let stored: Vec<WaitingStage> = self
                .engine
                .inner
                .store
                .waiting(session)
                .unwrap()
                .into_iter()
                .map(|waiting| waiting.stage)
                .collect();
            if self.waiting(session) == expected && stored == stages {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "waiting never became {expected:?}; it is {:?}",
            self.waiting(session)
        );
    }

    /// Waits until a turn has ended done with `last_text` in the conversation. It looks at
    /// the stored events, since opening the conversation would mark the turn as read.
    pub(super) async fn wait_until_done(&self, session: &SessionId, last_text: &str) {
        for _ in 0..400 {
            let events = self
                .engine
                .inner
                .store
                .events_after(session, 0, usize::MAX)
                .unwrap();
            let shown = project(&events).items().iter().any(|item| {
                matches!(item, ThreadItem::Message { author: Author::Bot, text, .. } if format!("Bot: {text}") == last_text)
            });
            if shown && self.state(session) == RunState::Done {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "the turn never ended with {last_text:?}: {:?}",
            self.texts(session)
        );
    }

    fn moments(&self) -> Vec<Moment> {
        lock(&self.sink.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Moment { moment } => Some(moment.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn returned(&self) -> Vec<String> {
        lock(&self.sink.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Returned { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn steers(&self, session: &SessionId) -> bool {
        self.engine
            .bots()
            .unwrap()
            .into_iter()
            .find(|bot| &bot.conversation == session)
            .unwrap()
            .steers
    }

    /// Asserts that the thread the UI built from patches is the one a fresh open returns.
    pub(super) fn assert_patches_match(&self, session: &SessionId) {
        let view = self.engine.open(session).unwrap();
        assert_eq!(self.sink.replay(session).0, view.items);
    }
}

pub(super) fn capabilities(steer: bool) -> Reply {
    Reply::json(
        200,
        json!({ "object": "hermes.capabilities", "features": { "run_steer": steer } }).to_string(),
    )
}

pub(super) fn accepted(run: &str) -> Reply {
    Reply::json(
        200,
        json!({ "object": "hermes.run.steer", "run_id": run, "accepted": true }).to_string(),
    )
}

pub(super) fn not_running() -> Reply {
    Reply::json(
        409,
        json!({ "error": { "code": "steer_not_accepted", "message": "Run is not running" } })
            .to_string(),
    )
}

pub(super) fn delta(run: &str, seq: u64, text: &str) -> Step {
    event(run, seq, json!({ "event": "message.delta", "delta": text }))
}

pub(super) fn tool_started(run: &str, seq: u64) -> Step {
    event(
        run,
        seq,
        json!({ "event": "tool.started", "tool": "terminal", "tool_call_id": "t1", "preview": "make" }),
    )
}

pub(super) fn tool_completed(run: &str, seq: u64) -> Step {
    event(
        run,
        seq,
        json!({ "event": "tool.completed", "tool": "terminal", "tool_call_id": "t1", "preview": "ok" }),
    )
}

pub(super) fn steered(run: &str, seq: u64) -> Step {
    event(
        run,
        seq,
        json!({ "event": "run.steered", "accepted": true }),
    )
}

pub(super) fn completed(run: &str, seq: u64, output: &str, unread: Option<&str>) -> Step {
    let mut payload = json!({
        "event": "run.completed",
        "output": output,
        "usage": { "input_tokens": 3, "output_tokens": 2 },
        "completed": true,
        "interrupted": false,
    });
    if let Some(unread) = unread {
        payload["pending_steer"] = json!(unread);
    }
    event(run, seq, payload)
}

/// A pause in a stream, long enough for a message to be sent to the run.
pub(super) fn pause() -> Step {
    Step::Wait(Duration::from_millis(400))
}

/// A whole run that answers with `output`.
pub(super) fn whole_run(server: &FakeServer, run: &str, output: &str) {
    server.enqueue(created(run));
    server.enqueue(Reply::Sse(vec![
        delta(run, 0, output),
        completed(run, 1, output, None),
    ]));
}

pub(super) fn steer_bodies(server: &FakeServer, run: &str) -> Vec<Value> {
    bodies(server, &format!("/v1/runs/{run}/steer"))
}

pub(super) fn user(content: &str) -> Value {
    json!({ "role": "user", "content": content })
}

pub(super) fn assistant(content: &str) -> Value {
    json!({ "role": "assistant", "content": content })
}

/// A chat reply that sends some text, pauses, then finishes.
pub(super) fn slow_chat(first: &str, rest: &str) -> Reply {
    Reply::Sse(vec![
        Step::data(format!(
            r#"{{"choices":[{{"delta":{{"content":"{first}"}}}}]}}"#
        )),
        pause(),
        Step::data(format!(
            r#"{{"choices":[{{"delta":{{"content":"{rest}"}},"finish_reason":"stop"}}]}}"#
        )),
        Step::done(),
    ])
}

/// A chat reply that sends some text and then nothing for a long time.
pub(super) fn stalled_chat(first: &str) -> Reply {
    Reply::Sse(vec![
        Step::data(format!(
            r#"{{"choices":[{{"delta":{{"content":"{first}"}}}}]}}"#
        )),
        Step::Wait(Duration::from_secs(30)),
    ])
}

pub(super) const SENT: WaitingState = WaitingState::Sent;
pub(super) const HELD: WaitingState = WaitingState::Held;

// Hermes

#[tokio::test]
async fn a_message_read_after_tools_lands_before_the_next_step() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        tool_started(RUN, 0),
        pause(),
        tool_completed(RUN, 1),
        steered(RUN, 2),
        delta(RUN, 3, "Done, without the docs."),
        completed(RUN, 4, "Done, without the docs.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    assert!(rig.steers(&session));

    rig.engine.send(&session, "Tidy the build").await.unwrap();
    rig.wait_for_text(&session, "tools: 1").await;
    rig.engine.send(&session, "Skip the docs").await.unwrap();
    rig.wait_for_waiting(&session, &[("Skip the docs", SENT)])
        .await;
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Tidy the build",
            "tools: 1",
            "You: Skip the docs",
            "Bot: Done, without the docs.",
            "usage"
        ]
    );
    assert_eq!(
        steer_bodies(&server, RUN),
        [json!({ "input": "Skip the docs" })]
    );
    assert!(rig.waiting(&session).is_empty());
    rig.assert_patches_match(&session);
    // The draft was the message, so sending it cleared it.
    assert_eq!(rig.engine.open(&session).unwrap().draft, "");
}

#[tokio::test]
async fn a_message_sent_while_a_request_is_open_goes_to_the_run_once_it_is_answered() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        event(
            RUN,
            0,
            json!({
                "event": "approval.request",
                "prompt_id": "prm_1",
                "execution_generation": 1,
                "command": "rm -rf build",
                "description": "delete in root path",
                "choices": ["once", "deny"],
            }),
        ),
        pause(),
        event(
            RUN,
            1,
            json!({ "event": "approval.responded", "choice": "deny", "request_id": "prm_1" }),
        ),
        pause(),
        steered(RUN, 2),
        delta(RUN, 3, "Left the docs alone."),
        completed(RUN, 4, "Left the docs alone.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    rig.engine.send(&session, "Clean the build").await.unwrap();
    rig.wait_for(&session, RunState::Waiting).await;
    rig.engine.send(&session, "Leave the docs").await.unwrap();
    // A run that waits on a request refuses messages, so nothing is sent to it yet.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(steer_bodies(&server, RUN).is_empty());
    assert_eq!(rig.waiting(&session), [("Leave the docs".to_owned(), SENT)]);

    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(
        steer_bodies(&server, RUN),
        [json!({ "input": "Leave the docs" })]
    );
    let texts = rig.texts(&session);
    assert_eq!(
        texts[texts.len() - 3..],
        ["You: Leave the docs", "Bot: Left the docs alone.", "usage"]
    );
    assert!(rig.waiting(&session).is_empty());
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn a_message_read_between_two_replies_cuts_the_first_and_replays_the_same() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking into it."),
        pause(),
        steered(RUN, 1),
        delta(RUN, 2, "Staging it is."),
        completed(RUN, 3, "Staging it is.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    first
        .engine
        .send(&session, "Check the build")
        .await
        .unwrap();
    first.wait_for_text(&session, "Bot: Looking into it.").await;
    first.engine.send(&session, "Use staging").await.unwrap();
    first
        .wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;
    first.wait_for(&session, RunState::Done).await;

    let expected = [
        "You: Check the build",
        "Bot: Looking into it.",
        "You: Use staging",
        "Bot: Staging it is.",
        "usage",
    ];
    assert_eq!(first.texts(&session), expected);
    first.assert_patches_match(&session);
    let items = first.engine.open(&session).unwrap().items;
    drop(first);

    // The stored events give exactly what was on screen.
    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(second.engine.open(&session).unwrap().items, items);
}

#[tokio::test]
async fn a_message_the_run_never_read_starts_the_next_turn_without_a_finished_notice() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.hermes_bot_with_instructions(&server).await;
    let session = bot.conversation.clone();
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        completed(RUN, 1, "Working.", Some("Use staging")),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    whole_run(&server, NEXT, "On staging.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    rig.wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;
    rig.wait_until_done(&session, "Bot: On staging.").await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Working.",
            "usage",
            "You: Use staging",
            "Bot: On staging.",
            "usage"
        ]
    );
    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs[1]["input"], "Use staging");
    assert_eq!(runs[1]["session_id"], RUN);
    // One start and one end: the bot never stopped working in between.
    assert_eq!(
        rig.moments(),
        [
            Moment::TurnStarted {
                bot: bot.id.clone()
            },
            Moment::TurnEnded {
                bot: bot.id,
                name: "Fern".into(),
                reason: EndReason::Completed,
                reply: "Working.\n\nOn staging.".into(),
                schedule: None,
            },
        ]
    );
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn several_messages_keep_their_order_when_only_the_newest_went_unread() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "First."),
        pause(),
        steered(RUN, 1),
        delta(RUN, 2, "Second."),
        completed(RUN, 3, "Second.", Some("And this")),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    server.enqueue(accepted(RUN));
    whole_run(&server, NEXT, "Third.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: First.").await;
    rig.engine.send(&session, "Also that").await.unwrap();
    rig.engine.send(&session, "And this").await.unwrap();
    rig.wait_for_waiting(&session, &[("Also that", SENT), ("And this", SENT)])
        .await;
    rig.wait_until_done(&session, "Bot: Third.").await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: First.",
            "You: Also that",
            "Bot: Second.",
            "usage",
            "You: And this",
            "Bot: Third.",
            "usage"
        ]
    );
    assert_eq!(
        steer_bodies(&server, RUN),
        [
            json!({ "input": "Also that" }),
            json!({ "input": "And this" })
        ]
    );
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn a_run_that_just_ended_refuses_the_message_which_goes_next() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Almost."),
        pause(),
        completed(RUN, 1, "Almost.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(not_running());
    whole_run(&server, NEXT, "Now that too.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Almost.").await;
    rig.engine.send(&session, "One more thing").await.unwrap();
    // Refused, so it is held for the next turn, where it can still be removed.
    rig.wait_for_waiting(&session, &[("One more thing", HELD)])
        .await;
    rig.wait_until_done(&session, "Bot: Now that too.").await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Almost.",
            "usage",
            "You: One more thing",
            "Bot: Now that too.",
            "usage"
        ]
    );
    assert_eq!(bodies(&server, "/v1/runs")[1]["input"], "One more thing");
}

#[tokio::test]
async fn a_message_sent_before_the_run_has_an_id_goes_to_it_once_it_does() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(Reply::Later(
        Duration::from_millis(200),
        Box::new(created(RUN)),
    ));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Hi."),
        pause(),
        steered(RUN, 1),
        delta(RUN, 2, "Brief it is."),
        completed(RUN, 3, "Brief it is.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    rig.engine.send(&session, "Hello").await.unwrap();
    rig.engine.send(&session, "Be brief").await.unwrap();
    assert_eq!(rig.waiting(&session), [("Be brief".to_owned(), SENT)]);
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Hello",
            "Bot: Hi.",
            "You: Be brief",
            "Bot: Brief it is.",
            "usage"
        ]
    );
    let paths: Vec<String> = server
        .requests()
        .into_iter()
        .map(|request| request.path)
        .collect();
    assert_eq!(
        paths,
        [
            "/v1/runs".to_owned(),
            format!("/v1/runs/{RUN}/events"),
            "/v1/capabilities".to_owned(),
            format!("/v1/runs/{RUN}/steer"),
        ]
    );
}

#[tokio::test]
async fn a_hermes_server_without_steering_holds_the_message() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        completed(RUN, 1, "Working.", None),
    ]));
    server.enqueue(Reply::json(404, r#"{"error":"not found"}"#));
    whole_run(&server, NEXT, "Done.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.engine.send(&session, "Then this").await.unwrap();
    rig.wait_for_waiting(&session, &[("Then this", HELD)]).await;
    assert!(!rig.steers(&session));
    rig.wait_until_done(&session, "Bot: Done.").await;

    assert_eq!(bodies(&server, "/v1/runs")[1]["input"], "Then this");
}

#[tokio::test]
async fn a_failed_run_returns_its_messages_to_the_composer_ahead_of_the_draft() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        event(
            RUN,
            1,
            json!({ "event": "run.failed", "error": "provider timed out", "pending_steer": "Use staging" }),
        ),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    rig.wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;
    rig.engine.set_draft(&session, "half a thought").unwrap();
    rig.wait_for(&session, RunState::Error).await;

    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Use staging\n\nhalf a thought");
    assert!(view.waiting.is_empty());
    assert_eq!(rig.returned(), ["Use staging"]);
    assert_eq!(bodies(&server, "/v1/runs").len(), 1);
    assert_eq!(
        rig.texts(&session)[..2],
        ["You: Go".to_owned(), "Bot: Working.".to_owned()]
    );
}

#[tokio::test]
async fn a_message_already_sent_to_the_run_cannot_be_removed() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        steered(RUN, 1),
        completed(RUN, 2, "Working.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    rig.wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;
    let id = rig.engine.open(&session).unwrap().waiting[0].id.clone();
    let error = rig.engine.remove_waiting(&session, &id).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Fern has this message already, so it can't be removed."
    );
    rig.wait_for(&session, RunState::Done).await;
    // Read with the only reply, which comes after it.
    assert_eq!(
        rig.texts(&session),
        ["You: Go", "You: Use staging", "Bot: Working.", "usage"]
    );
}

#[tokio::test]
async fn taking_back_a_turn_takes_the_message_that_landed_in_it() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        tool_started(RUN, 0),
        pause(),
        tool_completed(RUN, 1),
        delta(RUN, 2, "Done."),
        completed(RUN, 3, "Done.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    rig.engine.send(&session, "Tidy the build").await.unwrap();
    rig.wait_for_text(&session, "tools: 1").await;
    rig.engine.send(&session, "Skip the docs").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.texts(&session)[2], "You: Skip the docs");
    let view = rig.engine.open(&session).unwrap();
    assert!(view.last_turn.try_again && view.last_turn.edit);
    // The message to edit is the one that started the turn, not the one that joined it.
    assert_eq!(view.last_turn.start, Some(1));
    assert!(matches!(&view.items[0], ThreadItem::Message { id, .. } if id == "1"));

    whole_run(&server, NEXT, "Done again.");
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_until_done(&session, "Bot: Done again.").await;

    assert_eq!(
        rig.texts(&session),
        ["You: Tidy the build", "Bot: Done again.", "usage"]
    );
    // Trying again sends the message that started the turn, and only that.
    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs[1]["input"], "Tidy the build");
    assert!(runs[1].get("session_id").is_none());
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn a_restart_keeps_the_messages_of_a_turn_it_picks_up() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_secs(30)),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    first
        .engine
        .send(&session, "Check the build")
        .await
        .unwrap();
    first.wait_for_text(&session, "Bot: Looking.").await;
    first.engine.send(&session, "Use staging").await.unwrap();
    first
        .wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;

    // The run is replayed from its start to the new process.
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        steered(RUN, 1),
        delta(RUN, 2, "Staging it is."),
        completed(RUN, 3, "Staging it is.", None),
    ]));
    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    assert_eq!(second.waiting(&session), [("Use staging".to_owned(), SENT)]);
    second
        .wait_until_done(&session, "Bot: Staging it is.")
        .await;

    assert_eq!(
        second.texts(&session),
        [
            "You: Check the build",
            "Bot: Looking.",
            "You: Use staging",
            "Bot: Staging it is.",
            "usage"
        ]
    );
    assert!(second.waiting(&session).is_empty());
}

// Chat

#[tokio::test]
async fn a_held_chat_message_is_sent_when_the_turn_ends() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    assert!(!rig.steers(&session));
    server.enqueue(slow_chat("Part one", " and two."));
    server.enqueue(reply("Noted.", 1, 1));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part one").await;
    rig.engine.send(&session, "Also this").await.unwrap();
    rig.engine.send(&session, "And that").await.unwrap();
    assert_eq!(
        rig.waiting(&session),
        [
            ("Also this".to_owned(), HELD),
            ("And that".to_owned(), HELD)
        ]
    );
    assert_eq!(server.requests().len(), 1);
    rig.wait_until_done(&session, "Bot: Noted.").await;

    // Two messages, shown as two, sent as one.
    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Part one and two.",
            "You: Also this",
            "You: And that",
            "Bot: Noted.",
            "usage"
        ]
    );
    let chats = bodies(&server, "/chat/completions");
    assert_eq!(
        chats[1]["messages"],
        json!([
            system(),
            user("Go"),
            assistant("Part one and two."),
            user("Also this\n\nAnd that")
        ])
    );

    rig.chat(&server, &session, "Thanks", "Welcome").await;
    let chats = bodies(&server, "/chat/completions");
    assert_eq!(chats[2]["messages"][3], user("Also this\n\nAnd that"));
    assert_eq!(chats[2]["messages"][5], user("Thanks"));
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn a_stop_returns_held_messages_to_the_composer_ahead_of_the_draft() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    rig.engine.send(&session, "One").await.unwrap();
    rig.engine.send(&session, "Two").await.unwrap();
    rig.engine.set_draft(&session, "half a thought").unwrap();
    let last = rig.engine.open(&session).unwrap().last_turn;
    assert!(!last.try_again && !last.edit);

    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;

    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "One\n\nTwo\n\nhalf a thought");
    assert!(view.waiting.is_empty());
    assert_eq!(rig.returned(), ["One\n\nTwo"]);
    assert_eq!(server.requests().len(), 1);
    assert!(view.last_turn.try_again);
}

#[tokio::test]
async fn a_held_message_goes_back_to_the_composer_when_its_turn_ends_as_mosspit_quits() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(slow_chat("Part one", " and two."));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part one").await;
    rig.engine.send(&session, "Also this").await.unwrap();
    rig.engine.set_draft(&session, "half a thought").unwrap();
    rig.engine.shutdown().await;
    rig.wait_until_done(&session, "Bot: Part one and two.")
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let store = &rig.engine.inner.store;
    assert_eq!(
        store.draft(&session).unwrap().as_deref(),
        Some("Also this\n\nhalf a thought")
    );
    assert!(store.waiting(&session).unwrap().is_empty());
    assert_eq!(rig.returned(), ["Also this"]);
    assert_eq!(server.requests().len(), 1);
    assert!(
        !rig.moments()
            .iter()
            .any(|moment| matches!(moment, Moment::Stuck { .. }))
    );
}

/// A chat server may take minutes to start a reply, so a stop drops the request at once and
/// ends the turn as any stop does.
#[tokio::test]
async fn a_stop_before_a_chat_server_answers_drops_the_request() {
    let server = FakeServer::start().await;
    let rig = rig_patient_with_stops();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(Reply::Hang);

    rig.engine.send(&session, "Go").await.unwrap();
    while server.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rig.engine.send(&session, "One").await.unwrap();
    rig.engine.set_draft(&session, "half a thought").unwrap();
    let pressed = std::time::Instant::now();
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert!(
        pressed.elapsed() < Duration::from_millis(500),
        "{:?}",
        pressed.elapsed()
    );

    assert!(
        !rig.sink
            .states(&session)
            .contains(&RunState::StopUnconfirmed),
        "{:?}",
        rig.sink.states(&session)
    );
    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "One\n\nhalf a thought");
    assert!(view.waiting.is_empty());
    assert_eq!(rig.returned(), ["One"]);
    assert!(view.last_turn.try_again && view.last_turn.edit);
    assert_eq!(rig.engine.inner.store.open_turn_of(&session).unwrap(), None);
    assert_eq!(rig.texts(&session), ["You: Go", "Quiet note: Stopped."]);
    // The server sees the connection close, so the request really was dropped.
    for _ in 0..100 {
        if server.hung_up() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(server.hung_up(), 1);

    server.enqueue(reply("Fine now.", 1, 1));
    rig.engine.send(&session, "Again").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn a_held_message_can_be_removed_until_it_is_sent() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(slow_chat("Part", " done."));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    rig.engine.send(&session, "Never mind").await.unwrap();
    let id = rig.engine.open(&session).unwrap().waiting[0].id.clone();
    rig.engine.remove_waiting(&session, &id).unwrap();
    assert!(rig.waiting(&session).is_empty());
    assert_eq!(
        rig.engine
            .remove_waiting(&session, &id)
            .unwrap_err()
            .to_string(),
        "That message is no longer waiting."
    );
    rig.wait_for(&session, RunState::Done).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(server.requests().len(), 1);
    assert_eq!(rig.texts(&session), ["You: Go", "Bot: Part done."]);
    assert_eq!(rig.engine.open(&session).unwrap().draft, "");
}

#[tokio::test]
async fn a_restart_returns_the_messages_of_a_turn_it_cannot_pick_up() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));
    first.engine.send(&session, "Go").await.unwrap();
    first.wait_for_text(&session, "Bot: Part").await;
    first.engine.send(&session, "Also this").await.unwrap();
    first.engine.set_draft(&session, "typed after").unwrap();

    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    second.wait_for(&session, RunState::Error).await;

    let view = second.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Also this\n\ntyped after");
    assert!(view.waiting.is_empty());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn the_try_out_pane_still_refuses_a_message_while_busy() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::OpenAi,
            label: "Fake".into(),
            base_url: format!("{}/v1", server.url()),
            key: None,
            agent: String::new(),
        })
        .await
        .unwrap();
    let trial = rig
        .engine
        .trial_open(&backend.id, "", Some("test-model".into()))
        .unwrap();
    let session = trial.thread.session;
    server.enqueue(stalled_chat("Part"));
    let draft = || TrialDraft {
        name: "Fern".into(),
        role: String::new(),
        instructions: String::new(),
        model: None,
        codex: None,
        agent: None,
    };
    rig.engine
        .trial_send(&session, draft(), "Go")
        .await
        .unwrap();
    for _ in 0..400 {
        if rig.engine.turn_active(&session) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(matches!(
        rig.engine.trial_send(&session, draft(), "More").await,
        Err(EngineError::Busy)
    ));
    assert!(matches!(
        rig.engine.send(&session, "More").await,
        Err(EngineError::Busy)
    ));
    rig.engine.trial_close(&session).await.unwrap();
}

/// A session's transcript in which the person sent `texts` and the bot answered each.
fn transcript(texts: &[&str]) -> Reply {
    let rows: Vec<serde_json::Value> = texts
        .iter()
        .flat_map(|text| {
            [
                json!({ "role": "user", "content": text, "timestamp": 1.0 }),
                json!({ "role": "assistant", "content": "Noted.", "timestamp": 2.0 }),
            ]
        })
        .collect();
    Reply::json(200, json!({ "object": "list", "data": rows }).to_string())
}

/// A conversation opened before recovery reaches it leaves its waiting messages with the run,
/// so the reply lands with them and none go back to the composer.
#[tokio::test]
async fn opening_a_conversation_before_recovery_reaches_it_keeps_its_waiting_messages() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_secs(30)),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));
    first
        .engine
        .send(&session, "Check the build")
        .await
        .unwrap();
    first.wait_for_text(&session, "Bot: Looking.").await;
    first.engine.send(&session, "Use staging").await.unwrap();
    first
        .wait_for_waiting(&session, &[("Use staging", SENT)])
        .await;

    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        steered(RUN, 1),
        delta(RUN, 2, "Staging it is."),
        completed(RUN, 3, "Staging it is.", None),
    ]));
    let second = rig_with(Store::open(&path).unwrap());
    // The shell starts recovery in the background, and the window opens the bot it shows
    // as soon as it loads.
    let opened = second.engine.open(&session).unwrap();
    second.engine.recover().await.unwrap();
    second
        .wait_until_done(&session, "Bot: Staging it is.")
        .await;

    assert_eq!(
        second.texts(&session),
        [
            "You: Check the build",
            "Bot: Looking.",
            "You: Use staging",
            "Bot: Staging it is.",
            "usage"
        ]
    );
    assert_eq!(
        opened.draft, "",
        "the message the run took went back to the composer"
    );
    assert_eq!(second.engine.open(&session).unwrap().draft, "");
}

/// A run that ends while the server is still being asked whether it takes messages comes to
/// rest, and the message it never read starts the next turn once.
#[tokio::test]
async fn a_capability_check_that_never_answers_does_not_keep_a_finished_run_working() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        pause(),
        completed(RUN, 1, "Looking.", None),
    ]));
    server.enqueue(Reply::Hang);
    // The message the run never read starts the next turn.
    whole_run(&server, NEXT, "On staging.");

    rig.engine.send(&session, "Check the build").await.unwrap();
    rig.wait_for_text(&session, "Bot: Looking.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    // The run has ended on the server, so the bot comes to rest.
    rig.wait_for(&session, RunState::Done).await;
    rig.wait_until_done(&session, "Bot: On staging.").await;
    let texts = rig.texts(&session);
    assert_eq!(
        texts
            .iter()
            .filter(|text| *text == "You: Use staging")
            .count(),
        1,
        "{texts:?}"
    );
}

/// A steer accepted after the engine stopped waiting is checked against the server's record,
/// and one the run read is not sent again as the next turn.
#[tokio::test]
async fn a_slow_steer_the_run_took_is_not_sent_again_as_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_millis(3_000)),
        steered(RUN, 1),
        delta(RUN, 2, " Staging it is."),
        completed(RUN, 3, " Staging it is.", None),
    ]));
    server.enqueue(capabilities(true));
    // Accepted, but after the engine stopped waiting.
    server.enqueue(Reply::Later(
        Duration::from_millis(2_500),
        Box::new(accepted(RUN)),
    ));
    // The server's record shows the run read the message.
    server.enqueue(transcript(&["Check the build", "Use staging"]));
    whole_run(&server, NEXT, "Already on staging.");

    rig.engine.send(&session, "Check the build").await.unwrap();
    rig.wait_for_text(&session, "Bot: Looking.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    tokio::time::sleep(Duration::from_millis(4_500)).await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(
        runs.len(),
        1,
        "the message the run already took was sent again: {runs:?}"
    );
}

/// Runs a Hermes turn whose steer for "Use staging" answers only after the engine stopped
/// waiting, ending with `unread` as the run's `pending_steer`. Returns the session.
async fn slow_steer(rig: &Rig, server: &FakeServer, unread: Option<&str>) -> SessionId {
    let session = rig.hermes_bot_with_instructions(server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_millis(3_000)),
        steered(RUN, 1),
        delta(RUN, 2, " Done."),
        completed(RUN, 3, " Done.", unread),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(Reply::Later(
        Duration::from_millis(2_500),
        Box::new(accepted(RUN)),
    ));
    rig.engine.send(&session, "Check the build").await.unwrap();
    rig.wait_for_text(&session, "Bot: Looking.").await;
    rig.engine.send(&session, "Use staging").await.unwrap();
    session
}

fn transcript_reads(server: &FakeServer) -> usize {
    server
        .requests()
        .iter()
        .filter(|r| r.method == "GET" && r.path.starts_with("/api/sessions/"))
        .count()
}

/// A slow steer the run lists as unread is carried into the next turn, once.
#[tokio::test]
async fn a_slow_steer_the_run_lists_as_unread_starts_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = slow_steer(&rig, &server, Some("Use staging")).await;
    whole_run(&server, NEXT, "On staging.");
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    rig.wait_until_done(&session, "Bot: On staging.").await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1]["input"], "Use staging");
    assert_eq!(transcript_reads(&server), 0);
    let texts = rig.texts(&session);
    assert_eq!(
        texts
            .iter()
            .filter(|text| *text == "You: Use staging")
            .count(),
        1,
        "{texts:?}"
    );
}

#[tokio::test]
async fn a_slow_steer_missing_from_the_transcript_starts_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = slow_steer(&rig, &server, None).await;
    server.enqueue(transcript(&["Check the build"]));
    whole_run(&server, NEXT, "On staging.");
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    rig.wait_until_done(&session, "Bot: On staging.").await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1]["input"], "Use staging");
    assert_eq!(transcript_reads(&server), 1);
}

/// When the transcript can't be read, a slow steer is carried: twice is better than never.
#[tokio::test]
async fn a_slow_steer_is_carried_when_the_transcript_cannot_be_read() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = slow_steer(&rig, &server, None).await;
    server.enqueue(Reply::json(500, r#"{"error":"down"}"#));
    whole_run(&server, NEXT, "On staging.");
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    rig.wait_until_done(&session, "Bot: On staging.").await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1]["input"], "Use staging");
}

/// A send that reaches a conversation recovery hasn't picked up yet waits on the running
/// turn instead of starting a second one.
#[tokio::test]
async fn a_send_before_recovery_reaches_a_running_turn_does_not_start_another() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));
    first.engine.send(&session, "Go").await.unwrap();
    first.wait_for_text(&session, "Bot: Part").await;

    let second = rig_with(Store::open(&path).unwrap());
    assert_ne!(second.state(&session), RunState::Idle);
    second.engine.send(&session, "Hello?").await.unwrap();
    assert_eq!(second.waiting(&session), [("Hello?".to_owned(), HELD)]);
    // A chat turn can't be followed again, so it ends and the message goes back.
    second.wait_for(&session, RunState::Error).await;
    assert_eq!(bodies(&server, "/chat/completions").len(), 1);
    assert_eq!(second.engine.open(&session).unwrap().draft, "Hello?");
}

/// Held messages go out together, so one that would make them too large for Hermes is
/// refused when it is sent, text files included.
#[tokio::test]
async fn held_messages_too_large_together_for_hermes_are_refused_when_held() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_secs(30)),
    ]));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Looking.").await;

    let mut shot = png(16, 16);
    shot.resize(1_500_000, 0);
    for n in 0..4 {
        rig.engine
            .attach(
                &session,
                &format!("shot{n}.png"),
                "image/png",
                &shot,
                AttachTo::Draft,
            )
            .unwrap();
    }
    rig.engine.send(&session, "Shots").await.unwrap();
    assert_eq!(rig.waiting(&session), [("Shots".to_owned(), HELD)]);

    let log = "a".repeat(200_000);
    for n in 0..10 {
        rig.engine
            .attach(
                &session,
                &format!("log{n}.txt"),
                "text/plain",
                log.as_bytes(),
                AttachTo::Draft,
            )
            .unwrap();
    }
    let refused = rig.engine.send(&session, "Logs").await.unwrap_err();
    assert_eq!(invalid(refused), attachment::TOO_LARGE_WAITING);
    assert_eq!(rig.waiting(&session), [("Shots".to_owned(), HELD)]);
    // Nothing the person attached is lost: the files stay in the draft.
    assert_eq!(
        rig.engine.open(&session).unwrap().draft_attachments.len(),
        10
    );
}
