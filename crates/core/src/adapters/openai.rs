//! Adapter for servers with OpenAI-compatible chat completions.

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
use tokio_util::sync::CancellationToken;

use super::http::{
    MAX_REPLY_BYTES, Unread, capped, error_message, lock, open_stream, read_body, redact,
    reply_too_large, send,
};
use crate::backend::{
    ApprovalSupport, Backend, BackendError, Capabilities, ImagePart, Message, Probe,
    ReasoningEffort, ReplaySupport, Role, Secret, SessionSupport, StopOutcome, StopSupport,
    ToolSupport, Turn, TurnRequest, UsageSupport, with_said,
};
use crate::event::{BackendEvent, EndReason, Envelope, Usage};
use crate::ids::TurnId;

/// How many idle timeouts a reply may take to start. Servers for local models often send
/// nothing, not even headers, until the first token, which can take minutes while a model
/// loads or reads a long conversation.
pub const START_WAIT_FACTOR: u32 = 5;

#[derive(Clone, Debug)]
pub struct OpenAiConfig {
    /// Includes the version path, for example "http://192.168.1.30:8000/v1".
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub default_model: Option<String>,
    pub connect_timeout: Duration,
    /// How long a call that is not a stream may take, from sending it to its last byte.
    pub call_timeout: Duration,
    /// How long a streaming reply may send nothing before the turn fails. Its start may take
    /// `START_WAIT_FACTOR` times as long.
    pub idle_timeout: Duration,
}

#[derive(Debug)]
pub struct OpenAiBackend {
    base_url: String,
    api_key: Option<Secret>,
    default_model: Option<String>,
    call_timeout: Duration,
    idle_timeout: Duration,
    client: reqwest::Client,
    capabilities: Capabilities,
    turns: Arc<Mutex<Turns>>,
}

/// The running turns, each with the token that stops it.
type Turns = HashMap<TurnId, CancellationToken>;

static NEXT_TURN: AtomicU64 = AtomicU64::new(1);

/// A turn id no other adapter or launch hands out. Usage is kept by it, so a repeat would
/// replace an earlier turn's.
fn turn_id() -> TurnId {
    let count = NEXT_TURN.fetch_add(1, Ordering::Relaxed);
    // `RandomState` keys come from the operating system's randomness.
    let random = |part: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(count);
        hasher.write_u64(part);
        hasher.finish()
    };
    TurnId::new(format!("openai-turn-{:016x}{:016x}", random(0), random(1)))
}

