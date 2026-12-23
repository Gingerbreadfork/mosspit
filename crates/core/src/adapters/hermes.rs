//! Adapter for Hermes Agent's API server, using its runs API and their event streams.

use std::collections::hash_map::RandomState;
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::{Event, EventStreamError, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::header::AUTHORIZATION;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::http::{
    MAX_REPLY_BYTES, Unread, capped, lock, open_stream, read_body, redact, reply_too_large, send,
};
use super::openai::content_json;
use crate::backend::{
    Answer, ApprovalSupport, Backend, BackendError, Capabilities, EventStream, Message, Probe,
    RemoteSession, ReplaySupport, Role, Secret, SessionSupport, StopOutcome, StopSupport,
    ToolSupport, Turn, TurnRequest, UsageSupport, with_said,
};
use crate::event::{BackendEvent, EndReason, Envelope, RequestKind, RequestOutcome, Usage};
use crate::ids::{RequestId, SessionId, ToolCallId, TurnId};

/// The largest run the server takes.
pub const MAX_BODY_BYTES: usize = 10_000_000;
const TOO_LARGE: &str = "This message is too large for Hermes, which takes up to 10 MB at a time. Remove an attachment and try again.";

#[derive(Clone, Debug)]
pub struct HermesConfig {
    /// The server's root, such as "http://192.168.1.20:8642". A trailing "/v1" is removed.
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub connect_timeout: Duration,
    /// How long a call that is not a stream may take, from sending it to its last byte.
    pub call_timeout: Duration,
    /// How long an event stream may deliver nothing, its start included. The server sends
    /// keep-alives while a run is quiet, so real silence means it is gone.
    pub idle_timeout: Duration,
    /// The Hermes bot every call goes to, or `None` for the server's default agent.
    pub handle: Option<String>,
}

#[derive(Debug)]
pub struct HermesBackend {
    base_url: reqwest::Url,
    /// The path every call goes under: empty for the default agent, `p/<handle>` for a bot.
    prefix: Vec<String>,
    api_key: Option<Secret>,
    client: reqwest::Client,
    capabilities: Capabilities,
    turns: Arc<Mutex<Turns>>,
    call_timeout: Duration,
    idle_timeout: Duration,
    /// Whether the server takes messages during a run, once it has said.
    steer: Mutex<Option<bool>>,
}

/// Abandoned turns are never told they ended, so the cap keeps them from piling up.
const MAX_TURNS: usize = 64;

/// What each unfinished turn needs across all of its streams, including resumed ones.
#[derive(Debug, Default)]
struct Turns {
    states: HashMap<TurnId, TurnState>,
    /// How many turns have been added, which orders them by age.
    added: u64,
}

#[derive(Debug, Default)]
struct TurnState {
    added: u64,
    /// Approvals and questions still waiting on an answer, oldest first.
    requests: Vec<OpenRequest>,
    /// Whether a `message.delta` arrived on any of the turn's streams.
    text_seen: bool,
    /// Tool calls started and not yet finished, oldest first, as (tool name, id).
    open_tools: Vec<(String, ToolCallId)>,
    /// Whether the run took a message while it ran, so its end must say what became of it.
    steered: bool,
}

impl Turns {
    /// The turn's state, added when missing. Adding one past the cap evicts the oldest turn.
    fn state(&mut self, id: &TurnId) -> &mut TurnState {
        if !self.states.contains_key(id) {
            if self.states.len() >= MAX_TURNS {
                let oldest = self
                    .states
                    .iter()
                    .min_by_key(|(_, state)| state.added)
                    .map(|(oldest, _)| oldest.clone());
                if let Some(oldest) = oldest {
                    self.states.remove(&oldest);
                }
            }
            self.added += 1;
        }
        let added = self.added;
        self.states.entry(id.clone()).or_insert_with(|| TurnState {
            added,
            ..TurnState::default()
        })
    }
}

#[derive(Clone, Debug)]
struct OpenRequest {
    id: RequestId,
    kind: RequestKind,
    /// The id the server gave the request, sent back with the answer.
    server_id: Option<String>,
    execution_generation: Option<u64>,
    choices: Vec<String>,
    /// What this client answered. The server settles a request without saying how.
    answered: Option<RequestOutcome>,
}

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

impl HermesBackend {
    /// Records what this client answered to a request that is still open.
    fn note_answer(&self, turn: &TurnId, request: &RequestId, outcome: Option<RequestOutcome>) {
        let mut turns = lock(&self.turns);
        let open = turns
            .states
            .get_mut(turn)
            .and_then(|state| state.requests.iter_mut().find(|open| open.id == *request));
        if let Some(open) = open {
            open.answered = outcome;
        }
    }

    pub fn new(config: HermesConfig) -> Result<Self, BackendError> {
        let trimmed = config.base_url.trim_end_matches('/');
        let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
        let base_url = reqwest::Url::parse(root).map_err(|_| {
            BackendError::InvalidRequest("The address isn't a valid URL.".to_owned())
        })?;
        if base_url.cannot_be_a_base() {
            return Err(BackendError::InvalidRequest(
                "The address isn't a valid URL.".to_owned(),
            ));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .build()
            .map_err(|_| {
                BackendError::InvalidRequest("The connection couldn't be set up.".to_owned())
            })?;
        let prefix = match config.handle.as_deref().map(str::trim) {
            Some(handle) if !handle.is_empty() => vec!["p".to_owned(), handle.to_owned()],
            _ => Vec::new(),
        };
        Ok(Self {
            base_url,
            prefix,
            api_key: config.api_key,
            client,
            capabilities: Capabilities {
                tools: ToolSupport::OnServer,
                approvals: ApprovalSupport::WhileAttached,
                stop: StopSupport::Endpoint,
                replay: ReplaySupport::BySequence,
                sessions: SessionSupport::Server,
                usage: UsageSupport::Tokens,
            },
            turns: Arc::new(Mutex::new(Turns::default())),
            call_timeout: config.call_timeout,
            idle_timeout: config.idle_timeout,
            steer: Mutex::new(None),
        })
    }

    /// The URL of a path under the agent's root. Each segment is percent-encoded.
    fn url(&self, segments: &[&str]) -> reqwest::Url {
        let mut url = self.base_url.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(&self.prefix).extend(segments);
        }
        url
    }

    /// A call that is not a stream, with the key when there is one.
    fn request(&self, method: reqwest::Method, segments: &[&str]) -> reqwest::RequestBuilder {
        self.keyed(self.client.request(method, self.url(segments)))
            .timeout(self.call_timeout)
    }

    /// A call that needs no key.
    fn unkeyed_get(&self, segments: &[&str]) -> reqwest::RequestBuilder {
        self.client
            .get(self.url(segments))
            .timeout(self.call_timeout)
    }

    fn keyed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) => builder.header(AUTHORIZATION, format!("Bearer {}", key.expose())),
            None => builder,
        }
    }

    async fn send(
        &self,
        builder: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, BackendError> {
        send(builder, self.api_key.as_ref()).await
    }

    /// Opens a run's event stream, after the given sequence number when there is one.
    async fn open_events(
        &self,
        turn: &TurnId,
        after: Option<u64>,
        new_run: bool,
    ) -> Result<EventStream, BackendError> {
        let url = self.url(&["v1", "runs", turn.as_str(), "events"]);
        let mut builder = self.keyed(self.client.get(url));
        if let Some(after) = after {
            builder = builder.header("Last-Event-ID", after.to_string());
        }
        let response = open_stream(builder, self.api_key.as_ref(), self.idle_timeout).await?;

        let mut pending = VecDeque::new();
        if new_run {
            pending.push_back(Ok(Envelope::new(BackendEvent::TurnStarted)));
        }
        lock(&self.turns).state(turn);
        let last_byte = Arc::new(Mutex::new(Instant::now()));
        let seen = last_byte.clone();
        let unread = Arc::new(Unread::default());
        let bytes = response
            .bytes_stream()
            .inspect(move |_| *lock(&seen) = Instant::now());
        let state = RunStream {
            sse: Some(Box::pin(capped(bytes, unread.clone()).eventsource())),
            unread,
            last_byte,
            idle_timeout: self.idle_timeout,
            turns: self.turns.clone(),
            turn: turn.clone(),
            api_key: self.api_key.clone(),
            pending,
        };
        let events = futures_util::stream::unfold(state, |mut state| async move {
            let item = state.next_item().await?;
            Some((item, state))
        });
        Ok(Box::pin(events))
    }
}

#[async_trait]
impl Backend for HermesBackend {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn probe(&self) -> Result<Probe, BackendError> {
        // The health check needs no key, so the model list is what proves the key works.
        let health = self.unkeyed_get(&["health"]);
        let health = read_json(self.send(health).await?, "the health check").await?;
        let version = health
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_owned);

        let models = self
            .send(self.request(reqwest::Method::GET, &["v1", "models"]))
            .await?;
        let models = read_json(models, "the model list").await?;
        let models = data_array(&models, "the model list")?
            .iter()
            .filter_map(|model| model.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        Ok(Probe { models, version })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        let body = run_body(&request)?;
        if body.len() > MAX_BODY_BYTES {
            return Err(BackendError::InvalidRequest(TOO_LARGE.to_owned()));
        }
        let response = self
            .send(
                self.request(reqwest::Method::POST, &["v1", "runs"])
                    .header("Idempotency-Key", idempotency_key())
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body),
            )
            .await?;
        let created = read_json(response, "the new run").await?;
        let run_id = created
            .get("run_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| BackendError::Protocol("the new run has no `run_id`".to_owned()))?;

        let id = TurnId::new(run_id);
        // Without a session id the server uses the run id as the session id.
        let session = request.session.unwrap_or_else(|| SessionId::new(run_id));
        // The run exists from here on, so it is handed back even when its events can't be
        // read. A lost connection can be resumed; any other failure ends the turn.
        let events = match self.open_events(&id, None, true).await {
            Ok(events) => events,
            Err(error) => {
                let error = match error {
                    BackendError::Unreachable(_)
                    | BackendError::TimedOut
                    | BackendError::Dropped => {
                        lock(&self.turns).state(&id);
                        BackendError::Dropped
                    }
                    error => error,
                };
                let failed: [Result<Envelope, BackendError>; 2] =
                    [Ok(Envelope::new(BackendEvent::TurnStarted)), Err(error)];
                Box::pin(futures_util::stream::iter(failed))
            }
        };
        Ok(Turn {
            id,
            session: Some(session),
            events,
        })
    }

    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        let request = self.request(
            reqwest::Method::POST,
            &["v1", "runs", turn.as_str(), "stop"],
        );
        match self.send(request).await {
            Ok(_) => Ok(StopOutcome::Requested),
            Err(BackendError::Status {
                code: 404 | 409, ..
            }) => {
                lock(&self.turns).states.remove(turn);
                Err(BackendError::UnknownTurn)
            }
            Err(e) => Err(e),
        }
    }

    async fn answer(
        &self,
        turn: &TurnId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), BackendError> {
        let open = lock(&self.turns)
            .states
            .get(turn)
            .ok_or(BackendError::UnknownTurn)?
            .requests
            .iter()
            .find(|open| open.id == *request)
            .cloned()
            .ok_or_else(|| {
                BackendError::InvalidRequest("That request is no longer open.".to_owned())
            })?;
        let offered = |value: &str| open.choices.iter().any(|choice| choice == value);
        let (route, field, value, outcome) = match (open.kind, answer) {
            (RequestKind::Approval, Answer::AllowOnce) => (
                "approval",
                "choice",
                "once".to_owned(),
                RequestOutcome::Allowed,
            ),
            (RequestKind::Approval, Answer::AllowAlways) => (
                "approval",
                "choice",
                "always".to_owned(),
                RequestOutcome::Allowed,
            ),
            (RequestKind::Approval, Answer::Deny) => (
                "approval",
                "choice",
                "deny".to_owned(),
                RequestOutcome::Denied,
            ),
            (RequestKind::Approval, Answer::Text { value }) if offered(&value) => {
                let outcome = match value.as_str() {
                    "deny" => RequestOutcome::Denied,
                    _ => RequestOutcome::Allowed,
                };
                ("approval", "choice", value, outcome)
            }
            (RequestKind::Approval, Answer::Text { .. }) => {
                return Err(BackendError::InvalidRequest(
                    "That answer isn't one of the request's choices.".to_owned(),
                ));
            }
            (RequestKind::Question, Answer::Text { value }) => {
                ("clarify", "answer", value, RequestOutcome::Answered)
            }
            // An empty answer is how the server is told a question was skipped.
            (RequestKind::Question, Answer::Deny) => {
                ("clarify", "answer", String::new(), RequestOutcome::Denied)
            }
            (RequestKind::Question, _) => {
                return Err(BackendError::InvalidRequest(
                    "A question takes a written answer.".to_owned(),
                ));
            }
        };

        let mut body = Map::new();
        if let Some(server_id) = open.server_id {
            body.insert("request_id".to_owned(), json!(server_id));
        }
        if let Some(generation) = open.execution_generation {
            body.insert("execution_generation".to_owned(), json!(generation));
        }
        body.insert(field.to_owned(), json!(value));

        // The settling event can arrive before this call returns, so the answer is noted first.
        self.note_answer(turn, request, Some(outcome));
        let sent = self
            .send(
                self.request(reqwest::Method::POST, &["v1", "runs", turn.as_str(), route])
                    .json(&body),
            )
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(error) => {
                self.note_answer(turn, request, None);
                return Err(error);
            }
        };
        // Someone else answered first, so this answer is not the outcome.
        let reply: Value = read_body(response, MAX_REPLY_BYTES)
            .await
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok())
            .unwrap_or(Value::Null);
        if reply.get("status").and_then(Value::as_str) == Some("already_resolved") {
            self.note_answer(turn, request, None);
        }
        Ok(())
    }

    async fn can_steer(&self) -> bool {
        if let Some(known) = *lock(&self.steer) {
            return known;
        }
        let request = self.request(reqwest::Method::GET, &["v1", "capabilities"]);
        let known = match self.send(request).await {
            Ok(response) => read_json(response, "the capability list")
                .await
                .ok()
                .map(|body| body.pointer("/features/run_steer") == Some(&Value::Bool(true))),
            // A server from before the capability list has no way to steer a run.
            Err(BackendError::Status { code: 404, .. }) => Some(false),
            Err(_) => None,
        };
        if known.is_some() {
            *lock(&self.steer) = known;
        }
        known.unwrap_or(false)
    }

    async fn steer(&self, turn: &TurnId, text: &str) -> Result<(), BackendError> {
        let request = self
            .request(
                reqwest::Method::POST,
                &["v1", "runs", turn.as_str(), "steer"],
            )
            .json(&json!({ "input": text }));
        let response = match self.send(request).await {
            Ok(response) => response,
            // The run has ended or is ending, so it takes nothing more.
            Err(BackendError::Status {
                code: 404 | 409, ..
            }) => return Err(BackendError::UnknownTurn),
            Err(error) => return Err(error),
        };
        let reply = read_json(response, "the steer reply").await?;
        if reply.get("accepted").and_then(Value::as_bool) == Some(false) {
            return Err(BackendError::UnknownTurn);
        }
        if let Some(state) = lock(&self.turns).states.get_mut(turn) {
            state.steered = true;
        }
        Ok(())
    }

    async fn resume(&self, turn: &TurnId, after: Option<u64>) -> Result<EventStream, BackendError> {
        match self.open_events(turn, after, false).await {
            // A restarted server forgets its runs.
            Err(BackendError::Status { code: 404, .. }) => {
                lock(&self.turns).states.remove(turn);
                Err(BackendError::UnknownTurn)
            }
            other => other,
        }
    }

    async fn sessions(&self) -> Result<Vec<RemoteSession>, BackendError> {
        let response = self
            .send(self.request(reqwest::Method::GET, &["api", "sessions"]))
            .await?;
        let list = read_json(response, "the session list").await?;
        let sessions = data_array(&list, "the session list")?
            .iter()
            .filter_map(|session| {
                let id = session.get("id").and_then(Value::as_str)?;
                Some(RemoteSession {
                    id: SessionId::new(id),
                    title: non_empty(session.get("title")),
                    model: non_empty(session.get("model")),
                })
            })
            .collect();
        Ok(sessions)
    }

    async fn sent_texts(&self, session: &SessionId) -> Result<Vec<String>, BackendError> {
        let events = self.transcript(session.as_str()).await?;
        Ok(events
            .into_iter()
            .flat_map(|read| match read.event {
                BackendEvent::UserMessage { text, .. } => vec![text],
                BackendEvent::Interjected { texts, .. } => texts,
                _ => Vec::new(),
            })
            .collect())
    }

    async fn history(&self, session: &SessionId) -> Result<Vec<Message>, BackendError> {
        let response = self
            .send(self.request(
                reqwest::Method::GET,
                &["api", "sessions", session.as_str(), "messages"],
            ))
            .await?;
        let list = read_json(response, "the message list").await?;
        let messages = data_array(&list, "the message list")?
            .iter()
            .filter_map(|message| {
                let role = match message.get("role").and_then(Value::as_str)? {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    _ => return None,
                };
                let content = message_text(message.get("content")?);
                (!content.is_empty()).then(|| Message::new(role, content))
            })
            .collect();
        Ok(messages)
    }
}

