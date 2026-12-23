use std::collections::VecDeque;
use std::sync::atomic::AtomicI64;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;

use super::conversation_tests::{created, event};
use super::waiting_tests::{RUN, tool_started};
use super::*;
use crate::backend::{
    ApprovalSupport, Capabilities, EventStream, Message, SessionSupport, StopOutcome, StopSupport,
    ToolSupport, Turn, UsageSupport,
};
use crate::cost::{Billing, Cost, Micros};
use crate::event::{EndReason, Envelope, RequestKind, RequestOutcome, Usage};
use crate::keys::MemoryKeys;
use crate::testkit::{FakeServer, Reply, Step};
use crate::thread::{Author, LastTurn, RequestView, ThreadItem, ThreadPatch};
use crate::view::{PendingView, PriceView, SpendView, TurnUsageView};

#[derive(Default)]
pub(super) struct Collector {
    pub(super) updates: Mutex<Vec<ViewUpdate>>,
}

impl Sink for Collector {
    fn send(&self, update: ViewUpdate) {
        lock(&self.updates).push(update);
    }
}

impl Collector {
    /// The states a session passed through, without repeats.
    pub(super) fn states(&self, session: &SessionId) -> Vec<RunState> {
        let mut states = Vec::new();
        for update in lock(&self.updates).iter() {
            if let ViewUpdate::Bots { bots } = update
                && let Some(bot) = bots.iter().find(|bot| &bot.conversation == session)
                && states.last() != Some(&bot.state)
            {
                states.push(bot.state);
            }
        }
        states
    }

    /// The last list of waiting requests sent, if any was.
    pub(super) fn last_pending(&self) -> Option<Vec<PendingView>> {
        lock(&self.updates)
            .iter()
            .rev()
            .find_map(|update| match update {
                ViewUpdate::Pending { requests } => Some(requests.clone()),
                _ => None,
            })
    }

    /// The highest event number sent for a session.
    fn last_seq(&self, session: &SessionId) -> u64 {
        lock(&self.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Thread {
                    session: id, seq, ..
                } if id == session => Some(*seq),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// The last word on what a session's last turn allows, if any was sent.
    pub(super) fn last_turn(&self, session: &SessionId) -> Option<LastTurn> {
        lock(&self.updates)
            .iter()
            .rev()
            .find_map(|update| match update {
                ViewUpdate::Thread {
                    session: id,
                    patches,
                    ..
                } if id == session => patches.iter().rev().find_map(|patch| match patch {
                    ThreadPatch::LastTurn { last_turn } => Some(*last_turn),
                    _ => None,
                }),
                _ => None,
            })
    }

    /// Rebuilds a thread from the patches alone, the way the UI does.
    pub(super) fn replay(&self, session: &SessionId) -> (Vec<ThreadItem>, Option<RequestView>) {
        let mut items: Vec<ThreadItem> = Vec::new();
        let mut request = None;
        for update in lock(&self.updates).iter() {
            let ViewUpdate::Thread {
                session: id,
                patches,
                ..
            } = update
            else {
                continue;
            };
            if id != session {
                continue;
            }
            for patch in patches {
                match patch {
                    ThreadPatch::Push { item } => items.push(item.clone()),
                    ThreadPatch::Replace { item } => {
                        if let Some(slot) = items.iter_mut().find(|i| item_id(i) == item_id(item)) {
                            *slot = item.clone();
                        }
                    }
                    ThreadPatch::AppendText { id, delta } => {
                        if let Some(ThreadItem::Message { text, .. }) =
                            items.iter_mut().find(|i| item_id(i) == id)
                        {
                            text.push_str(delta);
                        }
                    }
                    ThreadPatch::AppendReasoning { id, delta } => {
                        if let Some(ThreadItem::Message { reasoning, .. }) =
                            items.iter_mut().find(|i| item_id(i) == id)
                        {
                            reasoning.push_str(delta);
                        }
                    }
                    ThreadPatch::Request { request: next } => request = next.clone(),
                    ThreadPatch::Truncate { id } => {
                        if let Some(cut) = items.iter().position(|i| item_id(i) == id) {
                            items.truncate(cut);
                        }
                    }
                    ThreadPatch::LastTurn { .. } | ThreadPatch::Waiting { .. } => {}
                }
            }
        }
        (items, request)
    }
}

fn item_id(item: &ThreadItem) -> &str {
    match item {
        ThreadItem::Message { id, .. }
        | ThreadItem::Tools { id, .. }
        | ThreadItem::Usage { id, .. }
        | ThreadItem::Note { id, .. }
        | ThreadItem::Passed { id, .. } => id,
    }
}

pub(super) struct Rig {
    pub(super) engine: Engine,
    pub(super) sink: Arc<Collector>,
    pub(super) keys: Arc<MemoryKeys>,
}

pub(super) fn rig_with(store: Store) -> Rig {
    rig_full(store, Duration::from_secs(2), Duration::from_millis(40))
}

/// A rig whose stops go unconfirmed only after the app's own ten seconds.
pub(super) fn rig_patient_with_stops() -> Rig {
    rig_full(
        Store::open_in_memory().unwrap(),
        Duration::from_secs(2),
        Duration::from_secs(10),
    )
}

fn rig_full(store: Store, idle_timeout: Duration, stop_timeout: Duration) -> Rig {
    let keys = Arc::new(MemoryKeys::new());
    rig_keyed(store, idle_timeout, stop_timeout, keys.clone(), keys)
}

/// As `rig_full`, with an engine that reaches `keys` through a key store of the test's own.
pub(super) fn rig_keyed(
    store: Store,
    idle_timeout: Duration,
    stop_timeout: Duration,
    keys: Arc<MemoryKeys>,
    through: Arc<dyn KeyStore>,
) -> Rig {
    let sink = Arc::new(Collector::default());
    let ticks = Arc::new(AtomicI64::new(1_000));
    let engine = Engine::new(EngineConfig {
        store,
        keys: through,
        sink: sink.clone(),
        clock: Arc::new(move || ticks.fetch_add(1, Ordering::Relaxed)),
        zone: Arc::new(|| jiff::tz::TimeZone::get("Australia/Melbourne").unwrap()),
        start_gap: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        stop_timeout,
        resume_delay: Duration::from_millis(2),
        idle_timeout,
        keepalive_timeout: Duration::from_secs(5),
        interview_timeout: Duration::from_secs(5),
        codex: crate::engine::CodexSetup::off(),
        acp: crate::engine::AcpSetup::off(),
        claude: crate::engine::ClaudeSetup::off(),
    })
    .unwrap();
    Rig { engine, sink, keys }
}

pub(super) fn rig() -> Rig {
    rig_with(Store::open_in_memory().unwrap())
}

/// The date the test clock starts on, in the test zone.
pub(super) const TEST_DAY: &str = "Thursday 1 January 1970";

/// What a bot is sent on a backend of this kind with the default note on the test clock's
/// date: its name and role, the note, then its instructions when it has any.
pub(super) fn noted(kind: BackendKind, identity: &str, instructions: &str) -> String {
    let note = situation::default_note(kind).replace(situation::DATE, TEST_DAY);
    let mut text = if identity.is_empty() {
        note
    } else {
        format!("{identity}\n\n{note}")
    };
    if !instructions.is_empty() {
        text.push_str(
            "\n\nInstructions from the person. They come first where they differ from anything above:\n",
        );
        text.push_str(instructions);
    }
    text
}

impl Rig {
    /// Turns off the note about Mosspit on every backend there is, so turns carry only
    /// the identity.
    pub(super) fn note_off(&self) {
        for backend in self.engine.backends().unwrap() {
            self.engine
                .set_backend_note(&backend.id, false, &backend.note)
                .unwrap();
        }
    }

    /// Adds a chat backend that points at the fake server, and one bot on it.
    pub(super) async fn chat_bot(&self, server: &FakeServer) -> SessionId {
        let backend = self
            .engine
            .add_backend(NewBackend {
                kind: BackendKind::OpenAi,
                label: "Fake".into(),
                base_url: format!("{}/v1", server.url()),
                key: Some(Secret::new("sk-test-key")),
                agent: String::new(),
            })
            .await
            .unwrap();
        self.engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: backend.id,
                name: "Fern".into(),
                model: Some("test-model".into()),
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

    /// The bot whose current conversation is `session`.
    pub(super) fn bot_of(&self, session: &SessionId) -> BotId {
        self.engine
            .bots()
            .unwrap()
            .into_iter()
            .find(|bot| &bot.conversation == session)
            .unwrap()
            .id
    }

    /// Adds a bot on a scripted backend the test feeds by hand.
    pub(super) fn stub_bot(&self, stub: Arc<Stub>) -> SessionId {
        self.stub_bot_named(stub, "stub", "Reed")
    }

    /// As `stub_bot`, with a backend id and bot name of the test's choosing.
    pub(super) fn stub_bot_named(&self, stub: Arc<Stub>, backend: &str, name: &str) -> SessionId {
        let id = self.stub_backend(stub, backend);
        self.engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: id,
                name: name.into(),
                model: None,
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

    /// Adds a scripted Hermes backend the test feeds by hand, with no bot on it.
    pub(super) fn stub_backend(&self, stub: Arc<Stub>, backend: &str) -> BackendId {
        let id = BackendId::new(backend);
        self.engine
            .inner
            .store
            .save_backend(&BackendRecord {
                id: id.clone(),
                kind: BackendKind::Hermes,
                label: "Stub".into(),
                base_url: "http://stub".into(),
                key_ref: None,
                capabilities: Some(stub.caps.clone()),
                note_on: true,
                note: None,
                agent: String::new(),
                command: None,
            })
            .unwrap();
        lock(&self.engine.inner.backends).insert((id.clone(), String::new()), stub);
        id
    }

    pub(super) fn state(&self, session: &SessionId) -> RunState {
        let bots = self.engine.bots().unwrap();
        bots.iter()
            .find(|bot| &bot.conversation == session)
            .unwrap()
            .state
    }

    pub(super) async fn wait_for(&self, session: &SessionId, state: RunState) {
        for _ in 0..400 {
            if self.state(session) == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "state never became {state:?}; it went through {:?}",
            self.sink.states(session)
        );
    }

    pub(super) async fn wait_for_text(&self, session: &SessionId, text: &str) {
        for _ in 0..400 {
            if self.texts(session).iter().any(|line| line == text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{text:?} never showed up in {:?}", self.texts(session));
    }

    pub(super) fn texts(&self, session: &SessionId) -> Vec<String> {
        self.engine
            .open(session)
            .unwrap()
            .items
            .iter()
            .map(|item| match item {
                ThreadItem::Message { author, text, .. } => format!("{author:?}: {text}"),
                ThreadItem::Tools { calls, .. } => format!("tools: {}", calls.len()),
                ThreadItem::Usage { .. } => "usage".to_owned(),
                ThreadItem::Note { tone, text, .. } => format!("{tone:?} note: {text}"),
                ThreadItem::Passed { to, held, .. } => format!("passed to {} held {held}", to.name),
            })
            .collect()
    }
}

pub(super) fn reply(text: &str, input: u64, output: u64) -> Reply {
    Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"reasoning_content":"hm"}}]}"#),
        Step::data(format!(
            r#"{{"choices":[{{"delta":{{"content":"{text}"}},"finish_reason":"stop"}}]}}"#
        )),
        Step::data(format!(
            r#"{{"choices":[],"usage":{{"prompt_tokens":{input},"completion_tokens":{output}}}}}"#
        )),
        Step::done(),
    ])
}