impl OpenAiBackend {
    pub fn new(config: OpenAiConfig) -> Result<Self, BackendError> {
        let base_url = config.base_url.trim_end_matches('/').to_owned();
        reqwest::Url::parse(&base_url).map_err(|_| {
            BackendError::InvalidRequest("The address isn't a valid URL.".to_owned())
        })?;
        let client = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .build()
            .map_err(|_| {
                BackendError::InvalidRequest("The connection couldn't be set up.".to_owned())
            })?;
        Ok(Self {
            base_url,
            api_key: config.api_key,
            default_model: config.default_model,
            call_timeout: config.call_timeout,
            idle_timeout: config.idle_timeout,
            client,
            capabilities: Capabilities {
                tools: ToolSupport::None,
                approvals: ApprovalSupport::None,
                stop: StopSupport::DropStream,
                replay: ReplaySupport::None,
                sessions: SessionSupport::Client,
                usage: UsageSupport::Tokens,
            },
            turns: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let builder = self
            .client
            .request(method, format!("{}{path}", self.base_url));
        match &self.api_key {
            Some(key) => builder.header(AUTHORIZATION, format!("Bearer {}", key.expose())),
            None => builder,
        }
    }

    fn body(&self, request: &TurnRequest) -> Result<Value, BackendError> {
        let model = request
            .model
            .as_ref()
            .or(self.default_model.as_ref())
            .ok_or_else(|| {
                BackendError::InvalidRequest("Choose a model for this bot first.".to_owned())
            })?;

        let mut messages: Vec<Value> = request
            .instructions
            .iter()
            .map(|text| json!({ "role": "system", "content": text }))
            .collect();
        // A message that got no reply goes out with the new one, since some servers refuse two
        // in a row from one side.
        let (unanswered, earlier) = match request.history.split_last() {
            Some((last, earlier)) if last.role == Role::User => (last.clone(), earlier),
            _ => (Message::new(Role::User, ""), request.history.as_slice()),
        };
        messages.extend(earlier.iter().map(message_json));
        messages.push(message_json(&with_new(unanswered, request)));

        let mut body = Map::new();
        body.insert("model".to_owned(), json!(model));
        body.insert("messages".to_owned(), Value::Array(messages));
        body.insert("stream".to_owned(), json!(true));
        body.insert(
            "stream_options".to_owned(),
            json!({ "include_usage": true }),
        );
        if let Some(effort) = request.reasoning_effort {
            body.insert("reasoning_effort".to_owned(), json!(effort.word()));
        }
        if let Some(max) = request.max_output_tokens {
            body.insert("max_tokens".to_owned(), json!(max));
        }
        Ok(Value::Object(body))
    }
}

#[async_trait]
impl Backend for OpenAiBackend {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn probe(&self) -> Result<Probe, BackendError> {
        let response = send(
            self.request(reqwest::Method::GET, "/models")
                .timeout(self.call_timeout),
            self.api_key.as_ref(),
        )
        .await?;
        let body = read_body(response, MAX_REPLY_BYTES).await?;
        let list: Value = serde_json::from_slice(&body).map_err(|e| {
            BackendError::Protocol(format!("the model list is not valid JSON: {e}"))
        })?;
        let data = list
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| BackendError::Protocol("the model list has no `data` array".into()))?;
        let models = data
            .iter()
            .filter_map(|model| model.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        Ok(Probe {
            models,
            version: None,
        })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        let body = self.body(&request)?;
        let response = open_stream(
            self.request(reqwest::Method::POST, "/chat/completions")
                .json(&body),
            self.api_key.as_ref(),
            self.idle_timeout * START_WAIT_FACTOR,
        )
        .await
        .map_err(|error| effort_refusal(error, request.reasoning_effort))?;

        let id = turn_id();
        let cancel = CancellationToken::new();
        lock(&self.turns).insert(id.clone(), cancel.clone());

        let last_byte = Arc::new(Mutex::new(Instant::now()));
        let seen = last_byte.clone();
        let unread = Arc::new(Unread::default());
        let bytes = response
            .bytes_stream()
            .inspect(move |_| *lock(&seen) = Instant::now());
        let state = TurnStream {
            sse: Some(Box::pin(capped(bytes, unread.clone()).eventsource())),
            unread,
            last_byte,
            idle_timeout: self.idle_timeout,
            cancel,
            registration: Some(Registration {
                turns: self.turns.clone(),
                id: id.clone(),
            }),
            api_key: self.api_key.clone(),
            pending: VecDeque::from([Ok(Envelope::new(BackendEvent::TurnStarted))]),
            usage: None,
            finish: None,
        };
        let events = futures_util::stream::unfold(state, |mut state| async move {
            let item = state.next_item().await?;
            Some((item, state))
        });

        Ok(Turn {
            id,
            session: None,
            events: Box::pin(events),
        })
    }

    /// Nothing exists on the server until it answers, so dropping the request stops the turn.
    fn drops_unanswered(&self) -> bool {
        true
    }

    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        let cancel = lock(&self.turns)
            .remove(turn)
            .ok_or(BackendError::UnknownTurn)?;
        cancel.cancel();
        Ok(StopOutcome::Dropped)
    }
}

type SseStream =
    Pin<Box<dyn Stream<Item = Result<Event, EventStreamError<reqwest::Error>>> + Send>>;

/// The state behind one turn's event stream.
struct TurnStream {
    /// The open reply. Set to `None` once the turn is over, which closes the connection.
    sse: Option<SseStream>,
    /// When the reply last delivered any bytes, comments and partial lines included.
    last_byte: Arc<Mutex<Instant>>,
    /// Bytes received since the last whole event.
    unread: Arc<Unread>,
    idle_timeout: Duration,
    cancel: CancellationToken,
    registration: Option<Registration>,
    api_key: Option<Secret>,
    /// Items ready to hand out, since one chunk can produce several.
    pending: VecDeque<Result<Envelope, BackendError>>,
    usage: Option<Usage>,
    finish: Option<EndReason>,
}

enum Incoming {
    Stopped,
    Idle,
    Sse(Option<Result<Event, EventStreamError<reqwest::Error>>>),
}

impl TurnStream {
    async fn next_item(&mut self) -> Option<Result<Envelope, BackendError>> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Some(item);
            }
            let deadline = *lock(&self.last_byte) + self.idle_timeout;
            let sse = self.sse.as_mut()?;
            let incoming = tokio::select! {
                biased;
                () = self.cancel.cancelled() => Incoming::Stopped,
                next = sse.next() => Incoming::Sse(next),
                () = tokio::time::sleep_until(deadline) => Incoming::Idle,
            };
            match incoming {
                Incoming::Stopped => self.end(EndReason::Stopped),
                // Bytes that didn't complete an event still count, so check before failing.
                Incoming::Idle => {
                    if lock(&self.last_byte).elapsed() >= self.idle_timeout {
                        self.fail(BackendError::Stalled);
                    }
                }
                Incoming::Sse(Some(Ok(event))) => {
                    self.unread.event();
                    self.handle_data(&event.data);
                }
                Incoming::Sse(Some(Err(EventStreamError::Transport(_)))) => {
                    self.fail(BackendError::Dropped);
                }
                Incoming::Sse(Some(Err(e))) => {
                    let message = redact(self.api_key.as_ref(), format!("bad event stream: {e}"));
                    self.fail(BackendError::Protocol(message));
                }
                Incoming::Sse(None) if self.unread.cut_short() => self.fail(reply_too_large()),
                Incoming::Sse(None) => match self.finish {
                    Some(reason) => self.end(reason),
                    None => self.fail(BackendError::Dropped),
                },
            }
        }
    }

    fn handle_data(&mut self, data: &str) {
        let data = data.trim();
        if data.is_empty() {
            return;
        }
        if data == "[DONE]" {
            self.end(self.finish.unwrap_or(EndReason::Completed));
            return;
        }
        let chunk: Value = match serde_json::from_str(data) {
            Ok(chunk) => chunk,
            Err(e) => {
                self.fail(BackendError::Protocol(format!(
                    "a stream chunk is not valid JSON: {e}"
                )));
                return;
            }
        };

        if let Some(error) = chunk.get("error").filter(|error| !error.is_null()) {
            let said = redact(self.api_key.as_ref(), error_message(error));
            let message = with_said("The backend reported an error.", &said);
            let code = error
                .get("code")
                .and_then(Value::as_u64)
                .and_then(|code| u16::try_from(code).ok());
            self.pending
                .push_back(Ok(Envelope::new(BackendEvent::Error { message, code })));
            self.close();
            return;
        }

        let choice = chunk.get("choices").and_then(|choices| choices.get(0));
        if let Some(delta) = choice.and_then(|choice| choice.get("delta")) {
            let reasoning = non_empty(delta.get("reasoning_content"))
                .or_else(|| non_empty(delta.get("reasoning")));
            if let Some(delta) = reasoning {
                self.emit(BackendEvent::Reasoning { delta });
            }
            if let Some(delta) = non_empty(delta.get("content")) {
                self.emit(BackendEvent::Text { delta });
            }
        }
        if let Some(reason) = choice
            .and_then(|choice| choice.get("finish_reason"))
            .and_then(Value::as_str)
        {
            self.finish = Some(match reason {
                "length" => EndReason::Truncated,
                _ => EndReason::Completed,
            });
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| usage.is_object()) {
            self.usage = Some(parse_usage(usage));
        }
    }

    fn emit(&mut self, event: BackendEvent) {
        self.pending.push_back(Ok(Envelope::new(event)));
    }

    /// Queues the usage, if any, and the end of the turn.
    fn end(&mut self, reason: EndReason) {
        if let Some(usage) = self.usage {
            self.emit(BackendEvent::Usage(usage));
        }
        self.emit(BackendEvent::TurnEnded { reason });
        self.close();
    }

    fn fail(&mut self, error: BackendError) {
        self.pending.push_back(Err(error));
        self.close();
    }

    /// Drops the connection and forgets the turn. Queued items are still handed out.
    fn close(&mut self) {
        self.sse = None;
        self.registration = None;
    }
}

