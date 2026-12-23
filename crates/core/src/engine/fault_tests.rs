//! Backend faults driven through the engine against the fake server, for both backend kinds.
//!
//! Each fault must end in a named state within seconds, leave a plain message in the thread and
//! the bot row, keep what already arrived, and let the next message run normally.

use std::sync::atomic::AtomicI64;
use std::time::Instant;

use serde_json::{Value, json};

use super::tests::{Rig, reply};
use super::*;
use crate::keys::MemoryKeys;
use crate::testkit::{FakeServer, Reply, Step};

const KEY: &str = "sk-test-key";
const RUN: &str = "run_fault";
/// A hang fails the test here instead of stalling the suite.
const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
enum Kind {
    Chat,
    Hermes,
}

struct Timing {
    connect: Duration,
    resume_delay: Duration,
    idle: Duration,
}

const SHORT: Timing = Timing {
    connect: Duration::from_secs(2),
    resume_delay: Duration::from_millis(2),
    idle: Duration::from_secs(2),
};

fn rig_timed(timing: Timing) -> Rig {
    rig_on(Store::open_in_memory().unwrap(), timing)
}

fn rig_on(store: Store, timing: Timing) -> Rig {
    let sink = Arc::new(super::tests::Collector::default());
    let keys = Arc::new(MemoryKeys::new());
    let ticks = Arc::new(AtomicI64::new(1_000));
    let engine = Engine::new(EngineConfig {
        store,
        keys: keys.clone(),
        sink: sink.clone(),
        clock: Arc::new(move || ticks.fetch_add(1, Ordering::Relaxed)),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: timing.connect,
        call_timeout: Duration::from_secs(1),
        stop_timeout: Duration::from_millis(40),
        resume_delay: timing.resume_delay,
        idle_timeout: timing.idle,
        keepalive_timeout: timing.idle,
        interview_timeout: Duration::from_secs(5),
        codex: crate::engine::CodexSetup::off(),
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    })
    .unwrap();
    Rig { engine, sink, keys }
}

fn rig() -> Rig {
    rig_timed(SHORT)
}