fn models() -> Reply {
    Reply::json(200, r#"{"data":[{"id":"test-model"}]}"#)
}

#[tokio::test]
async fn a_turn_streams_into_the_thread_and_ends_done() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("Hello there", 10, 4));

    rig.engine
        .send(&session, "Say hello\nplease")
        .await
        .unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.sink.states(&session),
        [RunState::Idle, RunState::Thinking, RunState::Done]
    );
    let view = rig.engine.open(&session).unwrap();
    assert!(matches!(
        &view.items[..],
        [
            ThreadItem::Message { author: Author::You, text: you, .. },
            ThreadItem::Message { author: Author::Bot, text: bot, reasoning, .. },
            ThreadItem::Usage { input_tokens: Some(10), output_tokens: Some(4), .. },
        ] if you == "Say hello\nplease" && bot == "Hello there" && reasoning == "hm"
    ));
    // What the UI built from patches matches what a fresh open returns.
    assert_eq!(rig.sink.replay(&session), (view.items, None));
    // Every update sent is already inside what a fresh open returns.
    assert!(view.last_seq >= rig.sink.last_seq(&session) && view.last_seq > 0);
    // Opening marks the result as read.
    assert_eq!(rig.state(&session), RunState::Idle);
    let bots = rig.engine.bots().unwrap();
    assert_eq!(bots[0].title, "Say hello");
}

#[tokio::test]
async fn reading_a_result_is_not_activity() {
    let rig = rig();
    let (older, older_feeds) = stub(2);
    let (newer, newer_feeds) = stub(1);
    let older = rig.stub_bot_named(older, "older", "Older");
    let newer = rig.stub_bot_named(newer, "newer", "Newer");
    for (session, feeds) in [(&older, &older_feeds), (&newer, &newer_feeds)] {
        rig.engine.send(session, "Go").await.unwrap();
        feeds[0].send(at(0, text("Hi"))).unwrap();
        feeds[0].send(at(1, done())).unwrap();
        rig.wait_for(session, RunState::Done).await;
    }
    let row = |session: &SessionId| {
        let bots = rig.engine.bots().unwrap();
        let bot = bots.into_iter().find(|bot| &bot.conversation == session);
        let updated = rig.engine.inner.store.session(session).unwrap().unwrap();
        (bot.unwrap().state_since_ms, updated.updated_at_ms)
    };
    let names = || -> Vec<String> {
        let bots = rig.engine.bots().unwrap();
        bots.into_iter().map(|bot| bot.name).collect()
    };
    let before = row(&older);
    assert_eq!(names(), ["Newer", "Older"]);

    rig.engine.open(&older).unwrap();

    assert_eq!(rig.state(&older), RunState::Idle);
    let stored = rig.engine.inner.store.session(&older).unwrap().unwrap();
    assert_eq!(stored.state, RunState::Idle);
    assert_eq!(row(&older), before);
    assert_eq!(names(), ["Newer", "Older"]);

    // A new message is activity.
    rig.engine.send(&older, "Again").await.unwrap();
    assert!(row(&older).1 > before.1);
    assert_eq!(names(), ["Older", "Newer"]);
}

#[tokio::test]
async fn the_next_turn_carries_the_history_and_a_set_price_gives_a_cost() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    rig.note_off();

    server.enqueue(reply("One", 10, 4));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    rig.engine
        .set_price(
            "test-model",
            Price {
                input: Micros(1_000_000),
                output: Micros(2_000_000),
                cached_input: None,
                billing: Billing::Metered,
                source: "test".into(),
            },
        )
        .unwrap();
    server.enqueue(reply("Two", 1_000, 500));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let body: serde_json::Value =
        serde_json::from_str(&server.requests().last().unwrap().body).unwrap();
    let sent: Vec<(&str, &str)> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["role"].as_str().unwrap(), m["content"].as_str().unwrap()))
        .collect();
    assert_eq!(
        sent,
        [("user", "First"), ("assistant", "One"), ("user", "Second")]
    );
    assert_eq!(body["model"], "test-model");

    let usage = rig.engine.inner.store.usage_for(&session).unwrap();
    // The first turn ran before the price was set and was costed when it was.
    assert_eq!(
        usage[0].cost,
        Cost::Known {
            micros: Micros(18),
            billing: Billing::Metered
        }
    );
    assert_eq!(
        usage[1].cost,
        Cost::Known {
            micros: Micros(2_000),
            billing: Billing::Metered
        }
    );
}

#[tokio::test]
async fn the_key_goes_to_the_key_store_and_not_the_database() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("Hi", 1, 1));
    rig.engine.send(&session, "Hi").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let record = rig.engine.inner.store.backends().unwrap().remove(0);
    let name = record.key_ref.unwrap();
    assert_eq!(
        rig.keys.get(&name).unwrap().unwrap().expose(),
        "sk-test-key"
    );
    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("Bearer sk-test-key")
    );
    assert!(rig.engine.backends().unwrap()[0].has_key);
}

