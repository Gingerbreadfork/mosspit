//! One running program spoken to in JSON-RPC over its pipes: calls and their answers, and
//! the program's own messages routed to the conversation they belong to.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::transport::{Line, Lines, Pipes};
use crate::adapters::http::{MAX_LINE_BYTES, lock, reply_too_large};
use crate::backend::BackendError;

/// How long a stopped program has to end by itself.
const STOP_WAIT: Duration = Duration::from_millis(1500);

/// A message from the program for one conversation.
#[derive(Debug)]
pub enum Inbound {
    Notification {
        method: String,
        params: Value,
    },
    /// The program waits on this one's answer.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// Mosspit answered the program's request with this id.
    Answered {
        id: Value,
    },
    /// The program is gone. `too_long` says Mosspit stopped it over a line past the limit.
    Closed {
        too_long: bool,
    },
}

/// An error the program answered a call with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    /// The program's name in a sentence, such as "Codex".
    pub who: String,
}

#[derive(Debug)]
pub enum CallError {
    /// The program refused the call.
    Refused(RpcError),
    /// The call never got an answer.
    Failed(BackendError),
}

impl From<CallError> for BackendError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Refused(error) => BackendError::InvalidRequest(crate::backend::with_said(
                &format!("{} refused the request.", error.who),
                &error.message,
            )),
            CallError::Failed(error) => error,
        }
    }
}

/// What the connection hands to the backend: messages for no conversation, and its end.
pub trait Listener: Send + Sync {
    fn notification(&self, method: &str, params: &Value);
    /// The program is gone. `asked` is true when Mosspit stopped it.
    fn closed(&self, asked: bool);
}

/// How one program's protocol differs from another's.
#[derive(Clone)]
pub struct Protocol {
    /// The program's name in a sentence, such as "Codex".
    pub who: String,
    /// Whether every message carries `"jsonrpc": "2.0"`.
    pub jsonrpc: bool,
    /// The field of a message's params that names its conversation.
    pub route_key: &'static str,
    /// The requests a conversation shows to the person.
    pub asked: &'static [&'static str],
    /// The answer that grants nothing, for a request no conversation can show.
    pub refusal: fn(&str) -> Option<Value>,
}

pub type Answer = Result<Value, CallError>;

pub struct Connection {
    protocol: Protocol,
    writer: tokio::sync::Mutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    next: AtomicU64,
    /// Each conversation's listener, by its id, with a number that tells listeners apart.
    routes: Mutex<HashMap<String, (u64, mpsc::UnboundedSender<Inbound>)>>,
    next_route: AtomicU64,
    /// Conversations this program has started or loaded.
    loaded: Mutex<HashSet<String>>,
    closed: AtomicBool,
    /// Why the connection closed, for the calls still waiting.
    failure: Mutex<Option<BackendError>>,
    stopping: AtomicBool,
    /// Ends the reading once Mosspit has stopped the program, even if its output stays open.
    halt: CancellationToken,
    child: Mutex<Option<Child>>,
    call_timeout: Duration,
}