impl Rig {
    /// Adds a backend of the given kind at a server root, and one bot on it.
    async fn bot_at(&self, kind: Kind, root: &str) -> SessionId {
        let (kind, base_url, model) = match kind {
            Kind::Chat => (
                BackendKind::OpenAi,
                format!("{root}/v1"),
                Some("test-model"),
            ),
            Kind::Hermes => (BackendKind::Hermes, root.to_owned(), None),
        };
        let backend = self
            .engine
            .add_backend(NewBackend {
                kind,
                label: "Fake".into(),
                base_url,
                key: Some(Secret::new(KEY)),
                agent: String::new(),
            })
            .await
            .unwrap();
        self.engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: backend.id,
                name: "Moss".into(),
                model: model.map(str::to_owned),
                density: Density::Desk,
                role: String::new(),
                instructions: String::new(),
                look: String::new(),
                codex: None,
                agent: None,
                group: None,
            })
            .unwrap()
            .conversation
    }

    async fn bot(&self, kind: Kind, server: &FakeServer) -> SessionId {
        self.bot_at(kind, &server.url()).await
    }

    /// Adds a Hermes backend that points at the fake server, and one bot on it.
    async fn hermes_bot(&self, server: &FakeServer) -> SessionId {
        self.bot(Kind::Hermes, server).await
    }

    /// Waits for the bot to reach a state, failing the test if it takes too long.
    async fn settle(&self, session: &SessionId, state: RunState) {
        let reached = tokio::time::timeout(DEADLINE, async {
            while self.state(session) != state {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            reached.is_ok(),
            "state never became {state:?} within {DEADLINE:?}; it went through {:?}",
            self.sink.states(session)
        );
    }

    fn detail(&self, session: &SessionId) -> Option<String> {
        let bots = self.engine.bots().unwrap();
        bots.into_iter()
            .find(|bot| &bot.conversation == session)?
            .detail
    }

    /// Checks the end state, the thread and the bot row after a fault.
    async fn assert_failed(&self, session: &SessionId, kept: &[&str], message: &str) {
        self.settle(session, RunState::Error).await;
        let mut expected: Vec<String> = kept.iter().map(|line| (*line).to_owned()).collect();
        expected.push(format!("Stuck note: {message}"));
        assert_eq!(self.texts(session), expected);
        assert_eq!(
            self.detail(session).as_deref(),
            Some(error_detail(message).as_str())
        );
        assert!(!message.contains(KEY));
        let bots = self.engine.bots().unwrap();
        assert!(
            !bots
                .iter()
                .any(|bot| &bot.conversation == session && bot.stopping)
        );
        self.assert_replays(session);
    }

    /// The patches sent, and the stored events read back after reopening, give the same thread.
    fn assert_replays(&self, session: &SessionId) {
        let items = self.engine.open(session).unwrap().items;
        assert_eq!(self.sink.replay(session).0, items);
        lock(&self.engine.inner.live).remove(session);
        assert_eq!(self.engine.open(session).unwrap().items, items);
    }

    /// Sends another message to a working server and expects it to finish.
    async fn assert_recovers(&self, kind: Kind, server: &FakeServer, session: &SessionId) {
        enqueue_turn(kind, server, "Fine now.");
        self.engine.send(session, "Again").await.unwrap();
        self.settle(session, RunState::Done).await;
        let texts = self.texts(session);
        let tail: Vec<&str> = texts
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(String::as_str)
            .collect();
        assert_eq!(tail, ["You: Again", "Bot: Fine now.", "usage"]);
    }
}

/// Queues a whole successful turn.
fn enqueue_turn(kind: Kind, server: &FakeServer, text: &str) {
    match kind {
        Kind::Chat => server.enqueue(reply(text, 1, 1)),
        Kind::Hermes => {
            server.enqueue(created());
            server.enqueue(Reply::Sse(vec![delta(0, text), completed(1, text)]));
        }
    }
}

fn chunk(text: &str) -> Step {
    Step::data(json!({ "choices": [{ "index": 0, "delta": { "content": text } }] }).to_string())
}

fn created() -> Reply {
    Reply::json(
        202,
        json!({ "run_id": RUN, "status": "started" }).to_string(),
    )
}

/// One Hermes run event with its sequence number in the `id:` field and the payload.
fn event(seq: u64, mut payload: Value) -> Step {
    payload["run_id"] = json!(RUN);
    payload["seq"] = json!(seq);
    Step::Send(format!("id: {seq}\ndata: {payload}\n\n"))
}

fn delta(seq: u64, text: &str) -> Step {
    event(seq, json!({ "event": "message.delta", "delta": text }))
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

fn tool_started(seq: u64) -> Step {
    event(
        seq,
        json!({ "event": "tool.started", "tool": "terminal", "tool_call_id": "call_1", "preview": "ls" }),
    )
}

fn tool_completed(seq: u64) -> Step {
    event(
        seq,
        json!({ "event": "tool.completed", "tool": "terminal", "tool_call_id": "call_1", "preview": "2 files" }),
    )
}

async fn closed_port() -> u16 {
    FakeServer::closed_port().await
}

fn unreachable(port: u16) -> String {
    format!(
        "Couldn't reach the backend at 127.0.0.1:{port}. Check that it is running and the address is right."
    )
}

const DROPPED: &str = "The connection to the backend dropped before the reply finished.";
const NO_ANSWER: &str =
    "The backend didn't answer in time. It may be busy or still loading a model. Try again.";
const UNREADABLE: &str = "The backend sent a reply that couldn't be read.";

// Unreachable on send

async fn a_closed_port_is_unreachable_and_recovers_once_listening(kind: Kind) {
    let port = closed_port().await;
    let rig = rig();
    let session = rig.bot_at(kind, &format!("http://127.0.0.1:{port}")).await;

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go"], &unreachable(port))
        .await;

    let server = FakeServer::start_on(port).await;
    rig.assert_recovers(kind, &server, &session).await;
}

#[tokio::test]
async fn chat_to_a_closed_port_says_the_backend_is_unreachable() {
    a_closed_port_is_unreachable_and_recovers_once_listening(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_to_a_closed_port_says_the_backend_is_unreachable() {
    a_closed_port_is_unreachable_and_recovers_once_listening(Kind::Hermes).await;
}

// Connected but silent

/// A server that takes the message and never answers ends the turn as not answering in time,
/// and the next message runs.
async fn a_server_that_never_answers_ends_the_turn(kind: Kind) {
    let server = FakeServer::start().await;
    // A chat reply may take five idle timeouts to start.
    let rig = rig_timed(Timing {
        idle: Duration::from_millis(300),
        ..SHORT
    });
    let session = rig.bot(kind, &server).await;
    server.enqueue(Reply::Hang);

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go"], NO_ANSWER).await;
    rig.assert_recovers(kind, &server, &session).await;
}

#[tokio::test]
async fn chat_server_that_never_answers_ends_the_turn() {
    a_server_that_never_answers_ends_the_turn(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_server_that_never_answers_ends_the_turn() {
    a_server_that_never_answers_ends_the_turn(Kind::Hermes).await;
}

// Slow to connect

/// A non-routable address never answers, so the connect timeout fires.
async fn a_connect_timeout_is_unreachable(kind: Kind) {
    let rig = rig_timed(Timing {
        connect: Duration::from_millis(300),
        ..SHORT
    });
    let session = rig.bot_at(kind, "http://10.255.255.1:9").await;

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(
        &session,
        &["You: Go"],
        "Couldn't reach the backend at 10.255.255.1:9. Check that it is running and the address is right.",
    )
    .await;

    // The network comes back: the same backend now answers from the fake server.
    let server = FakeServer::start().await;
    let record = rig.engine.inner.store.backends().unwrap().remove(0);
    let backend = build_backend(
        record.kind,
        &server.url(),
        Some(Secret::new(KEY)),
        rig.engine.timeouts(),
    )
    .unwrap();
    lock(&rig.engine.inner.backends).insert((record.id, String::new()), backend);
    rig.assert_recovers(kind, &server, &session).await;
}

#[tokio::test]
async fn chat_connect_timeout_says_the_backend_is_unreachable() {
    a_connect_timeout_is_unreachable(Kind::Chat).await;
}

#[tokio::test]
async fn hermes_connect_timeout_says_the_backend_is_unreachable() {
    a_connect_timeout_is_unreachable(Kind::Hermes).await;
}

// Refused on send

/// The first request of a turn gets the given reply.
async fn a_refused_send_shows_the_message_and_recovers(kind: Kind, refusal: Reply, message: &str) {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(kind, &server).await;
    server.enqueue(refusal);

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go"], message).await;
    rig.assert_recovers(kind, &server, &session).await;
}

fn with_headers(status: u16, headers: &[(&str, &str)], body: &str) -> Reply {
    Reply::Json {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body: body.to_owned(),
    }
}

const WRONG_KEY: &str = "The backend rejected the key. Check the key in the backend's settings.";

#[tokio::test]
async fn chat_wrong_key_says_the_key_was_rejected() {
    let refusal = Reply::json(
        401,
        r#"{"error":{"message":"Invalid API key sk-test-key"}}"#,
    );
    a_refused_send_shows_the_message_and_recovers(Kind::Chat, refusal, WRONG_KEY).await;
}

#[tokio::test]
async fn hermes_wrong_key_says_the_key_was_rejected() {
    let refusal = Reply::json(401, r#"{"error":{"message":"Invalid API key"}}"#);
    a_refused_send_shows_the_message_and_recovers(Kind::Hermes, refusal, WRONG_KEY).await;
}

const RATE_LIMITED: &str = "The backend is limiting requests. Try again in 30 seconds.";

fn rate_limited() -> Reply {
    with_headers(
        429,
        &[("Retry-After", "30")],
        r#"{"error":{"message":"slow down"}}"#,
    )
}

#[tokio::test]
async fn chat_rate_limit_names_the_wait() {
    a_refused_send_shows_the_message_and_recovers(Kind::Chat, rate_limited(), RATE_LIMITED).await;
}

#[tokio::test]
async fn hermes_rate_limit_names_the_wait() {
    a_refused_send_shows_the_message_and_recovers(Kind::Hermes, rate_limited(), RATE_LIMITED).await;
}

fn server_errors() -> Vec<(Reply, &'static str)> {
    vec![
        (
            Reply::json(500, r#"{"error":{"message":"model crashed"}}"#),
            "The backend ran into an error. It said: model crashed.",
        ),
        (Reply::json(500, ""), "The backend ran into an error."),
        (
            with_headers(
                500,
                &[("Content-Type", "text/html")],
                "<html><body>Internal Server Error</body></html>",
            ),
            "The backend ran into an error.",
        ),
        (
            Reply::json(503, r#"{"error":"overloaded"}"#),
            "The backend is unavailable right now. Try again in a moment. It said: overloaded.",
        ),
        (
            Reply::json(503, ""),
            "The backend is unavailable right now. Try again in a moment.",
        ),
    ]
}

#[tokio::test]
async fn chat_server_errors_say_the_backend_failed() {
    for (refusal, message) in server_errors() {
        a_refused_send_shows_the_message_and_recovers(Kind::Chat, refusal, message).await;
    }
}

#[tokio::test]
async fn hermes_server_errors_say_the_backend_failed() {
    for (refusal, message) in server_errors() {
        a_refused_send_shows_the_message_and_recovers(Kind::Hermes, refusal, message).await;
    }
}

fn not_found() -> Vec<(Reply, &'static str)> {
    vec![
        (
            Reply::json(
                404,
                r#"{"error":{"message":"The model `test-model` does not exist"}}"#,
            ),
            "The backend couldn't find that address or model. Check the backend's address and the bot's model. It said: The model `test-model` does not exist.",
        ),
        (
            Reply::json(404, ""),
            "The backend couldn't find that address or model. Check the backend's address and the bot's model.",
        ),
    ]
}

#[tokio::test]
async fn chat_not_found_points_at_the_address_and_model() {
    for (refusal, message) in not_found() {
        a_refused_send_shows_the_message_and_recovers(Kind::Chat, refusal, message).await;
    }
}

#[tokio::test]
async fn hermes_not_found_points_at_the_address_and_model() {
    for (refusal, message) in not_found() {
        a_refused_send_shows_the_message_and_recovers(Kind::Hermes, refusal, message).await;
    }
}

const WEB_PAGE: &str =
    "The address answered with a web page, not a backend. Check the address and port.";

fn web_page() -> Reply {
    with_headers(
        200,
        &[("Content-Type", "text/html; charset=utf-8")],
        "<!doctype html><title>Sign in to the network</title>",
    )
}

#[tokio::test]
async fn chat_a_web_page_says_the_address_is_not_a_backend() {
    a_refused_send_shows_the_message_and_recovers(Kind::Chat, web_page(), WEB_PAGE).await;
}

#[tokio::test]
async fn hermes_a_web_page_says_the_address_is_not_a_backend() {
    a_refused_send_shows_the_message_and_recovers(Kind::Hermes, web_page(), WEB_PAGE).await;
}

// Dropped mid-stream

#[tokio::test]
async fn chat_dropped_mid_stream_keeps_the_partial_reply() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![chunk("Half an "), Step::Drop]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "Bot: Half an "], DROPPED)
        .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

#[tokio::test]
async fn hermes_dropped_mid_stream_resumes_with_no_gaps_or_duplicates() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        tool_started(0),
        tool_completed(1),
        delta(2, "One "),
        delta(3, "two "),
        Step::Drop,
    ]));
    // The resumed stream repeats the last event before carrying on.
    server.enqueue(Reply::Sse(vec![
        delta(3, "two "),
        delta(4, "three."),
        completed(5, "One two three."),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.settle(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        ["You: Go", "tools: 1", "Bot: One two three.", "usage"]
    );
    let resumed = &server.requests()[2];
    assert_eq!(resumed.path, format!("/v1/runs/{RUN}/events"));
    assert_eq!(resumed.header("last-event-id"), Some("3"));
    assert_eq!(rig.detail(&session), None);
    rig.assert_replays(&session);
}

// Backend restart

/// Starts a Hermes turn that sends a tool call and some text, then waits for more.
async fn hermes_turn_in_progress(rig: &Rig, server: &FakeServer) -> SessionId {
    let session = rig.hermes_bot(server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        tool_started(0),
        tool_completed(1),
        delta(2, "Before the restart, "),
        Step::Wait(Duration::from_secs(30)),
    ]));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Before the restart, ")
        .await;
    session
}

#[tokio::test]
async fn hermes_completes_when_the_backend_returns_within_the_retries() {
    let rig = rig_timed(Timing {
        resume_delay: Duration::from_millis(150),
        ..SHORT
    });
    let server = FakeServer::start().await;
    let port = server.port();
    let session = hermes_turn_in_progress(&rig, &server).await;

    // The first resume finds the port closed and a later one finds the server back.
    let dropped = Instant::now();
    drop(server);
    tokio::time::sleep(Duration::from_millis(250)).await;
    let server = FakeServer::start_on(port).await;
    server.enqueue(Reply::Sse(vec![
        delta(2, "Before the restart, "),
        delta(3, "after it."),
        completed(4, "Before the restart, after it."),
    ]));
    rig.settle(&session, RunState::Done).await;

    assert!(dropped.elapsed() >= Duration::from_millis(400));
    assert_eq!(server.requests().len(), 1);
    assert_eq!(server.requests()[0].header("last-event-id"), Some("2"));
    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "tools: 1",
            "Bot: Before the restart, after it.",
            "usage"
        ]
    );
    rig.assert_replays(&session);
}

#[tokio::test]
async fn hermes_fails_with_the_partial_reply_when_the_backend_stays_down() {
    let rig = rig_timed(Timing {
        resume_delay: Duration::from_millis(20),
        ..SHORT
    });
    let server = FakeServer::start().await;
    let port = server.port();
    let session = hermes_turn_in_progress(&rig, &server).await;

    drop(server);
    rig.assert_failed(
        &session,
        &["You: Go", "tools: 1", "Bot: Before the restart, "],
        &unreachable(port),
    )
    .await;

    let server = FakeServer::start_on(port).await;
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

#[tokio::test]
async fn chat_fails_on_a_restart_and_the_next_turn_works_once_it_is_back() {
    let rig = rig();
    let server = FakeServer::start().await;
    let port = server.port();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        chunk("Before the restart, "),
        Step::Wait(Duration::from_secs(30)),
    ]));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Before the restart, ")
        .await;

    drop(server);
    rig.assert_failed(&session, &["You: Go", "Bot: Before the restart, "], DROPPED)
        .await;

    let server = FakeServer::start_on(port).await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

// Run gone after restart

#[tokio::test]
async fn hermes_says_the_run_is_gone_when_the_backend_forgot_it() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![delta(0, "Half"), Step::Drop]));
    server.enqueue(Reply::json(404, r#"{"error":{"message":"Run not found"}}"#));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(
        &session,
        &["You: Go", "Bot: Half"],
        "The backend no longer has this run.",
    )
    .await;

    // A forgotten run is not retried.
    assert_eq!(server.requests().len(), 3);
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

// Malformed stream

#[tokio::test]
async fn chat_an_event_that_is_not_json_ends_the_turn_unreadable() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        chunk("Fine so far"),
        Step::data("{not json"),
        Step::done(),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "Bot: Fine so far"], UNREADABLE)
        .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