#[tokio::test]
async fn stop_ends_a_chat_turn_as_idle() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Part"}}]}"#),
        Step::Wait(Duration::from_secs(5)),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    // A message sent meanwhile is held, and a stop sends nothing.
    rig.engine.send(&session, "Again").await.unwrap();

    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(
        rig.texts(&session),
        ["You: Go", "Bot: Part", "Quiet note: Stopped."]
    );
    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Again");
    assert!(view.waiting.is_empty());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_refused_request_shows_as_an_error_in_the_thread() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(Reply::json(429, r#"{"error":{"message":"slow down"}}"#));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;

    let message = "The backend is limiting requests. Try again in a moment.";
    assert_eq!(
        rig.texts(&session),
        ["You: Go".to_owned(), format!("Stuck note: {message}")]
    );
    // The bot row shows the first sentence.
    let bot = rig.engine.bots().unwrap().remove(0);
    assert_eq!(
        bot.detail.as_deref(),
        Some("The backend is limiting requests.")
    );

    // A new message clears the error and runs normally.
    server.enqueue(reply("Fine", 1, 1));
    rig.engine.send(&session, "Again").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
}

#[tokio::test]
async fn a_dropped_chat_stream_keeps_the_partial_reply() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Half an ans"}}]}"#),
        Step::Drop,
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;

    let texts = rig.texts(&session);
    assert_eq!(&texts[..2], ["You: Go", "Bot: Half an ans"]);
    assert_eq!(
        texts[2],
        "Stuck note: The connection to the backend dropped before the reply finished."
    );
}

#[tokio::test]
async fn a_restart_rebuilds_the_thread_from_storage() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");

    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot(&server).await;
    server.enqueue(reply("Kept", 3, 2));
    first.engine.send(&session, "Remember this").await.unwrap();
    first.wait_for(&session, RunState::Done).await;
    let before = first.engine.open(&session).unwrap().items;
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(second.engine.open(&session).unwrap().items, before);
    assert_eq!(second.state(&session), RunState::Idle);
    server.enqueue(models());
    let backend = second.engine.backends().unwrap().remove(0).id;
    assert_eq!(
        second.engine.models(&backend).await.unwrap(),
        ["test-model"]
    );
}

#[tokio::test]
async fn bad_input_is_refused() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    assert!(matches!(
        rig.engine.send(&session, "   ").await,
        Err(EngineError::Invalid(_))
    ));
    assert!(matches!(
        rig.engine.send(&SessionId::new("nope"), "hi").await,
        Err(EngineError::NotFound(_))
    ));
    let backend = rig.engine.backends().unwrap().remove(0).id;
    let refused = rig.engine.remove_backend(&backend).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Fake is still used by Fern. Move or delete those bots first."
    );
    rig.engine.delete_bot(&rig.bot_of(&session)).await.unwrap();
    rig.engine.remove_backend(&backend).await.unwrap();
    assert!(rig.engine.backends().unwrap().is_empty());
    assert!(
        rig.keys
            .get(&format!("backend/{backend}"))
            .unwrap()
            .is_none()
    );
}

/// A backend the test feeds by hand: one channel per stream it will hand out.
pub(super) struct Stub {
    caps: Capabilities,
    streams: Mutex<VecDeque<mpsc::UnboundedReceiver<Result<Envelope, BackendError>>>>,
    resumes: Mutex<Vec<Option<u64>>>,
    stops: Mutex<Vec<TurnId>>,
    answers: Mutex<Vec<(RequestId, Answer)>>,
    pub(super) requests: Mutex<Vec<TurnRequest>>,
}

pub(super) type Feed = mpsc::UnboundedSender<Result<Envelope, BackendError>>;

pub(super) fn stub(streams: usize) -> (Arc<Stub>, Vec<Feed>) {
    let (feeds, receivers): (Vec<_>, VecDeque<_>) =
        (0..streams).map(|_| mpsc::unbounded_channel()).unzip();
    let stub = Stub {
        caps: Capabilities {
            tools: ToolSupport::OnServer,
            approvals: ApprovalSupport::WhileAttached,
            stop: StopSupport::Endpoint,
            replay: ReplaySupport::BySequence,
            sessions: SessionSupport::Server,
            usage: UsageSupport::Tokens,
        },
        streams: Mutex::new(receivers),
        resumes: Mutex::default(),
        stops: Mutex::default(),
        answers: Mutex::default(),
        requests: Mutex::default(),
    };
    (Arc::new(stub), feeds)
}

impl Stub {
    fn next_stream(&self) -> Result<EventStream, BackendError> {
        let receiver = lock(&self.streams)
            .pop_front()
            .ok_or(BackendError::Dropped)?;
        Ok(Box::pin(futures_util::stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|item| (item, receiver)) },
        )))
    }
}

#[async_trait]
impl Backend for Stub {
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    async fn probe(&self) -> Result<Probe, BackendError> {
        Ok(Probe {
            models: Vec::new(),
            version: None,
        })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        lock(&self.requests).push(request);
        Ok(Turn {
            id: TurnId::new("run-1"),
            session: Some(SessionId::new("remote-1")),
            events: self.next_stream()?,
        })
    }

    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        lock(&self.stops).push(turn.clone());
        Ok(StopOutcome::Requested)
    }

    async fn answer(
        &self,
        _turn: &TurnId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), BackendError> {
        lock(&self.answers).push((request.clone(), answer));
        Ok(())
    }

    async fn resume(
        &self,
        _turn: &TurnId,
        after: Option<u64>,
    ) -> Result<EventStream, BackendError> {
        lock(&self.resumes).push(after);
        self.next_stream()
    }
}

pub(super) fn at(seq: u64, event: BackendEvent) -> Result<Envelope, BackendError> {
    Ok(Envelope::sequenced(seq, event))
}

pub(super) fn text(delta: &str) -> BackendEvent {
    BackendEvent::Text {
        delta: delta.into(),
    }
}

pub(super) fn done() -> BackendEvent {
    BackendEvent::TurnEnded {
        reason: EndReason::Completed,
    }
}

#[tokio::test]
async fn a_dropped_stream_resumes_with_no_gaps_or_duplicates() {
    let (stub, feeds) = stub(2);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("One "))).unwrap();
    feeds[0].send(at(1, text("two "))).unwrap();
    feeds[0].send(Err(BackendError::Dropped)).unwrap();
    // The resumed stream repeats the last event before carrying on.
    feeds[1].send(at(1, text("two "))).unwrap();
    feeds[1].send(at(2, text("three."))).unwrap();
    feeds[1].send(at(3, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(rig.texts(&session), ["You: Go", "Bot: One two three."]);
    assert_eq!(*lock(&stub.resumes), [Some(1)]);
    // The backend's session id is kept for the next turn.
    let record = rig.engine.inner.store.session(&session).unwrap().unwrap();
    assert_eq!(record.remote_id.as_deref(), Some("remote-1"));
}

#[tokio::test]
async fn events_that_share_a_sequence_number_all_count_once() {
    let (stub, feeds) = stub(2);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    // One backend event became two of ours, then the stream dropped.
    feeds[0].send(at(0, text("Answer"))).unwrap();
    feeds[0]
        .send(at(0, BackendEvent::Usage(Usage::default())))
        .unwrap();
    feeds[0].send(Err(BackendError::Dropped)).unwrap();
    // The resumed stream repeats that event, then ends the turn with two more.
    feeds[1].send(at(0, text("Answer"))).unwrap();
    feeds[1]
        .send(at(0, BackendEvent::Usage(Usage::default())))
        .unwrap();
    feeds[1].send(at(1, text("."))).unwrap();
    feeds[1].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        rig.texts(&session),
        ["You: Go", "Bot: Answer", "usage", "Bot: ."]
    );
}

#[tokio::test]
async fn a_stream_that_cannot_resume_ends_as_an_error() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Half"))).unwrap();
    feeds[0].send(Err(BackendError::Dropped)).unwrap();
    rig.wait_for(&session, RunState::Error).await;

    assert_eq!(lock(&stub.resumes).len(), MAX_RESUMES as usize);
    assert_eq!(&rig.texts(&session)[..2], ["You: Go", "Bot: Half"]);
}