impl Connection {
    /// Takes over a started program and reads what it writes until it ends.
    pub fn start(
        pipes: Pipes,
        call_timeout: Duration,
        listener: Arc<dyn Listener>,
        protocol: Protocol,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            protocol,
            writer: tokio::sync::Mutex::new(Some(pipes.writer)),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            routes: Mutex::new(HashMap::new()),
            next_route: AtomicU64::new(1),
            loaded: Mutex::new(HashSet::new()),
            closed: AtomicBool::new(false),
            failure: Mutex::new(None),
            stopping: AtomicBool::new(false),
            halt: CancellationToken::new(),
            child: Mutex::new(pipes.child),
            call_timeout,
        });
        let reader = connection.clone();
        let lines = Lines::new(pipes.reader, MAX_LINE_BYTES);
        tokio::spawn(async move { reader.read(lines, listener).await });
        connection
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Sends a call and waits for its answer, up to the call time limit.
    pub async fn call(&self, method: &str, params: Value) -> Answer {
        let (id, receiver) = match self.send_call(method, params).await {
            Ok(sent) => sent,
            Err(error) => return Err(CallError::Failed(error)),
        };
        match tokio::time::timeout(self.call_timeout, receiver).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(CallError::Failed(self.failure())),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(CallError::Failed(BackendError::TimedOut))
            }
        }
    }

    /// Sends a call whose answer may take as long as it takes, and hands back where it arrives.
    pub async fn start_call(
        &self,
        method: &str,
        params: Value,
    ) -> Result<oneshot::Receiver<Answer>, BackendError> {
        Ok(self.send_call(method, params).await?.1)
    }

    async fn send_call(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(u64, oneshot::Receiver<Answer>), BackendError> {
        if self.is_closed() {
            return Err(self.failure());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id, sender);
        let message = self.message(json!({ "id": id, "method": method, "params": params }));
        if let Err(error) = self.write(&message).await {
            lock(&self.pending).remove(&id);
            return Err(error);
        }
        Ok((id, receiver))
    }

    /// Sends a message that has no answer.
    pub async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), BackendError> {
        let message = match params {
            Some(params) => json!({ "method": method, "params": params }),
            None => json!({ "method": method }),
        };
        self.write(&self.message(message)).await
    }

    /// Answers one of the program's requests.
    pub async fn respond(&self, id: &Value, result: Value) -> Result<(), BackendError> {
        self.write(&self.message(json!({ "id": id, "result": result })))
            .await
    }

    async fn respond_error(&self, id: &Value, code: i64, message: &str) {
        let error = json!({ "id": id, "error": { "code": code, "message": message } });
        let _ = self.write(&self.message(error)).await;
    }

    /// A message with the protocol's version marker when it has one.
    fn message(&self, mut message: Value) -> Value {
        if self.protocol.jsonrpc
            && let Value::Object(fields) = &mut message
        {
            let mut marked = Map::new();
            marked.insert("jsonrpc".into(), json!("2.0"));
            marked.append(fields);
            return Value::Object(marked);
        }
        message
    }

    async fn write(&self, message: &Value) -> Result<(), BackendError> {
        let mut line = serde_json::to_vec(message).map_err(|error| {
            BackendError::Protocol(format!("a call couldn't be written: {error}"))
        })?;
        line.push(b'\n');
        let mut writer = self.writer.lock().await;
        let Some(writer) = writer.as_mut() else {
            return Err(self.failure());
        };
        let written = async {
            writer.write_all(&line).await?;
            writer.flush().await
        };
        written.await.map_err(|_| BackendError::Dropped)
    }

    /// Sends a conversation's messages to `sender` until the returned number is let go of.
    pub fn route(&self, conversation: &str, sender: mpsc::UnboundedSender<Inbound>) -> u64 {
        let number = self.next_route.fetch_add(1, Ordering::Relaxed);
        if self.is_closed() {
            let _ = sender.send(Inbound::Closed { too_long: false });
        }
        lock(&self.routes).insert(conversation.to_owned(), (number, sender));
        number
    }

    /// Stops routing a conversation's messages, unless a newer listener took it.
    pub fn unroute(&self, conversation: &str, number: u64) {
        let mut routes = lock(&self.routes);
        if routes
            .get(conversation)
            .is_some_and(|(held, _)| *held == number)
        {
            routes.remove(conversation);
        }
    }

    /// Hands a message to a conversation's listener. False when none is listening.
    pub fn tell(&self, conversation: &str, inbound: Inbound) -> bool {
        lock(&self.routes)
            .get(conversation)
            .is_some_and(|(_, sender)| sender.send(inbound).is_ok())
    }

    pub fn is_loaded(&self, conversation: &str) -> bool {
        lock(&self.loaded).contains(conversation)
    }

    pub fn mark_loaded(&self, conversation: &str) {
        lock(&self.loaded).insert(conversation.to_owned());
    }

    /// Stops the program. Closing its input lets it end the commands it runs first, and one
    /// that is still there after a moment is killed.
    pub async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        *self.writer.lock().await = None;
        let child = lock(&self.child).take();
        if let Some(mut child) = child
            && tokio::time::timeout(STOP_WAIT, child.wait()).await.is_err()
        {
            let _ = child.start_kill();
        }
        self.halt.cancel();
    }

    fn failure(&self) -> BackendError {
        lock(&self.failure).clone().unwrap_or(BackendError::Dropped)
    }

    async fn read(self: Arc<Self>, mut lines: Lines, listener: Arc<dyn Listener>) {
        let failure = loop {
            let line = tokio::select! {
                line = lines.next() => line,
                () = self.halt.cancelled() => Line::End,
            };
            match line {
                Line::Text(text) => self.take(&text, listener.as_ref()).await,
                Line::TooLong => break reply_too_large(),
                Line::End => break BackendError::Dropped,
            }
        };
        let too_long = failure != BackendError::Dropped;
        *lock(&self.failure) = Some(failure.clone());
        self.closed.store(true, Ordering::SeqCst);
        let asked = self.stopping.load(Ordering::SeqCst);
        for (_, sender) in lock(&self.pending).drain() {
            let _ = sender.send(Err(CallError::Failed(failure.clone())));
        }
        for (_, (_, sender)) in lock(&self.routes).drain() {
            let _ = sender.send(Inbound::Closed { too_long });
        }
        // A line that ran past the limit leaves the rest unreadable, so the program is stopped.
        if too_long {
            self.stop().await;
        } else if let Some(mut child) = lock(&self.child).take() {
            let _ = child.start_kill();
        }
        listener.closed(asked);
    }

    /// Hands one line on: an answer to its call, a request or notification to its conversation.
    async fn take(&self, text: &str, listener: &dyn Listener) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").filter(|id| !id.is_null());
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            (Some(method), Some(id)) => self.request(id.clone(), method, params).await,
            (Some(method), None) => {
                let conversation = params.get(self.protocol.route_key).and_then(Value::as_str);
                let routed = conversation.is_some_and(|conversation| {
                    self.tell(
                        conversation,
                        Inbound::Notification {
                            method: method.to_owned(),
                            params: params.clone(),
                        },
                    )
                });
                if !routed {
                    listener.notification(method, &params);
                }
            }
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { return };
                let Some(sender) = lock(&self.pending).remove(&id) else {
                    return;
                };
                let answer = match message.get("error") {
                    Some(error) => Err(CallError::Refused(RpcError {
                        code: error
                            .get("code")
                            .and_then(Value::as_i64)
                            .unwrap_or_default(),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        who: self.protocol.who.clone(),
                    })),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(answer);
            }
            (None, None) => {}
        }
    }

    /// A request goes to its conversation when it is one the person answers there. Anything
    /// else is refused, so nothing is ever granted without the person.
    async fn request(&self, id: Value, method: &str, params: Value) {
        if self.protocol.asked.contains(&method) {
            let conversation = params
                .get(self.protocol.route_key)
                .and_then(Value::as_str)
                .map(str::to_owned);
            let inbound = Inbound::Request {
                id: id.clone(),
                method: method.to_owned(),
                params,
            };
            if conversation.is_some_and(|conversation| self.tell(&conversation, inbound)) {
                return;
            }
        }
        match (self.protocol.refusal)(method) {
            Some(result) => {
                let _ = self.respond(&id, result).await;
            }
            None => {
                self.respond_error(&id, -32601, "Mosspit doesn't handle this request.")
                    .await
            }
        }
    }
}