#[tokio::test]
async fn hermes_an_event_that_is_not_json_ends_the_turn_unreadable_without_retrying() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        delta(0, "Fine so far"),
        Step::Send("id: 1\ndata: {not json\n\n".to_owned()),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "Bot: Fine so far"], UNREADABLE)
        .await;

    assert_eq!(server.requests().len(), 2);
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

#[tokio::test]
async fn chat_a_stream_cut_inside_an_event_keeps_what_arrived() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        chunk("Fine so far"),
        Step::Send(r#"data: {"choices":[{"delta":{"cont"#.to_owned()),
        Step::Drop,
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "Bot: Fine so far"], DROPPED)
        .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

#[tokio::test]
async fn hermes_a_stream_cut_inside_an_event_resumes_and_completes() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        delta(0, "Fine "),
        Step::Send("id: 1\ndata: {\"event\": \"message.del".to_owned()),
        Step::Drop,
    ]));
    server.enqueue(Reply::Sse(vec![
        delta(1, "so far."),
        completed(2, "Fine so far."),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.settle(&session, RunState::Done).await;

    assert_eq!(server.requests()[2].header("last-event-id"), Some("0"));
    assert_eq!(
        rig.texts(&session),
        ["You: Go", "Bot: Fine so far.", "usage"]
    );
    rig.assert_replays(&session);
}

// Stalled stream. Hermes has no idle timeout, since it stays silent while a long tool runs.

#[tokio::test]
async fn chat_a_stalled_stream_ends_the_turn() {
    let server = FakeServer::start().await;
    let rig = rig_timed(Timing {
        idle: Duration::from_millis(300),
        ..SHORT
    });
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        chunk("Part"),
        Step::Wait(Duration::from_secs(30)),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(
        &session,
        &["You: Go", "Bot: Part"],
        "The backend sent nothing for too long, so the turn was ended.",
    )
    .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

// Empty reply

const NO_REPLY_TEXT: &str = "The backend ended the turn without a reply.";

#[tokio::test]
async fn chat_a_turn_with_no_reply_is_an_error() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
        Step::data(r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":0}}"#),
        Step::done(),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "usage"], NO_REPLY_TEXT)
        .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

#[tokio::test]
async fn hermes_a_run_with_no_reply_is_an_error() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![completed(0, "")]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(&session, &["You: Go", "usage"], NO_REPLY_TEXT)
        .await;
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

#[tokio::test]
async fn hermes_a_run_that_only_ran_tools_is_done() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        tool_started(0),
        tool_completed(1),
        completed(2, ""),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.settle(&session, RunState::Done).await;

    assert_eq!(rig.texts(&session), ["You: Go", "tools: 1", "usage"]);
    rig.assert_replays(&session);
}

// Error event from the backend

#[tokio::test]
async fn hermes_a_failed_run_says_what_the_backend_said() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        delta(0, "Working on it"),
        event(
            1,
            json!({ "event": "run.failed", "error": "provider timed out" }),
        ),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(
        &session,
        &["You: Go", "Bot: Working on it"],
        "The backend couldn't finish the run. It said: provider timed out.",
    )
    .await;
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

#[tokio::test]
async fn chat_an_error_inside_the_stream_says_what_the_backend_said() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![
        chunk("Partial"),
        Step::data(r#"{"error":{"message":"Context length exceeded","code":400}}"#),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.assert_failed(
        &session,
        &["You: Go", "Bot: Partial"],
        "The backend reported an error. It said: Context length exceeded.",
    )
    .await;
    rig.assert_recovers(Kind::Chat, &server, &session).await;
}

// Stop during a fault

#[tokio::test]
async fn hermes_stop_while_resuming_does_not_stay_stopping() {
    let rig = rig_timed(Timing {
        resume_delay: Duration::from_millis(100),
        ..SHORT
    });
    let server = FakeServer::start().await;
    let port = server.port();
    let session = hermes_turn_in_progress(&rig, &server).await;

    drop(server);
    rig.engine.stop(&session).await.unwrap();
    rig.settle(&session, RunState::StopUnconfirmed).await;
    rig.assert_failed(
        &session,
        &["You: Go", "tools: 1", "Bot: Before the restart, "],
        &unreachable(port),
    )
    .await;

    let server = FakeServer::start_on(port).await;
    rig.assert_recovers(Kind::Hermes, &server, &session).await;
}

#[tokio::test]
async fn hermes_stop_that_the_backend_never_answers_is_flagged() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = hermes_turn_in_progress(&rig, &server).await;
    server.enqueue(Reply::Hang);

    let engine = rig.engine.clone();
    let stopping = session.clone();
    tokio::spawn(async move { engine.stop(&stopping).await });
    rig.settle(&session, RunState::StopUnconfirmed).await;

    let bots = rig.engine.bots().unwrap();
    assert!(!bots[0].stopping);
    assert_eq!(server.requests()[2].path, format!("/v1/runs/{RUN}/stop"));
}

