//! The interview's model calls, driven through the engine against the fake server.

use std::sync::atomic::AtomicI64;
use std::time::Instant;

use serde_json::{Value, json};

use super::tests::{Collector, Rig};
use super::*;
use crate::cost::{Billing, Micros};
use crate::interview::{InterviewAnswer, RETRY_LINE, UNREADABLE};
use crate::keys::MemoryKeys;
use crate::testkit::{FakeServer, Recorded, Reply, Step};

const KEY: &str = "sk-test-key";
const RUN: &str = "run_interview";
const DEADLINE: Duration = Duration::from_secs(5);
const QUESTIONS: &str = r#"{"questions":[{"question":"Should I fix things myself?","choices":["Yes","No"]},{"question":"How long should reviews be?","choices":[]}]}"#;
const DRAFT: &str = r#"{"role":"Reviews pull requests.","instructions":"Read the diff first."}"#;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Chat,
    Hermes,
}

fn rig_timed(interview_timeout: Duration) -> Rig {
    let sink = Arc::new(Collector::default());
    let keys = Arc::new(MemoryKeys::new());
    let ticks = Arc::new(AtomicI64::new(1_000));
    let engine = Engine::new(EngineConfig {
        store: Store::open_in_memory().unwrap(),
        keys: keys.clone(),
        sink: sink.clone(),
        clock: Arc::new(move || ticks.fetch_add(1, Ordering::Relaxed)),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        stop_timeout: Duration::from_secs(2),
        resume_delay: Duration::from_millis(2),
        idle_timeout: Duration::from_secs(30),
        keepalive_timeout: Duration::from_secs(30),
        interview_timeout,
        codex: crate::engine::CodexSetup::off(),
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    })
    .unwrap();
    Rig { engine, sink, keys }
}

fn rig() -> Rig {
    rig_timed(DEADLINE)
}

impl Rig {
    async fn interview_backend(&self, kind: Kind, root: &str) -> BackendId {
        let (kind, base_url) = match kind {
            Kind::Chat => (BackendKind::OpenAi, format!("{root}/v1")),
            Kind::Hermes => (BackendKind::Hermes, root.to_owned()),
        };
        self.engine
            .add_backend(NewBackend {
                kind,
                label: "Fake".into(),
                base_url,
                key: Some(Secret::new(KEY)),
                agent: String::new(),
            })
            .await
            .unwrap()
            .id
    }

    async fn context(&self, kind: Kind, server: &FakeServer) -> InterviewContext {
        let backend = self.interview_backend(kind, &server.url()).await;
        context(kind, backend)
    }
}

fn context(kind: Kind, backend: BackendId) -> InterviewContext {
    InterviewContext {
        backend,
        model: match kind {
            Kind::Chat => Some("test-model".into()),
            Kind::Hermes => None,
        },
        name: String::new(),
        goal: "Help me review Rust pull requests".into(),
        role: String::new(),
        instructions: String::new(),
        answers: Vec::new(),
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
            "usage": { "input_tokens": 300, "output_tokens": 200 },
            "completed": true,
            "interrupted": false,
        }),
    )
}

fn approval(seq: u64, id: &str) -> Step {
    event(
        seq,
        json!({
            "event": "approval.request",
            "prompt_id": id,
            "execution_generation": 1,
            "command": "rm -rf /tmp/build",
            "choices": ["once", "deny"],
        }),
    )
}

