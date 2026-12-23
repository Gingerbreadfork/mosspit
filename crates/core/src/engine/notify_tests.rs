//! The moments the engine announces for notifications, driven through real turns.

use serde_json::{Value, json};

use super::tests::{Collector, Rig, at, reply, rig, stub};
use super::*;
use crate::interview::InterviewContext;
use crate::testkit::{FakeServer, Reply, Step};

const RUN: &str = "run_notify";

impl Collector {
    pub(super) fn moments(&self) -> Vec<Moment> {
        lock(&self.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Moment { moment } => Some(moment.clone()),
                _ => None,
            })
            .collect()
    }
}

impl Rig {
    /// Adds a Hermes backend at the fake server, and one bot named Heath on it.
    async fn heath_on(&self, server: &FakeServer) -> (SessionId, BotId) {
        let backend = self
            .engine
            .add_backend(NewBackend {
                kind: BackendKind::Hermes,
                label: "Fake Hermes".into(),
                base_url: server.url(),
                key: Some(Secret::new("sk-test-key")),
                agent: String::new(),
            })
            .await
            .unwrap();
        let bot = self
            .engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: backend.id,
                name: "Heath".into(),
                model: None,
                density: Density::Desk,
                role: String::new(),
                instructions: String::new(),
                look: String::new(),
                codex: None,
                agent: None,
                group: None,
            })
            .unwrap();
        (bot.conversation, bot.id)
    }

    /// Waits until the moments stop coming, then returns them all.
    async fn settled_moments(&self, count: usize) -> Vec<Moment> {
        for _ in 0..400 {
            if self.sink.moments().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Anything sent twice would arrive straight after.
        tokio::time::sleep(Duration::from_millis(30)).await;
        self.sink.moments()
    }
}

fn created() -> Reply {
    Reply::json(
        202,
        json!({ "run_id": RUN, "status": "started" }).to_string(),
    )
}

fn event(seq: u64, mut payload: Value) -> Step {
    payload["run_id"] = json!(RUN);
    payload["seq"] = json!(seq);
    Step::Send(format!("id: {seq}\ndata: {payload}\n\n"))
}

fn completed(seq: u64, output: &str) -> Step {
    event(
        seq,
        json!({
            "event": "run.completed",
            "output": output,
            "usage": { "input_tokens": 3, "output_tokens": 2 },
            "completed": true,
            "interrupted": false,
        }),
    )
}

fn started(bot: &BotId) -> Moment {
    Moment::TurnStarted { bot: bot.clone() }
}

#[tokio::test]
async fn a_finished_turn_is_announced_once_with_its_reply() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    server.enqueue(reply("Hello there", 3, 2));

    rig.engine.send(&session, "Say hello").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.settled_moments(2).await,
        [
            started(&bot),
            Moment::TurnEnded {
                bot,
                name: "Fern".into(),
                reason: EndReason::Completed,
                reply: "Hello there".into(),
                schedule: None,
            },
        ]
    );
}

#[tokio::test]
async fn a_refused_turn_is_announced_once_as_stuck() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    server.enqueue(Reply::json(429, r#"{"error":{"message":"slow down"}}"#));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;

    assert_eq!(
        rig.settled_moments(2).await,
        [
            started(&bot),
            Moment::Stuck {
                bot,
                name: "Fern".into(),
                message: "The backend is limiting requests. Try again in a moment.".into(),
                schedule: None,
            },
        ]
    );
}

#[tokio::test]
async fn an_approval_is_announced_when_it_opens_and_when_it_closes() {
    let server = FakeServer::start().await;
    let rig = rig();
    let (session, bot) = rig.heath_on(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        event(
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
        event(
            1,
            json!({ "event": "approval.responded", "choice": "once", "request_id": "prm_1" }),
        ),
        event(
            2,
            json!({ "event": "message.delta", "delta": "Cleaned up." }),
        ),
        completed(3, "Cleaned up."),
    ]));

    rig.engine.send(&session, "Clean the build").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let moments = rig.settled_moments(4).await;
    let request = match &moments[1] {
        Moment::RequestOpened { request, .. } => request.clone(),
        other => panic!("expected a request, got {other:?}"),
    };
    assert_eq!(
        moments,
        [
            started(&bot),
            Moment::RequestOpened {
                bot: bot.clone(),
                name: "Heath".into(),
                request: request.clone(),
                summary: "wants to run a command Hermes flagged: delete in root path.".into(),
                command: Some("rm -rf build".into()),
                schedule: None,
            },
            Moment::RequestClosed {
                bot: bot.clone(),
                request,
            },
            Moment::TurnEnded {
                bot,
                name: "Heath".into(),
                reason: EndReason::Completed,
                reply: "Cleaned up.".into(),
                schedule: None,
            },
        ]
    );
}