#[tokio::test]
async fn hermes_a_stop_pressed_during_a_slow_start_still_stops_the_run() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    // The run is accepted well after the stop has gone unconfirmed.
    server.enqueue(Reply::Later(
        Duration::from_millis(600),
        Box::new(created()),
    ));
    let events = format!("/v1/runs/{RUN}/events");
    server.enqueue_for(
        &events,
        Reply::Sse(vec![
            delta(0, "Working"),
            Step::Wait(Duration::from_millis(500)),
            event(
                1,
                json!({ "event": "run.cancelled", "completed": false, "interrupted": true }),
            ),
        ]),
    );
    let stop = format!("/v1/runs/{RUN}/stop");
    server.enqueue_for(&stop, Reply::json(200, r#"{"status":"stopping"}"#));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.engine.stop(&session).await.unwrap();
    rig.settle(&session, RunState::StopUnconfirmed).await;
    let stops = || server.requests().iter().filter(|r| r.path == stop).count();
    assert_eq!(stops(), 0);

    rig.wait_for_text(&session, "Bot: Working").await;
    assert_eq!(stops(), 1);
    // Nothing has confirmed the stop yet, so the row still says so.
    assert_eq!(rig.state(&session), RunState::StopUnconfirmed);
    rig.settle(&session, RunState::Idle).await;
}

// The app closing in the middle of a turn

/// A rig on a database file. Its streams never time out, so the engine that is left
/// behind by a pretended restart writes nothing more.
fn rig_at(path: &std::path::Path) -> Rig {
    let patient = Timing {
        idle: Duration::from_secs(60),
        ..SHORT
    };
    rig_on(Store::open(path).unwrap(), patient)
}

fn hang() -> Step {
    Step::Wait(Duration::from_secs(30))
}

#[tokio::test]
async fn a_chat_turn_cut_off_by_a_restart_says_so_and_keeps_what_arrived() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let session = first.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![chunk("Half"), hang()]));
    first.engine.send(&session, "Go").await.unwrap();
    first.wait_for_text(&session, "Bot: Half").await;

    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    second.settle(&session, RunState::Error).await;
    assert_eq!(
        second.texts(&session),
        ["You: Go", "Bot: Half", &format!("Stuck note: {CUT_SHORT}")]
    );
    assert_eq!(
        second.detail(&session).as_deref(),
        Some(error_detail(CUT_SHORT).as_str())
    );
    second.assert_recovers(Kind::Chat, &server, &session).await;
}

