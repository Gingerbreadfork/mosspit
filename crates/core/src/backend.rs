//! The interface every backend adapter implements.

use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::adapters::acp::AgentRun;
use crate::adapters::codex::CodexRun;
use crate::event::Envelope;
use crate::ids::{RequestId, SessionId, TurnId};

/// The events of one turn. A transport failure arrives as `Err` and ends the stream.
pub type EventStream = Pin<Box<dyn Stream<Item = Result<Envelope, BackendError>> + Send>>;

#[async_trait]
pub trait Backend: Send + Sync {
    fn capabilities(&self) -> &Capabilities;

    /// Checks the address and key, and lists the models on offer.
    async fn probe(&self) -> Result<Probe, BackendError>;

    /// Starts a turn and returns its event stream.
    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError>;

    /// Stops a turn. The outcome says how sure the caller can be that it stopped.
    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError>;

    /// Whether a turn whose request hasn't been answered yet is stopped by dropping the
    /// request. A backend that may already hold the turn by then says no.
    fn drops_unanswered(&self) -> bool {
        false
    }

    /// Whether the backend says when a run reads a message sent into it. Without that, a
    /// message is placed after the tool calls that followed it.
    fn reports_reads(&self) -> bool {
        false
    }

    /// Answers an open request.
    async fn answer(
        &self,
        _turn: &TurnId,
        _request: &RequestId,
        _answer: Answer,
    ) -> Result<(), BackendError> {
        Err(BackendError::Unsupported("answering requests"))
    }

    /// Whether a running turn can be sent more messages. The answer may be asked of the
    /// backend the first time and remembered after.
    async fn can_steer(&self) -> bool {
        false
    }

    /// Sends a message to a running turn, which reads it after its current step.
    async fn steer(&self, _turn: &TurnId, _text: &str) -> Result<(), BackendError> {
        Err(BackendError::Unsupported("messages during a run"))
    }

    /// Reopens a turn's stream after a drop, starting after the given sequence number.
    async fn resume(
        &self,
        _turn: &TurnId,
        _after: Option<u64>,
    ) -> Result<EventStream, BackendError> {
        Err(BackendError::Unsupported("resuming a turn"))
    }

    /// Lists the sessions the backend keeps.
    async fn sessions(&self) -> Result<Vec<RemoteSession>, BackendError> {
        Err(BackendError::Unsupported("listing sessions"))
    }

    /// Loads a session's messages from the backend.
    async fn history(&self, _session: &SessionId) -> Result<Vec<Message>, BackendError> {
        Err(BackendError::Unsupported("loading history"))
    }

    /// The person's messages in the backend's record of a session, oldest first, including
    /// those that reached a run while it worked.
    async fn sent_texts(&self, _session: &SessionId) -> Result<Vec<String>, BackendError> {
        Err(BackendError::Unsupported("reading what a session was sent"))
    }
}