#[tokio::test]
async fn a_question_left_open_closes_with_its_failed_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let (session, bot) = rig.heath_on(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        event(
            0,
            json!({
                "event": "clarify.request",
                "kind": "clarify",
                "prompt_id": "prm_2",
                "question": "Which colour?",
                "choices": [],
            }),
        ),
        event(
            1,
            json!({ "event": "run.failed", "error": "out of memory" }),
        ),
    ]));

    rig.engine.send(&session, "Paint it").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;

    let moments = rig.settled_moments(4).await;
    assert_eq!(moments.len(), 4, "{moments:?}");
    assert!(matches!(
        &moments[1],
        Moment::RequestOpened { summary, .. } if summary == "asks: Which colour?"
    ));
    assert!(matches!(&moments[2], Moment::RequestClosed { bot: b, .. } if b == &bot));
    assert!(matches!(
        &moments[3],
        Moment::Stuck { message, .. } if message.starts_with("The backend couldn't finish the run.")
    ));
}

#[tokio::test]
async fn a_turn_the_person_stopped_ends_as_stopped() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    server.enqueue(Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Part"}}]}"#),
        Step::Wait(Duration::from_secs(5)),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;

    assert_eq!(
        rig.settled_moments(2).await,
        [
            started(&bot),
            Moment::TurnEnded {
                bot,
                name: "Fern".into(),
                reason: EndReason::Stopped,
                reply: "Part".into(),
                schedule: None,
            },
        ]
    );
}

#[tokio::test]
async fn an_error_after_the_person_asked_to_stop_is_not_stuck() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, super::tests::text("Working"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working").await;

    rig.engine.stop(&session).await.unwrap();
    feeds[0]
        .send(at(
            1,
            BackendEvent::Error {
                message: "The run was cancelled.".into(),
                code: None,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Error).await;

    let moments = rig.settled_moments(2).await;
    assert_eq!(moments.len(), 2, "{moments:?}");
    assert!(matches!(
        &moments[1],
        Moment::TurnEnded { reason: EndReason::Stopped, reply, .. } if reply == "Working"
    ));
}

#[tokio::test]
async fn a_reply_split_around_tools_is_joined() {
    let server = FakeServer::start().await;
    let rig = rig();
    let (session, _) = rig.heath_on(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        event(0, json!({ "event": "message.delta", "delta": "Looking." })),
        event(
            1,
            json!({ "event": "tool.started", "tool": "terminal", "tool_call_id": "call_1", "preview": "ls" }),
        ),
        event(
            2,
            json!({ "event": "tool.completed", "tool": "terminal", "tool_call_id": "call_1", "preview": "2 files" }),
        ),
        event(3, json!({ "event": "message.delta", "delta": "Two files." })),
        completed(4, "Looking.Two files."),
    ]));

    rig.engine.send(&session, "List").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let moments = rig.settled_moments(2).await;
    assert!(matches!(
        moments.last(),
        Some(Moment::TurnEnded { reply, .. }) if reply == "Looking.\n\nTwo files."
    ));
}

#[tokio::test]
async fn trials_announce_nothing() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    let backend = rig.engine.backends().unwrap().remove(0).id;
    let trial = rig
        .engine
        .trial_open(&backend, "", Some("test-model".into()))
        .unwrap()
        .bot
        .conversation;
    server.enqueue(reply("Bonjour", 1, 1));
    server.enqueue(Reply::json(500, r#"{"error":{"message":"down"}}"#));

    let draft = || TrialDraft {
        name: "Fern".into(),
        role: String::new(),
        instructions: String::new(),
        model: Some("test-model".into()),
        codex: None,
        agent: None,
    };
    let settles_as = async |state: RunState| {
        for _ in 0..400 {
            let record = rig.engine.inner.store.session(&trial).unwrap().unwrap();
            if record.state == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the trial never became {state:?}");
    };
    rig.engine
        .trial_send(&trial, draft(), "Hello")
        .await
        .unwrap();
    settles_as(RunState::Done).await;
    rig.engine
        .trial_send(&trial, draft(), "Again")
        .await
        .unwrap();
    settles_as(RunState::Error).await;
    rig.engine.trial_close(&trial).await.unwrap();

    assert_eq!(rig.settled_moments(1).await, []);
}

#[tokio::test]
async fn the_interview_announces_nothing() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    let backend = rig.engine.backends().unwrap().remove(0).id;
    let questions =
        r#"{"questions":[{"question":"Should I fix things myself?","choices":["Yes","No"]}]}"#;
    server.enqueue(Reply::Sse(vec![
        Step::data(
            json!({ "choices": [{ "index": 0, "delta": { "content": questions }, "finish_reason": "stop" }] })
                .to_string(),
        ),
        Step::done(),
    ]));

    let context = InterviewContext {
        backend,
        model: Some("test-model".into()),
        name: String::new(),
        goal: "Help me review Rust pull requests".into(),
        role: String::new(),
        instructions: String::new(),
        answers: Vec::new(),
    };
    let asked = rig.engine.interview_questions("i1", context).await.unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(rig.settled_moments(1).await, []);
}

#[tokio::test]
async fn deleting_a_bot_is_announced() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let bot = rig.bot_of(&session);
    rig.engine.delete_bot(&bot).await.unwrap();
    assert_eq!(rig.sink.moments(), [Moment::BotDeleted { bot }]);
}