#[tokio::test]
async fn a_hermes_turn_is_picked_up_after_a_restart_with_nothing_repeated() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let session = first.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![delta(0, "One "), delta(1, "two "), hang()]));
    first.engine.send(&session, "Count").await.unwrap();
    first.wait_for_text(&session, "Bot: One two ").await;

    // A restarted client asks for the run from its first event.
    server.enqueue(Reply::Sse(vec![
        delta(0, "One "),
        delta(1, "two "),
        delta(2, "three"),
        completed(3, "One two three"),
    ]));
    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    second.settle(&session, RunState::Done).await;
    assert_eq!(
        second.texts(&session),
        ["You: Count", "Bot: One two three", "usage"]
    );
    let reopened = server.requests().pop().unwrap();
    assert_eq!(reopened.path, format!("/v1/runs/{RUN}/events"));
    assert_eq!(reopened.header("last-event-id"), None);
    second
        .assert_recovers(Kind::Hermes, &server, &session)
        .await;
}

#[tokio::test]
async fn a_hermes_run_the_backend_forgot_during_a_restart_ends_as_an_error() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let session = first.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![delta(0, "One "), hang()]));
    first.engine.send(&session, "Count").await.unwrap();
    first.wait_for_text(&session, "Bot: One ").await;

    server.enqueue(Reply::json(404, r#"{"error":{"message":"Run not found"}}"#));
    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    second.settle(&session, RunState::Error).await;
    assert_eq!(
        second.texts(&session),
        [
            "You: Count",
            "Bot: One ",
            "Stuck note: The backend no longer has this run."
        ]
    );
}

#[tokio::test]
async fn a_request_still_waiting_after_a_restart_can_be_answered() {
    let ask = || {
        event(
            0,
            json!({
                "event": "approval.request",
                "prompt_id": "prm_1",
                "execution_generation": 1,
                "command": "rm -rf /tmp/build",
                "description": "delete in root path",
                "choices": ["once", "deny"],
            }),
        )
    };
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let session = first.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![ask(), hang()]));
    first.engine.send(&session, "Clean up").await.unwrap();
    first.settle(&session, RunState::Waiting).await;

    server.enqueue(Reply::Sse(vec![
        ask(),
        Step::Wait(Duration::from_millis(300)),
        event(
            1,
            json!({ "event": "approval.settled", "prompt_id": "prm_1", "execution_generation": 1 }),
        ),
        delta(2, "Left it alone."),
        completed(3, "Left it alone."),
    ]));
    server.enqueue(Reply::json(200, r#"{"status":"resolved"}"#));
    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    assert_eq!(second.state(&session), RunState::Waiting);
    let request = RequestId::new("prm_1");
    // The restarted engine lists the request among those waiting, and tells the UI.
    let pending = second.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].request.id, request);
    assert_eq!(pending[0].session, session);
    assert_eq!(second.sink.last_pending(), Some(pending));
    let waiting = second.engine.open(&session).unwrap().request;
    assert_eq!(waiting.map(|request| request.id), Some(request.clone()));
    assert_eq!(
        second.detail(&session).as_deref(),
        Some("wants to run a command Hermes flagged: delete in root path.")
    );
    // The answer can only be sent once the reopened stream has shown the request again.
    let answered = tokio::time::timeout(DEADLINE, async {
        while second
            .engine
            .answer(&session, &request, Answer::Deny)
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(answered.is_ok(), "the request could not be answered");

    second.settle(&session, RunState::Done).await;
    assert!(second.engine.pending().is_empty());
    let log = second.engine.request_log(&session).unwrap();
    assert_eq!(log[0].result_text, "Denied");
    assert_eq!(
        second.texts(&session),
        [
            "You: Clean up",
            "Quiet note: Denied.",
            "Bot: Left it alone.",
            "usage"
        ]
    );
    let posted = server
        .requests()
        .into_iter()
        .find(|recorded| recorded.path.ends_with("/approval"))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&posted.body).unwrap(),
        json!({ "request_id": "prm_1", "execution_generation": 1, "choice": "deny" })
    );
}