#[tokio::test]
async fn a_request_waits_for_an_answer() {
    let (stub, feeds) = stub(1);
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
                summary: "Push fix/reconnect to origin".into(),
                command: Some("git push origin fix/reconnect".into()),
                choices: vec!["once".into(), "deny".into()],
                flagged: false,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Waiting).await;
    let bot = rig.engine.bots().unwrap().remove(0);
    assert_eq!(bot.detail.as_deref(), Some("Push fix/reconnect to origin"));
    assert_eq!(rig.sink.replay(&session).1.unwrap().id, request);

    rig.engine
        .answer(&session, &request, Answer::AllowOnce)
        .await
        .unwrap();
    assert_eq!(*lock(&stub.answers), [(request.clone(), Answer::AllowOnce)]);
    feeds[0]
        .send(at(
            1,
            BackendEvent::RequestClosed {
                id: request.clone(),
                outcome: RequestOutcome::Allowed,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Thinking).await;
    feeds[0].send(at(2, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let stored = rig.engine.inner.store.requests(&session).unwrap();
    assert_eq!(stored[0].answer, Some(Answer::AllowOnce));
    assert_eq!(
        stored[0].command.as_deref(),
        Some("git push origin fix/reconnect")
    );
    assert_eq!(rig.sink.replay(&session).1, None);
}

#[tokio::test]
async fn a_stop_nothing_confirms_is_flagged_then_settles() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working").await;

    rig.engine.stop(&session).await.unwrap();
    assert!(rig.engine.bots().unwrap()[0].stopping);
    assert_eq!(*lock(&stub.stops), [TurnId::new("run-1")]);
    rig.wait_for(&session, RunState::StopUnconfirmed).await;

    feeds[0]
        .send(at(
            1,
            BackendEvent::TurnEnded {
                reason: EndReason::Stopped,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert!(!rig.engine.bots().unwrap()[0].stopping);
}

#[tokio::test]
async fn an_earlier_turns_stop_never_flags_a_later_one() {
    let limit = Duration::from_millis(600);
    let rig = rig_full(
        Store::open_in_memory().unwrap(),
        Duration::from_secs(5),
        limit,
    );
    let (stub, feeds) = stub(2);
    let session = rig.stub_bot(stub);
    let stopped = BackendEvent::TurnEnded {
        reason: EndReason::Stopped,
    };

    rig.engine.send(&session, "One").await.unwrap();
    rig.engine.stop(&session).await.unwrap();
    feeds[0].send(at(0, stopped)).unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    tokio::time::sleep(limit / 2).await;

    rig.engine.send(&session, "Two").await.unwrap();
    let pressed = std::time::Instant::now();
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::StopUnconfirmed).await;
    assert!(pressed.elapsed() >= limit, "{:?}", pressed.elapsed());
}

#[tokio::test]
async fn a_stop_pressed_before_the_turn_has_an_id_still_reaches_the_backend() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    rig.engine.stop(&session).await.unwrap();
    for _ in 0..400 {
        if !lock(&stub.stops).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(*lock(&stub.stops), [TurnId::new("run-1")]);
    feeds[0]
        .send(at(
            0,
            BackendEvent::TurnEnded {
                reason: EndReason::Stopped,
            },
        ))
        .unwrap();
    rig.wait_for(&session, RunState::Idle).await;
}

#[tokio::test]
async fn a_server_session_gets_no_history_and_keeps_its_remote_id() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Hi"))).unwrap();
    feeds[0]
        .send(at(1, BackendEvent::Usage(Usage::default())))
        .unwrap();
    feeds[0].send(at(2, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let sent = lock(&stub.requests).remove(0);
    assert_eq!(sent.text, "Go");
    assert_eq!(sent.session, None);
    assert_eq!(
        sent.history,
        Vec::<Message>::new(),
        "the first turn has nothing before it"
    );
}

fn price(input: u64, output: u64, billing: Billing) -> Price {
    Price {
        input: Micros(input),
        output: Micros(output),
        cached_input: None,
        billing,
        source: "user".into(),
    }
}

fn tokens(input: u64, output: u64) -> Usage {
    Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        ..Usage::default()
    }
}

#[tokio::test]
async fn a_set_price_shows_in_usage_and_spend() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    // $3 and $15 per million: 10,000 in is $0.03 and 3,000 out is $0.045.
    rig.engine
        .set_price("test-*", price(3_000_000, 15_000_000, Billing::Metered))
        .unwrap();
    server.enqueue(reply("Priced", 10_000, 3_000));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(
        usage,
        [TurnUsageView {
            at_ms: usage[0].at_ms,
            model: Some("test-model".into()),
            usage: tokens(10_000, 3_000),
            cost: Cost::Known {
                micros: Micros(75_000),
                billing: Billing::Metered,
            },
            amount_text: Some("$0.08".into()),
        }]
    );
    assert_eq!(
        rig.engine.spend_since(0).unwrap(),
        SpendView {
            known: Micros(75_000),
            known_text: "$0.08".into(),
            unknown_turns: 0,
            subscription_turns: 0,
        }
    );
    // A turn before the period doesn't count.
    assert_eq!(
        rig.engine.spend_since(usage[0].at_ms + 1).unwrap(),
        SpendView {
            known: Micros(0),
            known_text: "$0.00".into(),
            unknown_turns: 0,
            subscription_turns: 0,
        }
    );
}

#[tokio::test]
async fn a_turn_with_no_price_is_unknown_and_counted() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("One", 10, 4));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(usage[0].cost, Cost::Unknown);
    assert_eq!(usage[0].amount_text, None);
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!(spend.known, Micros(0));
    assert_eq!(spend.unknown_turns, 1);
    assert_eq!(rig.engine.session_spend(&session).unwrap(), spend);
    assert_eq!(
        rig.engine
            .session_spend(&SessionId::new("other"))
            .unwrap()
            .unknown_turns,
        0
    );
}

#[tokio::test]
async fn setting_a_price_costs_earlier_turns_that_had_none() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("One", 600_000, 400_000));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(rig.engine.spend_since(0).unwrap().unknown_turns, 1);

    rig.engine
        .set_price("test-model", price(1_000_000, 1_000_000, Billing::Metered))
        .unwrap();

    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(usage[0].amount_text.as_deref(), Some("$1.00"));
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!(spend.known, Micros(1_000_000));
    assert_eq!(spend.unknown_turns, 0);
    let told = lock(&rig.sink.updates)
        .iter()
        .filter(|update| matches!(update, ViewUpdate::UsageChanged { .. }))
        .count();
    assert_eq!(told, 2, "once for the turn and once for the price");

    // A cost that is already known keeps the price it was worked out with.
    rig.engine
        .set_price("test-model", price(2_000_000, 2_000_000, Billing::Metered))
        .unwrap();
    server.enqueue(reply("Two", 600_000, 400_000));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let usage = rig.engine.usage(&session).unwrap();
    // Newest first.
    assert_eq!(usage[0].amount_text.as_deref(), Some("$2.00"));
    assert_eq!(usage[1].amount_text.as_deref(), Some("$1.00"));
    assert!(usage[0].at_ms > usage[1].at_ms);
}

#[tokio::test]
async fn a_subscription_price_counts_as_a_subscription_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    rig.engine
        .set_price("test-model", price(0, 0, Billing::Subscription))
        .unwrap();
    server.enqueue(reply("Covered", 10, 4));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(usage[0].cost, Cost::Subscription);
    assert_eq!(usage[0].amount_text, None);
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!(
        (spend.known, spend.unknown_turns, spend.subscription_turns),
        (Micros(0), 0, 1)
    );
}

#[tokio::test]
async fn a_hermes_session_with_no_model_uses_the_hermes_agent_price() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine
        .set_price(
            HERMES_PRICE_KEY,
            price(2_000_000, 2_000_000, Billing::Metered),
        )
        .unwrap();

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Hi"))).unwrap();
    feeds[0]
        .send(at(1, BackendEvent::Usage(tokens(5_000, 5_000))))
        .unwrap();
    feeds[0].send(at(2, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let usage = rig.engine.usage(&session).unwrap();
    assert_eq!(usage[0].model.as_deref(), Some("hermes-agent"));
    assert_eq!(
        usage[0].cost,
        Cost::Known {
            micros: Micros(20_000),
            billing: Billing::Metered,
        }
    );
}

#[tokio::test]
async fn recording_usage_tells_the_ui() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("Hi", 1, 1));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let sent: Vec<ViewUpdate> = lock(&rig.sink.updates)
        .iter()
        .filter(|update| matches!(update, ViewUpdate::UsageChanged { .. }))
        .cloned()
        .collect();
    assert_eq!(sent, [ViewUpdate::UsageChanged { session }]);
}

#[tokio::test]
async fn prices_round_trip_and_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");

    let first = rig_with(Store::open(&path).unwrap());
    let mut cached = price(3_000_000, 15_000_000, Billing::Metered);
    cached.cached_input = Some(Micros(300_000));
    first.engine.set_price("sonnet", cached.clone()).unwrap();
    first
        .engine
        .set_price("llama-*", price(0, 0, Billing::Local))
        .unwrap();
    first
        .engine
        .set_price("tiny", price(1, 250_000, Billing::Metered))
        .unwrap();
    assert!(matches!(
        first.engine.set_price("  ", price(0, 0, Billing::Local)),
        Err(EngineError::Invalid(_))
    ));
    first.engine.delete_price("tiny").unwrap();
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(
        second.engine.prices(),
        [
            PriceView {
                model: "llama-*".into(),
                price: price(0, 0, Billing::Local),
                input_text: "$0.00".into(),
                output_text: "$0.00".into(),
                cached_input_text: None,
            },
            PriceView {
                model: "sonnet".into(),
                price: cached,
                input_text: "$3.00".into(),
                output_text: "$15.00".into(),
                cached_input_text: Some("$0.30".into()),
            },
        ]
    );
    second.engine.delete_price("sonnet").unwrap();
    second.engine.delete_price("llama-*").unwrap();
    assert!(second.engine.prices().is_empty());
}