/// The body of the request that starts a run.
fn run_body(request: &TurnRequest) -> Result<Vec<u8>, BackendError> {
    let mut body = Map::new();
    let input = if request.images.is_empty() {
        json!(request.text)
    } else {
        json!([{ "role": "user", "content": content_json(&request.text, &request.images) }])
    };
    body.insert("input".to_owned(), input);
    if let Some(session) = &request.session {
        body.insert("session_id".to_owned(), json!(session));
    }
    // Hermes adds these to its own system prompt for this run only, so they go on every run.
    if let Some(instructions) = &request.instructions {
        body.insert("instructions".to_owned(), json!(instructions));
    }
    serde_json::to_vec(&body)
        .map_err(|error| BackendError::Protocol(format!("the run couldn't be written: {error}")))
}

/// Whether a run started with `request` would be too large for Hermes to take.
pub fn too_large(request: &TurnRequest) -> bool {
    run_body(request).is_ok_and(|body| body.len() > MAX_BODY_BYTES)
}

/// One session the server lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    /// Where it was started, such as `cli`, `telegram` or `api_server`.
    pub source: String,
    pub title: Option<String>,
    /// The start of its first message.
    pub preview: Option<String>,
    pub message_count: u64,
    pub started_at_ms: i64,
    pub last_active_ms: i64,
    /// The session it was copied from, when it is a copy.
    pub parent: Option<String>,
}

/// One page of the server's sessions, the most recently active first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPage {
    pub sessions: Vec<SessionSummary>,
    pub has_more: bool,
}

/// An event read back from a stored transcript, with the time of the message it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptEvent {
    pub at_ms: i64,
    pub event: BackendEvent,
}

/// The most sessions the server lists at once.
pub const SESSION_PAGE: u32 = 200;
/// The most transcript rows the server gives at once.
const MESSAGE_PAGE: u32 = 500;
/// The most pages of one transcript that are read.
pub(super) const MAX_TRANSCRIPT_PAGES: usize = 200;
/// How much of a tool's result a conversation from elsewhere shows.
const TOOL_OUTPUT_LENGTH: usize = 8000;
const OUT_OF_BAND: &str = "[OUT-OF-BAND USER MESSAGE";
const OUT_OF_BAND_END: &str = "[/OUT-OF-BAND USER MESSAGE]";

impl HermesBackend {
    /// A GET of a path under the agent's root with a query.
    fn get_with(&self, segments: &[&str], query: &[(&str, String)]) -> reqwest::RequestBuilder {
        let mut url = self.url(segments);
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(name, value)| (*name, value.as_str())));
        self.keyed(self.client.get(url)).timeout(self.call_timeout)
    }

    /// One page of the sessions the server keeps. Hidden and archived ones are left out.
    pub async fn list_sessions(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<SessionPage, BackendError> {
        let query = [("limit", limit.to_string()), ("offset", offset.to_string())];
        let response = self
            .send(self.get_with(&["api", "sessions"], &query))
            .await?;
        let list = read_json(response, "the session list").await?;
        let sessions = data_array(&list, "the session list")?
            .iter()
            .filter_map(session_summary)
            .collect();
        let has_more = list.get("has_more").and_then(Value::as_bool) == Some(true);
        Ok(SessionPage { sessions, has_more })
    }

    /// A session's whole transcript as the events a conversation is drawn from.
    pub async fn transcript(&self, session: &str) -> Result<Vec<TranscriptEvent>, BackendError> {
        let mut rows = Vec::new();
        // Every page together is held to the size of one reply.
        let mut left = MAX_REPLY_BYTES;
        for pages in 0.. {
            if pages == MAX_TRANSCRIPT_PAGES {
                return Err(reply_too_large());
            }
            let query = [
                ("order", "oldest".to_owned()),
                ("limit", MESSAGE_PAGE.to_string()),
                ("offset", rows.len().to_string()),
            ];
            let segments = ["api", "sessions", session, "messages"];
            let response = self.send(self.get_with(&segments, &query)).await?;
            let body = read_body(response, left).await?;
            left -= body.len();
            let list = parse_json(&body, "the message list")?;
            let page = data_array(&list, "the message list")?;
            rows.extend(page.iter().cloned());
            if page.len() < MESSAGE_PAGE as usize {
                break;
            }
        }
        Ok(transcript_events(&rows))
    }

    /// Copies a session with its whole transcript and returns the copy, which this client owns.
    pub async fn fork(&self, session: &str) -> Result<SessionSummary, BackendError> {
        let request = self
            .request(reqwest::Method::POST, &["api", "sessions", session, "fork"])
            .json(&json!({}));
        let created = read_json(self.send(request).await?, "the copied session").await?;
        let body = created
            .get("session")
            .filter(|inner| inner.is_object())
            .unwrap_or(&created);
        session_summary(body)
            .ok_or_else(|| BackendError::Protocol("the copied session has no `id`".to_owned()))
    }

    /// Whether the server has the agent this adapter is aimed at. An unknown handle answers 404.
    pub async fn has_agent(&self) -> Result<bool, BackendError> {
        match self.send(self.unkeyed_get(&["health"])).await {
            Ok(_) => Ok(true),
            Err(BackendError::Status { code: 404, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The agent's toolsets in the server's order, with their labels in plain words.
    pub async fn toolsets(&self) -> Result<Vec<Toolset>, BackendError> {
        let response = self
            .send(self.request(reqwest::Method::GET, &["v1", "toolsets"]))
            .await?;
        let list = read_json(response, "the toolset list").await?;
        Ok(data_array(&list, "the toolset list")?
            .iter()
            .filter_map(toolset)
            .collect())
    }

    /// The skills installed for the agent, in the server's order.
    pub async fn skills(&self) -> Result<Vec<Skill>, BackendError> {
        let response = self
            .send(self.request(reqwest::Method::GET, &["v1", "skills"]))
            .await?;
        let list = read_json(response, "the skill list").await?;
        Ok(data_array(&list, "the skill list")?
            .iter()
            .filter_map(|skill| {
                Some(Skill {
                    name: non_empty(skill.get("name"))?,
                    description: non_empty(skill.get("description")).unwrap_or_default(),
                    category: non_empty(skill.get("category")),
                })
            })
            .collect())
    }
}

/// A group of tools the server can give the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toolset {
    pub name: String,
    /// The server's label without the emoji it starts with. The name when nothing is left.
    pub label: String,
    /// Whether the agent has it on the connection Mosspit uses.
    pub enabled: bool,
    pub configured: bool,
    pub tools: Vec<String>,
}

/// A skill the agent can load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub category: Option<String>,
}

fn toolset(entry: &Value) -> Option<Toolset> {
    let name = non_empty(entry.get("name"))?;
    let label = entry
        .get("label")
        .and_then(Value::as_str)
        .map(plain_label)
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| name.clone());
    let flag =
        |key: &str, missing: bool| entry.get(key).and_then(Value::as_bool).unwrap_or(missing);
    let tools = entry
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(Toolset {
        label,
        enabled: flag("enabled", false),
        // Only a server that says so has a toolset that needs setting up.
        configured: flag("configured", true),
        tools,
        name,
    })
}

/// A label with everything before its first letter or digit dropped.
fn plain_label(label: &str) -> String {
    label
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim_end()
        .to_owned()
}

fn session_summary(session: &Value) -> Option<SessionSummary> {
    let id = non_empty(session.get("id"))?;
    let ms = |key: &str| seconds_to_ms(session.get(key));
    Some(SessionSummary {
        id,
        source: non_empty(session.get("source")).unwrap_or_default(),
        title: non_empty(session.get("title")),
        preview: non_empty(session.get("preview")),
        message_count: session
            .get("message_count")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        started_at_ms: ms("started_at"),
        last_active_ms: ms("last_active").max(ms("started_at")),
        parent: non_empty(session.get("parent_session_id")),
    })
}

/// A time the server gives in seconds, as milliseconds. A missing one is zero.
#[allow(clippy::cast_possible_truncation)]
fn seconds_to_ms(value: Option<&Value>) -> i64 {
    value
        .and_then(Value::as_f64)
        .map_or(0, |seconds| (seconds * 1000.0).round() as i64)
}

/// Turns a transcript's rows into events: each message from the person starts a turn, the
/// agent's rows give its reasoning, text and tool calls, and tool rows give the results.
fn transcript_events(rows: &[Value]) -> Vec<TranscriptEvent> {
    let mut out = Vec::new();
    let mut open = false;
    let mut at_ms = 0;
    for row in rows {
        let at = seconds_to_ms(row.get("timestamp"));
        if at > 0 {
            at_ms = at;
        }
        let mut push = |event| out.push(TranscriptEvent { at_ms, event });
        let content = row.get("content").map(message_text).unwrap_or_default();
        match row.get("role").and_then(Value::as_str) {
            Some("user") => match out_of_band(&content) {
                Some(texts) if open => push(BackendEvent::Interjected {
                    texts,
                    cut: None,
                    attachments: Vec::new(),
                }),
                found => {
                    if open {
                        push(BackendEvent::TurnEnded {
                            reason: EndReason::Completed,
                        });
                    }
                    let text = match found {
                        Some(texts) => texts.join("\n\n"),
                        None if content.trim().is_empty() && has_image(row) => {
                            "An image was attached here.".to_owned()
                        }
                        None => content,
                    };
                    push(BackendEvent::UserMessage {
                        text,
                        attachments: Vec::new(),
                        from: None,
                    });
                    push(BackendEvent::TurnStarted);
                    open = true;
                }
            },
            Some("assistant") => {
                let reasoning = non_empty(row.get("reasoning_content"))
                    .or_else(|| non_empty(row.get("reasoning")));
                if let Some(delta) = reasoning {
                    push(BackendEvent::Reasoning { delta });
                }
                if !content.trim().is_empty() {
                    push(BackendEvent::Text { delta: content });
                }
                let calls = row.get("tool_calls").and_then(Value::as_array);
                for call in calls.into_iter().flatten() {
                    let Some(id) =
                        non_empty(call.get("id")).or_else(|| non_empty(call.get("call_id")))
                    else {
                        continue;
                    };
                    let function = call.get("function");
                    let name = non_empty(function.and_then(|f| f.get("name"))).unwrap_or_default();
                    let arguments = function
                        .and_then(|f| f.get("arguments"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    push(BackendEvent::ToolStarted {
                        id: ToolCallId::new(id),
                        name,
                        input: tool_input(arguments),
                    });
                }
            }
            Some("tool") => {
                let Some(id) = non_empty(row.get("tool_call_id")) else {
                    continue;
                };
                let id = ToolCallId::new(id);
                if !content.trim().is_empty() {
                    push(BackendEvent::ToolProgress {
                        id: id.clone(),
                        output: content.chars().take(TOOL_OUTPUT_LENGTH).collect(),
                    });
                }
                let (ok, summary) = tool_result(&content);
                push(BackendEvent::ToolFinished { id, ok, summary });
            }
            _ => {}
        }
    }
    if open {
        out.push(TranscriptEvent {
            at_ms,
            event: BackendEvent::TurnEnded {
                reason: EndReason::Completed,
            },
        });
    }
    out
}

/// The words of each message that joined a running turn, without the wrapping the server
/// adds. None when the text isn't wrapped.
fn out_of_band(text: &str) -> Option<Vec<String>> {
    let mut rest = text.trim();
    if !rest.starts_with(OUT_OF_BAND) {
        return None;
    }
    let mut texts = Vec::new();
    while let Some(start) = rest.find(OUT_OF_BAND) {
        let after = &rest[start + OUT_OF_BAND.len()..];
        let Some(head) = after.find(']') else { break };
        let body = &after[head + 1..];
        let (inner, next) = match body.find(OUT_OF_BAND_END) {
            Some(end) => (&body[..end], &body[end + OUT_OF_BAND_END.len()..]),
            None => (body, ""),
        };
        if !inner.trim().is_empty() {
            texts.push(inner.trim().to_owned());
        }
        rest = next;
    }
    (!texts.is_empty()).then_some(texts)
}

fn has_image(row: &Value) -> bool {
    row.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part.get("type").and_then(Value::as_str) == Some("image_url"))
        })
}