/// Removes a turn from the running set when dropped.
struct Registration {
    turns: Arc<Mutex<Turns>>,
    id: TurnId,
}

impl Drop for Registration {
    fn drop(&mut self) {
        lock(&self.turns).remove(&self.id);
    }
}

fn message_json(message: &Message) -> Value {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    json!({ "role": role, "content": content_json(&message.content, &message.images) })
}

/// The person's unanswered message with the new one after it, a blank line apart.
fn with_new(mut message: Message, request: &TurnRequest) -> Message {
    if !message.content.is_empty() && !request.text.is_empty() {
        message.content.push_str("\n\n");
    }
    message.content.push_str(&request.text);
    message.images.extend_from_slice(&request.images);
    message
}

/// A message's content: plain text, or a text part followed by image parts when it has images.
pub(super) fn content_json(text: &str, images: &[ImagePart]) -> Value {
    if images.is_empty() {
        return json!(text);
    }
    let text = (!text.is_empty()).then(|| json!({ "type": "text", "text": text }));
    let images = images
        .iter()
        .map(|image| json!({ "type": "image_url", "image_url": { "url": image.data_url() } }));
    Value::Array(text.into_iter().chain(images).collect())
}

/// What to do when the server refused a turn over its thinking effort.
pub const REFUSED_EFFORT: &str = "The server refused the thinking effort this bot asks for. Set the bot's thinking effort back to Default, then try again.";