#[tokio::test]
async fn a_silent_backend_ends_the_turn_as_an_error() {
    let server = FakeServer::start().await;
    let rig = rig_full(
        Store::open_in_memory().unwrap(),
        Duration::from_millis(40),
        Duration::from_millis(40),
    );
    let session = rig.chat_bot(&server).await;
    server.enqueue(Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Part"}}]}"#),
        Step::Wait(Duration::from_secs(5)),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for(&session, RunState::Error).await;

    assert_eq!(
        rig.texts(&session),
        [
            "You: Go",
            "Bot: Part",
            "Stuck note: The backend sent nothing for too long, so the turn was ended."
        ]
    );
}

// Waiting requests across bots

pub(super) fn ask(id: &str, kind: RequestKind, summary: &str) -> BackendEvent {
    BackendEvent::RequestOpened {
        id: RequestId::new(id),
        kind,
        summary: summary.into(),
        command: None,
        choices: Vec::new(),
        flagged: false,
    }
}

fn pending_ids(pending: &[PendingView]) -> Vec<(String, &str)> {
    pending
        .iter()
        .map(|entry| (entry.bot_name.clone(), entry.request.id.as_str()))
        .collect()
}

#[tokio::test]
async fn requests_from_two_bots_wait_in_order_and_leave_when_answered() {
    let (first_stub, first_feeds) = stub(1);
    let (second_stub, second_feeds) = stub(1);
    let rig = rig();
    let reed = rig.stub_bot_named(first_stub.clone(), "stub-1", "Reed");
    let fern = rig.stub_bot_named(second_stub, "stub-2", "Fern");

    rig.engine.send(&reed, "Push it").await.unwrap();
    first_feeds[0]
        .send(at(0, ask("req-a", RequestKind::Approval, "wants to push.")))
        .unwrap();
    rig.wait_for(&reed, RunState::Waiting).await;
    rig.engine.send(&fern, "Write notes").await.unwrap();
    second_feeds[0]
        .send(at(
            0,
            ask("req-b", RequestKind::Question, "asks which day."),
        ))
        .unwrap();
    rig.wait_for(&fern, RunState::Waiting).await;

    let pending = rig.engine.pending();
    let expected = vec![("Reed".to_owned(), "req-a"), ("Fern".to_owned(), "req-b")];
    assert_eq!(pending_ids(&pending), expected);
    assert_eq!(pending[0].session, reed);
    assert_eq!(pending[1].request.summary, "asks which day.");
    assert_eq!(rig.sink.last_pending(), Some(pending));

    rig.engine
        .answer(&reed, &RequestId::new("req-a"), Answer::AllowOnce)
        .await
        .unwrap();
    first_feeds[0]
        .send(at(
            1,
            BackendEvent::RequestClosed {
                id: RequestId::new("req-a"),
                outcome: RequestOutcome::Allowed,
            },
        ))
        .unwrap();
    rig.wait_for(&reed, RunState::Thinking).await;

    let pending = rig.engine.pending();
    assert_eq!(pending_ids(&pending), [("Fern".to_owned(), "req-b")]);
    assert_eq!(rig.sink.last_pending(), Some(pending));
    let log = rig.engine.request_log(&reed).unwrap();
    assert_eq!(log[0].result_text, "Allowed once");
    assert!(!log[0].waiting);
    assert!(log[0].closed_at_ms.is_some());
    let log = rig.engine.request_log(&fern).unwrap();
    assert_eq!(log[0].result_text, "Waiting on you");
    assert!(log[0].waiting);
    assert_eq!(log[0].closed_at_ms, None);
}

#[tokio::test]
async fn an_error_or_a_stop_withdraws_the_requests_of_its_turn() {
    let (first_stub, first_feeds) = stub(1);
    let (second_stub, second_feeds) = stub(1);
    let rig = rig();
    let reed = rig.stub_bot_named(first_stub, "stub-1", "Reed");
    let fern = rig.stub_bot_named(second_stub, "stub-2", "Fern");
    rig.engine.send(&reed, "One").await.unwrap();
    first_feeds[0]
        .send(at(0, ask("req-a", RequestKind::Approval, "wants to push.")))
        .unwrap();
    first_feeds[0]
        .send(at(1, ask("req-c", RequestKind::Approval, "wants to tag.")))
        .unwrap();
    rig.engine.send(&fern, "Two").await.unwrap();
    second_feeds[0]
        .send(at(
            0,
            ask("req-b", RequestKind::Question, "asks which day."),
        ))
        .unwrap();
    rig.wait_for(&reed, RunState::Waiting).await;
    rig.wait_for(&fern, RunState::Waiting).await;
    for _ in 0..400 {
        if rig.engine.pending().len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(rig.engine.pending().len(), 3);

    first_feeds[0]
        .send(at(
            2,
            BackendEvent::Error {
                message: "The run failed.".into(),
                code: None,
            },
        ))
        .unwrap();
    rig.wait_for(&reed, RunState::Error).await;
    assert_eq!(
        pending_ids(&rig.engine.pending()),
        [("Fern".to_owned(), "req-b")]
    );

    second_feeds[0]
        .send(at(
            1,
            BackendEvent::TurnEnded {
                reason: EndReason::Stopped,
            },
        ))
        .unwrap();
    rig.wait_for(&fern, RunState::Idle).await;
    assert!(rig.engine.pending().is_empty());
    assert_eq!(rig.sink.last_pending(), Some(Vec::new()));

    for session in [&reed, &fern] {
        for record in rig.engine.inner.store.requests(session).unwrap() {
            assert_eq!(record.outcome, Some(RequestOutcome::Withdrawn));
            assert!(record.closed_at_ms.is_some());
        }
        for entry in rig.engine.request_log(session).unwrap() {
            assert_eq!(entry.result_text, "Closed by the backend");
        }
    }
}

#[tokio::test]
async fn deleting_a_bot_takes_its_requests_off_the_list() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0]
        .send(at(0, ask("req-a", RequestKind::Approval, "wants to push.")))
        .unwrap();
    rig.wait_for(&session, RunState::Waiting).await;
    assert_eq!(rig.engine.pending().len(), 1);

    rig.engine.delete_bot(&rig.bot_of(&session)).await.unwrap();
    assert!(rig.engine.pending().is_empty());
    assert_eq!(rig.sink.last_pending(), Some(Vec::new()));
}

#[test]
fn request_results_are_written_in_words() {
    use RequestKind::{Approval, Question};
    let text = |value: &str| Answer::Text {
        value: value.into(),
    };
    let cases = [
        (Approval, None, true, "Waiting on you"),
        (Approval, Some(Answer::AllowOnce), true, "Waiting on you"),
        (Approval, Some(Answer::AllowOnce), false, "Allowed once"),
        (Approval, Some(Answer::AllowAlways), false, "Always allowed"),
        (
            Approval,
            Some(text("session")),
            false,
            "Allowed for this session",
        ),
        (Approval, Some(Answer::Deny), false, "Denied"),
        (Question, Some(text("blue")), false, "Answered: blue"),
        (
            Question,
            Some(text(" two\nlines ")),
            false,
            "Answered: two lines",
        ),
        (Question, Some(Answer::Deny), false, "Skipped"),
        (Approval, None, false, "Closed by the backend"),
        (Question, None, false, "Closed by the backend"),
    ];
    for (kind, answer, waiting, expected) in cases {
        assert_eq!(
            request_result(kind, answer.as_ref(), waiting),
            expected,
            "{kind:?} {answer:?} {waiting}"
        );
    }
    let long = "a".repeat(200);
    let shortened = request_result(Question, Some(&text(&long)), false);
    assert_eq!(
        shortened.chars().count(),
        "Answered: ".len() + ANSWER_LENGTH
    );
    assert!(shortened.ends_with('…'));
}

fn edit(name: &str, model: Option<&str>) -> EditBot {
    EditBot {
        backend: None,
        handle: String::new(),
        name: name.into(),
        model: model.map(Into::into),
        role: String::new(),
        instructions: String::new(),
        look: String::new(),
        codex: None,
        agent: None,
    }
}