#[tokio::test]
async fn a_saved_state_that_disagrees_with_the_stored_events_is_put_right() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let session = first.bot(Kind::Chat, &server).await;
    enqueue_turn(Kind::Chat, &server, "All done.");
    first.engine.send(&session, "Go").await.unwrap();
    first.settle(&session, RunState::Done).await;
    let before = first.texts(&session);
    // The app closed after the last event was stored and before the state was.
    first
        .engine
        .inner
        .store
        .set_session_state(&session, RunState::Thinking, 0)
        .unwrap();

    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    assert_eq!(second.state(&session), RunState::Done);
    assert_eq!(second.texts(&session), before);
}

/// Makes a conversation's stored events unreadable.
fn damage(path: &std::path::Path, session: &SessionId) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let changed = conn
        .execute(
            "UPDATE events SET event = '{}' WHERE session = ?1",
            [session.as_str()],
        )
        .unwrap();
    assert!(changed > 0);
}

#[tokio::test]
async fn a_conversation_that_cannot_be_read_does_not_stop_the_others_recovering() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let healthy = first.bot(Kind::Chat, &server).await;
    let damaged = first.bot(Kind::Chat, &server).await;
    for session in [&healthy, &damaged] {
        server.enqueue(Reply::Sse(vec![chunk("Half"), hang()]));
        first.engine.send(session, "Go").await.unwrap();
        first.wait_for_text(session, "Bot: Half").await;
    }
    damage(&path, &damaged);

    // The one worked on last is recovered first.
    let second = rig_at(&path);
    second.engine.recover().await.unwrap();

    second.settle(&healthy, RunState::Error).await;
    assert_eq!(second.state(&damaged), RunState::Error);
    // Its backend can be changed again, since no turn is taken to be running on it.
    let bot = second.bot_of(&damaged);
    let backend = second.engine.bot_record(&bot).unwrap().backend;
    second.engine.ensure_backend_idle(&backend).unwrap();
    // It stays that way after another restart.
    let third = rig_at(&path);
    assert_eq!(third.state(&damaged), RunState::Error);
}