/// A tool call's arguments for one row: its command when it has one, else the arguments.
fn tool_input(arguments: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(arguments).ok();
    let command = parsed.as_ref().and_then(|args| {
        ["command", "path", "query", "url"]
            .iter()
            .find_map(|key| non_empty(args.get(*key)))
    });
    let text = match (command, &parsed) {
        (Some(command), _) => command,
        (None, Some(args)) => args.to_string(),
        (None, None) => arguments.to_owned(),
    };
    clip_line(&text, 200)
}

/// Whether a tool's stored result reads as a success, and a short summary of it.
fn tool_result(content: &str) -> (bool, String) {
    let parsed: Option<Value> = serde_json::from_str(content).ok();
    let failed = parsed.as_ref().is_some_and(|result| {
        result.get("success") == Some(&Value::Bool(false))
            || matches!(result.get("error"), Some(Value::String(e)) if !e.is_empty())
            || result.get("error") == Some(&Value::Bool(true))
    });
    let said = parsed.as_ref().and_then(|result| {
        non_empty(result.get("message")).or_else(|| non_empty(result.get("error")))
    });
    let summary = said.unwrap_or_else(|| {
        content
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .to_owned()
    });
    (!failed, clip_line(&summary, 80))
}

/// Text on one line, cut to `max` characters with "…".
fn clip_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut short: String = line.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

type SseStream =
    Pin<Box<dyn Stream<Item = Result<Event, EventStreamError<reqwest::Error>>> + Send>>;

/// The state behind one run's event stream.
struct RunStream {
    /// The open reply. Set to `None` once the run is over, which closes the connection.
    sse: Option<SseStream>,
    /// When the reply last delivered any bytes, keep-alive comments included.
    last_byte: Arc<Mutex<Instant>>,
    /// Bytes received since the last whole event.
    unread: Arc<Unread>,
    idle_timeout: Duration,
    turns: Arc<Mutex<Turns>>,
    turn: TurnId,
    api_key: Option<Secret>,
    /// Items ready to hand out, since one event can produce several.
    pending: VecDeque<Result<Envelope, BackendError>>,
}

impl RunStream {
    async fn next_item(&mut self) -> Option<Result<Envelope, BackendError>> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Some(item);
            }
            let deadline = *lock(&self.last_byte) + self.idle_timeout;
            let sse = self.sse.as_mut()?;
            let next = tokio::select! {
                biased;
                next = sse.next() => Some(next),
                () = tokio::time::sleep_until(deadline) => None,
            };
            match next {
                // A keep-alive carries no event but moves the deadline, so check before failing.
                None => {
                    if lock(&self.last_byte).elapsed() >= self.idle_timeout {
                        self.fail(BackendError::Stalled);
                    }
                }
                Some(Some(Ok(event))) => {
                    self.unread.event();
                    self.handle(&event);
                }
                Some(None) if self.unread.cut_short() => self.fail(reply_too_large()),
                Some(Some(Err(EventStreamError::Transport(_))) | None) => {
                    self.fail(BackendError::Dropped);
                }
                Some(Some(Err(e))) => {
                    let message = redact(self.api_key.as_ref(), format!("bad event stream: {e}"));
                    self.fail(BackendError::Protocol(message));
                }
            }
        }
    }

    fn handle(&mut self, event: &Event) {
        let data = event.data.trim();
        if data.is_empty() {
            return;
        }
        let payload: Value = match serde_json::from_str(data) {
            Ok(payload) => payload,
            Err(e) => {
                self.fail(BackendError::Protocol(format!(
                    "a run event is not valid JSON: {e}"
                )));
                return;
            }
        };
        let seq = payload
            .get("seq")
            .and_then(Value::as_u64)
            .or_else(|| event.id.trim().parse().ok());
        let name = payload.get("event").and_then(Value::as_str).unwrap_or("");

        match name {
            "message.delta" => {
                if let Some(delta) = non_empty(payload.get("delta")) {
                    self.with_state(|state| state.text_seen = true);
                    self.emit(seq, BackendEvent::Text { delta });
                }
            }
            "message.interim" => {
                let streamed = payload
                    .get("already_streamed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(delta) = non_empty(payload.get("text")).filter(|_| !streamed) {
                    self.emit(seq, BackendEvent::Text { delta });
                }
            }
            "reasoning.available" => {
                if let Some(delta) = non_empty(payload.get("text")) {
                    self.emit(seq, BackendEvent::Reasoning { delta });
                }
            }
            "tool.started" => self.tool_started(seq, &payload),
            "tool.completed" => self.tool_completed(seq, &payload),
            "approval.request" => self.request_opened(seq, &payload, RequestKind::Approval),
            "clarify.request" => self.request_opened(seq, &payload, RequestKind::Question),
            "approval.settled" | "clarify.settled" => self.request_settled(seq, &payload),
            "approval.responded" => self.approval_responded(seq, &payload),
            "replay.truncated" => self.emit(seq, BackendEvent::Gap),
            "run.steered" => self.with_state(|state| state.steered = true),
            "run.completed" => {
                self.settle(seq, &payload, true);
                if !self.with_state(|state| state.text_seen)
                    && let Some(delta) = non_empty(payload.get("output"))
                {
                    self.emit(seq, BackendEvent::Text { delta });
                }
                if let Some(usage) = payload.get("usage").filter(|usage| usage.is_object()) {
                    self.emit(seq, BackendEvent::Usage(parse_usage(usage)));
                }
                let interrupted = payload
                    .get("interrupted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let reason = if interrupted {
                    EndReason::Stopped
                } else {
                    EndReason::Completed
                };
                self.emit(seq, BackendEvent::TurnEnded { reason });
                self.end();
            }
            "run.cancelled" => {
                self.settle(seq, &payload, false);
                self.emit(
                    seq,
                    BackendEvent::TurnEnded {
                        reason: EndReason::Stopped,
                    },
                );
                self.end();
            }
            "run.failed" | "run.interrupted" => {
                self.settle(seq, &payload, false);
                let lead = if name == "run.failed" {
                    "The backend couldn't finish the run."
                } else {
                    "The backend interrupted the run."
                };
                let said = non_empty(payload.get("error")).unwrap_or_default();
                let message = with_said(lead, &redact(self.api_key.as_ref(), said));
                self.emit(
                    seq,
                    BackendEvent::Error {
                        message,
                        code: None,
                    },
                );
                self.end();
            }
            // Lifecycle events and names added by newer servers carry nothing to show.
            _ => {}
        }
    }

    /// Says what became of the messages a run was given, ahead of its terminal events.
    fn settle(&mut self, seq: Option<u64>, payload: &Value, completed: bool) {
        let unread = non_empty(payload.get("pending_steer"));
        if !self.with_state(|state| state.steered) && unread.is_none() {
            return;
        }
        let output = payload
            .get("output")
            .and_then(Value::as_str)
            .filter(|_| completed)
            .map(str::to_owned);
        self.emit(seq, BackendEvent::Settled { output, unread });
    }

    fn tool_started(&mut self, seq: Option<u64>, payload: &Value) {
        let name = non_empty(payload.get("tool")).unwrap_or_default();
        let id = match non_empty(payload.get("tool_call_id")) {
            Some(id) => ToolCallId::new(id),
            None => ToolCallId::new(format!("{name}-{}", seq.unwrap_or_default())),
        };
        self.with_state(|state| state.open_tools.push((name.clone(), id.clone())));
        let input = non_empty(payload.get("preview")).unwrap_or_default();
        self.emit(seq, BackendEvent::ToolStarted { id, name, input });
    }

    /// Without a `tool_call_id`, a completion finishes the oldest open call of the same tool.
    fn tool_completed(&mut self, seq: Option<u64>, payload: &Value) {
        let call_id = non_empty(payload.get("tool_call_id"));
        let name = non_empty(payload.get("tool")).unwrap_or_default();
        let started = self.with_state(|state| {
            let tools = &mut state.open_tools;
            let position = match &call_id {
                Some(id) => tools.iter().position(|(_, open)| open.as_str() == id),
                None => tools.iter().position(|(open, _)| *open == name),
            };
            position.map(|position| tools.remove(position).1)
        });
        let id = match (started, call_id) {
            (Some(id), _) => id,
            (None, Some(id)) => ToolCallId::new(id),
            (None, None) => return,
        };
        let error = payload
            .get("error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let summary = non_empty(payload.get("preview")).unwrap_or_default();
        self.emit(
            seq,
            BackendEvent::ToolFinished {
                id,
                ok: !error,
                summary,
            },
        );
    }

    fn request_opened(&mut self, seq: Option<u64>, payload: &Value, kind: RequestKind) {
        let server_id =
            non_empty(payload.get("prompt_id")).or_else(|| non_empty(payload.get("request_id")));
        let id = match &server_id {
            Some(id) => RequestId::new(id.as_str()),
            None => RequestId::new(format!("request-{}-{}", self.turn, seq.unwrap_or_default())),
        };
        let choices: Vec<String> = payload
            .get("choices")
            .and_then(Value::as_array)
            .map(|choices| {
                choices
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        // A replay can repeat a request, so the newer copy replaces the older one.
        self.with_state(|state| {
            let answered = state
                .requests
                .iter()
                .find(|known| known.id == id)
                .and_then(|known| known.answered);
            state.requests.retain(|known| known.id != id);
            state.requests.push(OpenRequest {
                id: id.clone(),
                kind,
                server_id,
                execution_generation: payload.get("execution_generation").and_then(Value::as_u64),
                choices: choices.clone(),
                answered,
            });
        });
        // The summary is read after the bot's name, as in "Fern wants to run a command."
        let (summary, command, flagged) = match kind {
            RequestKind::Approval => {
                let reason = non_empty(payload.get("description"));
                let summary = match &reason {
                    Some(reason) => format!(
                        "wants to run a command Hermes flagged: {}",
                        ended(reason.trim())
                    ),
                    None => "wants to run a command.".to_owned(),
                };
                (summary, non_empty(payload.get("command")), reason.is_some())
            }
            RequestKind::Question => (
                match non_empty(payload.get("question")) {
                    Some(question) => format!("asks: {}", question.trim()),
                    None => "has a question.".to_owned(),
                },
                None,
                false,
            ),
        };
        self.emit(
            seq,
            BackendEvent::RequestOpened {
                id,
                kind,
                summary,
                command,
                choices,
                flagged,
            },
        );
    }

    /// Closes a request the server has settled. With no answer from this client it was
    /// answered somewhere else or timed out, and the server doesn't say which.
    fn request_settled(&mut self, seq: Option<u64>, payload: &Value) {
        let Some(server_id) = non_empty(payload.get("prompt_id")) else {
            return;
        };
        let closed = self.with_state(|state| {
            let position = state
                .requests
                .iter()
                .position(|open| open.server_id.as_ref() == Some(&server_id))?;
            Some(state.requests.remove(position))
        });
        let Some(open) = closed else {
            return;
        };
        let outcome = open.answered.unwrap_or(RequestOutcome::Withdrawn);
        self.emit(
            seq,
            BackendEvent::RequestClosed {
                id: open.id,
                outcome,
            },
        );
    }

    /// Without a `request_id`, the response closes the oldest open request.
    fn approval_responded(&mut self, seq: Option<u64>, payload: &Value) {
        let server_id = non_empty(payload.get("request_id"));
        let closed = self.with_state(|state| {
            let requests = &mut state.requests;
            let position = match &server_id {
                Some(server_id) => requests
                    .iter()
                    .position(|open| open.server_id.as_ref() == Some(server_id)),
                None => (!requests.is_empty()).then_some(0),
            };
            position.map(|position| requests.remove(position).id)
        });
        let Some(id) = closed else {
            return;
        };
        let outcome = match payload.get("choice").and_then(Value::as_str) {
            Some("deny") => RequestOutcome::Denied,
            _ => RequestOutcome::Allowed,
        };
        self.emit(seq, BackendEvent::RequestClosed { id, outcome });
    }

    fn emit(&mut self, seq: Option<u64>, event: BackendEvent) {
        let envelope = match seq {
            Some(seq) => Envelope::sequenced(seq, event),
            None => Envelope::new(event),
        };
        self.pending.push_back(Ok(envelope));
    }

    fn fail(&mut self, error: BackendError) {
        self.pending.push_back(Err(error));
        self.close();
    }

    /// Drops the connection. Queued items are still handed out.
    fn close(&mut self) {
        self.sse = None;
    }

    /// Drops the connection and forgets the turn, which is over.
    fn end(&mut self) {
        lock(&self.turns).states.remove(&self.turn);
        self.close();
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut TurnState) -> R) -> R {
        f(lock(&self.turns).state(&self.turn))
    }
}

/// The text with a full stop, unless it already ends a sentence.
fn ended(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

/// A new, hard to guess key for each `POST /v1/runs`.
fn idempotency_key() -> String {
    let count = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
    // `RandomState` keys come from the operating system's randomness.
    let random = |part: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(count);
        hasher.write_u64(part);
        hasher.finish()
    };
    format!("mosspit-{:016x}{:016x}", random(0), random(1))
}

async fn read_json(response: reqwest::Response, what: &str) -> Result<Value, BackendError> {
    parse_json(&read_body(response, MAX_REPLY_BYTES).await?, what)
}

fn parse_json(body: &[u8], what: &str) -> Result<Value, BackendError> {
    serde_json::from_slice(body)
        .map_err(|e| BackendError::Protocol(format!("{what} is not valid JSON: {e}")))
}

fn data_array<'a>(list: &'a Value, what: &str) -> Result<&'a Vec<Value>, BackendError> {
    list.get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| BackendError::Protocol(format!("{what} has no `data` array")))
}

fn non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// The text of a stored message, whose content is a string or a list of parts.
fn message_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
        _ => String::new(),
    }
}