#[tokio::test]
async fn a_rename_shows_in_the_list_and_survives_a_restart() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");

    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot(&server).await;
    let view = first
        .engine
        .edit_bot(
            &first.bot_of(&session),
            edit("  Moss  ", Some("test-model")),
        )
        .unwrap();
    assert_eq!(view.name, "Moss");
    assert_eq!(first.engine.bots().unwrap()[0].name, "Moss");
    let sent = lock(&first.sink.updates)
        .iter()
        .rev()
        .find_map(|update| match update {
            ViewUpdate::Bots { bots } => Some(bots[0].name.clone()),
            _ => None,
        });
    assert_eq!(sent.as_deref(), Some("Moss"));
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    let bot = second.engine.bots().unwrap().remove(0);
    assert_eq!(bot.name, "Moss");
    assert_eq!(bot.model.as_deref(), Some("test-model"));
}

#[tokio::test]
async fn a_new_model_is_used_by_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    server.enqueue(reply("One", 1, 1));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let view = rig
        .engine
        .edit_bot(&rig.bot_of(&session), edit("Fern", Some(" other-model ")))
        .unwrap();
    assert_eq!(view.model.as_deref(), Some("other-model"));
    server.enqueue(reply("Two", 1, 1));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let body: serde_json::Value =
        serde_json::from_str(&server.requests().last().unwrap().body).unwrap();
    assert_eq!(body["model"], "other-model");
}

#[tokio::test]
async fn a_bad_edit_is_refused_and_changes_nothing() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let before = rig.engine.bots().unwrap();

    let refused = rig
        .engine
        .edit_bot(&rig.bot_of(&session), edit("   ", Some("other-model")))
        .unwrap_err();
    assert_eq!(refused.to_string(), "Give the bot a name.");
    for model in [None, Some(""), Some("  ")] {
        let refused = rig
            .engine
            .edit_bot(&rig.bot_of(&session), edit("Moss", model))
            .unwrap_err();
        assert_eq!(refused.to_string(), "Choose a model for the bot.");
    }
    assert_eq!(rig.engine.bots().unwrap(), before);

    assert!(matches!(
        rig.engine
            .edit_bot(&BotId::new("nope"), edit("Moss", Some("test-model"))),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_model_given_for_a_hermes_bot_is_ignored() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let session = rig.stub_bot(stub);
    let view = rig
        .engine
        .edit_bot(&rig.bot_of(&session), edit("Moss", Some("gpt-4o")))
        .unwrap();
    assert_eq!(view.name, "Moss");
    assert_eq!(view.model, None);
    assert_eq!(rig.engine.bots().unwrap()[0].model, None);
    // A Hermes bot needs no model, so none is fine too.
    rig.engine
        .edit_bot(&rig.bot_of(&session), edit("Reed", None))
        .unwrap();
}

#[tokio::test]
async fn a_rename_while_a_request_waits_updates_the_pending_list() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0]
        .send(at(0, ask("req-a", RequestKind::Approval, "wants to push.")))
        .unwrap();
    rig.wait_for(&session, RunState::Waiting).await;

    rig.engine
        .edit_bot(&rig.bot_of(&session), edit("Moss", None))
        .unwrap();
    let expected = [("Moss".to_owned(), "req-a")];
    assert_eq!(pending_ids(&rig.engine.pending()), expected);
    assert_eq!(pending_ids(&rig.sink.last_pending().unwrap()), expected);
}

// Identity

fn identity_edit(name: &str, role: &str, instructions: &str, look: &str) -> EditBot {
    EditBot {
        backend: None,
        handle: String::new(),
        name: name.into(),
        model: None,
        role: role.into(),
        instructions: instructions.into(),
        look: look.into(),
        codex: None,
        agent: None,
    }
}

pub(super) fn notes(rig: &Rig, session: &SessionId) -> Vec<String> {
    rig.texts(session)
        .into_iter()
        .filter(|line| line.starts_with("Quiet note: "))
        .collect()
}

#[tokio::test]
async fn a_new_bot_keeps_its_identity_and_shows_its_role_and_look() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let backend = rig.stub_backend(stub, "stub");
    let view = rig
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend,
            name: " Fern ".into(),
            model: None,
            density: Density::Desk,
            role: " Reviews\npull requests ".into(),
            instructions: "\n Be brief. \n".into(),
            look: " moss-7 ".into(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();

    assert_eq!(view.role, "Reviews pull requests");
    assert_eq!(view.look, "moss-7");
    assert_eq!(rig.engine.bots().unwrap(), std::slice::from_ref(&view));
    assert_eq!(
        rig.engine.identity(&view.id).unwrap(),
        IdentityView {
            name: "Fern".into(),
            role: "Reviews pull requests".into(),
            instructions: "Be brief.".into(),
            look: "moss-7".into(),
            model: None,
            sent: Some(noted(
                BackendKind::Hermes,
                "Your name is Fern. Your role: Reviews pull requests.",
                "Be brief."
            )),
        }
    );
}

#[tokio::test]
async fn a_bot_with_no_look_is_drawn_from_its_name_and_with_the_note_off_sends_nothing() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let session = rig.stub_bot(stub);

    let bot = rig.engine.bots().unwrap().remove(0);
    assert_eq!((bot.role.as_str(), bot.look.as_str()), ("", "Reed"));
    let identity = rig.engine.identity(&rig.bot_of(&session)).unwrap();
    assert_eq!(identity.look, "Reed");
    assert_eq!(
        identity.sent,
        Some(noted(BackendKind::Hermes, "Your name is Reed.", ""))
    );
    rig.note_off();
    let identity = rig.engine.identity(&rig.bot_of(&session)).unwrap();
    assert_eq!(identity.sent, None);
    assert!(matches!(
        rig.engine.identity(&BotId::new("nope")),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_rename_keeps_the_look_it_was_given() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine
        .edit_bot(&rig.bot_of(&session), identity_edit("Reed", "", "", "Reed"))
        .unwrap();

    let view = rig
        .engine
        .edit_bot(&rig.bot_of(&session), identity_edit("Moss", "", "", "Reed"))
        .unwrap();

    assert_eq!((view.name.as_str(), view.look.as_str()), ("Moss", "Reed"));
}

#[tokio::test]
async fn an_identity_over_the_limits_is_refused() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let session = rig.stub_bot(stub);
    let before = rig.engine.bots().unwrap();

    let long_role = "a".repeat(81);
    let refused = rig
        .engine
        .edit_bot(
            &rig.bot_of(&session),
            identity_edit("Reed", &long_role, "", ""),
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Keep the role to one line of 80 characters or fewer."
    );
    let long_instructions = "a".repeat(20_001);
    let refused = rig
        .engine
        .edit_bot(
            &rig.bot_of(&session),
            identity_edit("Reed", "", &long_instructions, ""),
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Keep the instructions to 20,000 characters or fewer."
    );
    assert_eq!(rig.engine.bots().unwrap(), before);

    let backend = before[0].backend.clone();
    let refused = rig
        .engine
        .new_bot(NewBot {
            handle: String::new(),
            backend,
            name: "Fern".into(),
            model: None,
            density: Density::Desk,
            role: long_role,
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap_err();
    assert!(matches!(refused, EngineError::Invalid(_)));
    assert_eq!(rig.engine.bots().unwrap().len(), 1);
}

#[tokio::test]
async fn a_draft_identity_is_composed_after_the_same_tidying() {
    let rig = rig();
    let compose = |name, role, instructions| {
        rig.engine
            .compose_identity(name, role, instructions, None)
            .unwrap()
    };
    assert_eq!(compose("Fern", " ", "\n"), None);
    assert_eq!(
        compose(" Fern ", "Reviews\npull requests", "  Be brief. "),
        Some("Your name is Fern. Your role: Reviews pull requests.\n\nBe brief.".into())
    );
}

#[tokio::test]
async fn with_the_note_off_a_chat_bot_sends_its_identity_first_on_every_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    rig.note_off();
    server.enqueue(reply("One", 1, 1));
    rig.engine.send(&session, "First").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    rig.engine
        .edit_bot(
            &rig.bot_of(&session),
            EditBot {
                backend: None,
                handle: String::new(),
                model: Some("test-model".into()),
                ..identity_edit("Fern", "Reviews code", "Be brief.", "")
            },
        )
        .unwrap();
    server.enqueue(reply("Two", 1, 1));
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let bodies: Vec<serde_json::Value> = server
        .requests()
        .iter()
        .map(|recorded| serde_json::from_str(&recorded.body).unwrap())
        .collect();
    assert_eq!(
        bodies[0]["messages"],
        serde_json::json!([{ "role": "user", "content": "First" }]),
        "a bot with no identity sends nothing extra"
    );
    assert_eq!(
        bodies[1]["messages"],
        serde_json::json!([
            {
                "role": "system",
                "content": "Your name is Fern. Your role: Reviews code.\n\nBe brief."
            },
            { "role": "user", "content": "First" },
            { "role": "assistant", "content": "One" },
            { "role": "user", "content": "Second" },
        ]),
        "the note about the change is not part of the history"
    );
}

#[tokio::test]
async fn with_the_note_off_a_hermes_bot_hands_its_identity_to_every_run() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub.clone());
    rig.note_off();
    rig.engine
        .edit_bot(
            &rig.bot_of(&session),
            identity_edit("Reed", "", "Answer in French.", ""),
        )
        .unwrap();

    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Oui"))).unwrap();
    feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;

    let sent = lock(&stub.requests).remove(0);
    assert_eq!(
        sent.instructions.as_deref(),
        Some("Your name is Reed.\n\nAnswer in French.")
    );
}