// What the log hears

/// Every field of every captured event, for checking that nothing private got in.
fn written(events: &crate::log::capture::Events) -> String {
    events
        .all()
        .iter()
        .flat_map(|captured| captured.fields.iter().map(|(_, value)| value.clone()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[tokio::test]
async fn a_turn_that_ends_stuck_is_logged_with_its_kind_and_status_only() {
    let (events, _guard) = crate::log::capture::start();
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::json(500, r#"{"error":{"message":"model crashed"}}"#));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.settle(&session, RunState::Error).await;

    let added = events.named("backend", "added");
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].field("kind"), Some("openai"));
    assert_eq!(added[0].field("scheme"), Some("http"));
    assert_eq!(added[0].field("reach"), Some("\"this computer\""));
    let stuck = events.named("turn", "stuck");
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0].field("session"), Some(session.as_str()));
    assert_eq!(stuck[0].field("backend"), Some("openai"));
    assert_eq!(stuck[0].field("error"), Some("status"));
    assert_eq!(stuck[0].field("status"), Some("500"));
    let all = written(&events);
    for private in ["model crashed", "Go", "Moss", "Fake", KEY, "127.0.0.1"] {
        assert!(!all.contains(private), "{private} reached the log: {all}");
    }
}

#[tokio::test]
async fn a_run_the_backend_failed_is_logged_as_reported_by_it() {
    let (events, _guard) = crate::log::capture::start();
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![
        delta(0, "Working on it"),
        event(
            1,
            json!({ "event": "run.failed", "error": "provider timed out" }),
        ),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.settle(&session, RunState::Error).await;

    let stuck = events.named("turn", "stuck");
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0].field("backend"), Some("hermes"));
    assert_eq!(stuck[0].field("error"), Some("reported_by_backend"));
    assert!(!written(&events).contains("provider timed out"));
}