fn parse_usage(usage: &Value) -> Usage {
    let count = |key: &str| usage.get(key).and_then(Value::as_u64);
    Usage {
        input_tokens: count("input_tokens"),
        output_tokens: count("output_tokens"),
        reasoning_tokens: count("reasoning_tokens"),
        cached_input_tokens: count("cache_read_tokens"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testkit::{FakeServer, Reply, Step};

    const KEY: &str = "hk-test-very-secret-456";
    const RUN: &str = "run_test1";

    type Item = Result<Envelope, BackendError>;

    fn config(url: &str, key: Option<&str>) -> HermesConfig {
        HermesConfig {
            base_url: url.to_owned(),
            api_key: key.map(Secret::new),
            connect_timeout: Duration::from_secs(2),
            call_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(5),
            handle: None,
        }
    }

    fn backend(server: &FakeServer, key: Option<&str>) -> HermesBackend {
        HermesBackend::new(config(&server.url(), key)).unwrap()
    }

    fn created(run_id: &str) -> Reply {
        let body = json!({ "run_id": run_id, "status": "started", "replayed": false });
        Reply::json(202, body.to_string())
    }

    /// One frame with its sequence number in both the `id:` field and the payload.
    fn event(seq: u64, mut payload: Value) -> Step {
        payload["run_id"] = json!(RUN);
        payload["seq"] = json!(seq);
        Step::Send(format!("id: {seq}\ndata: {payload}\n\n"))
    }

    fn completed(seq: u64, output: &str, interrupted: bool) -> Step {
        event(
            seq,
            json!({
                "event": "run.completed",
                "output": output,
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 2,
                    "total_tokens": 12,
                    "cache_read_tokens": 4,
                    "cache_write_tokens": 0,
                },
                "completed": !interrupted,
                "partial": false,
                "interrupted": interrupted,
            }),
        )
    }

    /// A recorded stream, sent one frame per chunk.
    fn frames(recording: &str) -> Vec<Step> {
        recording
            .split("\n\n")
            .filter(|frame| !frame.is_empty())
            .map(|frame| Step::Send(format!("{frame}\n\n")))
            .collect()
    }

    async fn collect(events: EventStream) -> Vec<Item> {
        events.collect().await
    }

    async fn next(turn: &mut Turn) -> Item {
        turn.events.next().await.unwrap()
    }

    /// Submits "Hi" against a server that streams the given steps, and collects the events.
    async fn run(steps: Vec<Step>) -> Vec<Item> {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(steps));
        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();
        collect(turn.events).await
    }

    fn started() -> Item {
        Ok(Envelope::new(BackendEvent::TurnStarted))
    }

    fn at(seq: u64, event: BackendEvent) -> Item {
        Ok(Envelope::sequenced(seq, event))
    }

    fn text(seq: u64, delta: &str) -> Item {
        at(
            seq,
            BackendEvent::Text {
                delta: delta.to_owned(),
            },
        )
    }

    fn usage(seq: u64) -> Item {
        at(
            seq,
            BackendEvent::Usage(Usage {
                input_tokens: Some(10),
                output_tokens: Some(2),
                reasoning_tokens: None,
                cached_input_tokens: Some(4),
            }),
        )
    }

    fn ended(seq: u64, reason: EndReason) -> Item {
        at(seq, BackendEvent::TurnEnded { reason })
    }

    /// Joins each run of `Text` items into one, which keeps the first item's sequence number.
    fn collapse_text(items: Vec<Item>) -> Vec<Item> {
        let mut joined: Vec<Item> = Vec::new();
        for item in items {
            if let (
                Ok(Envelope {
                    event: BackendEvent::Text { delta },
                    ..
                }),
                Some(Ok(Envelope {
                    event: BackendEvent::Text { delta: previous },
                    ..
                })),
            ) = (&item, joined.last_mut())
            {
                previous.push_str(delta);
                continue;
            }
            joined.push(item);
        }
        joined
    }

    /// Replays a recorded stream and returns the run's status record and the turn.
    async fn replay(recording: &str, status: &str) -> (Value, Turn) {
        let status: Value = serde_json::from_str(status).unwrap();
        let run_id = status["run_id"].as_str().unwrap();
        let server = FakeServer::start().await;
        server.enqueue(created(run_id));
        server.enqueue(Reply::Sse(frames(recording)));
        let turn = backend(&server, Some(KEY))
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();
        assert_eq!(turn.id.as_str(), run_id);
        assert_eq!(
            turn.session.as_ref().map(SessionId::as_str),
            status["session_id"].as_str()
        );
        (status, turn)
    }

    #[tokio::test]
    async fn plain_recording_maps_exactly() {
        let (_, turn) = replay(
            include_str!("../../tests/fixtures/hermes/plain.sse"),
            include_str!("../../tests/fixtures/hermes/plain.status.json"),
        )
        .await;

        assert_eq!(
            collect(turn.events).await,
            [
                started(),
                text(0, "ok"),
                at(
                    1,
                    BackendEvent::Usage(Usage {
                        input_tokens: Some(12122),
                        output_tokens: Some(14),
                        reasoning_tokens: None,
                        cached_input_tokens: None,
                    })
                ),
                ended(1, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn tool_recording_maps_exactly() {
        let (_, turn) = replay(
            include_str!("../../tests/fixtures/hermes/tool.sse"),
            include_str!("../../tests/fixtures/hermes/tool.status.json"),
        )
        .await;

        let call = ToolCallId::new("call_f657228559284218ace00032");
        assert_eq!(
            collect(turn.events).await,
            [
                started(),
                at(
                    0,
                    BackendEvent::ToolStarted {
                        id: call.clone(),
                        name: "terminal".to_owned(),
                        input: "echo mosspit-test".to_owned(),
                    }
                ),
                at(
                    1,
                    BackendEvent::ToolFinished {
                        id: call,
                        ok: true,
                        summary: String::new(),
                    }
                ),
                text(2, "\n\nm"),
                text(3, "oss"),
                text(4, "pit"),
                text(5, "-test"),
                at(
                    6,
                    BackendEvent::Usage(Usage {
                        input_tokens: Some(24390),
                        output_tokens: Some(130),
                        reasoning_tokens: None,
                        cached_input_tokens: None,
                    })
                ),
                ended(6, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn auto_approved_recording_maps_exactly() {
        let (status, turn) = replay(
            include_str!("../../tests/fixtures/hermes/auto_approved.sse"),
            include_str!("../../tests/fixtures/hermes/auto_approved.status.json"),
        )
        .await;
        let events = collect(turn.events).await;

        let text_seqs: Vec<Option<u64>> = events
            .iter()
            .filter_map(|item| item.as_ref().ok())
            .filter(|envelope| matches!(envelope.event, BackendEvent::Text { .. }))
            .map(|envelope| envelope.remote_seq)
            .collect();
        assert_eq!(text_seqs, (2..=44).map(Some).collect::<Vec<_>>());

        let call = ToolCallId::new("call_dc45233db50e4441881dd224");
        let output = status["output"].as_str().unwrap();
        assert_eq!(
            collapse_text(events),
            [
                started(),
                at(
                    0,
                    BackendEvent::ToolStarted {
                        id: call.clone(),
                        name: "terminal".to_owned(),
                        input: "rm -rf /tmp/mosspit-approval-test-does-not-exist".to_owned(),
                    }
                ),
                at(
                    1,
                    BackendEvent::ToolFinished {
                        id: call,
                        ok: true,
                        summary: String::new(),
                    }
                ),
                text(2, &format!("\n\n{output}")),
                at(
                    45,
                    BackendEvent::Usage(Usage {
                        input_tokens: Some(24444),
                        output_tokens: Some(142),
                        reasoning_tokens: None,
                        cached_input_tokens: None,
                    })
                ),
                ended(45, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn submit_sends_the_input_and_a_fresh_idempotency_key() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![completed(0, "", false)]));
        server.enqueue(created("run_test2"));
        server.enqueue(Reply::Sse(vec![completed(0, "", false)]));
        let backend = backend(&server, Some(KEY));
        let mut request = TurnRequest::new("Hi");
        request.history = vec![Message {
            role: Role::User,
            content: "Earlier".to_owned(),
            images: Vec::new(),
        }];
        request.model = Some("other-model".to_owned());
        request.max_output_tokens = Some(64);

        let first = backend.submit(request).await.unwrap();
        let second = backend.submit(TurnRequest::new("Again")).await.unwrap();

        assert_eq!(first.id, TurnId::new(RUN));
        assert_eq!(first.session, Some(SessionId::new(RUN)));
        assert_eq!(second.session, Some(SessionId::new("run_test2")));
        let requests = server.requests();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/v1/runs");
        let body: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(body, json!({ "input": "Hi" }));
        let bearer = format!("Bearer {KEY}");
        assert_eq!(requests[0].header("authorization"), Some(bearer.as_str()));
        let first_key = requests[0].header("idempotency-key").unwrap();
        let second_key = requests[2].header("idempotency-key").unwrap();
        assert!(first_key.starts_with("mosspit-"), "{first_key}");
        assert_ne!(first_key, second_key);
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[1].path, "/v1/runs/run_test1/events");
        assert_eq!(requests[1].header("authorization"), Some(bearer.as_str()));
        assert_eq!(requests[1].header("last-event-id"), None);
    }

    #[tokio::test]
    async fn a_run_over_ten_megabytes_is_refused_before_it_is_sent() {
        let server = FakeServer::start().await;
        let mut request = TurnRequest::new("Look");
        request.images = vec![crate::backend::ImagePart {
            media_type: "image/png".into(),
            bytes: vec![0; 7_600_000],
        }];

        let error = backend(&server, None).submit(request).await.err().unwrap();

        assert_eq!(error, BackendError::InvalidRequest(TOO_LARGE.to_owned()));
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn submit_with_a_session_sends_and_keeps_it() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![completed(0, "", false)]));
        let mut request = TurnRequest::new("Next");
        request.session = Some(SessionId::new("space-session"));

        let turn = backend(&server, None).submit(request).await.unwrap();

        assert_eq!(turn.id, TurnId::new(RUN));
        assert_eq!(turn.session, Some(SessionId::new("space-session")));
        let recorded = &server.requests()[0];
        assert_eq!(recorded.header("authorization"), None);
        let body: Value = serde_json::from_str(&recorded.body).unwrap();
        assert_eq!(
            body,
            json!({ "input": "Next", "session_id": "space-session" })
        );
    }

    #[tokio::test]
    async fn instructions_go_in_the_body_of_every_run() {
        let server = FakeServer::start().await;
        for run in [RUN, "run_test2"] {
            server.enqueue(created(run));
            server.enqueue(Reply::Sse(vec![completed(0, "", false)]));
        }
        let backend = backend(&server, None);
        let mut first = TurnRequest::new("Hi");
        first.instructions = Some("Your name is Fern.\n\nBe brief.".to_owned());
        let mut later = TurnRequest::new("Next");
        later.session = Some(SessionId::new("space-session"));
        later.instructions = Some("Your name is Fern.".to_owned());

        backend.submit(first).await.unwrap();
        backend.submit(later).await.unwrap();

        let requests = server.requests();
        let first: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(
            first,
            json!({ "input": "Hi", "instructions": "Your name is Fern.\n\nBe brief." })
        );
        let later: Value = serde_json::from_str(&requests[2].body).unwrap();
        assert_eq!(
            later,
            json!({
                "input": "Next",
                "session_id": "space-session",
                "instructions": "Your name is Fern.",
            })
        );
    }

    #[tokio::test]
    async fn no_instructions_leave_them_out_of_the_body() {
        let server = FakeServer::start().await;
        for run in [RUN, "run_test2"] {
            server.enqueue(created(run));
            server.enqueue(Reply::Sse(vec![completed(0, "", false)]));
        }
        let backend = backend(&server, None);
        let mut later = TurnRequest::new("Next");
        later.session = Some(SessionId::new("space-session"));

        backend.submit(TurnRequest::new("Hi")).await.unwrap();
        backend.submit(later).await.unwrap();

        let requests = server.requests();
        let first: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(first, json!({ "input": "Hi" }));
        let later: Value = serde_json::from_str(&requests[2].body).unwrap();
        assert_eq!(
            later,
            json!({ "input": "Next", "session_id": "space-session" })
        );
    }

    #[tokio::test]
    async fn submit_without_a_run_id_is_protocol() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(202, r#"{"status":"started"}"#));

        let error = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .err()
            .unwrap();

        assert!(matches!(error, BackendError::Protocol(_)), "{error:?}");
    }

    #[tokio::test]
    async fn completed_output_without_deltas_becomes_text() {
        let events = run(vec![completed(0, "All done.", false)]).await;

        assert_eq!(
            events,
            [
                started(),
                text(0, "All done."),
                usage(0),
                ended(0, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn interrupted_completion_is_stopped() {
        let events = run(vec![
            event(0, json!({ "event": "message.delta", "delta": "Half" })),
            completed(1, "Half", true),
        ])
        .await;

        assert_eq!(
            events,
            [
                started(),
                text(0, "Half"),
                usage(1),
                ended(1, EndReason::Stopped),
            ]
        );
    }

    #[tokio::test]
    async fn cancelled_run_is_stopped() {
        let events = run(vec![
            event(0, json!({ "event": "run.stopping" })),
            event(
                1,
                json!({ "event": "run.cancelled", "completed": false, "interrupted": true }),
            ),
            event(
                2,
                json!({ "event": "message.delta", "delta": "never read" }),
            ),
        ])
        .await;

        assert_eq!(events, [started(), ended(1, EndReason::Stopped)]);
    }

    #[tokio::test]
    async fn failed_run_is_an_error_event() {
        let events = run(vec![event(
            0,
            json!({ "event": "run.failed", "error": "provider timed out", "completed": false }),
        )])
        .await;

        assert_eq!(
            events,
            [
                started(),
                at(
                    0,
                    BackendEvent::Error {
                        message:
                            "The backend couldn't finish the run. It said: provider timed out."
                                .to_owned(),
                        code: None,
                    }
                ),
            ]
        );
    }

    #[tokio::test]
    async fn interrupted_run_is_an_error_event() {
        let events = run(vec![event(
            0,
            json!({ "event": "run.interrupted", "error": "Gateway shutdown interrupted the run." }),
        )])
        .await;

        assert_eq!(
            events,
            [
                started(),
                at(
                    0,
                    BackendEvent::Error {
                        message: "The backend interrupted the run. It said: Gateway shutdown interrupted the run."
                            .to_owned(),
                        code: None,
                    }
                ),
            ]
        );
    }

    #[tokio::test]
    async fn approval_answers_send_the_exact_body() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                0,
                json!({
                    "event": "approval.request",
                    "prompt_id": "prm_1",
                    "execution_generation": 3,
                    "command": "rm -rf /tmp/build",
                    "description": "delete in root path",
                    "pattern_key": "delete in root path",
                    "choices": ["once", "session", "always", "deny"],
                }),
            ),
            Step::Wait(Duration::from_secs(30)),
        ]));
        for _ in 0..4 {
            server.enqueue(Reply::json(
                200,
                r#"{"object":"hermes.run.approval_response"}"#,
            ));
        }
        let backend = backend(&server, Some(KEY));
        let mut turn = backend.submit(TurnRequest::new("Clean up")).await.unwrap();

        assert_eq!(next(&mut turn).await, started());
        assert_eq!(
            next(&mut turn).await,
            at(
                0,
                BackendEvent::RequestOpened {
                    id: RequestId::new("prm_1"),
                    kind: RequestKind::Approval,
                    summary: "wants to run a command Hermes flagged: delete in root path."
                        .to_owned(),
                    command: Some("rm -rf /tmp/build".to_owned()),
                    choices: vec![
                        "once".to_owned(),
                        "session".to_owned(),
                        "always".to_owned(),
                        "deny".to_owned(),
                    ],
                    flagged: true,
                }
            )
        );

        let request = RequestId::new("prm_1");
        let answers = [
            Answer::AllowOnce,
            Answer::AllowAlways,
            Answer::Deny,
            Answer::Text {
                value: "session".to_owned(),
            },
        ];
        for answer in answers {
            backend.answer(&turn.id, &request, answer).await.unwrap();
        }
        let unoffered = Answer::Text {
            value: "maybe".to_owned(),
        };
        let error = backend
            .answer(&turn.id, &request, unoffered)
            .await
            .unwrap_err();

        assert!(
            matches!(error, BackendError::InvalidRequest(_)),
            "{error:?}"
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 6);
        let bodies: Vec<Value> = requests[2..]
            .iter()
            .map(|recorded| {
                assert_eq!(recorded.method, "POST");
                assert_eq!(recorded.path, "/v1/runs/run_test1/approval");
                serde_json::from_str(&recorded.body).unwrap()
            })
            .collect();
        let body = |choice: &str| json!({ "request_id": "prm_1", "execution_generation": 3, "choice": choice });
        assert_eq!(
            bodies,
            [body("once"), body("always"), body("deny"), body("session")]
        );
    }

    /// Replays a recording that pauses after its approval request, so a test can answer it.
    async fn replay_with_approval(
        recording: &str,
        run_id: &str,
        answer_reply: Reply,
    ) -> (FakeServer, HermesBackend, Turn) {
        let mut steps = Vec::new();
        for step in frames(recording) {
            let asks = matches!(&step, Step::Send(frame) if frame.contains("approval.request"));
            steps.push(step);
            if asks {
                steps.push(Step::Wait(Duration::from_millis(100)));
            }
        }
        let server = FakeServer::start().await;
        server.enqueue(created(run_id));
        server.enqueue(Reply::Sse(steps));
        server.enqueue(answer_reply);
        let backend = backend(&server, Some(KEY));
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        (server, backend, turn)
    }

    fn resolved() -> Reply {
        Reply::json(200, r#"{"status":"resolved"}"#)
    }

    const DENIED_RUN: &str = "run_dd3ee3216cad4171b3bc3858d5a109c2";
    const DENIED_PROMPT: &str = "017266b160054b3fb386a37845a6c59a";
    const ONCE_RUN: &str = "run_107aa40c4469488da965a95eb3479831";
    const ONCE_PROMPT: &str = "359087dc7dd44f7ebb633268f67237ec";

    fn recorded_request(prompt: &str, command: &str) -> BackendEvent {
        BackendEvent::RequestOpened {
            id: RequestId::new(prompt),
            kind: RequestKind::Approval,
            summary: "wants to run a command Hermes flagged: delete in root path.".to_owned(),
            command: Some(command.to_owned()),
            choices: ["once", "deny", "session", "always"]
                .map(str::to_owned)
                .to_vec(),
            flagged: true,
        }
    }

    #[tokio::test]
    async fn denied_approval_recording_maps_exactly() {
        let (server, backend, mut turn) = replay_with_approval(
            include_str!("../../tests/fixtures/hermes/approval_denied.sse"),
            DENIED_RUN,
            resolved(),
        )
        .await;
        let call = ToolCallId::new("call_80b7fbdc362f481d91fd876e");
        let command = "rm -rf /tmp/mosspit-test/work/does-not-exist-1";
        let request = RequestId::new(DENIED_PROMPT);

        assert_eq!(next(&mut turn).await, started());
        assert_eq!(
            next(&mut turn).await,
            at(
                0,
                BackendEvent::ToolStarted {
                    id: call.clone(),
                    name: "terminal".to_owned(),
                    input: command.to_owned(),
                }
            )
        );
        assert_eq!(
            next(&mut turn).await,
            at(1, recorded_request(DENIED_PROMPT, command))
        );
        backend
            .answer(&turn.id, &request, Answer::Deny)
            .await
            .unwrap();
        assert_eq!(
            next(&mut turn).await,
            at(
                2,
                BackendEvent::RequestClosed {
                    id: request,
                    outcome: RequestOutcome::Denied,
                }
            )
        );
        assert_eq!(
            next(&mut turn).await,
            at(
                3,
                BackendEvent::ToolFinished {
                    id: call,
                    ok: false,
                    summary: String::new(),
                }
            )
        );
        let rest = collapse_text(collect(turn.events).await);
        assert_eq!(rest.len(), 3, "{rest:?}");
        assert!(
            matches!(&rest[0], Ok(Envelope { event: BackendEvent::Text { delta }, .. }) if delta.contains("refused")),
            "{rest:?}"
        );
        assert_eq!(
            rest[2],
            at(
                28,
                BackendEvent::TurnEnded {
                    reason: EndReason::Completed
                }
            )
        );

        let posted = server.requests().pop().unwrap();
        assert_eq!(posted.method, "POST");
        assert_eq!(posted.path, format!("/v1/runs/{DENIED_RUN}/approval"));
        assert_eq!(
            serde_json::from_str::<Value>(&posted.body).unwrap(),
            json!({ "request_id": DENIED_PROMPT, "execution_generation": 1, "choice": "deny" })
        );
    }

    #[tokio::test]
    async fn allowed_approval_recording_closes_as_allowed() {
        let (_server, backend, mut turn) = replay_with_approval(
            include_str!("../../tests/fixtures/hermes/approval_once.sse"),
            ONCE_RUN,
            resolved(),
        )
        .await;
        let request = RequestId::new(ONCE_PROMPT);
        for _ in 0..3 {
            next(&mut turn).await.unwrap();
        }
        backend
            .answer(&turn.id, &request, Answer::AllowOnce)
            .await
            .unwrap();

        assert_eq!(
            next(&mut turn).await,
            at(
                2,
                BackendEvent::RequestClosed {
                    id: request,
                    outcome: RequestOutcome::Allowed,
                }
            )
        );
        assert!(matches!(
            next(&mut turn).await.unwrap().event,
            BackendEvent::ToolFinished { ok: true, .. }
        ));
    }

    /// The outcome of a request this client didn't answer is not known.
    async fn closes_as_withdrawn(answer_reply: Reply, answer: bool) {
        let (_server, backend, mut turn) = replay_with_approval(
            include_str!("../../tests/fixtures/hermes/approval_once.sse"),
            ONCE_RUN,
            answer_reply,
        )
        .await;
        let request = RequestId::new(ONCE_PROMPT);
        for _ in 0..3 {
            next(&mut turn).await.unwrap();
        }
        if answer {
            let _ = backend.answer(&turn.id, &request, Answer::AllowOnce).await;
        }
        assert_eq!(
            next(&mut turn).await,
            at(
                2,
                BackendEvent::RequestClosed {
                    id: request,
                    outcome: RequestOutcome::Withdrawn,
                }
            )
        );
    }

    #[tokio::test]
    async fn a_request_settled_without_an_answer_is_withdrawn() {
        closes_as_withdrawn(resolved(), false).await;
    }

    #[tokio::test]
    async fn an_answer_that_came_second_is_not_the_outcome() {
        closes_as_withdrawn(Reply::json(200, r#"{"status":"already_resolved"}"#), true).await;
    }

    #[tokio::test]
    async fn an_answer_the_server_refused_is_not_the_outcome() {
        closes_as_withdrawn(Reply::json(500, r#"{"error":{"message":"no"}}"#), true).await;
    }

    #[tokio::test]
    async fn questions_are_asked_answered_and_skipped() {
        let question = |seq: u64, id: &str| {
            event(
                seq,
                json!({
                    "event": "clarify.request",
                    "kind": "clarify",
                    "prompt_id": id,
                    "execution_generation": 2,
                    "question": "Which colour?",
                    "choices": ["red", "blue"],
                    "multi_select": false,
                }),
            )
        };
        let settled = |seq: u64, id: &str| {
            event(
                seq,
                json!({ "event": "clarify.settled", "prompt_id": id, "execution_generation": 2 }),
            )
        };
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            question(0, "clr_1"),
            Step::Wait(Duration::from_millis(100)),
            settled(1, "clr_1"),
            question(2, "clr_2"),
            Step::Wait(Duration::from_millis(100)),
            settled(3, "clr_2"),
            Step::Wait(Duration::from_secs(30)),
        ]));
        server.enqueue(resolved());
        server.enqueue(resolved());
        let backend = backend(&server, Some(KEY));
        let mut turn = backend.submit(TurnRequest::new("Paint")).await.unwrap();
        let opened = |id: &str| BackendEvent::RequestOpened {
            id: RequestId::new(id),
            kind: RequestKind::Question,
            summary: "asks: Which colour?".to_owned(),
            command: None,
            choices: vec!["red".to_owned(), "blue".to_owned()],
            flagged: false,
        };
        let closed = |id: &str, outcome| BackendEvent::RequestClosed {
            id: RequestId::new(id),
            outcome,
        };

        assert_eq!(next(&mut turn).await, started());
        assert_eq!(next(&mut turn).await, at(0, opened("clr_1")));
        let first = RequestId::new("clr_1");
        let refused = backend
            .answer(&turn.id, &first, Answer::AllowOnce)
            .await
            .unwrap_err();
        assert!(
            matches!(refused, BackendError::InvalidRequest(_)),
            "{refused:?}"
        );
        let blue = Answer::Text {
            value: "blue".to_owned(),
        };
        backend.answer(&turn.id, &first, blue).await.unwrap();
        assert_eq!(
            next(&mut turn).await,
            at(1, closed("clr_1", RequestOutcome::Answered))
        );

        assert_eq!(next(&mut turn).await, at(2, opened("clr_2")));
        backend
            .answer(&turn.id, &RequestId::new("clr_2"), Answer::Deny)
            .await
            .unwrap();
        assert_eq!(
            next(&mut turn).await,
            at(3, closed("clr_2", RequestOutcome::Denied))
        );

        let bodies: Vec<Value> = server.requests()[2..]
            .iter()
            .map(|recorded| {
                assert_eq!(recorded.path, "/v1/runs/run_test1/clarify");
                serde_json::from_str(&recorded.body).unwrap()
            })
            .collect();
        assert_eq!(
            bodies,
            [
                json!({ "request_id": "clr_1", "execution_generation": 2, "answer": "blue" }),
                json!({ "request_id": "clr_2", "execution_generation": 2, "answer": "" }),
            ]
        );
    }

    #[tokio::test]
    async fn approval_without_an_id_is_answered_without_one() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                4,
                json!({ "event": "approval.request", "command": "sudo reboot", "choices": ["once", "deny"] }),
            ),
            Step::Wait(Duration::from_secs(30)),
        ]));
        server.enqueue(Reply::json(200, "{}"));
        let backend = backend(&server, None);
        let mut turn = backend.submit(TurnRequest::new("Reboot")).await.unwrap();

        next(&mut turn).await.unwrap();
        let opened = next(&mut turn).await.unwrap();
        let BackendEvent::RequestOpened { id, summary, .. } = opened.event else {
            panic!("expected a request, got {opened:?}");
        };
        assert_eq!(id, RequestId::new(format!("request-{RUN}-4")));
        assert_eq!(summary, "wants to run a command.");
        backend.answer(&turn.id, &id, Answer::Deny).await.unwrap();

        let body: Value = serde_json::from_str(&server.requests()[2].body).unwrap();
        assert_eq!(body, json!({ "choice": "deny" }));
    }

    #[tokio::test]
    async fn an_approval_without_an_id_is_the_same_one_when_its_run_is_replayed_and_only_then() {
        let server = FakeServer::start().await;
        let backend = backend(&server, None);
        let mut ids = Vec::new();
        for run in [RUN, RUN, "run_test2"] {
            server.enqueue(Reply::Sse(vec![
                event(
                    4,
                    json!({ "event": "approval.request", "command": "ls", "choices": ["once"] }),
                ),
                completed(5, "Done", false),
            ]));
            let events = collect(backend.resume(&TurnId::new(run), None).await.unwrap()).await;
            ids.extend(
                events
                    .into_iter()
                    .filter_map(|item| match item.unwrap().event {
                        BackendEvent::RequestOpened { id, .. } => Some(id),
                        _ => None,
                    }),
            );
        }
        assert_eq!(ids[0], ids[1]);
        assert_ne!(ids[0], ids[2]);
    }

    #[tokio::test]
    async fn approval_responses_close_requests() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                0,
                json!({ "event": "approval.request", "prompt_id": "prm_1", "command": "a", "choices": ["once", "deny"] }),
            ),
            event(
                1,
                json!({ "event": "approval.request", "prompt_id": "prm_2", "command": "b", "choices": ["once", "deny"] }),
            ),
            event(
                2,
                json!({ "event": "approval.responded", "choice": "once", "request_id": "prm_2", "resolved": 1 }),
            ),
            event(
                3,
                json!({ "event": "approval.responded", "choice": "deny", "resolved": 1 }),
            ),
            event(4, json!({ "event": "approval.responded", "choice": "once" })),
            Step::Wait(Duration::from_secs(30)),
        ]));
        let backend = backend(&server, None);
        let mut turn = backend.submit(TurnRequest::new("Go")).await.unwrap();

        let mut events = Vec::new();
        for _ in 0..5 {
            events.push(next(&mut turn).await.unwrap().event);
        }
        let closed: Vec<&BackendEvent> = events[3..].iter().collect();
        assert_eq!(
            closed,
            [
                &BackendEvent::RequestClosed {
                    id: RequestId::new("prm_2"),
                    outcome: RequestOutcome::Allowed,
                },
                &BackendEvent::RequestClosed {
                    id: RequestId::new("prm_1"),
                    outcome: RequestOutcome::Denied,
                },
            ]
        );
        let error = backend
            .answer(&turn.id, &RequestId::new("prm_1"), Answer::AllowOnce)
            .await
            .unwrap_err();
        assert!(
            matches!(error, BackendError::InvalidRequest(_)),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn answers_to_unknown_requests_and_turns_are_refused() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![Step::Wait(Duration::from_secs(30))]));
        let backend = backend(&server, None);
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        let unknown_request = backend
            .answer(&turn.id, &RequestId::new("prm_9"), Answer::AllowOnce)
            .await
            .unwrap_err();
        let unknown_turn = backend
            .answer(
                &TurnId::new("run_other"),
                &RequestId::new("prm_9"),
                Answer::AllowOnce,
            )
            .await
            .unwrap_err();

        assert!(
            matches!(unknown_request, BackendError::InvalidRequest(_)),
            "{unknown_request:?}"
        );
        assert_eq!(unknown_turn, BackendError::UnknownTurn);
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn resumed_completion_does_not_repeat_streamed_text() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                0,
                json!({ "event": "tool.started", "tool": "terminal", "preview": "ls" }),
            ),
            event(1, json!({ "event": "message.delta", "delta": "Hel" })),
            event(2, json!({ "event": "message.delta", "delta": "lo" })),
            Step::Drop,
        ]));
        server.enqueue(Reply::Sse(vec![
            event(
                3,
                json!({ "event": "tool.completed", "tool": "terminal", "error": false, "preview": "" }),
            ),
            completed(4, "Hello", false),
        ]));
        let backend = backend(&server, None);

        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        let before = collect(turn.events).await;
        let after = collect(backend.resume(&turn.id, Some(2)).await.unwrap()).await;

        assert_eq!(before.last(), Some(&Err(BackendError::Dropped)));
        assert_eq!(
            after,
            [
                at(
                    3,
                    BackendEvent::ToolFinished {
                        id: ToolCallId::new("terminal-0"),
                        ok: true,
                        summary: String::new(),
                    }
                ),
                usage(4),
                ended(4, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn resumed_completion_shows_unstreamed_output_once() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(0, json!({ "event": "run.started" })),
            Step::Drop,
        ]));
        server.enqueue(Reply::Sse(vec![completed(1, "Done.", false)]));
        let backend = backend(&server, None);

        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        let before = collect(turn.events).await;
        let after = collect(backend.resume(&turn.id, Some(0)).await.unwrap()).await;

        assert_eq!(before, [started(), Err(BackendError::Dropped)]);
        assert_eq!(
            after,
            [text(1, "Done."), usage(1), ended(1, EndReason::Completed)]
        );
    }

    #[tokio::test]
    async fn approval_survives_a_drop_and_resume() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                0,
                json!({ "event": "approval.request", "prompt_id": "prm_1", "execution_generation": 3, "choices": ["once", "deny"] }),
            ),
            Step::Drop,
        ]));
        server.enqueue(Reply::Sse(vec![Step::Wait(Duration::from_secs(30))]));
        server.enqueue(Reply::json(200, "{}"));
        let backend = backend(&server, None);

        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        let before = collect(turn.events).await;
        let resumed = backend.resume(&turn.id, Some(0)).await.unwrap();
        backend
            .answer(&turn.id, &RequestId::new("prm_1"), Answer::AllowOnce)
            .await
            .unwrap();

        assert_eq!(before.last(), Some(&Err(BackendError::Dropped)));
        let recorded = &server.requests()[3];
        assert_eq!(recorded.path, "/v1/runs/run_test1/approval");
        let body: Value = serde_json::from_str(&recorded.body).unwrap();
        assert_eq!(
            body,
            json!({ "request_id": "prm_1", "execution_generation": 3, "choice": "once" })
        );
        drop(resumed);
    }

    #[tokio::test]
    async fn turn_state_is_forgotten_after_a_terminal_event_or_unknown_stop() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(
                0,
                json!({ "event": "approval.request", "prompt_id": "prm_1", "choices": ["once"] }),
            ),
            Step::Drop,
        ]));
        server.enqueue(Reply::Sse(vec![event(
            1,
            json!({ "event": "run.cancelled", "interrupted": true }),
        )]));
        server.enqueue(created("run_test2"));
        server.enqueue(Reply::Sse(vec![Step::Wait(Duration::from_secs(30))]));
        server.enqueue(Reply::json(404, r#"{"error":{"message":"Run not found"}}"#));
        let backend = backend(&server, None);

        let first = backend.submit(TurnRequest::new("One")).await.unwrap();
        collect(first.events).await;
        assert!(lock(&backend.turns).states.contains_key(&first.id));
        let resumed = collect(backend.resume(&first.id, Some(0)).await.unwrap()).await;
        assert_eq!(resumed, [ended(1, EndReason::Stopped)]);
        let error = backend
            .answer(&first.id, &RequestId::new("prm_1"), Answer::AllowOnce)
            .await
            .unwrap_err();
        assert_eq!(error, BackendError::UnknownTurn);

        let second = backend.submit(TurnRequest::new("Two")).await.unwrap();
        drop(second.events);
        assert!(lock(&backend.turns).states.contains_key(&second.id));
        assert_eq!(
            backend.stop(&second.id).await,
            Err(BackendError::UnknownTurn)
        );
        assert!(lock(&backend.turns).states.is_empty());
    }

    #[test]
    fn the_cap_evicts_the_oldest_turn() {
        let mut turns = Turns::default();
        for n in 0..MAX_TURNS {
            turns.state(&TurnId::new(format!("run_{n}")));
        }
        turns.state(&TurnId::new("run_0"));

        turns.state(&TurnId::new("run_new"));

        assert_eq!(turns.states.len(), MAX_TURNS);
        assert!(!turns.states.contains_key(&TurnId::new("run_0")));
        assert!(turns.states.contains_key(&TurnId::new("run_1")));
        assert!(turns.states.contains_key(&TurnId::new("run_new")));
    }

    #[tokio::test]
    async fn lifecycle_and_unknown_events_are_skipped() {
        let events = run(vec![
            event(0, json!({ "event": "run.queued", "message": "busy" })),
            event(1, json!({ "event": "run.started" })),
            event(2, json!({ "event": "run.steered", "accepted": true })),
            event(
                3,
                json!({ "event": "subagent.start", "goal": "look around" }),
            ),
            event(4, json!({ "event": "subagent.complete", "status": "ok" })),
            event(5, json!({ "event": "run.stopping" })),
            event(6, json!({ "event": "tool.progress.new", "x": 1 })),
            event(7, json!({ "no_event_name": true })),
            event(8, json!({ "event": "message.delta", "delta": "Hi" })),
            completed(9, "Hi", false),
        ])
        .await;

        // The steer marker carries nothing to show, but the run's end now says how it went.
        assert_eq!(
            events,
            [
                started(),
                text(8, "Hi"),
                settled(9, Some("Hi"), None),
                usage(9),
                ended(9, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn interim_text_is_shown_only_when_not_already_streamed() {
        let events = run(vec![
            event(
                0,
                json!({ "event": "message.interim", "text": "Checking the logs.", "already_streamed": false }),
            ),
            event(
                1,
                json!({ "event": "message.interim", "text": "Seen before.", "already_streamed": true }),
            ),
            completed(2, "The logs are clean.", false),
        ])
        .await;

        assert_eq!(
            events,
            [
                started(),
                text(0, "Checking the logs."),
                text(2, "The logs are clean."),
                usage(2),
                ended(2, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn reasoning_is_reasoning() {
        let events = run(vec![
            event(
                0,
                json!({ "event": "reasoning.available", "text": "Thinking it over." }),
            ),
            event(1, json!({ "event": "reasoning.available", "text": "" })),
            completed(2, "", false),
        ])
        .await;

        assert_eq!(
            events,
            [
                started(),
                at(
                    0,
                    BackendEvent::Reasoning {
                        delta: "Thinking it over.".to_owned()
                    }
                ),
                usage(2),
                ended(2, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn tool_completions_without_ids_pair_with_the_oldest_call() {
        let started_tool = |seq, tool: &str| {
            event(
                seq,
                json!({ "event": "tool.started", "tool": tool, "preview": format!("{tool} {seq}") }),
            )
        };
        let completed_tool = |seq, tool: &str, error: bool| {
            event(
                seq,
                json!({ "event": "tool.completed", "tool": tool, "duration": 0.1, "error": error, "preview": "out" }),
            )
        };
        let events = run(vec![
            started_tool(0, "terminal"),
            started_tool(1, "read_file"),
            started_tool(2, "terminal"),
            completed_tool(3, "terminal", true),
            completed_tool(4, "read_file", false),
            completed_tool(5, "terminal", false),
            completed_tool(6, "terminal", false),
            completed(7, "", false),
        ])
        .await;

        let finished: Vec<(Option<u64>, String, bool)> = events
            .iter()
            .filter_map(|item| item.as_ref().ok())
            .filter_map(|envelope| match &envelope.event {
                BackendEvent::ToolFinished { id, ok, .. } => {
                    Some((envelope.remote_seq, id.to_string(), *ok))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            finished,
            [
                (Some(3), "terminal-0".to_owned(), false),
                (Some(4), "read_file-1".to_owned(), true),
                (Some(5), "terminal-2".to_owned(), true),
            ]
        );
    }

    #[tokio::test]
    async fn a_run_stream_that_goes_silent_is_stalled() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(0, json!({ "event": "message.delta", "delta": "Start" })),
            Step::Wait(Duration::from_secs(30)),
        ]));
        let mut config = config(&server.url(), None);
        config.idle_timeout = Duration::from_millis(40);
        let backend = HermesBackend::new(config).unwrap();
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(
            collect(turn.events).await,
            [started(), text(0, "Start"), Err(BackendError::Stalled)]
        );
        // The turn can still be resumed, so its state is kept.
        assert!(lock(&backend.turns).states.contains_key(&turn.id));
    }

    #[tokio::test]
    async fn keep_alives_hold_a_quiet_run_open() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        let mut steps = vec![event(
            0,
            json!({ "event": "message.delta", "delta": "Start" }),
        )];
        for _ in 0..8 {
            steps.push(Step::Wait(Duration::from_millis(20)));
            steps.push(Step::Send(": keepalive\n\n".to_owned()));
        }
        steps.push(completed(1, "Start", false));
        server.enqueue(Reply::Sse(steps));
        let mut config = config(&server.url(), None);
        config.idle_timeout = Duration::from_millis(80);
        let backend = HermesBackend::new(config).unwrap();
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        let events = collect(turn.events).await;
        assert!(
            events.iter().all(Result::is_ok),
            "the stream stalled: {events:?}"
        );
        assert_eq!(events.last(), Some(&ended(1, EndReason::Completed)));
    }

    #[tokio::test]
    async fn a_run_whose_events_cannot_be_opened_is_handed_back_to_resume() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Close);
        server.enqueue(Reply::Sse(vec![
            event(0, json!({ "event": "message.delta", "delta": "Here" })),
            completed(1, "Here", false),
        ]));
        let backend = backend(&server, None);
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(
            collect(turn.events).await,
            [started(), Err(BackendError::Dropped)]
        );
        let resumed = backend.resume(&turn.id, None).await.unwrap();
        let events = collect(resumed).await;
        assert_eq!(events.first(), Some(&text(0, "Here")));
        assert_eq!(events.last(), Some(&ended(1, EndReason::Completed)));
    }

    #[tokio::test]
    async fn a_run_whose_events_are_refused_is_handed_back_with_the_error() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::json(500, r#"{"error":{"message":"boom"}}"#));
        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(turn.id, TurnId::new(RUN));
        assert_eq!(turn.session, Some(SessionId::new(RUN)));
        assert_eq!(
            collect(turn.events).await,
            [
                started(),
                Err(BackendError::Status {
                    code: 500,
                    message: "boom".to_owned(),
                    retry_after: None,
                })
            ]
        );
    }

    #[tokio::test]
    async fn dropped_mid_run_is_dropped() {
        let events = run(vec![
            event(0, json!({ "event": "message.delta", "delta": "Half a" })),
            Step::Drop,
        ])
        .await;

        assert_eq!(
            events,
            [started(), text(0, "Half a"), Err(BackendError::Dropped)]
        );
    }

    #[tokio::test]
    async fn clean_end_without_a_terminal_event_is_dropped() {
        let events = run(vec![
            Step::Send(": open\n\n".to_owned()),
            event(0, json!({ "event": "message.delta", "delta": "Half a" })),
            Step::Send(": stream closed\n\n".to_owned()),
        ])
        .await;

        assert_eq!(
            events,
            [started(), text(0, "Half a"), Err(BackendError::Dropped)]
        );
    }

    #[tokio::test]
    async fn malformed_data_is_protocol() {
        let events = run(vec![
            event(0, json!({ "event": "message.delta", "delta": "Fine" })),
            Step::Send("id: 1\ndata: {not json\n\n".to_owned()),
            completed(2, "", false),
        ])
        .await;

        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(events[1], text(0, "Fine"));
        assert!(
            matches!(events[2], Err(BackendError::Protocol(_))),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn sse_id_is_used_when_the_payload_has_no_seq() {
        let events = run(vec![
            Step::Send(
                "id: 7\ndata: {\"event\": \"message.delta\", \"delta\": \"x\"}\n\n".to_owned(),
            ),
            completed(8, "", false),
        ])
        .await;

        assert_eq!(events[1], text(7, "x"));
    }

    #[tokio::test]
    async fn resume_sends_last_event_id_and_no_turn_started() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::Send(": open\n\n".to_owned()),
            event(3, json!({ "event": "message.delta", "delta": "lo" })),
            completed(4, "Hello", false),
        ]));
        server.enqueue(Reply::Sse(vec![
            Step::Send(
                "data: {\"event\": \"replay.truncated\", \"oldest_retained_seq\": 5}\n\n"
                    .to_owned(),
            ),
            completed(9, "Hello", false),
        ]));
        let backend = backend(&server, Some(KEY));
        let turn = TurnId::new(RUN);

        let after = collect(backend.resume(&turn, Some(2)).await.unwrap()).await;
        let from_start = collect(backend.resume(&turn, None).await.unwrap()).await;

        assert_eq!(
            after,
            [text(3, "lo"), usage(4), ended(4, EndReason::Completed)]
        );
        assert_eq!(
            from_start,
            [
                Ok(Envelope::new(BackendEvent::Gap)),
                text(9, "Hello"),
                usage(9),
                ended(9, EndReason::Completed),
            ]
        );
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/runs/run_test1/events");
        assert_eq!(requests[0].header("last-event-id"), Some("2"));
        assert_eq!(requests[1].header("last-event-id"), None);
    }

    #[tokio::test]
    async fn stop_posts_and_is_requested() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            r#"{"run_id":"run_test1","status":"stopping"}"#,
        ));
        let backend = backend(&server, Some(KEY));

        let outcome = backend.stop(&TurnId::new(RUN)).await;

        assert_eq!(outcome, Ok(StopOutcome::Requested));
        let recorded = &server.requests()[0];
        assert_eq!(recorded.method, "POST");
        assert_eq!(recorded.path, "/v1/runs/run_test1/stop");
        let bearer = format!("Bearer {KEY}");
        assert_eq!(recorded.header("authorization"), Some(bearer.as_str()));
    }

    #[tokio::test]
    async fn stop_of_an_unknown_or_inactive_run_is_unknown_turn() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            404,
            r#"{"error":{"message":"Run not found: run_x","code":"run_not_found"}}"#,
        ));
        server.enqueue(Reply::json(
            409,
            r#"{"error":{"message":"Run is not active","code":"run_not_active"}}"#,
        ));
        server.enqueue(Reply::json(500, r#"{"error":{"message":"boom"}}"#));
        let backend = backend(&server, None);
        let turn = TurnId::new("run_x");

        assert_eq!(backend.stop(&turn).await, Err(BackendError::UnknownTurn));
        assert_eq!(backend.stop(&turn).await, Err(BackendError::UnknownTurn));
        assert_eq!(
            backend.stop(&turn).await,
            Err(BackendError::Status {
                code: 500,
                message: "boom".to_owned(),
                retry_after: None,
            })
        );
    }

    #[tokio::test]
    async fn probe_reads_the_version_and_models() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            r#"{"status":"ok","platform":"hermes-agent","version":"0.23.4"}"#,
        ));
        server.enqueue(Reply::json(
            200,
            r#"{"object":"list","data":[{"id":"hermes-agent","object":"model"},{"id":"fast","object":"model"}]}"#,
        ));

        let probe = backend(&server, Some(KEY)).probe().await.unwrap();

        assert_eq!(
            probe,
            Probe {
                models: vec!["hermes-agent".to_owned(), "fast".to_owned()],
                version: Some("0.23.4".to_owned()),
            }
        );
        let requests = server.requests();
        assert_eq!(requests[0].path, "/health");
        assert_eq!(requests[0].header("authorization"), None);
        assert_eq!(requests[1].path, "/v1/models");
        let bearer = format!("Bearer {KEY}");
        assert_eq!(requests[1].header("authorization"), Some(bearer.as_str()));
    }

    #[tokio::test]
    async fn probe_with_a_bad_key_is_unauthorized() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, r#"{"status":"ok","version":"0.23.4"}"#));
        server.enqueue(Reply::json(
            401,
            r#"{"error":{"message":"Invalid API key"}}"#,
        ));

        let error = backend(&server, Some("wrong")).probe().await.unwrap_err();

        assert_eq!(error, BackendError::Unauthorized);
    }

    #[tokio::test]
    async fn closed_port_is_unreachable() {
        let url = format!("http://127.0.0.1:{}", FakeServer::closed_port().await);
        let backend = HermesBackend::new(config(&url, Some(KEY))).unwrap();

        let error = backend.probe().await.unwrap_err();

        assert!(matches!(error, BackendError::Unreachable(_)), "{error:?}");
        assert!(!error.to_string().contains(KEY));
    }

    #[tokio::test]
    async fn trailing_v1_is_removed_from_the_base_url() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, r#"{"version":"0.23.4"}"#));
        server.enqueue(Reply::json(200, r#"{"data":[]}"#));
        let backend = HermesBackend::new(config(&format!("{}/v1/", server.url()), None)).unwrap();

        backend.probe().await.unwrap();

        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/health", "/v1/models"]);
    }

    #[tokio::test]
    async fn sessions_are_mapped() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            json!({
                "object": "list",
                "data": [
                    { "id": "s1", "source": "api_server", "model": "hermes-agent", "title": "Fix the build", "message_count": 4 },
                    { "id": "s2", "model": "", "title": null },
                    { "title": "no id" },
                ],
                "limit": 50,
                "offset": 0,
                "has_more": false,
            })
            .to_string(),
        ));

        let sessions = backend(&server, Some(KEY)).sessions().await.unwrap();

        assert_eq!(
            sessions,
            [
                RemoteSession {
                    id: SessionId::new("s1"),
                    title: Some("Fix the build".to_owned()),
                    model: Some("hermes-agent".to_owned()),
                },
                RemoteSession {
                    id: SessionId::new("s2"),
                    title: None,
                    model: None,
                },
            ]
        );
        assert_eq!(server.requests()[0].path, "/api/sessions");
    }

    #[tokio::test]
    async fn history_keeps_user_and_assistant_text() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            json!({
                "object": "list",
                "session_id": "s 1",
                "data": [
                    { "id": 1, "role": "system", "content": "Be brief." },
                    { "id": 2, "role": "user", "content": "List the files." },
                    { "id": 3, "role": "assistant", "content": "", "tool_calls": [{ "id": "call_1" }] },
                    { "id": 4, "role": "tool", "content": "a.txt", "tool_call_id": "call_1" },
                    { "id": 5, "role": "assistant", "content": "There is one file." },
                    { "id": 6, "role": "user", "content": [
                        { "type": "text", "text": "And this?" },
                        { "type": "image_url", "image_url": { "url": "data:," } },
                    ] },
                ],
                "pagination": { "limit": 500, "offset": 0, "order": "latest", "returned": 6 },
            })
            .to_string(),
        ));

        let history = backend(&server, None)
            .history(&SessionId::new("s 1"))
            .await
            .unwrap();

        assert_eq!(
            history,
            [
                Message {
                    role: Role::User,
                    content: "List the files.".to_owned(),
                    images: Vec::new(),
                },
                Message {
                    role: Role::Assistant,
                    content: "There is one file.".to_owned(),
                    images: Vec::new(),
                },
                Message {
                    role: Role::User,
                    content: "And this?".to_owned(),
                    images: Vec::new(),
                },
            ]
        );
        assert_eq!(server.requests()[0].path, "/api/sessions/s%201/messages");
    }

    #[tokio::test]
    async fn the_key_never_leaks() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, "{}"));
        let echo = format!(r#"{{"error":{{"message":"bad header Bearer {KEY}"}}}}"#);
        server.enqueue(Reply::json(400, echo));
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![event(
            0,
            json!({ "event": "run.failed", "error": format!("provider refused {KEY}") }),
        )]));
        let backend = backend(&server, Some(KEY));

        let probe_error = backend.probe().await.unwrap_err();
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        let events = collect(turn.events).await;

        assert!(
            matches!(probe_error, BackendError::Status { .. }),
            "{probe_error:?}"
        );
        assert!(!probe_error.to_string().contains(KEY), "{probe_error}");
        assert!(!format!("{probe_error:?}").contains(KEY));
        assert_eq!(
            events[1],
            at(
                0,
                BackendEvent::Error {
                    message:
                        "The backend couldn't finish the run. It said: provider refused [key]."
                            .to_owned(),
                    code: None,
                }
            )
        );
        assert!(!format!("{backend:?}").contains(KEY));
        assert!(!format!("{:?}", config("http://x", Some(KEY))).contains(KEY));
    }

    #[test]
    fn capabilities_match_hermes() {
        let backend = HermesBackend::new(config("http://127.0.0.1:1", None)).unwrap();

        assert_eq!(
            backend.capabilities(),
            &Capabilities {
                tools: ToolSupport::OnServer,
                approvals: ApprovalSupport::WhileAttached,
                stop: StopSupport::Endpoint,
                replay: ReplaySupport::BySequence,
                sessions: SessionSupport::Server,
                usage: UsageSupport::Tokens,
            }
        );
    }

    fn settled(seq: u64, output: Option<&str>, unread: Option<&str>) -> Item {
        at(
            seq,
            BackendEvent::Settled {
                output: output.map(str::to_owned),
                unread: unread.map(str::to_owned),
            },
        )
    }

    fn steer_accepted() -> Reply {
        let body = json!({ "object": "hermes.run.steer", "run_id": RUN, "accepted": true });
        Reply::json(200, body.to_string())
    }

    #[tokio::test]
    async fn steering_is_read_from_the_capability_list_once() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            json!({ "object": "hermes.capabilities", "features": { "run_steer": true } })
                .to_string(),
        ));
        let backend = backend(&server, Some(KEY));

        assert!(backend.can_steer().await);
        assert!(backend.can_steer().await);

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/capabilities");
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
    }

    #[tokio::test]
    async fn a_server_without_the_feature_or_the_list_cannot_steer() {
        for reply in [
            Reply::json(
                200,
                json!({ "features": { "run_steer": false } }).to_string(),
            ),
            Reply::json(200, json!({ "features": {} }).to_string()),
            Reply::json(404, r#"{"error":"not found"}"#),
        ] {
            let server = FakeServer::start().await;
            server.enqueue(reply);
            let backend = backend(&server, None);
            assert!(!backend.can_steer().await);
            // The answer is kept, so the server is asked once.
            assert!(!backend.can_steer().await);
            assert_eq!(server.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn a_capability_list_that_fails_is_asked_again_next_time() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(500, r#"{"error":"busy"}"#));
        server.enqueue(Reply::json(
            200,
            json!({ "features": { "run_steer": true } }).to_string(),
        ));
        let backend = backend(&server, None);

        assert!(!backend.can_steer().await);
        assert!(backend.can_steer().await);
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn steer_posts_the_text_to_the_run() {
        let server = FakeServer::start().await;
        server.enqueue(steer_accepted());
        let backend = backend(&server, Some(KEY));

        backend
            .steer(&TurnId::new(RUN), "Use the staging database")
            .await
            .unwrap();

        let request = &server.requests()[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, format!("/v1/runs/{RUN}/steer"));
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(body, json!({ "input": "Use the staging database" }));
    }

    #[tokio::test]
    async fn a_run_that_is_not_running_refuses_the_steer() {
        let refusals = [
            Reply::json(
                409,
                json!({ "error": { "code": "steer_not_accepted", "message": "Run is not running" } })
                    .to_string(),
            ),
            Reply::json(404, r#"{"error":"Run not found"}"#),
            Reply::json(
                200,
                json!({ "object": "hermes.run.steer", "run_id": RUN, "accepted": false })
                    .to_string(),
            ),
        ];
        for refusal in refusals {
            let server = FakeServer::start().await;
            server.enqueue(refusal);
            let error = backend(&server, None)
                .steer(&TurnId::new(RUN), "More")
                .await
                .unwrap_err();
            assert_eq!(error, BackendError::UnknownTurn);
        }

        let server = FakeServer::start().await;
        server.enqueue(Reply::json(400, r#"{"error":"input is required"}"#));
        let error = backend(&server, None)
            .steer(&TurnId::new(RUN), "")
            .await
            .unwrap_err();
        assert!(
            matches!(error, BackendError::Status { code: 400, .. }),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_steered_run_says_its_last_reply_at_the_end() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![
            event(0, json!({ "event": "message.delta", "delta": "First." })),
            Step::Wait(Duration::from_millis(200)),
            event(1, json!({ "event": "run.steered", "accepted": true })),
            event(2, json!({ "event": "message.delta", "delta": "Second." })),
            completed(3, "Second.", false),
        ]));
        server.enqueue(steer_accepted());
        let backend = backend(&server, None);
        let mut turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        assert_eq!(next(&mut turn).await, started());
        assert_eq!(next(&mut turn).await, text(0, "First."));
        backend.steer(&turn.id, "Also this").await.unwrap();

        assert_eq!(
            collect(turn.events).await,
            [
                text(2, "Second."),
                settled(3, Some("Second."), None),
                usage(3),
                ended(3, EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn every_terminal_event_says_what_the_run_never_read() {
        let pending = "Use staging\nAnd be quick";
        let terminals = [
            (
                json!({ "event": "run.completed", "output": "Done.", "completed": true,
                    "interrupted": false, "pending_steer": pending }),
                Some("Done."),
                ended(1, EndReason::Completed),
            ),
            (
                json!({ "event": "run.cancelled", "interrupted": true, "pending_steer": pending }),
                None,
                ended(1, EndReason::Stopped),
            ),
            (
                json!({ "event": "run.failed", "error": "boom", "pending_steer": pending }),
                None,
                at(
                    1,
                    BackendEvent::Error {
                        message: "The backend couldn't finish the run. It said: boom.".into(),
                        code: None,
                    },
                ),
            ),
        ];
        for (terminal, output, last) in terminals {
            let events = run(vec![
                event(0, json!({ "event": "message.delta", "delta": "Done." })),
                event(1, terminal),
            ])
            .await;
            assert_eq!(events[2], settled(1, output, Some(pending)));
            assert_eq!(events.last(), Some(&last));
        }
    }

    #[test]
    fn bad_base_url_is_invalid() {
        let error = HermesBackend::new(config("not a url", None)).unwrap_err();

        assert!(
            matches!(error, BackendError::InvalidRequest(_)),
            "{error:?}"
        );
    }

    fn at_handle(server: &FakeServer, handle: &str) -> HermesBackend {
        let mut config = config(&server.url(), Some(KEY));
        config.handle = Some(handle.to_owned());
        HermesBackend::new(config).unwrap()
    }

    #[tokio::test]
    async fn a_handle_puts_every_call_under_its_profile() {
        let server = FakeServer::start().await;
        server.enqueue(created(RUN));
        server.enqueue(Reply::Sse(vec![completed(0, "Hi", false)]));
        server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
        server.enqueue(Reply::json(200, r#"{"data":[],"has_more":false}"#));
        let backend = at_handle(&server, "researcher");

        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();
        collect(turn.events).await;
        assert!(backend.has_agent().await.unwrap());
        backend.list_sessions(0, 50).await.unwrap();

        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(
            paths,
            [
                "/p/researcher/v1/runs",
                "/p/researcher/v1/runs/run_test1/events",
                "/p/researcher/health",
                "/p/researcher/api/sessions?limit=50&offset=0",
            ]
        );
    }

    #[tokio::test]
    async fn an_unknown_handle_has_no_agent_and_other_failures_are_errors() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            404,
            r#"{"error":"Unknown or unconfigured profile","code":"profile_unknown"}"#,
        ));
        server.enqueue(Reply::json(200, r#"{"status":"ok","version":"0.23.4"}"#));
        server.enqueue(Reply::json(500, r#"{"error":"boom"}"#));

        assert!(!at_handle(&server, "nosuch").has_agent().await.unwrap());
        assert!(at_handle(&server, "hermes").has_agent().await.unwrap());
        let error = at_handle(&server, "ops").has_agent().await.unwrap_err();
        assert!(
            matches!(error, BackendError::Status { code: 500, .. }),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_page_of_sessions_is_read_with_its_times() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            json!({
                "object": "list",
                "data": [
                    {
                        "id": "api_1795853999_d1a12bc0",
                        "source": "api_server",
                        "title": "fork",
                        "started_at": 1_795_853_999.102_890_3,
                        "message_count": 6,
                        "parent_session_id": "local-11dc",
                        "last_active": 1_795_854_005.501_246_2,
                        "preview": "Remember the word walnut. Reply with just OK.",
                    },
                    {
                        "id": "local-11dc",
                        "source": "oneshot",
                        "title": null,
                        "started_at": 1_795_853_802.780_235,
                        "ended_at": 1_795_853_812.031_414_7,
                        "end_reason": "cli_close",
                        "message_count": 4,
                        "parent_session_id": null,
                        "last_active": 1_795_853_811.743_550_3,
                        "preview": "Remember the word walnut. Reply with just OK.",
                    },
                    { "title": "no id" },
                ],
                "limit": 200,
                "offset": 200,
                "has_more": true,
            })
            .to_string(),
        ));

        let page = backend(&server, Some(KEY))
            .list_sessions(200, 200)
            .await
            .unwrap();

        assert!(page.has_more);
        assert_eq!(
            page.sessions,
            [
                SessionSummary {
                    id: "api_1795853999_d1a12bc0".into(),
                    source: "api_server".into(),
                    title: Some("fork".into()),
                    preview: Some("Remember the word walnut. Reply with just OK.".into()),
                    message_count: 6,
                    started_at_ms: 1_795_853_999_103,
                    last_active_ms: 1_795_854_005_501,
                    parent: Some("local-11dc".into()),
                },
                SessionSummary {
                    id: "local-11dc".into(),
                    source: "oneshot".into(),
                    title: None,
                    preview: Some("Remember the word walnut. Reply with just OK.".into()),
                    message_count: 4,
                    started_at_ms: 1_795_853_802_780,
                    last_active_ms: 1_795_853_811_744,
                    parent: None,
                },
            ]
        );
        let request = &server.requests()[0];
        assert_eq!(request.path, "/api/sessions?limit=200&offset=200");
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
    }

    /// The transcript of the real copied session in the samples, with its tool call.
    pub(crate) fn sample_transcript() -> Value {
        json!({
            "object": "list",
            "session_id": "api_1795853999_d1a12bc0",
            "data": [
                { "id": 4, "role": "session_meta", "content": "{}", "timestamp": 1_795_853_802.9 },
                {
                    "id": 5, "role": "user",
                    "content": "Remember the word walnut. Reply with just OK.",
                    "tool_call_id": null, "tool_calls": null, "tool_name": null,
                    "timestamp": 1_795_853_802.993_554, "reasoning": null, "reasoning_content": null,
                },
                {
                    "id": 6, "role": "assistant", "content": "",
                    "tool_calls": [{
                        "id": "call_842f", "call_id": "call_842f", "type": "function",
                        "function": {
                            "name": "memory",
                            "arguments": "{\"target\": \"memory\", \"operations\": [{\"action\": \"add\", \"content\": \"walnut\"}]}",
                        },
                    }],
                    "timestamp": 1_795_853_811.188_520_7,
                    "finish_reason": "tool_calls",
                    "reasoning": "The user wants me to remember the word \"walnut\". Should I save…",
                    "reasoning_content": "The user wants me to remember the word \"walnut\". Should I save it to memory?",
                },
                {
                    "id": 7, "role": "tool",
                    "content": "{\"success\": true, \"done\": true, \"message\": \"Applied 1 operation(s).\"}",
                    "tool_call_id": "call_842f", "tool_name": "memory",
                    "timestamp": 1_795_853_811.204_956_8,
                },
                {
                    "id": 8, "role": "assistant", "content": "OK",
                    "timestamp": 1_795_853_811.743_550_3,
                    "reasoning": "The user just wants me to say \"OK\".",
                    "reasoning_content": "The user just wants me to say \"OK\".",
                },
                {
                    "id": 9, "role": "user",
                    "content": "Which word did I ask you to remember? Reply with just the word.",
                    "timestamp": 1_795_853_999.118_951, "display_kind": "internal_notification",
                },
                {
                    "id": 10, "role": "user",
                    "content": "[OUT-OF-BAND USER MESSAGE from the desktop app]\nJust the word, no full stop.\n[/OUT-OF-BAND USER MESSAGE]",
                    "timestamp": 1_795_854_000.0,
                },
                {
                    "id": 11, "role": "assistant", "content": "walnut",
                    "timestamp": 1_795_854_005.501_246_2,
                    "reasoning": "The memory says \"walnut.\"", "reasoning_content": null,
                },
            ],
            "pagination": { "limit": 500, "offset": 0, "order": "oldest", "returned": 8 },
        })
    }

    #[tokio::test]
    async fn a_transcript_becomes_turns_with_reasoning_tool_calls_and_results() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, sample_transcript().to_string()));

        let events = backend(&server, None)
            .transcript("api_1795853999_d1a12bc0")
            .await
            .unwrap();

        let call = ToolCallId::new("call_842f");
        let shown: Vec<BackendEvent> = events.iter().map(|read| read.event.clone()).collect();
        assert_eq!(
            shown,
            [
                BackendEvent::UserMessage {
                    text: "Remember the word walnut. Reply with just OK.".into(),
                    attachments: Vec::new(),
                    from: None,
                },
                BackendEvent::TurnStarted,
                BackendEvent::Reasoning {
                    delta: "The user wants me to remember the word \"walnut\". Should I save it to memory?".into(),
                },
                BackendEvent::ToolStarted {
                    id: call.clone(),
                    name: "memory".into(),
                    input: r#"{"operations":[{"action":"add","content":"walnut"}],"target":"memory"}"#.into(),
                },
                BackendEvent::ToolProgress {
                    id: call.clone(),
                    output: r#"{"success": true, "done": true, "message": "Applied 1 operation(s)."}"#.into(),
                },
                BackendEvent::ToolFinished {
                    id: call,
                    ok: true,
                    summary: "Applied 1 operation(s).".into(),
                },
                BackendEvent::Reasoning {
                    delta: "The user just wants me to say \"OK\".".into(),
                },
                BackendEvent::Text { delta: "OK".into() },
                BackendEvent::TurnEnded {
                    reason: EndReason::Completed,
                },
                BackendEvent::UserMessage {
                    text: "Which word did I ask you to remember? Reply with just the word.".into(),
                    attachments: Vec::new(),
                    from: None,
                },
                BackendEvent::TurnStarted,
                BackendEvent::Interjected {
                    texts: vec!["Just the word, no full stop.".into()],
                    cut: None,
                    attachments: Vec::new(),
                },
                BackendEvent::Reasoning {
                    delta: "The memory says \"walnut.\"".into(),
                },
                BackendEvent::Text {
                    delta: "walnut".into(),
                },
                BackendEvent::TurnEnded {
                    reason: EndReason::Completed,
                },
            ]
        );
        assert_eq!(events[0].at_ms, 1_795_853_802_994);
        assert_eq!(events.last().unwrap().at_ms, 1_795_854_005_501);
        assert_eq!(
            server.requests()[0].path,
            "/api/sessions/api_1795853999_d1a12bc0/messages?order=oldest&limit=500&offset=0"
        );
    }

    #[test]
    fn a_failed_tool_and_an_out_of_band_message_that_starts_a_turn_read_plainly() {
        let rows = [
            json!({
                "role": "user",
                "content": "[OUT-OF-BAND USER MESSAGE]Check the logs[/OUT-OF-BAND USER MESSAGE]",
                "timestamp": 1.0,
            }),
            json!({
                "role": "assistant", "content": "",
                "tool_calls": [{ "id": "c1", "function": { "name": "terminal", "arguments": "{\"command\": \"tail -n 50 app.log\"}" } }],
                "timestamp": 2.0,
            }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "{\"success\": false, \"error\": \"No such file\"}", "timestamp": 3.0 }),
        ];

        let events: Vec<BackendEvent> = transcript_events(&rows)
            .into_iter()
            .map(|read| read.event)
            .collect();

        assert_eq!(
            events[0],
            BackendEvent::UserMessage {
                text: "Check the logs".into(),
                attachments: Vec::new(),
                from: None,
            }
        );
        assert_eq!(
            events[2],
            BackendEvent::ToolStarted {
                id: ToolCallId::new("c1"),
                name: "terminal".into(),
                input: "tail -n 50 app.log".into(),
            }
        );
        assert_eq!(
            events[4],
            BackendEvent::ToolFinished {
                id: ToolCallId::new("c1"),
                ok: false,
                summary: "No such file".into(),
            }
        );
    }

    #[tokio::test]
    async fn a_long_transcript_is_read_page_by_page() {
        let server = FakeServer::start().await;
        let row = |n: usize| json!({ "role": if n.is_multiple_of(2) { "user" } else { "assistant" }, "content": format!("m{n}"), "timestamp": 1.0 });
        let first: Vec<Value> = (0..500).map(row).collect();
        server.enqueue(Reply::json(200, json!({ "data": first }).to_string()));
        server.enqueue(Reply::json(200, json!({ "data": [row(500)] }).to_string()));

        let events = backend(&server, None).transcript("s1").await.unwrap();

        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(
            paths,
            [
                "/api/sessions/s1/messages?order=oldest&limit=500&offset=0",
                "/api/sessions/s1/messages?order=oldest&limit=500&offset=500",
            ]
        );
        let users = events
            .iter()
            .filter(|read| matches!(read.event, BackendEvent::UserMessage { .. }))
            .count();
        assert_eq!(users, 251);
    }

    #[tokio::test]
    async fn a_copy_is_made_with_an_empty_body_and_read_back() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            201,
            json!({
                "id": "api_copy",
                "source": "api_server",
                "title": "fork",
                "parent_session_id": "local-1",
                "started_at": 10.0,
                "last_active": 10.0,
            })
            .to_string(),
        ));

        let copy = backend(&server, Some(KEY)).fork("local-1").await.unwrap();

        assert_eq!(copy.id, "api_copy");
        assert_eq!(copy.parent.as_deref(), Some("local-1"));
        let request = &server.requests()[0];
        assert_eq!(
            (request.method.as_str(), request.path.as_str()),
            ("POST", "/api/sessions/local-1/fork")
        );
        assert_eq!(request.body, "{}");
    }

    pub(crate) const TOOLSETS: &str = include_str!("../../tests/fixtures/hermes/toolsets.json");
    pub(crate) const SKILLS: &str = include_str!("../../tests/fixtures/hermes/skills.json");
    pub(crate) const SKILLS_FAULT: &str =
        include_str!("../../tests/fixtures/hermes/skills_error.json");

    #[tokio::test]
    async fn toolsets_are_read_with_plain_labels_in_the_servers_order() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, TOOLSETS));

        let toolsets = at_handle(&server, "researcher").toolsets().await.unwrap();

        assert_eq!(server.requests()[0].path, "/p/researcher/v1/toolsets");
        assert_eq!(
            server.requests()[0].header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
        assert_eq!(toolsets.len(), 26);
        assert_eq!(
            toolsets[0],
            Toolset {
                name: "web".into(),
                label: "Web Search & Scraping".into(),
                enabled: true,
                configured: true,
                tools: vec!["web_extract".into(), "web_search".into()],
            }
        );
        let vision = toolsets.iter().find(|t| t.name == "vision").unwrap();
        assert_eq!(vision.label, "Vision / Image Analysis");
        let video = toolsets.iter().find(|t| t.name == "video").unwrap();
        assert!(!video.enabled);
        let speech = toolsets.iter().find(|t| t.name == "stt").unwrap();
        assert_eq!(speech.label, "Speech-to-Text");
        assert!(speech.tools.is_empty());
        let on = toolsets.iter().filter(|t| t.enabled).count();
        assert_eq!((on, toolsets.len() - on), (14, 12));
    }

    #[tokio::test]
    async fn a_label_that_is_only_an_emoji_falls_back_to_the_name() {
        let server = FakeServer::start().await;
        let body = json!({
            "object": "list",
            "data": [
                { "name": "mystery", "label": "🧩 ", "enabled": false, "configured": false, "tools": [] },
                { "name": "bare", "enabled": true },
            ],
        });
        server.enqueue(Reply::json(200, body.to_string()));

        let toolsets = backend(&server, None).toolsets().await.unwrap();

        assert_eq!(server.requests()[0].path, "/v1/toolsets");
        assert_eq!(
            toolsets,
            [
                Toolset {
                    name: "mystery".into(),
                    label: "mystery".into(),
                    enabled: false,
                    configured: false,
                    tools: Vec::new(),
                },
                Toolset {
                    name: "bare".into(),
                    label: "bare".into(),
                    enabled: true,
                    configured: true,
                    tools: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn labels_lose_everything_before_the_first_letter_or_digit() {
        assert_eq!(plain_label("🔍 Web Search"), "Web Search");
        assert_eq!(plain_label("👁️  Vision"), "Vision");
        assert_eq!(plain_label("⏰ 3D Printing "), "3D Printing");
        assert_eq!(plain_label("Plain"), "Plain");
        assert_eq!(plain_label("🧩"), "");
    }

    #[tokio::test]
    async fn skills_are_read_with_their_categories() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, SKILLS));

        let skills = at_handle(&server, "researcher").skills().await.unwrap();

        assert_eq!(server.requests()[0].path, "/p/researcher/v1/skills");
        assert_eq!(skills.len(), 12);
        assert_eq!(skills[0].name, "yuanbao");
        assert_eq!(skills[0].category, None);
        assert_eq!(
            skills[1],
            Skill {
                name: "claude-code".into(),
                description: "Delegate coding to Claude Code CLI (features, PRs).".into(),
                category: Some("autonomous-ai-agents".into()),
            }
        );
    }

    #[tokio::test]
    async fn a_skill_list_that_fails_says_how() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(500, SKILLS_FAULT));
        server.enqueue(Reply::json(404, r#"{"error":"Not Found"}"#));

        let fault = backend(&server, None).skills().await.unwrap_err();
        let old = backend(&server, None).skills().await.unwrap_err();

        assert!(
            matches!(&fault, BackendError::Status { code: 500, message, .. } if message == "Failed to enumerate skills"),
            "{fault:?}"
        );
        assert!(
            matches!(old, BackendError::Status { code: 404, .. }),
            "{old:?}"
        );
    }
}