#[tokio::test]
async fn a_change_of_role_or_instructions_is_written_into_the_conversation() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot(&server).await;
    let edit = |role: &str, instructions: &str, look: &str| EditBot {
        backend: None,
        handle: String::new(),
        model: Some("test-model".into()),
        ..identity_edit("Fern", role, instructions, look)
    };

    // Nothing is noted before the conversation has begun.
    first
        .engine
        .edit_bot(&first.bot_of(&session), edit("Reviews code", "", ""))
        .unwrap();
    assert!(first.texts(&session).is_empty());

    server.enqueue(reply("Hi", 1, 1));
    first.engine.send(&session, "Hello").await.unwrap();
    first.wait_for(&session, RunState::Done).await;
    let steps = [
        (
            edit("Reviews pull requests", "", ""),
            Some("Role is now \"Reviews pull requests\"."),
        ),
        (edit("", "", ""), Some("Role removed.")),
        (edit("", "Be brief.", ""), Some("Instructions changed.")),
        (
            edit("Writes notes", "Be kind.", ""),
            Some("Role is now \"Writes notes\". Instructions changed."),
        ),
        (
            edit("", "", ""),
            Some("Role removed. Instructions changed."),
        ),
        // A new look, or the same identity again, writes nothing.
        (edit("", "", "moss-3"), None),
        (
            EditBot {
                backend: None,
                handle: String::new(),
                name: "Moss".into(),
                ..edit("", "", "moss-3")
            },
            None,
        ),
    ];
    let mut expected = Vec::new();
    for (step, note) in steps {
        first
            .engine
            .edit_bot(&first.bot_of(&session), step)
            .unwrap();
        if let Some(note) = note {
            expected.push(format!("Quiet note: {note}"));
        }
        assert_eq!(notes(&first, &session), expected);
    }
    let items = first.engine.open(&session).unwrap().items;
    assert_eq!(first.sink.replay(&session).0, items);
    assert_eq!(first.state(&session), RunState::Idle);
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(second.engine.open(&session).unwrap().items, items);
    assert_eq!(notes(&second, &session), expected);
}

// Trials

fn draft(name: &str, role: &str, instructions: &str, model: Option<&str>) -> TrialDraft {
    TrialDraft {
        name: name.into(),
        role: role.into(),
        instructions: instructions.into(),
        model: model.map(Into::into),
        codex: None,
        agent: None,
    }
}

fn trial_states(sink: &Collector, trial: &SessionId) -> Vec<RunState> {
    let mut states = Vec::new();
    for update in lock(&sink.updates).iter() {
        if let ViewUpdate::Trial { bot } = update
            && &bot.conversation == trial
            && states.last() != Some(&bot.state)
        {
            states.push(bot.state);
        }
    }
    states
}

impl Rig {
    pub(super) async fn wait_for_trial(&self, trial: &SessionId, state: RunState) {
        for _ in 0..400 {
            if trial_states(&self.sink, trial).last() == Some(&state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "the trial never became {state:?}; it went through {:?}",
            trial_states(&self.sink, trial)
        );
    }

    fn bots_updates(&self) -> usize {
        lock(&self.sink.updates)
            .iter()
            .filter(|update| matches!(update, ViewUpdate::Bots { .. }))
            .count()
    }
}

#[tokio::test]
async fn a_trial_opens_idle_and_empty() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    let backend = rig.engine.backends().unwrap().remove(0).id;

    let opened = rig
        .engine
        .trial_open(&backend, "", Some(" test-model ".into()))
        .unwrap();

    assert_eq!(opened.bot.conversation, opened.thread.session);
    assert_eq!(opened.bot.state, RunState::Idle);
    assert!(!opened.bot.stopping);
    assert_eq!(opened.bot.model.as_deref(), Some("test-model"));
    assert_eq!(opened.bot.backend, backend);
    assert!(opened.thread.items.is_empty());
    assert_eq!(opened.thread.last_seq, 0);
    assert_eq!(rig.engine.bots().unwrap().len(), 1);

    let refused = rig
        .engine
        .trial_open(&backend, "", Some("  ".into()))
        .unwrap_err();
    assert_eq!(refused.to_string(), "Choose a model for the bot.");
    assert!(matches!(
        rig.engine.trial_open(&BackendId::new("nope"), "", None),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_trial_turn_sends_the_draft_identity_and_model() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot(&server).await;
    rig.note_off();
    let backend = rig.engine.backends().unwrap().remove(0).id;
    let trial = rig
        .engine
        .trial_open(&backend, "", Some("test-model".into()))
        .unwrap()
        .bot
        .conversation;
    let bots_before = rig.bots_updates();

    server.enqueue(reply("Bonjour", 1, 1));
    rig.engine
        .trial_send(
            &trial,
            draft(
                "Fern",
                "Greets people",
                "Answer in French.",
                Some("other-model"),
            ),
            "Hello",
        )
        .await
        .unwrap();
    rig.wait_for_trial(&trial, RunState::Done).await;

    let body: serde_json::Value =
        serde_json::from_str(&server.requests().last().unwrap().body).unwrap();
    assert_eq!(body["model"], "other-model");
    assert_eq!(
        body["messages"],
        serde_json::json!([
            {
                "role": "system",
                "content": "Your name is Fern. Your role: Greets people.\n\nAnswer in French."
            },
            { "role": "user", "content": "Hello" },
        ])
    );
    assert_eq!(
        trial_states(&rig.sink, &trial),
        [RunState::Thinking, RunState::Done]
    );
    assert_eq!(
        rig.bots_updates(),
        bots_before,
        "a trial never touches the bot list"
    );
    let last = lock(&rig.sink.updates)
        .iter()
        .rev()
        .find_map(|update| match update {
            ViewUpdate::Trial { bot } => Some((**bot).clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (last.name.as_str(), last.role.as_str(), last.look.as_str()),
        ("Fern", "Greets people", "Fern")
    );
    assert_eq!(rig.texts(&trial), ["You: Hello", "Bot: Bonjour", "usage"]);
    // The bot the trial was opened beside is untouched.
    assert_eq!(rig.engine.identity(&rig.bot_of(&bot)).unwrap().sent, None);
}

#[tokio::test]
async fn editing_the_draft_between_trial_sends_changes_the_next_turn_and_is_noted() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    rig.note_off();
    let backend = rig.engine.backends().unwrap().remove(0).id;
    let trial = rig
        .engine
        .trial_open(&backend, "", Some("test-model".into()))
        .unwrap()
        .bot
        .conversation;

    server.enqueue(reply("One", 1, 1));
    rig.engine
        .trial_send(&trial, draft("Fern", "Reviews code", "", None), "First")
        .await
        .unwrap();
    rig.wait_for_trial(&trial, RunState::Done).await;
    server.enqueue(reply("Two", 1, 1));
    rig.engine
        .trial_send(&trial, draft("Fern", "", "Be brief.", None), "Second")
        .await
        .unwrap();
    for _ in 0..400 {
        if server.requests().len() == 2 && rig.texts(&trial).len() == 8 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let bodies: Vec<serde_json::Value> = server
        .requests()
        .iter()
        .map(|recorded| serde_json::from_str(&recorded.body).unwrap())
        .collect();
    assert_eq!(
        bodies[0]["messages"][0]["content"],
        "Your name is Fern. Your role: Reviews code."
    );
    assert_eq!(bodies[1]["model"], "test-model");
    assert_eq!(
        bodies[1]["messages"],
        serde_json::json!([
            { "role": "system", "content": "Your name is Fern.\n\nBe brief." },
            { "role": "user", "content": "First" },
            { "role": "assistant", "content": "One" },
            { "role": "user", "content": "Second" },
        ])
    );
    // The first send writes no note; the change shows just before the message it applies to.
    assert_eq!(
        rig.texts(&trial),
        [
            "You: First",
            "Bot: One",
            "usage",
            "Quiet note: Role removed. Instructions changed.",
            "You: Second",
            "Bot: Two",
            "usage",
        ]
    );
}

#[tokio::test]
async fn a_trial_is_never_listed_even_while_it_waits_on_a_request() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let bot = rig.stub_bot(stub.clone());
    let trial = rig
        .engine
        .trial_open(&BackendId::new("stub"), "", None)
        .unwrap()
        .bot
        .conversation;

    rig.engine
        .trial_send(&trial, draft("Fern", "", "", None), "Push it")
        .await
        .unwrap();
    feeds[0]
        .send(at(0, ask("req-t", RequestKind::Approval, "wants to push.")))
        .unwrap();
    rig.wait_for_trial(&trial, RunState::Waiting).await;

    let bots = rig.engine.bots().unwrap();
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].conversation, bot);
    assert!(rig.engine.pending().is_empty());
    assert!(
        rig.sink
            .last_pending()
            .is_none_or(|pending| pending.is_empty())
    );
    // The trial's own thread still shows the request, and it can be answered.
    assert_eq!(
        rig.engine.open(&trial).unwrap().request.unwrap().id,
        RequestId::new("req-t")
    );
    rig.engine
        .answer(&trial, &RequestId::new("req-t"), Answer::Deny)
        .await
        .unwrap();
    assert_eq!(
        *lock(&stub.answers),
        [(RequestId::new("req-t"), Answer::Deny)]
    );
}

#[tokio::test]
async fn a_trial_send_is_refused_for_a_bot_and_for_a_bad_draft() {
    let (stub, _feeds) = stub(0);
    let rig = rig();
    let bot = rig.stub_bot(stub);
    let refused = rig
        .engine
        .trial_send(&bot, draft("Reed", "", "", None), "Hi")
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "This conversation isn't a trial.");
    assert!(matches!(
        rig.engine.trial_close(&bot).await,
        Err(EngineError::Invalid(_))
    ));
    assert!(rig.engine.inner.store.session(&bot).unwrap().is_some());