fn ok() -> Reply {
    Reply::json(200, r#"{"status":"resolved"}"#)
}

fn hang() -> Step {
    Step::Wait(Duration::from_secs(30))
}

/// Queues one whole reply carrying the text.
fn enqueue_reply(kind: Kind, server: &FakeServer, text: &str) {
    match kind {
        Kind::Chat => server.enqueue(Reply::Sse(vec![
            Step::data(json!({ "choices": [{ "index": 0, "delta": { "reasoning_content": "hm" } }] }).to_string()),
            Step::data(
                json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": "stop" }] })
                    .to_string(),
            ),
            Step::data(json!({ "choices": [], "usage": { "prompt_tokens": 300, "completion_tokens": 200 } }).to_string()),
            Step::done(),
        ])),
        Kind::Hermes => {
            server.enqueue(created());
            server.enqueue(Reply::Sse(vec![
                event(0, json!({ "event": "message.delta", "delta": text })),
                completed(1, text),
            ]));
        }
    }
}

/// The system and user text of each model call the server received, in order.
fn calls(kind: Kind, server: &FakeServer) -> Vec<(String, String)> {
    let path = match kind {
        Kind::Chat => "/v1/chat/completions",
        Kind::Hermes => "/v1/runs",
    };
    server
        .requests()
        .iter()
        .filter(|recorded| recorded.method == "POST" && recorded.path == path)
        .map(|recorded| {
            let body: Value = serde_json::from_str(&recorded.body).unwrap();
            match kind {
                Kind::Chat => {
                    assert_eq!(body["model"], "test-model");
                    let messages = body["messages"].as_array().unwrap();
                    assert_eq!(messages.len(), 2, "{messages:?}");
                    assert_eq!(messages[0]["role"], "system");
                    assert_eq!(messages[1]["role"], "user");
                    (
                        messages[0]["content"].as_str().unwrap().to_owned(),
                        messages[1]["content"].as_str().unwrap().to_owned(),
                    )
                }
                Kind::Hermes => {
                    let fields: Vec<&String> = body.as_object().unwrap().keys().collect();
                    assert_eq!(fields, ["input", "instructions"], "no session is sent");
                    (
                        body["instructions"].as_str().unwrap().to_owned(),
                        body["input"].as_str().unwrap().to_owned(),
                    )
                }
            }
        })
        .collect()
}

/// Waits for the server to receive a request whose path ends with `suffix`.
async fn wait_for_path(server: &FakeServer, suffix: &str) -> Recorded {
    let found = tokio::time::timeout(DEADLINE, async {
        loop {
            let requests = server.requests();
            if let Some(found) = requests.iter().find(|r| r.path.ends_with(suffix)) {
                return found.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    found.unwrap_or_else(|_| panic!("nothing was sent to {suffix}"))
}

fn assert_nothing_listed(rig: &Rig) {
    assert!(rig.engine.bots().unwrap().is_empty());
    assert!(rig.engine.pending().is_empty());
    assert!(rig.engine.inner.store.sessions().unwrap().is_empty());
    assert!(lock(&rig.engine.inner.live).is_empty());
    assert!(lock(&rig.engine.inner.interviews).is_empty());
}

// Requests

async fn questions_send_the_system_text_and_the_user_text(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let mut context = rig.context(kind, &server).await;
    context.name = "Fern".into();
    context.role = "Reviews code".into();
    context.instructions = "Be brief.\n\nBe kind.".into();
    context.answers = vec![
        InterviewAnswer {
            question: "Should I fix things myself?".into(),
            answer: "Only suggest".into(),
        },
        InterviewAnswer {
            question: "How long should reviews be?".into(),
            answer: String::new(),
        },
    ];
    enqueue_reply(kind, &server, QUESTIONS);

    let questions = rig.engine.interview_questions("i1", context).await.unwrap();

    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].choices, ["Yes", "No"]);
    assert_eq!(
        calls(kind, &server),
        [(
            QUESTIONS_PROMPT.to_owned(),
            "What I want the assistant to do: Help me review Rust pull requests\n\
             Its name: Fern\n\
             Its role so far: Reviews code\n\
             Its instructions so far:\n\
             Be brief.\n\nBe kind.\n\
             What I have answered so far:\n\
             Q: Should I fix things myself?\n\
             A: Only suggest"
                .to_owned()
        )]
    );
    assert_nothing_listed(&rig);
}

#[tokio::test]
async fn chat_questions_send_the_system_text_first_and_the_user_text_after() {
    questions_send_the_system_text_and_the_user_text(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_questions_send_the_system_text_as_instructions_and_the_user_text_as_input() {
    questions_send_the_system_text_and_the_user_text(Kind::Hermes).await;
}

async fn a_draft_sends_its_own_system_text_and_leaves_out_empty_parts(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let mut context = rig.context(kind, &server).await;
    context.answers = vec![InterviewAnswer {
        question: "Should I fix things myself?".into(),
        answer: " No ".into(),
    }];
    enqueue_reply(
        kind,
        &server,
        &format!("Here it is:\n```json\n{DRAFT}\n```"),
    );

    let draft = rig.engine.interview_draft("i1", context).await.unwrap();

    assert_eq!(
        draft,
        InterviewDraft {
            role: "Reviews pull requests".into(),
            instructions: "Read the diff first.".into(),
        }
    );
    assert_eq!(
        calls(kind, &server),
        [(
            DRAFT_PROMPT.to_owned(),
            "What I want the assistant to do: Help me review Rust pull requests\n\
             What I have answered so far:\n\
             Q: Should I fix things myself?\n\
             A: No"
                .to_owned()
        )]
    );
    assert_nothing_listed(&rig);
}

#[tokio::test]
async fn chat_draft_sends_its_own_system_text_and_leaves_out_empty_parts() {
    a_draft_sends_its_own_system_text_and_leaves_out_empty_parts(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_draft_sends_its_own_system_text_and_leaves_out_empty_parts() {
    a_draft_sends_its_own_system_text_and_leaves_out_empty_parts(Kind::Hermes).await;
}

#[tokio::test]
async fn questions_are_read_from_a_reply_with_reasoning_and_prose_around_the_json() {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(Kind::Chat, &server).await;
    let reply = format!(
        "<think>The shape is {{\"questions\":[{{\"question\":\"...\"}}]}}.</think>\nSure! {QUESTIONS}\nGood luck."
    );
    enqueue_reply(Kind::Chat, &server, &reply);

    let questions = rig.engine.interview_questions("i1", context).await.unwrap();
    assert_eq!(questions[0].question, "Should I fix things myself?");
}

#[tokio::test]
async fn an_empty_goal_is_refused_before_anything_is_sent() {
    let server = FakeServer::start().await;
    let rig = rig();
    let mut context = rig.context(Kind::Chat, &server).await;
    context.goal = "  ".into();
    let error = rig
        .engine
        .interview_questions("i1", context)
        .await
        .unwrap_err();
    assert!(matches!(error, EngineError::Invalid(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "Say in a sentence what you want the bot to do."
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_chat_interview_without_a_model_is_refused() {
    let server = FakeServer::start().await;
    let rig = rig();
    let mut context = rig.context(Kind::Chat, &server).await;
    context.model = Some(" ".into());
    let error = rig.engine.interview_draft("i1", context).await.unwrap_err();
    assert_eq!(error.to_string(), "Choose a model for the bot.");
    assert!(server.requests().is_empty());
}

// Unreadable replies

async fn an_unreadable_reply_is_asked_again_once_and_then_read(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(kind, &server).await;
    enqueue_reply(kind, &server, "I'd ask about tests and style.");
    enqueue_reply(kind, &server, QUESTIONS);

    let questions = rig.engine.interview_questions("i1", context).await.unwrap();

    assert_eq!(questions.len(), 2);
    let user = "What I want the assistant to do: Help me review Rust pull requests";
    let calls = calls(kind, &server);
    assert_eq!(
        calls,
        [
            (QUESTIONS_PROMPT.to_owned(), user.to_owned()),
            (QUESTIONS_PROMPT.to_owned(), format!("{user}\n{RETRY_LINE}")),
        ]
    );
}

#[tokio::test]
async fn chat_unreadable_reply_is_asked_again_once_and_then_read() {
    an_unreadable_reply_is_asked_again_once_and_then_read(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_unreadable_reply_is_asked_again_once_and_then_read() {
    an_unreadable_reply_is_asked_again_once_and_then_read(Kind::Hermes).await;
}

async fn two_unreadable_replies_give_the_plain_sentence(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(kind, &server).await;
    enqueue_reply(kind, &server, r#"{"role":"Helps"}"#);
    enqueue_reply(kind, &server, r#"{"role":"Helps","instructions":"  "}"#);

    let error = rig.engine.interview_draft("i1", context).await.unwrap_err();

    assert!(matches!(error, EngineError::Unreadable), "{error:?}");
    assert_eq!(error.to_string(), UNREADABLE);
    assert_eq!(calls(kind, &server).len(), 2);
    assert_nothing_listed(&rig);
}

#[tokio::test]
async fn chat_two_unreadable_replies_give_the_plain_sentence() {
    two_unreadable_replies_give_the_plain_sentence(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_two_unreadable_replies_give_the_plain_sentence() {
    two_unreadable_replies_give_the_plain_sentence(Kind::Hermes).await;
}

// Never acting

#[tokio::test]
async fn hermes_approvals_and_questions_during_an_interview_are_refused_by_themselves() {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(Kind::Hermes, &server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        approval(0, "prm_1"),
        Step::Wait(Duration::from_millis(150)),
        event(
            1,
            json!({ "event": "approval.responded", "choice": "deny", "request_id": "prm_1" }),
        ),
        event(
            2,
            json!({
                "event": "clarify.request",
                "prompt_id": "clr_1",
                "execution_generation": 1,
                "question": "Which repository?",
                "choices": [],
            }),
        ),
        Step::Wait(Duration::from_millis(150)),
        event(
            3,
            json!({ "event": "clarify.settled", "prompt_id": "clr_1", "execution_generation": 1 }),
        ),
        event(4, json!({ "event": "message.delta", "delta": QUESTIONS })),
        completed(5, QUESTIONS),
    ]));
    server.enqueue(ok());
    server.enqueue(ok());

    let questions = rig.engine.interview_questions("i1", context).await.unwrap();

    assert_eq!(questions.len(), 2);
    let approval = wait_for_path(&server, "/approval").await;
    assert_eq!(approval.path, format!("/v1/runs/{RUN}/approval"));
    assert_eq!(
        serde_json::from_str::<Value>(&approval.body).unwrap(),
        json!({ "request_id": "prm_1", "execution_generation": 1, "choice": "deny" })
    );
    let clarify = wait_for_path(&server, "/clarify").await;
    assert_eq!(
        serde_json::from_str::<Value>(&clarify.body).unwrap(),
        json!({ "request_id": "clr_1", "execution_generation": 1, "answer": "" })
    );
    assert_nothing_listed(&rig);
    assert!(
        !lock(&rig.sink.updates)
            .iter()
            .any(|update| matches!(update, ViewUpdate::Pending { .. })),
        "the UI never hears of the request"
    );
}

// Cancel and the time limit

/// Starts a call that hangs, and returns once the engine is sure to know its turn.
async fn hanging_call(
    rig: &Rig,
    kind: Kind,
    server: &FakeServer,
) -> tokio::task::JoinHandle<Result<Vec<InterviewQuestion>, EngineError>> {
    let context = rig.context(kind, server).await;
    match kind {
        Kind::Chat => server.enqueue(Reply::Sse(vec![
            Step::data(
                json!({ "choices": [{ "index": 0, "delta": { "content": "{" } }] }).to_string(),
            ),
            hang(),
        ])),
        Kind::Hermes => {
            server.enqueue(created());
            // The engine answers the approval only once it knows the turn.
            server.enqueue(Reply::Sse(vec![approval(0, "prm_1"), hang()]));
            server.enqueue(ok());
            server.enqueue(ok());
        }
    }
    let engine = rig.engine.clone();
    let call = tokio::spawn(async move { engine.interview_questions("i1", context).await });
    match kind {
        Kind::Chat => {
            wait_for_path(server, "/chat/completions").await;
        }
        Kind::Hermes => {
            wait_for_path(server, "/approval").await;
        }
    }
    call
}

async fn finish(
    call: tokio::task::JoinHandle<Result<Vec<InterviewQuestion>, EngineError>>,
) -> EngineError {
    tokio::time::timeout(DEADLINE, call)
        .await
        .expect("the call never ended")
        .unwrap()
        .unwrap_err()
}

async fn cancel_stops_the_call(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let call = hanging_call(&rig, kind, &server).await;

    rig.engine.interview_cancel("i1");
    let error = finish(call).await;

    assert!(matches!(error, EngineError::Cancelled), "{error:?}");
    assert_eq!(error.to_string(), "The interview was cancelled.");
    if let Kind::Hermes = kind {
        wait_for_path(&server, &format!("/v1/runs/{RUN}/stop")).await;
    }
    assert_nothing_listed(&rig);
}

#[tokio::test]
async fn chat_cancel_stops_the_call_with_the_cancelled_error() {
    cancel_stops_the_call(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_cancel_stops_the_run_with_the_cancelled_error() {
    cancel_stops_the_call(Kind::Hermes).await;
}

#[tokio::test]
async fn cancelling_an_unknown_call_does_nothing() {
    let rig = rig();
    rig.engine.interview_cancel("nothing");
    assert_nothing_listed(&rig);
}

async fn the_time_limit_stops_the_call(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig_timed(Duration::from_millis(400));
    let started = Instant::now();
    let call = hanging_call(&rig, kind, &server).await;

    let error = finish(call).await;

    assert!(matches!(error, EngineError::TimedOut), "{error:?}");
    assert_eq!(
        error.to_string(),
        "The backend took too long to answer, so the interview stopped waiting."
    );
    assert!(started.elapsed() >= Duration::from_millis(400));
    if let Kind::Hermes = kind {
        wait_for_path(&server, &format!("/v1/runs/{RUN}/stop")).await;
    }
    assert_nothing_listed(&rig);
}

#[tokio::test]
async fn chat_time_limit_ends_the_call_with_its_own_error() {
    the_time_limit_stops_the_call(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_time_limit_stops_the_run_with_its_own_error() {
    the_time_limit_stops_the_call(Kind::Hermes).await;
}

// Backend failures

const WRONG_KEY: &str = "The backend rejected the key. Check the key in the backend's settings.";

async fn a_wrong_key_gives_its_own_message(kind: Kind) {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(kind, &server).await;
    server.enqueue(Reply::json(
        401,
        r#"{"error":{"message":"Invalid API key sk-test-key"}}"#,
    ));

    let error = rig
        .engine
        .interview_questions("i1", context)
        .await
        .unwrap_err();

    assert!(
        matches!(error, EngineError::Backend(BackendError::Unauthorized)),
        "{error:?}"
    );
    assert_eq!(error.to_string(), WRONG_KEY);
    assert_eq!(server.requests().len(), 1, "a failure is not asked again");
}

#[tokio::test]
async fn chat_wrong_key_gives_its_own_message() {
    a_wrong_key_gives_its_own_message(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_wrong_key_gives_its_own_message() {
    a_wrong_key_gives_its_own_message(Kind::Hermes).await;
}

async fn an_unreachable_backend_gives_its_own_message(kind: Kind) {
    let port = FakeServer::closed_port().await;
    let rig = rig();
    let backend = rig
        .interview_backend(kind, &format!("http://127.0.0.1:{port}"))
        .await;

    let error = rig
        .engine
        .interview_draft("i1", context(kind, backend))
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "Couldn't reach the backend at 127.0.0.1:{port}. Check that it is running and the address is right."
        )
    );
}

#[tokio::test]
async fn chat_unreachable_backend_gives_its_own_message() {
    an_unreachable_backend_gives_its_own_message(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_unreachable_backend_gives_its_own_message() {
    an_unreachable_backend_gives_its_own_message(Kind::Hermes).await;
}

#[tokio::test]
async fn a_hermes_run_that_fails_gives_the_backend_message() {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(Kind::Hermes, &server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![event(
        0,
        json!({ "event": "run.failed", "error": "model overloaded" }),
    )]));

    let error = rig
        .engine
        .interview_questions("i1", context)
        .await
        .unwrap_err();

    assert!(matches!(error, EngineError::Failed(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "The backend couldn't finish the run. It said: model overloaded."
    );
}

#[tokio::test]
async fn a_chat_stream_that_drops_is_reported_and_not_resumed() {
    let server = FakeServer::start().await;
    let rig = rig();
    let context = rig.context(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        Step::data(
            json!({ "choices": [{ "index": 0, "delta": { "content": "{\"qu" } }] }).to_string(),
        ),
        Step::Drop,
    ]));

    let error = rig
        .engine
        .interview_questions("i1", context)
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "The connection to the backend dropped before the reply finished."
    );
    assert_eq!(server.requests().len(), 1);
}

// Spend

#[tokio::test]
async fn interview_usage_counts_in_the_spend_and_belongs_to_no_bot() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.engine
        .set_price(
            "test-model",
            Price {
                input: Micros(1_000_000),
                output: Micros(2_000_000),
                cached_input: None,
                billing: Billing::Metered,
                source: "user".into(),
            },
        )
        .unwrap();
    let chat = rig.context(Kind::Chat, &server).await;
    let hermes = rig.context(Kind::Hermes, &server).await;
    enqueue_reply(Kind::Chat, &server, "not json");
    enqueue_reply(Kind::Chat, &server, QUESTIONS);
    enqueue_reply(Kind::Hermes, &server, DRAFT);

    rig.engine.interview_questions("i1", chat).await.unwrap();
    rig.engine.interview_draft("i2", hermes).await.unwrap();

    // Each chat call used 300 input and 200 output tokens at $1 and $2 per million.
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!(spend.known, Micros(2 * 700));
    assert_eq!(spend.unknown_turns, 1, "Hermes has no price set");
    let records = rig.engine.inner.store.usage_since(0).unwrap();
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .all(|record| record.session.as_str() == INTERVIEW_USAGE)
    );
    assert_eq!(
        records
            .iter()
            .map(|record| record.model.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("test-model"),
            Some("test-model"),
            Some(HERMES_PRICE_KEY)
        ]
    );
    let told = lock(&rig.sink.updates)
        .iter()
        .filter(|update| {
            matches!(update, ViewUpdate::UsageChanged { session } if session.as_str() == INTERVIEW_USAGE)
        })
        .count();
    assert_eq!(told, 3);
    assert_nothing_listed(&rig);

    // A price set later costs the Hermes call too.
    rig.engine
        .set_price(
            HERMES_PRICE_KEY,
            Price {
                input: Micros(1_000_000),
                output: Micros(1_000_000),
                cached_input: None,
                billing: Billing::Metered,
                source: "user".into(),
            },
        )
        .unwrap();
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!(spend.known, Micros(2 * 700 + 500));
    assert_eq!(spend.unknown_turns, 0);
}