#[tokio::test]
async fn a_stopped_turn_is_not_logged_as_stuck() {
    let (events, _guard) = crate::log::capture::start();
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![chunk("Half"), hang()]));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Half").await;

    rig.engine.stop(&session).await.unwrap();
    rig.settle(&session, RunState::Idle).await;

    assert!(events.named("turn", "stuck").is_empty());
}

#[tokio::test]
async fn recovery_logs_how_many_turns_were_picked_up_and_cut_short() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_at(&path);
    let chat = first.bot(Kind::Chat, &server).await;
    server.enqueue(Reply::Sse(vec![chunk("Half"), hang()]));
    first.engine.send(&chat, "Go").await.unwrap();
    first.wait_for_text(&chat, "Bot: Half").await;
    let hermes = first.hermes_bot(&server).await;
    server.enqueue(created());
    server.enqueue(Reply::Sse(vec![delta(0, "One "), hang()]));
    first.engine.send(&hermes, "Count").await.unwrap();
    first.wait_for_text(&hermes, "Bot: One ").await;

    server.enqueue(Reply::Sse(vec![delta(0, "One "), completed(1, "One two")]));
    let (events, _guard) = crate::log::capture::start();
    let second = rig_at(&path);
    second.engine.recover().await.unwrap();
    second.settle(&hermes, RunState::Done).await;

    let recovered = events.named("recovery", "recovered");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].field("picked_up"), Some("1"));
    assert_eq!(recovered[0].field("cut_short"), Some("1"));
    let stuck = events.named("turn", "stuck");
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0].field("session"), Some(chat.as_str()));
    assert_eq!(stuck[0].field("error"), Some("cut_short"));
}