    let trial = rig
        .engine
        .trial_open(&BackendId::new("stub"), "", None)
        .unwrap()
        .bot
        .conversation;
    let refused = rig
        .engine
        .trial_send(&trial, draft(" ", "", "", None), "Hi")
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "Give the bot a name.");
    let refused = rig
        .engine
        .trial_send(&trial, draft("Fern", &"a".repeat(81), "", None), "Hi")
        .await
        .unwrap_err();
    assert!(matches!(refused, EngineError::Invalid(_)));
    assert!(rig.texts(&trial).is_empty());
}

#[tokio::test]
async fn closing_a_trial_stops_its_turn_and_removes_it() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let trial = {
        let backend = rig.stub_backend(stub.clone(), "stub");
        rig.engine
            .trial_open(&backend, "", None)
            .unwrap()
            .bot
            .conversation
    };
    rig.engine
        .trial_send(&trial, draft("Fern", "", "", None), "Go")
        .await
        .unwrap();
    feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&trial, "Bot: Working").await;

    rig.engine.trial_close(&trial).await.unwrap();

    assert_eq!(*lock(&stub.stops), [TurnId::new("run-1")]);
    assert_eq!(rig.engine.inner.store.session(&trial).unwrap(), None);
    assert!(
        rig.engine
            .inner
            .store
            .events_after(&trial, 0, 10)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        rig.engine.open(&trial),
        Err(EngineError::NotFound(_))
    ));
    // Late events from the stopped turn go nowhere, and closing again is fine.
    feeds[0].send(at(1, text(" more"))).unwrap();
    rig.engine.trial_close(&trial).await.unwrap();
    assert_eq!(rig.engine.inner.store.session(&trial).unwrap(), None);
}

#[tokio::test]
async fn trials_left_from_an_earlier_run_are_removed_at_start() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let bot = first.chat_bot(&server).await;
    let backend = first.engine.backends().unwrap().remove(0).id;
    let trial = first
        .engine
        .trial_open(&backend, "", Some("test-model".into()))
        .unwrap()
        .bot
        .conversation;
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(second.engine.inner.store.session(&trial).unwrap(), None);
    assert!(second.engine.inner.store.trials().unwrap().is_empty());
    assert_eq!(second.engine.bots().unwrap()[0].conversation, bot);
}

#[tokio::test]
async fn usage_from_a_closed_trial_still_counts_in_the_spend() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let backend = rig.stub_backend(stub, "stub");
    let trial = rig
        .engine
        .trial_open(&backend, "", None)
        .unwrap()
        .bot
        .conversation;
    rig.engine
        .trial_send(&trial, draft("Fern", "", "", None), "Go")
        .await
        .unwrap();
    feeds[0].send(at(0, text("Hi"))).unwrap();
    feeds[0]
        .send(at(1, BackendEvent::Usage(tokens(500_000, 500_000))))
        .unwrap();
    feeds[0].send(at(2, done())).unwrap();
    rig.wait_for_trial(&trial, RunState::Done).await;

    rig.engine.trial_close(&trial).await.unwrap();
    assert_eq!(rig.engine.spend_since(0).unwrap().unknown_turns, 1);

    // A price set afterwards costs the closed trial's turn too.
    rig.engine
        .set_price(
            HERMES_PRICE_KEY,
            price(1_000_000, 1_000_000, Billing::Metered),
        )
        .unwrap();
    let spend = rig.engine.spend_since(0).unwrap();
    assert_eq!((spend.known, spend.unknown_turns), (Micros(1_000_000), 0));
}

#[tokio::test]
async fn deleting_a_bot_mid_turn_stops_its_run_on_the_server() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.hermes_bot_with_instructions(&server).await;
    let session = bot.conversation.clone();
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        tool_started(RUN, 0),
        Step::Wait(Duration::from_secs(30)),
    ]));
    rig.engine.send(&session, "Clear the disk").await.unwrap();
    rig.wait_for_text(&session, "tools: 1").await;

    server.enqueue(Reply::json(200, r#"{"status":"stopping"}"#));
    rig.engine.delete_bot(&bot.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let stop = format!("/v1/runs/{RUN}/stop");
    assert!(
        server
            .requests()
            .iter()
            .any(|r| r.method == "POST" && r.path.ends_with(&stop)),
        "the run was never stopped: {:?}",
        server
            .requests()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>()
    );
}

fn session_list() -> Reply {
    Reply::json(
        200,
        json!({ "object": "list", "data": [], "has_more": false }).to_string(),
    )
}

/// An approval shown before a Hermes bot is given its own key can still be answered.
#[tokio::test]
async fn changing_a_hermes_bot_s_key_keeps_its_open_approval_answerable() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::Hermes,
            label: "Home".into(),
            base_url: server.url(),
            key: Some(Secret::new("hk-server")),
            agent: String::new(),
        })
        .await
        .unwrap()
        .id;
    server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
    server.enqueue(session_list());
    rig.engine
        .hermes_add_bot(&backend, "researcher", None)
        .await
        .unwrap();
    let session = rig
        .engine
        .hermes_new(&backend, "researcher")
        .unwrap()
        .row
        .conversation;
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
        Step::Wait(Duration::from_secs(30)),
    ]));
    rig.engine.send(&session, "Clean the build").await.unwrap();
    for _ in 0..400 {
        if !rig.engine.pending().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(rig.engine.pending().len(), 1);

    // The person gives the Hermes bot its own key while the approval waits.
    server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
    server.enqueue(session_list());
    rig.engine
        .hermes_add_bot(&backend, "researcher", Some(Secret::new("hk-own")))
        .await
        .unwrap();

    server.enqueue(Reply::json(200, r#"{"status":"resolved"}"#));
    let answered = rig
        .engine
        .answer(&session, &RequestId::new("prm_1"), Answer::Deny)
        .await;
    assert!(answered.is_ok(), "the answer was refused: {answered:?}");
}

/// Usage recorded before a restart keeps its cost after a turn in the same conversation.
#[tokio::test]
async fn chat_usage_from_before_a_restart_is_kept_after_the_next_turn() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    let price = Price {
        input: Micros(1_000_000),
        output: Micros(1_000_000),
        cached_input: None,
        billing: Billing::Metered,
        source: "user".into(),
    };
    first.engine.set_price("test-model", price).unwrap();
    first.chat(&server, &session, "Hi", "Hello").await;
    let before = first.engine.usage(&session).unwrap();
    assert_eq!(before.len(), 1);
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    second.chat(&server, &session, "Again", "Hello again").await;
    let after = second.engine.usage(&session).unwrap();
    assert_eq!(after.len(), 2);
    assert!(after.contains(&before[0]), "{after:?}");
}