/// Reads a refused request as a refusal of its thinking effort when it carried one and the
/// server's reason names it. Any other error is left as it is.
fn effort_refusal(error: BackendError, effort: Option<ReasoningEffort>) -> BackendError {
    let BackendError::Status { code, message, .. } = &error else {
        return error;
    };
    let said = message.to_ascii_lowercase();
    let names_it = said.contains("reasoning") || said.contains("effort");
    if effort.is_some() && matches!(code, 400 | 422) && names_it {
        BackendError::InvalidRequest(crate::backend::with_said(REFUSED_EFFORT, message))
    } else {
        error
    }
}

fn non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_usage(usage: &Value) -> Usage {
    let count = |path: &[&str]| {
        path.iter()
            .try_fold(usage, |value, key| value.get(key))
            .and_then(Value::as_u64)
    };
    Usage {
        input_tokens: count(&["prompt_tokens"]),
        output_tokens: count(&["completion_tokens"]),
        reasoning_tokens: count(&["completion_tokens_details", "reasoning_tokens"]),
        cached_input_tokens: count(&["prompt_tokens_details", "cached_tokens"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{FakeServer, Reply, Step};

    const KEY: &str = "sk-test-very-secret-123";

    fn config(url: &str, key: Option<&str>) -> OpenAiConfig {
        OpenAiConfig {
            base_url: format!("{url}/v1"),
            api_key: key.map(Secret::new),
            default_model: Some("small-model".to_owned()),
            connect_timeout: Duration::from_secs(2),
            call_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(2),
        }
    }

    fn backend(server: &FakeServer, key: Option<&str>) -> OpenAiBackend {
        OpenAiBackend::new(config(&server.url(), key)).unwrap()
    }

    async fn collect(turn: Turn) -> Vec<Result<BackendEvent, BackendError>> {
        turn.events
            .map(|item| item.map(|envelope| envelope.event))
            .collect()
            .await
    }

    async fn next_event(turn: &mut Turn) -> Result<BackendEvent, BackendError> {
        let item = turn.events.next().await.unwrap();
        item.map(|envelope| envelope.event)
    }

    fn text(delta: &str) -> String {
        json!({ "choices": [{ "index": 0, "delta": { "content": delta }, "finish_reason": null }] })
            .to_string()
    }

    fn finish(reason: &str) -> String {
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }] }).to_string()
    }

    fn ok(event: BackendEvent) -> Result<BackendEvent, BackendError> {
        Ok(event)
    }

    fn text_event(delta: &str) -> Result<BackendEvent, BackendError> {
        ok(BackendEvent::Text {
            delta: delta.to_owned(),
        })
    }

    fn ended(reason: EndReason) -> Result<BackendEvent, BackendError> {
        ok(BackendEvent::TurnEnded { reason })
    }

    #[tokio::test]
    async fn probe_lists_models_and_sends_the_key() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(
            200,
            r#"{"object":"list","data":[{"id":"small-model"},{"id":"large-model"}]}"#,
        ));

        let probe = backend(&server, Some(KEY)).probe().await.unwrap();

        assert_eq!(probe.models, ["small-model", "large-model"]);
        assert_eq!(probe.version, None);
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/models");
        let expected = format!("Bearer {KEY}");
        assert_eq!(requests[0].header("authorization"), Some(expected.as_str()));
    }

    #[tokio::test]
    async fn probe_without_a_key_sends_no_authorization() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, r#"{"data":[]}"#));

        let probe = backend(&server, None).probe().await.unwrap();

        assert!(probe.models.is_empty());
        assert_eq!(server.requests()[0].header("authorization"), None);
    }

    #[tokio::test]
    async fn probe_401_is_unauthorized() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(401, r#"{"error":{"message":"bad key"}}"#));

        let error = backend(&server, Some(KEY)).probe().await.unwrap_err();

        assert_eq!(error, BackendError::Unauthorized);
    }

    #[tokio::test]
    async fn probe_403_is_unauthorized() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(403, "forbidden"));

        let error = backend(&server, Some(KEY)).probe().await.unwrap_err();

        assert_eq!(error, BackendError::Unauthorized);
    }

    #[tokio::test]
    async fn probe_429_carries_retry_after() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Json {
            status: 429,
            headers: vec![("Retry-After".to_owned(), "7".to_owned())],
            body: r#"{"error":{"message":"slow down"}}"#.to_owned(),
        });

        let error = backend(&server, None).probe().await.unwrap_err();

        assert_eq!(
            error,
            BackendError::Status {
                code: 429,
                message: "slow down".to_owned(),
                retry_after: Some(Duration::from_secs(7)),
            }
        );
    }

    #[tokio::test]
    async fn probe_unparseable_body_is_protocol() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(200, "<html>not json</html>"));

        let error = backend(&server, None).probe().await.unwrap_err();

        assert!(matches!(error, BackendError::Protocol(_)), "{error:?}");
    }

    #[tokio::test]
    async fn status_message_is_cut_to_200_characters() {
        let server = FakeServer::start().await;
        let body = json!({ "error": { "message": "x".repeat(500) } });
        server.enqueue(Reply::json(500, body.to_string()));

        let error = backend(&server, None).probe().await.unwrap_err();

        let BackendError::Status { message, .. } = error else {
            panic!("expected a status error, got {error:?}");
        };
        assert_eq!(message.len(), 200);
    }

    #[tokio::test]
    async fn closed_port_is_unreachable() {
        let url = format!("http://127.0.0.1:{}", FakeServer::closed_port().await);
        let backend = OpenAiBackend::new(config(&url, Some(KEY))).unwrap();

        let error = backend.probe().await.unwrap_err();

        assert!(matches!(error, BackendError::Unreachable(_)), "{error:?}");
        assert!(!error.to_string().contains(KEY));
    }

    #[tokio::test]
    async fn submit_maps_a_reasoning_stream() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(
                r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"Thinking it over.","content":""},"finish_reason":null}]}"#,
            ),
            Step::data(
                r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"","content":"Hello there."},"finish_reason":null}]}"#,
            ),
            Step::data(
                r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
            ),
            Step::data(
                r#"{"id":"c1","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":58,"completion_tokens":24,"total_tokens":82,"completion_tokens_details":{"reasoning_tokens":24}}}"#,
            ),
            Step::done(),
        ]));

        let turn = backend(&server, Some(KEY))
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(turn.session, None);
        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                ok(BackendEvent::Reasoning {
                    delta: "Thinking it over.".to_owned()
                }),
                text_event("Hello there."),
                ok(BackendEvent::Usage(Usage {
                    input_tokens: Some(58),
                    output_tokens: Some(24),
                    reasoning_tokens: Some(24),
                    cached_input_tokens: None,
                })),
                ended(EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn submit_sends_the_full_request() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::done()]));
        let mut request = TurnRequest::new("And now?");
        request.history = vec![
            Message {
                role: Role::System,
                content: "Be brief.".to_owned(),
                images: Vec::new(),
            },
            Message {
                role: Role::User,
                content: "Hello".to_owned(),
                images: Vec::new(),
            },
            Message {
                role: Role::Assistant,
                content: "Hi.".to_owned(),
                images: Vec::new(),
            },
        ];
        request.model = Some("large-model".to_owned());
        request.reasoning_effort = Some(ReasoningEffort::Xhigh);
        request.max_output_tokens = Some(256);

        let turn = backend(&server, Some(KEY)).submit(request).await.unwrap();
        collect(turn).await;

        let recorded = &server.requests()[0];
        assert_eq!(recorded.method, "POST");
        assert_eq!(recorded.path, "/v1/chat/completions");
        let body: Value = serde_json::from_str(&recorded.body).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "large-model",
                "messages": [
                    { "role": "system", "content": "Be brief." },
                    { "role": "user", "content": "Hello" },
                    { "role": "assistant", "content": "Hi." },
                    { "role": "user", "content": "And now?" },
                ],
                "stream": true,
                "stream_options": { "include_usage": true },
                "reasoning_effort": "xhigh",
                "max_tokens": 256,
            })
        );
    }

    #[tokio::test]
    async fn submit_omits_unset_options_and_uses_the_default_model() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::done()]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();
        collect(turn).await;

        let recorded = &server.requests()[0];
        assert_eq!(recorded.header("authorization"), None);
        let body: Value = serde_json::from_str(&recorded.body).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "small-model",
                "messages": [{ "role": "user", "content": "Hi" }],
                "stream": true,
                "stream_options": { "include_usage": true },
            })
        );
    }

    /// The request body the server received for each submit.
    async fn bodies(server: &FakeServer, requests: Vec<TurnRequest>) -> Vec<Value> {
        let backend = backend(server, None);
        for request in requests {
            server.enqueue(Reply::Sse(vec![Step::done()]));
            collect(backend.submit(request).await.unwrap()).await;
        }
        server
            .requests()
            .iter()
            .map(|recorded| serde_json::from_str(&recorded.body).unwrap())
            .collect()
    }

    fn later_turn(instructions: Option<&str>) -> TurnRequest {
        let mut request = TurnRequest::new("And now?");
        request.history = vec![
            Message {
                role: Role::User,
                content: "Hello".to_owned(),
                images: Vec::new(),
            },
            Message {
                role: Role::Assistant,
                content: "Hi.".to_owned(),
                images: Vec::new(),
            },
        ];
        request.instructions = instructions.map(str::to_owned);
        request
    }

    #[tokio::test]
    async fn instructions_go_first_as_a_system_message_on_every_turn() {
        let server = FakeServer::start().await;
        let mut first = TurnRequest::new("Hello");
        first.instructions = Some("Your name is Fern.\n\nBe brief.".to_owned());

        let sent = bodies(&server, vec![first, later_turn(Some("Your name is Fern."))]).await;

        assert_eq!(
            sent[0],
            json!({
                "model": "small-model",
                "messages": [
                    { "role": "system", "content": "Your name is Fern.\n\nBe brief." },
                    { "role": "user", "content": "Hello" },
                ],
                "stream": true,
                "stream_options": { "include_usage": true },
            })
        );
        assert_eq!(
            sent[1],
            json!({
                "model": "small-model",
                "messages": [
                    { "role": "system", "content": "Your name is Fern." },
                    { "role": "user", "content": "Hello" },
                    { "role": "assistant", "content": "Hi." },
                    { "role": "user", "content": "And now?" },
                ],
                "stream": true,
                "stream_options": { "include_usage": true },
            })
        );
    }

    #[tokio::test]
    async fn a_message_after_an_unanswered_one_goes_out_with_it_as_one() {
        let server = FakeServer::start().await;
        let image = |byte| ImagePart {
            media_type: "image/png".to_owned(),
            bytes: vec![byte],
        };
        let unanswered = |content: &str, images| {
            let mut request = later_turn(None);
            request.history.push(Message {
                role: Role::User,
                content: content.to_owned(),
                images,
            });
            request
        };
        let words = unanswered("Look", Vec::new());
        let mut both = unanswered("Look", vec![image(1)]);
        both.images = vec![image(2)];
        let image_alone = unanswered("", vec![image(1)]);

        let sent = bodies(&server, vec![words, both, image_alone]).await;

        let asked = |content: Value| {
            json!([
                { "role": "user", "content": "Hello" },
                { "role": "assistant", "content": "Hi." },
                { "role": "user", "content": content },
            ])
        };
        let part = |text: &str| json!({ "type": "text", "text": text });
        let picture =
            |byte| json!({ "type": "image_url", "image_url": { "url": image(byte).data_url() } });
        assert_eq!(sent[0]["messages"], asked(json!("Look\n\nAnd now?")));
        assert_eq!(
            sent[1]["messages"],
            asked(json!([part("Look\n\nAnd now?"), picture(1), picture(2)]))
        );
        assert_eq!(
            sent[2]["messages"],
            asked(json!([part("And now?"), picture(1)]))
        );
    }

    #[tokio::test]
    async fn no_instructions_add_no_system_message() {
        let server = FakeServer::start().await;

        let sent = bodies(&server, vec![TurnRequest::new("Hello"), later_turn(None)]).await;

        assert_eq!(
            sent[0]["messages"],
            json!([{ "role": "user", "content": "Hello" }])
        );
        assert_eq!(
            sent[1]["messages"],
            json!([
                { "role": "user", "content": "Hello" },
                { "role": "assistant", "content": "Hi." },
                { "role": "user", "content": "And now?" },
            ])
        );
    }

    #[tokio::test]
    async fn submit_without_a_model_is_invalid() {
        let server = FakeServer::start().await;
        let mut config = config(&server.url(), None);
        config.default_model = None;
        let backend = OpenAiBackend::new(config).unwrap();

        let error = backend.submit(TurnRequest::new("Hi")).await.err().unwrap();

        assert!(
            matches!(error, BackendError::InvalidRequest(_)),
            "{error:?}"
        );
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn length_finish_is_truncated() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(r#"{"choices":[{"delta":{"reasoning":"Hmm"}}]}"#),
            Step::data(text("Once upon")),
            Step::data(finish("length")),
            Step::done(),
        ]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Story"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                ok(BackendEvent::Reasoning {
                    delta: "Hmm".to_owned()
                }),
                text_event("Once upon"),
                ended(EndReason::Truncated),
            ]
        );
    }

    #[tokio::test]
    async fn clean_end_after_finish_reason_completes() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(text("Done")),
            Step::data(finish("stop")),
        ]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Done"),
                ended(EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn only_done_completes() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::done()]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [ok(BackendEvent::TurnStarted), ended(EndReason::Completed)]
        );
    }

    #[tokio::test]
    async fn dropped_mid_reply_is_dropped() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::data(text("Half a")), Step::Drop]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Half a"),
                Err(BackendError::Dropped),
            ]
        );
    }

    #[tokio::test]
    async fn clean_end_without_finish_is_dropped() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::data(text("Half a"))]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Half a"),
                Err(BackendError::Dropped),
            ]
        );
    }

    #[tokio::test]
    async fn stop_ends_the_turn_as_stopped() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(
                r#"{"choices":[{"delta":{"content":"Start"}}],"usage":{"prompt_tokens":5}}"#,
            ),
            Step::Wait(Duration::from_secs(30)),
            Step::data(text("never sent")),
            Step::done(),
        ]));
        let backend = backend(&server, None);
        let mut turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(next_event(&mut turn).await, ok(BackendEvent::TurnStarted));
        assert_eq!(next_event(&mut turn).await, text_event("Start"));
        assert_eq!(backend.stop(&turn.id).await, Ok(StopOutcome::Dropped));

        let rest = collect(turn).await;
        assert_eq!(
            rest,
            [
                ok(BackendEvent::Usage(Usage {
                    input_tokens: Some(5),
                    ..Usage::default()
                })),
                ended(EndReason::Stopped),
            ]
        );
    }

    #[tokio::test]
    async fn second_stop_is_unknown_turn() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::Wait(Duration::from_secs(30))]));
        let backend = backend(&server, None);
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(backend.stop(&turn.id).await, Ok(StopOutcome::Dropped));
        assert_eq!(backend.stop(&turn.id).await, Err(BackendError::UnknownTurn));
        assert_eq!(
            collect(turn).await,
            [ok(BackendEvent::TurnStarted), ended(EndReason::Stopped)]
        );
    }

    #[tokio::test]
    async fn finished_or_dropped_turns_are_forgotten() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::done()]));
        server.enqueue(Reply::Sse(vec![Step::Wait(Duration::from_secs(30))]));
        let backend = backend(&server, None);

        let finished = backend.submit(TurnRequest::new("One")).await.unwrap();
        let id = finished.id.clone();
        collect(finished).await;
        assert_eq!(backend.stop(&id).await, Err(BackendError::UnknownTurn));

        let abandoned = backend.submit(TurnRequest::new("Two")).await.unwrap();
        let id = abandoned.id.clone();
        drop(abandoned);
        assert_eq!(backend.stop(&id).await, Err(BackendError::UnknownTurn));

        assert!(lock(&backend.turns).is_empty());
    }

    #[tokio::test]
    async fn turn_ids_are_unique() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![Step::done()]));
        server.enqueue(Reply::Sse(vec![Step::done()]));
        let backend = backend(&server, None);

        let first = backend.submit(TurnRequest::new("One")).await.unwrap();
        let second = backend.submit(TurnRequest::new("Two")).await.unwrap();

        assert_ne!(first.id, second.id);
    }

    #[tokio::test]
    async fn error_chunk_becomes_an_error_event() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(text("Partial")),
            Step::data(r#"{"error":{"message":"model crashed","code":500}}"#),
            Step::data(text("ignored")),
            Step::done(),
        ]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Partial"),
                ok(BackendEvent::Error {
                    message: "The backend reported an error. It said: model crashed.".to_owned(),
                    code: Some(500),
                }),
            ]
        );
    }

    #[tokio::test]
    async fn submit_429_carries_the_json_message() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Json {
            status: 429,
            headers: vec![("Retry-After".to_owned(), "3".to_owned())],
            body: r#"{"error":{"message":"queue is full","type":"rate_limit"}}"#.to_owned(),
        });

        let error = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .err()
            .unwrap();

        assert_eq!(
            error,
            BackendError::Status {
                code: 429,
                message: "queue is full".to_owned(),
                retry_after: Some(Duration::from_secs(3)),
            }
        );
    }

    #[tokio::test]
    async fn malformed_chunk_is_protocol() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(text("Fine")),
            Step::data("{not json"),
            Step::done(),
        ]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();
        let events = collect(turn).await;

        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(events[1], text_event("Fine"));
        assert!(
            matches!(events[2], Err(BackendError::Protocol(_))),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn comments_crlf_empty_events_and_split_chunks_are_handled() {
        let server = FakeServer::start().await;
        let first = text("Hel");
        let (head, tail) = first.split_at(10);
        server.enqueue(Reply::Sse(vec![
            Step::Send(": ping\r\n\r\n".to_owned()),
            Step::Send(format!("data: {head}")),
            Step::Send(format!("{tail}\r\n\r\n")),
            Step::Send("data:\r\n\r\n".to_owned()),
            Step::Send(format!(": keep-alive\r\ndata: {}\r\n\r\n", text("lo"))),
            Step::Send(format!("data: {}\r\n\r\n", finish("stop"))),
            Step::Send("data: [DONE]\r\n\r\n".to_owned()),
        ]));

        let turn = backend(&server, None)
            .submit(TurnRequest::new("Hi"))
            .await
            .unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Hel"),
                text_event("lo"),
                ended(EndReason::Completed),
            ]
        );
    }

    #[tokio::test]
    async fn the_key_never_leaks() {
        let server = FakeServer::start().await;
        let echo = format!(r#"{{"error":{{"message":"bad header Bearer {KEY}"}}}}"#);
        server.enqueue(Reply::json(400, echo.clone()));
        server.enqueue(Reply::json(400, format!("plain text {KEY}")));
        let backend = backend(&server, Some(KEY));

        let first = backend.probe().await.unwrap_err();
        let second = backend.probe().await.unwrap_err();

        for error in [first, second] {
            assert!(matches!(error, BackendError::Status { .. }), "{error:?}");
            assert!(!error.to_string().contains(KEY), "{error}");
            assert!(!format!("{error:?}").contains(KEY), "{error:?}");
        }
        assert!(!format!("{backend:?}").contains(KEY));
        assert!(!format!("{:?}", config("http://x", Some(KEY))).contains(KEY));
    }

    #[test]
    fn capabilities_match_a_plain_chat_server() {
        let backend = OpenAiBackend::new(config("http://127.0.0.1:1", None)).unwrap();

        assert_eq!(
            backend.capabilities(),
            &Capabilities {
                tools: ToolSupport::None,
                approvals: ApprovalSupport::None,
                stop: StopSupport::DropStream,
                replay: ReplaySupport::None,
                sessions: SessionSupport::Client,
                usage: UsageSupport::Tokens,
            }
        );
    }

    #[tokio::test]
    async fn a_silent_stream_stalls() {
        let server = FakeServer::start().await;
        server.enqueue(Reply::Sse(vec![
            Step::data(text("Start")),
            Step::Wait(Duration::from_millis(400)),
            Step::data(text("too late")),
            Step::done(),
        ]));
        let mut config = config(&server.url(), None);
        config.idle_timeout = Duration::from_millis(40);
        let backend = OpenAiBackend::new(config).unwrap();
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Start"),
                Err(BackendError::Stalled),
            ]
        );
        assert!(lock(&backend.turns).is_empty());
    }

    #[tokio::test]
    async fn a_stream_that_keeps_sending_does_not_stall() {
        let server = FakeServer::start().await;
        let mut steps = Vec::new();
        for _ in 0..8 {
            steps.push(Step::Wait(Duration::from_millis(20)));
            // A comment line carries no event but still shows the server is alive.
            steps.push(Step::Send(": keep-alive\n\n".to_owned()));
        }
        steps.push(Step::data(text("Done")));
        steps.push(Step::done());
        server.enqueue(Reply::Sse(steps));
        let mut config = config(&server.url(), None);
        config.idle_timeout = Duration::from_millis(80);
        let backend = OpenAiBackend::new(config).unwrap();
        let turn = backend.submit(TurnRequest::new("Hi")).await.unwrap();

        assert_eq!(
            collect(turn).await,
            [
                ok(BackendEvent::TurnStarted),
                text_event("Done"),
                ended(EndReason::Completed),
            ]
        );
    }

    async fn refusal(effort: Option<ReasoningEffort>, body: &str) -> BackendError {
        let server = FakeServer::start().await;
        server.enqueue(Reply::json(400, body));
        let mut request = TurnRequest::new("Hi");
        request.reasoning_effort = effort;
        match backend(&server, None).submit(request).await {
            Ok(_) => panic!("the turn was accepted"),
            Err(error) => error,
        }
    }

    #[tokio::test]
    async fn a_refused_effort_says_to_set_it_back_to_default() {
        let said = r#"{"error":{"message":"Unsupported parameter: 'reasoning_effort' is not supported with this model."}}"#;
        let error = refusal(Some(ReasoningEffort::High), said).await;
        assert_eq!(
            error.to_string(),
            format!(
                "{REFUSED_EFFORT} It said: Unsupported parameter: 'reasoning_effort' is not supported with this model."
            )
        );
    }

    #[tokio::test]
    async fn only_a_refusal_that_names_the_effort_is_read_as_one() {
        let unrelated = r#"{"error":{"message":"The model is not loaded."}}"#;
        let error = refusal(Some(ReasoningEffort::High), unrelated).await;
        assert!(
            matches!(error, BackendError::Status { code: 400, .. }),
            "{error:?}"
        );

        let named = r#"{"error":{"message":"reasoning_effort is unknown"}}"#;
        let error = refusal(None, named).await;
        assert!(
            matches!(error, BackendError::Status { code: 400, .. }),
            "{error:?}"
        );
    }
}