/// What a backend can do, and where each control is enforced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Capabilities {
    pub tools: ToolSupport,
    pub approvals: ApprovalSupport,
    pub stop: StopSupport,
    pub replay: ReplaySupport,
    pub sessions: SessionSupport,
    pub usage: UsageSupport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolSupport {
    None,
    /// Tools run on the backend's machine.
    OnServer,
    /// Tools run on this computer, inside the backend's own sandbox.
    OnThisComputer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ApprovalSupport {
    /// The backend never asks.
    None,
    /// The backend asks while a stream is attached and decides alone otherwise.
    WhileAttached,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StopSupport {
    /// Closing the connection is the only way to stop.
    DropStream,
    /// The backend has a stop call.
    Endpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReplaySupport {
    None,
    /// Events carry sequence numbers and a stream can restart after one.
    BySequence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SessionSupport {
    /// The backend keeps nothing, so the client stores the conversation.
    Client,
    /// The backend keeps sessions and their history.
    Server,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UsageSupport {
    None,
    Tokens,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BackendKind {
    /// Hermes Agent's API server.
    Hermes,
    /// Any server with OpenAI-compatible chat completions.
    OpenAi,
    /// OpenAI's Codex tool on this computer, signed in to a ChatGPT subscription.
    Codex,
    /// The Claude Code the person installed on this computer and signed in to themselves.
    ClaudeCode,
    /// A vendor's command-line agent on this computer, spoken to over the Agent Client Protocol.
    Acp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Probe {
    pub models: Vec<String>,
    /// The backend's own version, when it reports one.
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRequest {
    /// The backend's session to continue, for backends that keep sessions.
    pub session: Option<SessionId>,
    /// Earlier messages, for backends that keep nothing.
    pub history: Vec<Message>,
    /// The person's words, followed by any text files they attached.
    pub text: String,
    /// The images attached to the message, in order.
    pub images: Vec<ImagePart>,
    pub model: Option<String>,
    /// The bot's identity, sent ahead of the conversation on every turn.
    pub instructions: Option<String>,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub max_output_tokens: Option<u32>,
    /// Where and how a turn on Codex or Claude Code runs. Every other backend ignores it.
    pub codex: Option<CodexRun>,
    /// Where and how a turn on an agent runs. Every other backend ignores it.
    pub agent: Option<AgentRun>,
}

impl TurnRequest {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            session: None,
            history: Vec::new(),
            text: text.into(),
            images: Vec::new(),
            model: None,
            instructions: None,
            reasoning_effort: None,
            max_output_tokens: None,
            codex: None,
            agent: None,
        }
    }
}

pub struct Turn {
    pub id: TurnId,
    /// The backend's session, when it keeps one.
    pub session: Option<SessionId>,
    pub events: EventStream,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    /// The images the person attached, sent again with the history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePart>,
}

impl Message {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
        }
    }
}

/// An image to send to the model, with its type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePart {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

impl ImagePart {
    /// The image as a `data:` URL, the form both backends take.
    pub fn data_url(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.media_type,
            crate::attachment::base64(&self.bytes)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    Xhigh,
}

impl ReasoningEffort {
    /// Every effort, lowest first.
    pub const ALL: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::Xhigh];

    /// The word an OpenAI-compatible server takes, which is also the stored one.
    pub fn word(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }

    /// The effort a stored word names. Any other word is refused.
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effort| effort.word() == word)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum Answer {
    AllowOnce,
    AllowAlways,
    Deny,
    /// A reply in the user's own words, or one of the backend's choices.
    Text {
        value: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopOutcome {
    /// The backend confirmed the turn stopped.
    Confirmed,
    /// The backend accepted the request. An event will confirm it.
    Requested,
    /// The connection was closed. The backend was not asked.
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSession {
    pub id: SessionId,
    pub title: Option<String>,
    pub model: Option<String>,
}

/// What went wrong talking to a backend. The messages are shown to the user as written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BackendError {
    /// Holds the backend's host and port.
    #[error(
        "Couldn't reach the backend at {0}. Check that it is running and the address is right."
    )]
    Unreachable(String),
    #[error("The backend rejected the key. Check the key in the backend's settings.")]
    Unauthorized,
    #[error("{}", status_text(*.code, .message, *.retry_after))]
    Status {
        code: u16,
        /// The backend's own error message, when it sent one as JSON.
        message: String,
        /// How long the backend asked the client to wait.
        retry_after: Option<Duration>,
    },
    /// The backend was reached but didn't answer within the wait.
    #[error(
        "The backend didn't answer in time. It may be busy or still loading a model. Try again."
    )]
    TimedOut,
    #[error("The connection to the backend dropped before the reply finished.")]
    Dropped,
    #[error("The backend sent nothing for too long, so the turn was ended.")]
    Stalled,
    /// Holds what was wrong, for logs.
    #[error("The backend sent a reply that couldn't be read.")]
    Protocol(String),
    #[error("The address answered with a web page, not a backend. Check the address and port.")]
    NotABackend,
    #[error("This backend doesn't support {0}.")]
    Unsupported(&'static str),
    #[error("The backend no longer has this run.")]
    UnknownTurn,
    #[error("{0}")]
    InvalidRequest(String),
}

/// The message for a reply with an error status.
fn status_text(code: u16, said: &str, retry_after: Option<Duration>) -> String {
    let wait = match retry_after {
        Some(wait) => format!("Try again in {}.", wait_text(wait)),
        None => "Try again in a moment.".to_owned(),
    };
    let lead = match code {
        404 => "The backend couldn't find that address or model. Check the backend's address and the bot's model.".to_owned(),
        408 | 504 => "The backend took too long to answer.".to_owned(),
        429 => return format!("The backend is limiting requests. {wait}"),
        503 => format!("The backend is unavailable right now. {wait}"),
        400..=499 => "The backend refused the request.".to_owned(),
        _ => "The backend ran into an error.".to_owned(),
    };
    with_said(&lead, said)
}

fn wait_text(wait: Duration) -> String {
    let seconds = wait.as_secs().max(1);
    match seconds {
        1 => "1 second".to_owned(),
        2..=59 => format!("{seconds} seconds"),
        _ => match seconds.div_ceil(60) {
            1 => "1 minute".to_owned(),
            minutes => format!("{minutes} minutes"),
        },
    }
}

/// A message followed by what the backend said about it, when it said anything.
pub(crate) fn with_said(lead: &str, said: &str) -> String {
    let said = said.trim();
    if said.is_empty() {
        return lead.to_owned();
    }
    let mut said: String = said.chars().take(200).collect();
    if !said.ends_with(['.', '!', '?']) {
        said.push('.');
    }
    format!("{lead} It said: {said}")
}

/// An API key that never shows up in logs or debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}
