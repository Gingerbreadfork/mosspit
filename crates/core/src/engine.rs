//! The session engine: runs turns, keeps each conversation's state and thread, and tells the UI
//! what changed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use jiff::tz::TimeZone;
use tokio_util::sync::CancellationToken;

use crate::adapters::acp::{AcpBackend, AgentBackendView, AgentSettings};
use crate::adapters::claude::{ClaudeBackend, ClaudeStatus};
use crate::adapters::codex::{CodexBackend, CodexRun, CodexSettings, CodexStatus};
use crate::adapters::hermes::{HermesBackend, HermesConfig, SessionSummary};
use crate::adapters::local::command::ApprovedCommand;
use crate::adapters::openai::{OpenAiBackend, OpenAiConfig};
use crate::attachment::{self, Attachment, AttachmentKind};
use crate::backend::{
    Answer, Backend, BackendError, BackendKind, EventStream, ImagePart, Probe, ReplaySupport,
    Secret, Turn, TurnRequest,
};
use crate::cost::{Cost, CostTotal, Price, PriceTable, format_usd, format_usd_exact};
use crate::event::{
    BackendEvent, EndReason, Envelope, NotPassed, RequestKind, RequestOutcome, Sender, Usage,
};
use crate::handover;
use crate::identity::{checked_instructions, checked_role, tidy_instructions, tidy_role};
use crate::ids::{
    AttachmentId, BackendId, BotId, GroupId, RequestId, ScheduleId, SessionId, TurnId,
};
use crate::interview::{
    self, DRAFT_PROMPT, InterviewContext, InterviewDraft, InterviewQuestion, QUESTIONS_PROMPT,
};
use crate::keys::{KeyError, KeyStore};
use crate::log::{self, ErrorKind, Failure};
use crate::mention;
use crate::notify::Moment;
use crate::pass::{self, MAX_PASSES, Peer};
use crate::reveal::reveal;
use crate::run_state::{Input, RunState, RunTracker};
use crate::schedule::describe;
use crate::situation::{self, Persona, Run, Situation, date_at, time_at};
use crate::store::{
    AttachmentPlace, BackendRecord, BotRecord, Density, OpenTurn, RequestRecord, RunOutcome,
    SessionRecord, Store, StoreError, StoredEvent, UsageRecord, WaitingRecord, WaitingStage,
};
use crate::thread::{
    Author, LastTurn, SenderView, ThreadBuilder, ThreadItem, ThreadPatch, TurnOutcome, TurnSummary,
    WaitingState, WaitingView, id_of, item_seq, project,
};
use crate::view::{
    BackendView, BotView, ConversationView, IdentityView, PendingView, PriceView, RequestLogView,
    SpendView, ThreadView, TrialView, TurnUsageView, ViewUpdate,
};

/// How many times a dropped stream is reopened before the turn is marked as failed.
const MAX_RESUMES: u32 = 3;
const TITLE_LENGTH: usize = 60;
const DETAIL_LENGTH: usize = 80;
const ANSWER_LENGTH: usize = 60;
const NO_REPLY: &str = "The backend ended the turn without a reply.";
const CUT_SHORT: &str = "This turn was cut short because Mosspit closed while the bot was working.";
const CLOSING: &str = "Mosspit is closing.";
const HERMES_KEEPS: &str = "Hermes keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const CODEX_KEEPS: &str = "Codex keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const CLAUDE_KEEPS: &str = "Claude Code keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const AGENT_KEEPS: &str = "The agent keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
/// The usage name for an agent's turn on the model the agent chose.
pub const AGENT_PRICE_KEY: &str = "agent";
/// The session name interview usage is kept under. It belongs to no bot.
pub const INTERVIEW_USAGE: &str = "interview";
/// The price name for a Hermes session with no model of its own.
pub const HERMES_PRICE_KEY: &str = "hermes-agent";
/// The usage name for a Codex turn on the model Codex chose.
pub const CODEX_PRICE_KEY: &str = "codex";
/// The usage name for a Claude Code turn on the model Claude Code chose.
pub const CLAUDE_PRICE_KEY: &str = "claude-code";
const TRIAL_ATTACHMENTS: &str = "Attachments can't be added while trying out a bot.";
const JOINED_EDIT: &str = "This turn started from more than one message, so it can't be edited. Send a new message instead.";
const PASSED_REDO: &str = "This turn answered another bot's message, so it can't be sent again or edited. Send a new message instead.";

/// Receives every change the UI should draw.
pub trait Sink: Send + Sync {
    fn send(&self, update: ViewUpdate);
}

pub struct EngineConfig {
    pub store: Store,
    pub keys: Arc<dyn KeyStore>,
    pub sink: Arc<dyn Sink>,
    /// The current time in Unix milliseconds.
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The time zone schedules follow, read every time it is needed.
    pub zone: Arc<dyn Fn() -> TimeZone + Send + Sync>,
    /// The wait between runs of schedules that come due together.
    pub start_gap: Duration,
    pub connect_timeout: Duration,
    /// How long a call to a backend that is not a stream may take, from sending it to its
    /// last byte.
    pub call_timeout: Duration,
    /// How long a stop may go unconfirmed before the UI says so.
    pub stop_timeout: Duration,
    /// The wait before the first attempt to reopen a dropped stream. Later attempts wait longer.
    pub resume_delay: Duration,
    /// How long a chat reply may send nothing before the turn fails as stalled.
    pub idle_timeout: Duration,
    /// How long a backend that sends keep-alives may send nothing before its stream is reopened.
    pub keepalive_timeout: Duration,
    /// How long one interview call may take before it is stopped.
    pub interview_timeout: Duration,
    /// How bots on Codex are started and where their folders go.
    pub codex: CodexSetup,
    /// How agents are started.
    pub acp: AcpSetup,
    /// How Claude Code is started.
    pub claude: ClaudeSetup,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Keys(#[from] KeyError),
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error("{0} not found")]
    NotFound(String),
    #[error("The bot is still working on the last message.")]
    Busy,
    /// The bot's current conversation is not at rest, said in a sentence that names the bot.
    #[error("{0}")]
    Occupied(String),
    #[error("{0}")]
    Invalid(String),
    /// The person cancelled an interview call.
    #[error("The interview was cancelled.")]
    Cancelled,
    #[error("The backend took too long to answer, so the interview stopped waiting.")]
    TimedOut,
    /// A failure the backend reported during an interview call, in its own words.
    #[error("{0}")]
    Failed(String),
    #[error("{}", interview::UNREADABLE)]
    Unreadable,
    /// A key was refused, said in a sentence that names where to change it.
    #[error("{0}")]
    Rejected(String),
}

pub struct NewBackend {
    pub kind: BackendKind,
    pub label: String,
    pub base_url: String,
    pub key: Option<Secret>,
    /// For an agent backend, the named agent's id or "other". Ignored by other kinds.
    pub agent: String,
}

/// A change to a backend. The address and key apply only to Hermes and OpenAI-compatible
/// backends. `key` none keeps the stored key unless `forget_key` is set.
pub struct BackendChange {
    pub label: String,
    pub base_url: String,
    pub key: Option<Secret>,
    pub forget_key: bool,
}

pub struct NewBot {
    pub backend: BackendId,
    /// The Hermes bot it runs on, empty for the server's default agent.
    pub handle: String,
    pub name: String,
    pub model: Option<String>,
    pub density: Density,
    pub role: String,
    pub instructions: String,
    /// The seed for the bot's face. Empty means the name.
    pub look: String,
    /// Where a bot on Codex works and what it may do. Ignored on other backends.
    pub codex: Option<CodexSettings>,
    /// Where a bot on an agent works and the options it chose. Ignored on other backends.
    pub agent: Option<AgentSettings>,
    /// The group it starts in, if any.
    pub group: Option<GroupId>,
}

pub struct EditBot {
    /// The backend it moves to, or none to stay on its own.
    pub backend: Option<BackendId>,
    /// The Hermes bot it runs on, empty for the server's default agent.
    pub handle: String,
    pub name: String,
    pub model: Option<String>,
    pub role: String,
    pub instructions: String,
    pub look: String,
    /// Where a bot on Codex works and what it may do. Ignored on other backends.
    pub codex: Option<CodexSettings>,
    /// Where a bot on an agent works and the options it chose. Ignored on other backends.
    pub agent: Option<AgentSettings>,
}

/// A quick change of a bot's backend and model. Everything else the backend needs is what the
/// bot last had, or the backend's default.
pub struct MoveBot {
    pub backend: BackendId,
    /// The Hermes bot it runs on. None keeps its own on the same server, and takes the
    /// server's default agent on another.
    pub handle: Option<String>,
    pub model: Option<String>,
    /// An agent's option values by id. None keeps its own on the same agent, and takes the
    /// agent's defaults on another.
    pub options: Option<std::collections::BTreeMap<String, String>>,
}

/// Where a new attachment goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachTo {
    /// The conversation's draft, which the next message sends.
    Draft,
    /// The message being edited. It is kept apart until the edit is sent.
    Edit,
}

/// An identity being tried in a trial before it is saved.
pub struct TrialDraft {
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub model: Option<String>,
    /// Where a trial on Codex works and what it may do. Ignored on other backends.
    pub codex: Option<CodexSettings>,
    /// Where a trial on an agent works and the options it uses. Ignored on other backends.
    pub agent: Option<AgentSettings>,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    keys: Arc<dyn KeyStore>,
    sink: Arc<dyn Sink>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    zone: Arc<dyn Fn() -> TimeZone + Send + Sync>,
    start_gap: Duration,
    connect_timeout: Duration,
    call_timeout: Duration,
    stop_timeout: Duration,
    resume_delay: Duration,
    idle_timeout: Duration,
    keepalive_timeout: Duration,
    interview_timeout: Duration,
    /// The runtime the engine was made on, for work started from a thread outside it.
    runtime: Option<tokio::runtime::Handle>,
    /// Adapters by backend and Hermes handle, empty for the default agent.
    backends: Mutex<HashMap<(BackendId, String), Arc<dyn Backend>>>,
    /// How often adapters were dropped because an address or a key changed. Counted under the
    /// `backends` lock, so one built from what was there before is not kept.
    dropped: AtomicU64,
    /// The same Hermes adapters, for the calls only Hermes has.
    hermes: Mutex<HashMap<(BackendId, String), Arc<HermesBackend>>>,
    /// Each Hermes agent's sessions as last listed, for what a copy is called and came from.
    listings: Mutex<HashMap<(BackendId, String), Vec<SessionSummary>>>,
    live: Mutex<HashMap<SessionId, Live>>,
    /// Held while a send or a change of current conversation checks and changes run state,
    /// so a bot never has two conversations that are not at rest.
    switching: Mutex<()>,
    /// Held while a backend is changed or removed, so no change works from a key another one
    /// has replaced.
    changing: tokio::sync::Mutex<()>,
    prices: Mutex<PriceTable>,
    next_id: AtomicU64,
    /// Interview calls in progress, by the id the caller gave.
    interviews: Mutex<HashMap<String, Arc<InterviewCall>>>,
    /// Whether times in words use a 12-hour clock.
    hour12: AtomicBool,
    /// Set once a pass has settled every run left half started, and cleared when one fails to
    /// start, so the next pass settles it.
    passed: AtomicBool,
    /// Runs started by hand that failed to start. None of them is started later.
    given_up: Mutex<HashSet<i64>>,
    /// Set once Mosspit quits. No turn or schedule starts after that.
    closing: AtomicBool,
    /// Wakes the scheduler early when a schedule changes.
    wake: tokio::sync::Notify,
    /// Held while a schedule's run is checked and started, so two never start at once.
    starting: tokio::sync::Mutex<()>,
    /// Held while a session left running at the last close is loaded, so it is loaded once.
    restoring: Mutex<()>,
    /// Turns loaded after a restart that still need their stream reopened.
    pickups: Mutex<HashMap<SessionId, Pickup>>,
    codex_setup: CodexSetup,
    /// The Codex adapter of each Codex backend, for the calls only Codex has.
    codex: Mutex<HashMap<BackendId, Arc<CodexBackend>>>,
    /// The Codex adapter the Backends dialog checks before a backend is saved, with the
    /// path it was given.
    setup_codex: tokio::sync::Mutex<Option<(String, Arc<CodexBackend>)>>,
    /// What each trial on Codex or Claude Code may do, from the draft it was last sent with.
    trial_codex: Mutex<HashMap<SessionId, CodexSettings>>,
    claude_setup: ClaudeSetup,
    /// The adapter of each Claude Code backend, for the calls only Claude Code has.
    claude: Mutex<HashMap<BackendId, Arc<ClaudeBackend>>>,
    /// The adapter the Backends dialog checks before a backend is saved, with the path it
    /// was given.
    setup_claude: tokio::sync::Mutex<Option<(String, Arc<ClaudeBackend>)>>,
    acp_setup: AcpSetup,
    /// The adapter of each agent backend, for the calls only agents have.
    acp: Mutex<HashMap<BackendId, Arc<AcpBackend>>>,
    /// The agent the Backends dialog checks before a backend is saved, with the agent and
    /// place it was given.
    setup_acp: tokio::sync::Mutex<Option<SetupAgent>>,
    /// Where each trial on an agent works and its options, from the draft it was last sent with.
    trial_agent: Mutex<HashMap<SessionId, AgentSettings>>,
    /// The typed commands the person allowed in the shell's own dialog since the app started.
    approved: Mutex<Vec<ApprovedCommand>>,
}

/// The agent the Backends dialog checks, under the agent and the place it was given.
type SetupAgent = ((String, String), Arc<AcpBackend>);

/// A turn left running at the last close, loaded and waiting to be followed again.
struct Pickup {
    open: Option<OpenTurn>,
    replied: bool,
}

/// One interview call, so it can be cancelled.
struct InterviewCall {
    serial: u64,
    cancel: CancellationToken,
}

/// How far a turn had got when its events are picked up.
struct Progress {
    /// The backend's number for the last event already stored.
    cursor: Option<u64>,
    /// Whether the turn has produced text, a tool call or a request.
    replied: bool,
}

/// A session's state while the app runs.
struct Live {
    /// The bot's name, for the list of waiting requests.
    name: String,
    /// The row the session is shown and notified under: its bot, or the conversation's own
    /// id for a Hermes section conversation or a schedule's run. None for a trial.
    bot: Option<BotId>,
    /// The bot the conversation belongs to, when it has one.
    owner: Option<BotId>,
    /// The schedule whose run this is, with the schedule's name for notifications.
    run: Option<(ScheduleId, String)>,
    /// A trial's requests are never listed with the bots'.
    trial: bool,
    kind: BackendKind,
    tracker: RunTracker,
    thread: ThreadBuilder,
    /// What the UI was last told the last turn allows.
    last_turn: LastTurn,
    turn: Option<TurnId>,
    last_seq: u64,
    since_ms: i64,
    detail: Option<String>,
    /// The messages that have not reached the conversation yet, oldest first: the person's,
    /// and those other bots passed on.
    waiting: Vec<Waiting>,
    /// Rises with every change to `waiting`, so the UI can skip an older list.
    waiting_rev: u64,
    /// Whether the backend takes messages during a run, once that is known.
    steer: Option<bool>,
    /// Set when a turn ended normally with messages waiting, which start the next turn.
    carry: bool,
    /// Where the reply of the next announcement starts, while one turn follows straight on
    /// from another. The turn that follows starts quietly.
    unannounced: Option<u64>,
    /// Held while a message goes to the run and while the run's end is taken in, so the
    /// two never cross.
    gate: Arc<tokio::sync::Mutex<()>>,
    /// Held while the backend is asked whether it takes messages during a run, so it is asked
    /// once at a time. Kept apart from `gate` so a run's end never waits on the question.
    checking: Arc<tokio::sync::Mutex<()>>,
    /// The adapter the running turn goes through. Answers and stops must use it, since only
    /// it knows the turn.
    adapter: Option<Arc<dyn Backend>>,
    /// Why Mosspit is ending the running turn as stuck, for the log.
    failure: Option<Failure>,
    /// What the backend said the running turn cost, until its usage arrives.
    charged: Option<crate::cost::Micros>,
    /// The bots the last turn was told it may pass to, by the names it was told.
    told: Vec<(BotId, String)>,
}

impl Live {
    fn new(
        name: String,
        record: &SessionRecord,
        kind: BackendKind,
        tracker: RunTracker,
        events: &[StoredEvent],
        waiting: Vec<WaitingRecord>,
    ) -> Self {
        let mut state = Live {
            name,
            bot: row_of(record),
            owner: record.bot.clone(),
            run: None,
            trial: record.trial,
            kind,
            tracker,
            thread: project(events),
            last_turn: LastTurn::default(),
            turn: None,
            last_seq: events.last().map_or(0, |event| event.seq),
            since_ms: record.updated_at_ms,
            detail: None,
            waiting: waiting.into_iter().map(Waiting::from).collect(),
            waiting_rev: 0,
            steer: (!steers_by_default(kind)).then_some(false),
            carry: false,
            unannounced: None,
            gate: Arc::default(),
            checking: Arc::default(),
            adapter: None,
            failure: None,
            charged: None,
            told: Vec::new(),
        };
        state.last_turn = last_turn_view(&state);
        state
    }
}

/// A message that has not reached the conversation yet.
struct Waiting {
    id: i64,
    text: String,
    attachments: Vec<Attachment>,
    at_ms: i64,
    stage: WaitingStage,
    /// Whether a tool call finished after the running turn took the message.
    after_tool: bool,
    /// True while the message is on its way to the run.
    sending: bool,
    /// The bot that passed it on. Such a message always waits for the next turn, which it
    /// starts alone, and never goes back to the composer.
    from: Option<Sender>,
}

impl From<WaitingRecord> for Waiting {
    fn from(record: WaitingRecord) -> Self {
        Self {
            id: record.id,
            text: record.text,
            attachments: record.attachments,
            at_ms: record.at_ms,
            stage: record.stage,
            after_tool: record.after_tool,
            sending: false,
            from: record.from,
        }
    }
}

impl Engine {
    pub fn new(config: EngineConfig) -> Result<Self, EngineError> {
        let mut prices = PriceTable::new();
        for (model, price) in config.store.prices()? {
            prices.set(model, price);
        }
        // Trials only live while the app runs, and so do files attached to an edit never sent.
        for trial in config.store.trials()? {
            config.store.delete_trial(&trial)?;
        }
        config.store.delete_loose_attachments()?;
        let engine = Self {
            inner: Arc::new(Inner {
                store: config.store,
                keys: config.keys,
                sink: config.sink,
                clock: config.clock,
                zone: config.zone,
                start_gap: config.start_gap,
                connect_timeout: config.connect_timeout,
                call_timeout: config.call_timeout,
                stop_timeout: config.stop_timeout,
                resume_delay: config.resume_delay,
                idle_timeout: config.idle_timeout,
                keepalive_timeout: config.keepalive_timeout,
                interview_timeout: config.interview_timeout,
                runtime: tokio::runtime::Handle::try_current().ok(),
                backends: Mutex::new(HashMap::new()),
                dropped: AtomicU64::new(0),
                hermes: Mutex::new(HashMap::new()),
                listings: Mutex::new(HashMap::new()),
                live: Mutex::new(HashMap::new()),
                switching: Mutex::new(()),
                changing: tokio::sync::Mutex::new(()),
                prices: Mutex::new(prices),
                next_id: AtomicU64::new(1),
                interviews: Mutex::new(HashMap::new()),
                hour12: AtomicBool::new(false),
                passed: AtomicBool::new(false),
                given_up: Mutex::new(HashSet::new()),
                closing: AtomicBool::new(false),
                wake: tokio::sync::Notify::new(),
                starting: tokio::sync::Mutex::new(()),
                restoring: Mutex::new(()),
                pickups: Mutex::new(HashMap::new()),
                codex_setup: config.codex,
                codex: Mutex::new(HashMap::new()),
                setup_codex: tokio::sync::Mutex::new(None),
                trial_codex: Mutex::new(HashMap::new()),
                claude_setup: config.claude,
                claude: Mutex::new(HashMap::new()),
                setup_claude: tokio::sync::Mutex::new(None),
                acp_setup: config.acp,
                acp: Mutex::new(HashMap::new()),
                setup_acp: tokio::sync::Mutex::new(None),
                trial_agent: Mutex::new(HashMap::new()),
                approved: Mutex::new(Vec::new()),
            }),
        };
        engine.repair_current()?;
        Ok(engine)
    }

    /// Gives every bot a current conversation that exists, in case one was lost.
    fn repair_current(&self) -> Result<(), EngineError> {
        let store = &self.inner.store;
        for bot in store.bots()? {
            let conversations = store.conversations(&bot.id)?;
            let valid = bot
                .current
                .as_ref()
                .is_some_and(|current| conversations.iter().any(|c| &c.id == current));
            if valid {
                continue;
            }
            let next = match conversations.into_iter().next() {
                Some(record) => record.id,
                None => {
                    let fresh = self.conversation_record(&bot);
                    store.save_session(&fresh)?;
                    fresh.id
                }
            };
            store.set_current(&bot.id, &next)?;
        }
        Ok(())
    }

    // Backends

    pub fn backends(&self) -> Result<Vec<BackendView>, EngineError> {
        Ok(self
            .inner
            .store
            .backends()?
            .iter()
            .map(|record| self.backend_view(record))
            .collect())
    }

    /// Checks an address and key without saving anything.
    pub async fn test_backend(
        &self,
        kind: BackendKind,
        base_url: &str,
        key: Option<Secret>,
    ) -> Result<Probe, EngineError> {
        let result = if kind == BackendKind::Codex {
            match self.setup_codex(base_url).await {
                Ok((codex, _)) => codex.probe().await.map_err(EngineError::from),
                Err(error) => Err(error),
            }
        } else if kind == BackendKind::ClaudeCode {
            match self.setup_claude(base_url).await {
                Ok((claude, _)) => claude.probe().await.map_err(EngineError::from),
                Err(error) => Err(error),
            }
        } else if kind == BackendKind::Acp {
            Err(EngineError::Invalid(
                "An agent is checked with its own status, not a test.".into(),
            ))
        } else {
            match build_backend(kind, base_url, key, self.timeouts()) {
                Ok(backend) => backend.probe().await.map_err(EngineError::from),
                Err(error) => Err(error.into()),
            }
        };
        let at = log::Endpoint::of(base_url);
        match &result {
            Ok(probe) => {
                let version = probe.version.as_deref().and_then(log::Version::parse);
                log::backend_tested(kind, at, Ok(version.as_ref()));
            }
            Err(error) => log::backend_tested(kind, at, Err(Failure::of_engine(error))),
        }
        result
    }

    pub async fn add_backend(&self, new: NewBackend) -> Result<BackendView, EngineError> {
        let label = new.label.trim();
        if label.is_empty() {
            return Err(EngineError::Invalid("Give the backend a name.".into()));
        }
        if new.kind == BackendKind::Codex {
            return self.add_codex(label, &new.base_url).await;
        }
        if new.kind == BackendKind::ClaudeCode {
            return self.add_claude(label, &new.base_url).await;
        }
        if new.kind == BackendKind::Acp {
            return self.add_acp(label, &new.agent, &new.base_url).await;
        }
        let built = build_agent(
            new.kind,
            &new.base_url,
            new.key.clone(),
            "",
            self.timeouts(),
        )?;
        let backend = built.0.clone();
        let id = BackendId::new(self.fresh_id("b"));
        let key_ref = match new.key {
            Some(key) => {
                let name = format!("backend/{id}");
                self.with_keys({
                    let name = name.clone();
                    move |keys| keys.set(&name, &key)
                })
                .await?;
                Some(name)
            }
            None => None,
        };
        let record = BackendRecord {
            id: id.clone(),
            kind: new.kind,
            label: label.to_owned(),
            base_url: new.base_url.trim().to_owned(),
            key_ref,
            capabilities: Some(backend.capabilities().clone()),
            note_on: true,
            note: None,
            agent: String::new(),
            command: None,
        };
        self.inner.store.save_backend(&record)?;
        log::backend_added(&id, record.kind, log::Endpoint::of(&record.base_url));
        let dropped = self.inner.dropped.load(Ordering::SeqCst);
        self.keep_agent(&id, "", built, dropped);
        self.emit_backends();
        self.emit_hermes();
        Ok(self.backend_view(&record))
    }

    /// Sets whether a backend's note about Mosspit is sent, and its text. A text equal to the
    /// default for the backend's kind is kept as the default, so a later default reaches it.
    pub fn set_backend_note(
        &self,
        id: &BackendId,
        on: bool,
        text: &str,
    ) -> Result<BackendView, EngineError> {
        let record = self.backend_record(id)?;
        let note = situation::checked_note(record.kind, text).map_err(EngineError::Invalid)?;
        self.inner.store.set_backend_note(id, on, note.as_deref())?;
        self.emit_backends();
        Ok(self.backend_view(&self.backend_record(id)?))
    }

    /// Changes a backend's name and, for a Hermes or OpenAI-compatible one, its address and
    /// key. A change of address or key is refused while a turn on the backend is open, and
    /// the backend's adapters are built again for the next turn.
    pub async fn update_backend(
        &self,
        id: &BackendId,
        change: BackendChange,
    ) -> Result<BackendView, EngineError> {
        let _changing = self.inner.changing.lock().await;
        let record = self.backend_record(id)?;
        let label = change.label.trim();
        if label.is_empty() {
            return Err(EngineError::Invalid("Give the backend a name.".into()));
        }
        let http = matches!(record.kind, BackendKind::Hermes | BackendKind::OpenAi);
        let base_url = if http {
            change.base_url.trim()
        } else {
            record.base_url.as_str()
        };
        let moved = base_url != record.base_url;
        let key = change
            .key
            .filter(|key| http && !key.expose().trim().is_empty());
        let forget = http && key.is_none() && change.forget_key && record.key_ref.is_some();
        let replaced = key.is_some();
        if !moved && !replaced && !forget {
            self.inner.store.update_backend(
                id,
                label,
                &record.base_url,
                record.key_ref.as_deref(),
            )?;
            self.emit_renamed();
            return Ok(self.backend_view(&self.backend_record(id)?));
        }
        self.ensure_backend_idle(id)?;
        let secret = match (&key, &record.key_ref) {
            (Some(key), _) => Some(key.clone()),
            (None, Some(name)) if !forget => {
                let name = name.clone();
                self.with_keys(move |keys| keys.get(&name)).await?
            }
            _ => None,
        };
        let built = build_agent(record.kind, base_url, secret, "", self.timeouts())?;
        // A new key gets a new name, so the old address never goes with the new key.
        let key_ref = match key {
            Some(key) => {
                let name = format!("backend/{id}/{}", self.fresh_id("k"));
                self.with_keys({
                    let name = name.clone();
                    move |keys| keys.set(&name, &key)
                })
                .await?;
                Some(name)
            }
            None if forget => None,
            None => record.key_ref.clone(),
        };
        if let Err(error) = self.switch_backend(id, label, base_url, key_ref.as_deref(), built) {
            if replaced && let Some(name) = key_ref {
                let _ = self.with_keys(move |keys| keys.delete(&name)).await;
            }
            return Err(error);
        }
        if (forget || replaced)
            && let Some(name) = record.key_ref
        {
            let deleted = self.with_keys(move |keys| keys.delete(&name)).await;
            // A replaced key that can't be deleted is only left unused.
            if forget {
                deleted?;
            }
        }
        let at = moved.then(|| log::Endpoint::of(base_url));
        let what = if forget {
            "removed"
        } else if replaced {
            "replaced"
        } else {
            "kept"
        };
        log::backend_changed(id, record.kind, at, what);
        self.emit_renamed();
        Ok(self.backend_view(&self.backend_record(id)?))
    }

    /// Stores a backend's new address and key together and has its next turn use `built`, unless
    /// a turn on it is open.
    fn switch_backend(
        &self,
        id: &BackendId,
        label: &str,
        base_url: &str,
        key_ref: Option<&str>,
        built: Built,
    ) -> Result<(), EngineError> {
        let _switching = lock(&self.inner.switching);
        self.ensure_backend_idle(id)?;
        let store = &self.inner.store;
        let sessions: HashSet<SessionId> = store
            .sessions()?
            .into_iter()
            .filter(|session| &session.backend == id)
            .map(|session| session.id)
            .collect();
        store.update_backend(id, label, base_url, key_ref)?;
        let dropped = {
            let mut backends = lock(&self.inner.backends);
            backends.retain(|(backend, _), _| backend != id);
            lock(&self.inner.hermes).retain(|(backend, _), _| backend != id);
            self.inner.dropped.fetch_add(1, Ordering::SeqCst) + 1
        };
        for (session, state) in lock(&self.inner.live).iter_mut() {
            if sessions.contains(session) {
                state.adapter = None;
            }
        }
        self.keep_agent(id, "", built, dropped);
        Ok(())
    }

    /// Tells the UI about every view that shows a backend's name.
    fn emit_renamed(&self) {
        self.emit_backends();
        self.emit_hermes();
        self.emit_bots();
        self.emit_schedules();
    }

    /// Refuses with a sentence naming the bots while any conversation on a backend has a turn
    /// open, a request waiting or a message about to start one.
    fn ensure_backend_idle(&self, id: &BackendId) -> Result<(), EngineError> {
        let live = lock(&self.inner.live);
        let mut names: Vec<String> = Vec::new();
        for session in self.inner.store.sessions()? {
            if &session.backend != id {
                continue;
            }
            let busy = match live.get(&session.id) {
                Some(state) => state.tracker.active() || state.carry,
                None => was_running(session.state),
            };
            if !busy {
                continue;
            }
            let name = match live.get(&session.id) {
                Some(state) => state.name.clone(),
                None => self.who(&session)?.name,
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let Some((last, rest)) = names.split_last() else {
            return Ok(());
        };
        Err(EngineError::Occupied(if rest.is_empty() {
            format!("{last} is working. Change this backend when it is done.")
        } else {
            format!(
                "{} and {last} are working. Change this backend when they are done.",
                rest.join(", ")
            )
        }))
    }

    /// Removes a backend and its key. Refused while any bot still uses it.
    pub async fn remove_backend(&self, id: &BackendId) -> Result<(), EngineError> {
        let _changing = self.inner.changing.lock().await;
        let record = self.backend_record(id)?;
        let users: Vec<String> = self
            .inner
            .store
            .bots()?
            .into_iter()
            .filter(|bot| &bot.backend == id)
            .map(|bot| bot.name)
            .collect();
        if !users.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{} is still used by {}. Move or delete those bots first.",
                record.label,
                users.join(", ")
            )));
        }
        let trials = self
            .inner
            .store
            .sessions()?
            .into_iter()
            .filter(|session| &session.backend == id && session.trial);
        for trial in trials {
            self.trial_close(&trial.id).await?;
        }
        self.move_off(id)?;
        self.remove_section(id).await?;
        self.inner.store.delete_backend(id)?;
        lock(&self.inner.backends).retain(|(backend, _), _| backend != id);
        lock(&self.inner.hermes).retain(|(backend, _), _| backend != id);
        lock(&self.inner.listings).retain(|(backend, _), _| backend != id);
        let codex = lock(&self.inner.codex).remove(id);
        if let Some(codex) = codex {
            codex.shutdown().await;
        }
        self.forget_acp(id).await;
        self.forget_claude(id).await;
        log::backend_removed(id, record.kind);
        if let Some(name) = record.key_ref {
            self.with_keys(move |keys| keys.delete(&name)).await?;
        }
        self.emit_backends();
        self.emit_hermes();
        Ok(())
    }

    /// The models a backend offers right now.
    pub async fn models(&self, id: &BackendId) -> Result<Vec<String>, EngineError> {
        let backend = self.agent(id, "").await?;
        Ok(backend.probe().await?.models)
    }

    // Bots

    pub fn bots(&self) -> Result<Vec<BotView>, EngineError> {
        let labels = self.backend_labels()?;
        let mut sessions: HashMap<SessionId, SessionRecord> = HashMap::new();
        let mut counts: HashMap<BotId, u32> = HashMap::new();
        for record in self.inner.store.sessions()? {
            if let Some(bot) = &record.bot
                && record.schedule.is_empty()
            {
                *counts.entry(bot.clone()).or_default() += 1;
            }
            sessions.insert(record.id.clone(), record);
        }
        let bots = self.inner.store.bots()?;
        let live = lock(&self.inner.live);
        Ok(bots
            .into_iter()
            .filter_map(|bot| {
                let current = sessions.get(bot.current.as_ref()?)?;
                let (label, kind) = labels
                    .get(&bot.backend)
                    .cloned()
                    .unwrap_or((String::new(), BackendKind::OpenAi));
                let count = counts.get(&bot.id).copied().unwrap_or_default();
                let view = live_view(live.get(&current.id), kind);
                let unmovable = moving::unmovable(&live, &bot);
                let mut row = bot_view(bot, current, count, label, view);
                row.unmovable = unmovable;
                Some(row)
            })
            .collect())
    }

    /// Creates a bot with its first conversation, which is empty.
    pub fn new_bot(&self, new: NewBot) -> Result<BotView, EngineError> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("Give the bot a name.".into()));
        }
        let role = checked_role(&new.role).map_err(EngineError::Invalid)?;
        let instructions = checked_instructions(&new.instructions).map_err(EngineError::Invalid)?;
        let handle = self.checked_handle(&new.backend, &new.handle)?;
        let kind = self.backend_record(&new.backend)?.kind;
        if let Some(group) = &new.group {
            self.group_record(group)?;
        }
        let mut bot = BotRecord {
            id: BotId::new(self.fresh_id("bot")),
            backend: new.backend,
            name: name.to_owned(),
            model: new.model.filter(|model| !model.trim().is_empty()),
            density: new.density,
            role,
            instructions,
            look: new.look.trim().to_owned(),
            current: None,
            created_at_ms: self.now(),
            handle,
            folder: String::new(),
            access: crate::adapters::codex::Access::Read.word().to_owned(),
            effort: String::new(),
            options: std::collections::BTreeMap::new(),
            group: new.group,
        };
        if matches!(kind, BackendKind::Codex | BackendKind::ClaudeCode) {
            self.set_codex_settings(&mut bot, new.codex.unwrap_or_default())?;
        }
        if kind == BackendKind::Acp {
            self.set_agent_settings(&mut bot, new.agent.unwrap_or_default())?;
        }
        let first = self.conversation_record(&bot);
        self.inner.store.create_bot(&bot, &first)?;
        self.emit_bots();
        self.bot_view_of(&bot.id)
    }

    /// Sets a bot's name, identity, backend and model. A Hermes bot keeps no model, since
    /// Hermes chooses its own. Changes apply from the next turn, and a move or a new role or
    /// instructions are noted in the current conversation. A move is refused while the bot works.
    pub fn edit_bot(&self, id: &BotId, edit: EditBot) -> Result<BotView, EngineError> {
        let name = edit.name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("Give the bot a name.".into()));
        }
        let role = checked_role(&edit.role).map_err(EngineError::Invalid)?;
        let instructions =
            checked_instructions(&edit.instructions).map_err(EngineError::Invalid)?;
        let _switching = lock(&self.inner.switching);
        let mut bot = self.bot_record(id)?;
        let before = bot.clone();
        let target = edit.backend.unwrap_or_else(|| bot.backend.clone());
        let backend = self.backend_record(&target)?;
        let handle = self.checked_handle(&target, &edit.handle)?;
        let model = edit.model.as_deref().map(str::trim).unwrap_or_default();
        bot.model = match backend.kind {
            BackendKind::Hermes => None,
            BackendKind::OpenAi if model.is_empty() => {
                return Err(EngineError::Invalid("Choose a model for the bot.".into()));
            }
            _ => (!model.is_empty()).then(|| model.to_owned()),
        };
        bot.backend = target;
        bot.handle = handle;
        let moved = bot.backend != before.backend || bot.handle != before.handle;
        let remodelled = bot.model != before.model;
        if moved || remodelled {
            self.ensure_movable(&before)?;
        }
        if moved && backend.id != before.backend {
            self.check_schedules_allowed(&before, &backend)?;
        }
        let kind_changed = !self
            .backend_record(&before.backend)
            .is_ok_and(|old| old.kind == backend.kind);
        if matches!(backend.kind, BackendKind::Codex | BackendKind::ClaudeCode) {
            let kept = (moved || kind_changed).then(|| CodexSettings {
                folder: bot.folder.clone(),
                access: crate::adapters::codex::Access::parse(&bot.access)
                    .unwrap_or(crate::adapters::codex::Access::Read),
                effort: if kind_changed {
                    String::new()
                } else {
                    bot.effort.clone()
                },
            });
            if let Some(settings) = edit.codex.or(kept) {
                self.set_codex_settings(&mut bot, settings)?;
            }
        }
        // An effort is kept only on the same backend with the same model.
        let chat_moved = backend.kind == BackendKind::OpenAi && (moved || remodelled);
        if chat_moved || !effort::keeps_effort(backend.kind) {
            bot.effort.clear();
        }
        if backend.kind == BackendKind::Acp {
            let kept = moved.then(|| AgentSettings {
                folder: bot.folder.clone(),
                options: std::collections::BTreeMap::new(),
            });
            if let Some(settings) = edit.agent.or(kept) {
                self.set_agent_settings(&mut bot, settings)?;
            }
        }
        bot.name = name.to_owned();
        bot.look = edit.look.trim().to_owned();
        let change = identity_change(&bot.role, &bot.instructions, &role, &instructions);
        bot.role = role;
        bot.instructions = instructions;
        self.inner.store.save_bot(&bot)?;
        if let Some(current) = &bot.current {
            if moved || remodelled {
                self.carry_over(current, &bot, remodelled)?;
            }
            self.note_identity_change(current, change)?;
        }

        let mut has_request = false;
        for state in lock(&self.inner.live).values_mut() {
            if state.owner.as_ref() == Some(id) {
                state.name = bot.name.clone();
                has_request |= !open_requests(state).is_empty();
            }
        }
        self.emit_bots();
        self.emit_schedules();
        if has_request {
            self.emit_pending();
        }
        self.bot_view_of(id)
    }

    /// Moves a bot to another backend or model, keeping its identity and whatever else it had
    /// that still applies there. Refused as `edit_bot` refuses.
    pub fn move_bot(&self, id: &BotId, to: MoveBot) -> Result<BotView, EngineError> {
        let bot = self.bot_record(id)?;
        let same = to.backend == bot.backend;
        let model = to
            .model
            .map(|model| model.trim().to_owned())
            .filter(|model| !model.is_empty());
        let effort = if same && model == bot.model {
            bot.effort.clone()
        } else {
            String::new()
        };
        let handle = to.handle.unwrap_or_else(|| {
            if same {
                bot.handle.clone()
            } else {
                String::new()
            }
        });
        let options = to.options.unwrap_or_else(|| {
            if same {
                bot.options.clone()
            } else {
                std::collections::BTreeMap::new()
            }
        });
        let edit = EditBot {
            backend: Some(to.backend),
            handle,
            name: bot.name.clone(),
            model,
            role: bot.role.clone(),
            instructions: bot.instructions.clone(),
            look: bot.look.clone(),
            codex: Some(CodexSettings {
                folder: bot.folder.clone(),
                access: crate::adapters::codex::Access::parse(&bot.access)
                    .unwrap_or(crate::adapters::codex::Access::Read),
                effort,
            }),
            agent: Some(AgentSettings {
                folder: bot.folder.clone(),
                options,
            }),
        };
        self.edit_bot(id, edit)
    }

    /// A bot's identity and the text it sends to the model.
    pub fn identity(&self, id: &BotId) -> Result<IdentityView, EngineError> {
        let bot = self.bot_record(id)?;
        let backend = self.backend_record(&bot.backend)?;
        let persona = Persona {
            name: &bot.name,
            role: &bot.role,
            instructions: &bot.instructions,
        };
        let sent = self.compose_now(persona, &backend);
        Ok(IdentityView {
            sent,
            look: look_of(&bot.look, &bot.name),
            name: bot.name,
            role: bot.role,
            instructions: bot.instructions,
            model: bot.model,
        })
    }

    /// The text a draft identity would send on a backend now, tidied as a saved one is. With
    /// no backend chosen it is the identity alone.
    pub fn compose_identity(
        &self,
        name: &str,
        role: &str,
        instructions: &str,
        backend: Option<&BackendId>,
    ) -> Result<Option<String>, EngineError> {
        let role = tidy_role(role);
        let instructions = tidy_instructions(instructions);
        let name = name.trim();
        let Some(backend) = backend else {
            return Ok(crate::identity::compose(name, &role, &instructions));
        };
        let backend = self.backend_record(backend)?;
        let persona = Persona {
            name,
            role: &role,
            instructions: &instructions,
        };
        Ok(self.compose_now(persona, &backend))
    }

    /// What a bot's conversation on this backend would be sent now, outside any schedule's run.
    fn compose_now(&self, persona: Persona<'_>, backend: &BackendRecord) -> Option<String> {
        let text = situation::compose(&Situation {
            persona: Some(persona),
            note: note_of(backend).as_deref(),
            today: date_at(self.now(), &self.zone()),
            run: None,
        });
        sent_as(backend.kind, text)
    }

    /// The text every turn of a conversation is sent ahead of it. `opening` marks the turn a
    /// schedule sent to start its run.
    fn instructions_for(
        &self,
        record: &SessionRecord,
        who: &Who,
        opening: bool,
    ) -> Result<Option<String>, EngineError> {
        let backend = self.backend_record(&record.backend)?;
        let note = note_of(&backend);
        // A Hermes section conversation has only the agent's name, which is no persona.
        let persona = (record.bot.is_some() || !record.section).then_some(Persona {
            name: &who.name,
            role: &who.role,
            instructions: &who.instructions,
        });
        let schedule = if record.schedule.is_empty() {
            None
        } else {
            let id = ScheduleId::new(record.schedule.as_str());
            self.inner.store.schedule(&id)?
        };
        let now = self.now();
        let zone = self.zone();
        let (hour12, year) = self.words(&zone);
        let rule = schedule
            .as_ref()
            .map(|s| describe(&s.repeat, hour12, year))
            .unwrap_or_default();
        let run = match &schedule {
            None => None,
            Some(schedule) if opening => {
                let due = self
                    .inner
                    .store
                    .run_of(&record.id)?
                    .filter(|run| run.late)
                    .map(|run| time_at(run.due_ms, &zone));
                Some(Run::Opening {
                    schedule: &schedule.name,
                    rule: &rule,
                    now: time_at(now, &zone),
                    due,
                    hour12,
                })
            }
            Some(schedule) => Some(Run::Reply {
                schedule: &schedule.name,
            }),
        };
        // A note that is off takes the schedule's paragraph with it.
        let run = run.filter(|_| note.is_some());
        let situation = Situation {
            persona,
            note: note.as_deref(),
            today: date_at(now, &zone),
            run,
        };
        Ok(sent_as(backend.kind, situation::compose(&situation)))
    }

    /// Deletes a bot and every one of its conversations, with its schedules and their runs,
    /// stopping any turn under way in them.
    pub async fn delete_bot(&self, id: &BotId) -> Result<(), EngineError> {
        let taken: Vec<(SessionRecord, Option<Live>)> = {
            // No turn can start while this is held, so none is left out of the stops below.
            let _switching = lock(&self.inner.switching);
            let sessions = self.inner.store.delete_bot(id)?;
            let mut live = lock(&self.inner.live);
            let taken = sessions
                .into_iter()
                .map(|record| {
                    let state = live.remove(&record.id);
                    (record, state)
                })
                .collect();
            live.retain(|_, state| state.owner.as_ref() != Some(id));
            taken
        };
        self.emit_bots();
        self.emit_schedules();
        self.emit_pending();
        self.emit_moment(Moment::BotDeleted { bot: id.clone() });
        for (record, _) in &taken {
            if !record.schedule.is_empty() {
                self.emit_moment(Moment::BotDeleted {
                    bot: BotId::new(record.id.as_str()),
                });
            }
        }
        for (record, state) in taken {
            self.stop_taken(&record, state).await;
        }
        Ok(())
    }

    /// The whole spend of a bot, across all its conversations, deleted ones included.
    pub fn bot_spend(&self, id: &BotId) -> Result<SpendView, EngineError> {
        self.bot_record(id)?;
        Ok(spend_view(&self.inner.store.usage_for_bot(id)?))
    }

    // Conversations

    /// Starts a fresh conversation and makes it the bot's current one. Refused while the
    /// current one is not at rest, and does nothing while the current one is empty.
    pub fn new_conversation(&self, id: &BotId) -> Result<BotView, EngineError> {
        let _switching = lock(&self.inner.switching);
        let bot = self.bot_record(id)?;
        if let Some(current) = &bot.current {
            self.ensure_at_rest(&bot.name, current, "")?;
            if self.is_empty(current)? {
                return self.bot_view_of(id);
            }
        }
        let fresh = self.conversation_record(&bot);
        self.inner.store.save_session(&fresh)?;
        self.inner.store.set_current(id, &fresh.id)?;
        self.emit_bots();
        self.bot_view_of(id)
    }

    /// A bot's conversations, the most recently active first.
    pub fn conversations(&self, id: &BotId) -> Result<Vec<ConversationView>, EngineError> {
        let bot = self.bot_record(id)?;
        let records = self.inner.store.conversations(id)?;
        let live = lock(&self.inner.live);
        Ok(records
            .into_iter()
            .map(|record| ConversationView {
                state: match live.get(&record.id) {
                    Some(state) => state.tracker.state(),
                    None => stored_state(record.state),
                },
                current: bot.current.as_ref() == Some(&record.id),
                id: record.id,
                title: record.title,
                created_at_ms: record.created_at_ms,
                updated_at_ms: record.updated_at_ms,
            })
            .collect())
    }

    /// Makes one of a bot's conversations its current one. Refused while the current one is
    /// not at rest. An empty conversation left behind is deleted.
    pub fn open_conversation(
        &self,
        id: &BotId,
        session: &SessionId,
    ) -> Result<BotView, EngineError> {
        let _switching = lock(&self.inner.switching);
        let bot = self.bot_record(id)?;
        let target = self.session_record(session)?;
        if target.bot.as_ref() != Some(id) || !target.schedule.is_empty() {
            return Err(EngineError::Invalid(format!(
                "That conversation isn't one of {}'s.",
                bot.name
            )));
        }
        if bot.current.as_ref() == Some(session) {
            return self.bot_view_of(id);
        }
        if let Some(current) = &bot.current {
            self.ensure_at_rest(&bot.name, current, "")?;
        }
        self.inner.store.set_current(id, session)?;
        if let Some(left) = &bot.current
            && self.is_empty(left)?
        {
            lock(&self.inner.live).remove(left);
            self.inner.store.delete_conversation(left)?;
        }
        self.emit_bots();
        self.bot_view_of(id)
    }

    /// Deletes one of a bot's conversations, keeping its usage in the spend. Refused while it
    /// is not at rest. When it was the current one, the most recently active other
    /// conversation takes its place, or a new empty one when there is none.
    pub fn delete_conversation(&self, session: &SessionId) -> Result<BotView, EngineError> {
        let _switching = lock(&self.inner.switching);
        let record = self.session_record(session)?;
        let Some(id) = record.bot.filter(|_| record.schedule.is_empty()) else {
            return Err(EngineError::Invalid(
                "This conversation isn't one of a bot's own.".into(),
            ));
        };
        let bot = self.bot_record(&id)?;
        self.ensure_at_rest(&bot.name, session, " Stop it before deleting it.")?;
        if bot.current.as_ref() == Some(session) {
            let other = self
                .inner
                .store
                .conversations(&id)?
                .into_iter()
                .find(|conversation| &conversation.id != session);
            let next = match other {
                Some(conversation) => conversation.id,
                None => {
                    let fresh = self.conversation_record(&bot);
                    self.inner.store.save_session(&fresh)?;
                    fresh.id
                }
            };
            self.inner.store.set_current(&id, &next)?;
        }
        lock(&self.inner.live).remove(session);
        self.inner.store.delete_conversation(session)?;
        self.emit_bots();
        self.bot_view_of(&id)
    }

    /// Opens a session's conversation and marks its result as read.
    pub fn open(&self, session: &SessionId) -> Result<ThreadView, EngineError> {
        self.ensure_live(session)?;
        self.transition(session, Input::Read)?;
        let draft = self.inner.store.draft(session)?.unwrap_or_default();
        let draft_attachments = self.inner.store.draft_attachments(session)?;
        let live = lock(&self.inner.live);
        let state = live
            .get(session)
            .ok_or_else(|| not_found("session", session))?;
        Ok(ThreadView {
            session: session.clone(),
            items: state.thread.items().to_vec(),
            request: state.thread.request().cloned(),
            draft,
            draft_attachments,
            last_seq: state.last_seq,
            last_turn: last_turn_view(state),
            waiting: waiting_views(state),
            waiting_rev: state.waiting_rev,
        })
    }

    pub fn set_draft(&self, session: &SessionId, text: &str) -> Result<(), EngineError> {
        Ok(self.inner.store.set_draft(session, text)?)
    }

    // Attachments

    /// Checks a file and stores it, in the draft or for the message being edited. A file
    /// that can't be attached is refused with a sentence that says why.
    pub fn attach(
        &self,
        session: &SessionId,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        to: AttachTo,
    ) -> Result<Attachment, EngineError> {
        let record = self.session_record(session)?;
        if record.trial {
            return Err(EngineError::Invalid(TRIAL_ATTACHMENTS.into()));
        }
        let checked = attachment::check(name, media_type, bytes).map_err(EngineError::Invalid)?;
        let attachment = Attachment {
            id: AttachmentId::new(self.fresh_id("a")),
            kind: checked.kind,
            name: checked.name,
            media_type: checked.media_type,
            size: bytes.len() as u64,
            width: checked.width,
            height: checked.height,
        };
        let place = match to {
            AttachTo::Draft => {
                let mut draft = self.inner.store.draft_attachments(session)?;
                draft.push(attachment.clone());
                attachment::check_set(&draft).map_err(EngineError::Invalid)?;
                AttachmentPlace::Draft
            }
            AttachTo::Edit => AttachmentPlace::Loose,
        };
        self.inner
            .store
            .add_attachment(session, &attachment, bytes, place, self.now())?;
        Ok(attachment)
    }

    /// Takes an attachment out of the draft, or one added while editing, and deletes it.
    pub fn remove_attachment(
        &self,
        session: &SessionId,
        id: &AttachmentId,
    ) -> Result<(), EngineError> {
        match self.inner.store.attachment(id)? {
            Some((owner, _, AttachmentPlace::Draft | AttachmentPlace::Loose))
                if &owner == session =>
            {
                self.inner.store.delete_attachments(&[id])?;
                Ok(())
            }
            Some((owner, ..)) if &owner == session => Err(EngineError::Invalid(
                "That attachment was already sent, so it can't be removed.".into(),
            )),
            _ => Err(not_found("attachment", id)),
        }
    }

    /// An attachment with its bytes.
    pub fn attachment(&self, id: &AttachmentId) -> Result<(Attachment, Vec<u8>), EngineError> {
        let (_, attachment, _) = self
            .inner
            .store
            .attachment(id)?
            .ok_or_else(|| not_found("attachment", id))?;
        let bytes = self
            .inner
            .store
            .attachment_bytes(id)?
            .ok_or_else(|| not_found("attachment", id))?;
        Ok((attachment, bytes))
    }

    /// The text and images a message is sent as: its words followed by its text files, and
    /// its images in order.
    fn expand(
        &self,
        text: &str,
        attachments: &[Attachment],
    ) -> Result<(String, Vec<ImagePart>), EngineError> {
        let mut files = Vec::new();
        let mut images = Vec::new();
        for attachment in attachments {
            let bytes = self
                .inner
                .store
                .attachment_bytes(&attachment.id)?
                .ok_or_else(|| not_found("attachment", &attachment.id))?;
            match attachment.kind {
                AttachmentKind::Image => images.push(ImagePart {
                    media_type: attachment.media_type.clone(),
                    bytes,
                }),
                AttachmentKind::Text => {
                    let text = String::from_utf8(bytes).map_err(|_| {
                        EngineError::Invalid(format!(
                            "{} couldn't be read as text.",
                            attachment.name
                        ))
                    })?;
                    files.push((attachment.name.as_str(), text));
                }
            }
        }
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        Ok((attachment::compose(text, &files), images))
    }

    /// The text a running turn is sent for a waiting message. It carries no images.
    fn steer_text(&self, text: &str, attachments: &[Attachment]) -> String {
        if attachments.is_empty() {
            return text.to_owned();
        }
        self.expand(text, attachments)
            .map_or_else(|_| text.to_owned(), |(text, _)| text)
    }

    // Turns

    /// Sends a message and starts a turn. The reply arrives through the sink. Only a bot's
    /// current conversation can be sent to. While a turn runs the message waits on it: it
    /// goes to the run on a backend that takes it, and is held for the next turn otherwise.
    pub async fn send(&self, session: &SessionId, text: &str) -> Result<(), EngineError> {
        let text = text.trim();
        self.follow_bot(session)?;
        let (record, request) = match self.begin_turn(session, Outgoing::New(text))? {
            Begun::Turn(turn) => *turn,
            Begun::Waiting { flush: true } => {
                // A backend that can't be reached now leaves the message for the turn's end.
                let record = self.session_record(session)?;
                if let Ok(backend) = self.turn_backend(&record).await {
                    tokio::spawn(self.clone().flush(session.clone(), backend));
                }
                return Ok(());
            }
            Begun::Waiting { flush: false } | Begun::Nothing => return Ok(()),
        };
        let backend = match self.session_backend(&record).await {
            Ok(backend) => backend,
            Err(error) => {
                self.fail_turn(session, &error.to_string(), Failure::of_engine(&error));
                return Ok(());
            }
        };
        let engine = self.clone();
        let session = session.clone();
        tokio::spawn(async move { engine.run_turn(session, backend, request).await });
        Ok(())
    }

    /// Takes back the last turn and sends its message again, or `text` in its place, as one
    /// step. What the backend keeps decides what can be taken back, and a request that can't
    /// be met is refused whole. The reply arrives through the sink.
    pub async fn redo(&self, session: &SessionId, text: Option<&str>) -> Result<(), EngineError> {
        self.redo_with(session, text, None).await
    }

    /// As `redo`. An edit sends `attachments` in place of the message's own when given: any
    /// of its own and any added while editing, in order.
    pub async fn redo_with(
        &self,
        session: &SessionId,
        text: Option<&str>,
        attachments: Option<&[AttachmentId]>,
    ) -> Result<(), EngineError> {
        let outgoing = match text.map(str::trim) {
            Some("") if attachments.is_none_or(<[AttachmentId]>::is_empty) => {
                return Err(empty_message());
            }
            Some(text) => Outgoing::Edited(text, attachments),
            None => Outgoing::Again,
        };
        self.follow_bot(session)?;
        let record = self.session_record(session)?;
        // Found first, so a backend that can't be used refuses before anything is taken back.
        let backend = self.session_backend(&record).await?;
        let Begun::Turn(turn) = self.begin_turn(session, outgoing)? else {
            return Ok(());
        };
        let (_, request) = *turn;
        let engine = self.clone();
        let session = session.clone();
        tokio::spawn(async move { engine.run_turn(session, backend, request).await });
        Ok(())
    }

    /// Checks a send may start, takes back the last turn when asked to, stores the message
    /// and marks the turn as submitted. A new message sent while a turn runs waits on it.
    /// A new message takes whatever attachments the draft holds.
    fn begin_turn(
        &self,
        session: &SessionId,
        outgoing: Outgoing<'_>,
    ) -> Result<Begun, EngineError> {
        let _switching = lock(&self.inner.switching);
        let closing = self.closing();
        if closing && !matches!(outgoing, Outgoing::Passed(..)) {
            return Err(EngineError::Invalid(CLOSING.into()));
        }
        let mut record = self.session_record(session)?;
        let who = self.who(&record)?;
        if let Some(bot) = &record.bot
            && record.schedule.is_empty()
            && self.bot_record(bot)?.current.as_ref() != Some(session)
        {
            return Err(EngineError::Invalid(format!(
                "This isn't {}'s current conversation. Open it to continue it.",
                who.name
            )));
        }
        self.ensure_live(session)?;
        let draft = match outgoing {
            Outgoing::New(text) => {
                let draft = self.inner.store.draft_attachments(session)?;
                if text.is_empty() && draft.is_empty() {
                    return Err(empty_message());
                }
                attachment::check_set(&draft).map_err(EngineError::Invalid)?;
                draft
            }
            _ => Vec::new(),
        };
        let opening;
        let (messages, landing, redo, first_from) = {
            let mut live = lock(&self.inner.live);
            let state = live
                .get_mut(session)
                .ok_or_else(|| not_found("session", session))?;
            let busy = state.tracker.active() || state.carry;
            opening = !record.schedule.is_empty()
                && matches!(outgoing, Outgoing::New(_))
                && state.thread.turn_count() == 0;
            match outgoing {
                Outgoing::New(text) if busy => {
                    if record.trial {
                        return Err(EngineError::Busy);
                    }
                    let flush = self.queue(session, state, text, draft)?;
                    return Ok(Begun::Waiting { flush });
                }
                // One passed on while Mosspit quits waits until it is next opened.
                Outgoing::Passed(text, from) if busy || closing => {
                    self.hold_passed(session, state, text, from)?;
                    return Ok(Begun::Waiting { flush: false });
                }
                Outgoing::Waiting => {
                    if !state.carry {
                        return Ok(Begun::Nothing);
                    }
                    state.carry = false;
                    // A turn begun meanwhile keeps the held messages until it ends.
                    if state.tracker.active() || state.waiting.is_empty() {
                        return Ok(Begun::Nothing);
                    }
                    // A message from another bot starts a turn alone. The person's messages
                    // before the next one from a bot go together.
                    let take = match state.waiting.first() {
                        Some(first) if first.from.is_some() => 1,
                        _ => state
                            .waiting
                            .iter()
                            .take_while(|w| w.from.is_none())
                            .count(),
                    };
                    let chosen = &state.waiting[..take];
                    let messages = chosen
                        .iter()
                        .map(|w| (w.text.clone(), w.attachments.clone()))
                        .collect();
                    let ids = chosen.iter().map(|w| w.id).collect();
                    (messages, ids, None, chosen[0].from.clone())
                }
                _ if busy => return Err(EngineError::Busy),
                Outgoing::New(text) => (vec![(text.to_owned(), draft)], Vec::new(), None, None),
                Outgoing::Passed(text, from) => (
                    vec![(text.to_owned(), Vec::new())],
                    Vec::new(),
                    None,
                    Some(from.clone()),
                ),
                Outgoing::Again | Outgoing::Edited(..) => {
                    let edit = matches!(outgoing, Outgoing::Edited(..));
                    let turn = state.thread.last_turn().ok_or_else(|| {
                        EngineError::Invalid(if edit {
                            "There is no message to edit yet.".into()
                        } else {
                            "There is no message to send again yet.".into()
                        })
                    })?;
                    if turn.from.is_some() {
                        return Err(EngineError::Invalid(PASSED_REDO.into()));
                    }
                    let joined = state.thread.last_joined().to_vec();
                    if edit && !joined.is_empty() {
                        return Err(EngineError::Invalid(JOINED_EDIT.into()));
                    }
                    let redo = plan(state, turn, edit)?;
                    let message = match outgoing {
                        Outgoing::Edited(text, kept) => {
                            let attachments = match kept {
                                Some(ids) => self.edited_set(session, ids, &turn.attachments)?,
                                None => turn.attachments.clone(),
                            };
                            if text.is_empty() && attachments.is_empty() {
                                return Err(empty_message());
                            }
                            attachment::check_set(&attachments).map_err(EngineError::Invalid)?;
                            (text.to_owned(), attachments)
                        }
                        _ => (turn.text.clone(), turn.attachments.clone()),
                    };
                    // Every message that started the turn goes again, each as it was.
                    let mut messages = vec![message];
                    messages.extend(joined);
                    (messages, Vec::new(), Some(redo), None)
                }
            }
        };
        let (first, first_attachments) = messages.first().cloned().unwrap_or_default();
        let person: Vec<&str> = messages
            .iter()
            .skip(usize::from(first_from.is_some()))
            .map(|(text, _)| text.as_str())
            .collect();
        let bots = if person.iter().any(|text| text.contains('@')) {
            self.named_bots()?
        } else {
            Vec::new()
        };
        let peers = self.peers_of(&Self::pass_set(
            &record,
            first_from.as_ref(),
            &person,
            &bots,
        ))?;
        // Read before anything is stored, so a file that can't be read changes nothing.
        let mut parts = Vec::new();
        let mut images = Vec::new();
        for (index, (text, attachments)) in messages.iter().enumerate() {
            let (mut text, found) = self.expand(text, attachments)?;
            if index == 0
                && let Some(from) = &first_from
            {
                text = self.passed_text(from, &who.name, &text, &peers)?;
            }
            if !text.is_empty() {
                parts.push(text);
            }
            images.extend(found);
        }
        if first_from.is_none() && !peers.is_empty() {
            parts.push(pass::tagged_note(&passing::peer_list(&peers)));
        }
        let instructions = self.instructions_for(&record, &who, opening)?;
        let codex = self.codex_run(&record)?;
        let agent = self.agent_run(&record)?;
        let reasoning_effort = self.chat_effort(&record)?;

        let mut changed = false;
        if redo.as_ref().is_some_and(|redo| redo.fresh_session) && record.remote_id.is_some() {
            record.remote_id = None;
            changed = true;
        }
        let take_back = redo.as_ref().and_then(|redo| redo.take_back);
        // A move noted after the turn stays noted, now ahead of the turn sent again.
        let moves: Vec<BackendEvent> = match take_back {
            Some(from) => self
                .inner
                .store
                .events_after(session, from.saturating_sub(1), usize::MAX)?
                .into_iter()
                .map(|stored| stored.event)
                .filter(|event| matches!(event, BackendEvent::Moved { .. }))
                .collect(),
            None => Vec::new(),
        };
        // A backend that keeps nothing is sent the history. One that keeps sessions is
        // handed the earlier conversation when this turn starts a new session there. Both
        // are read without the turn to take back, before it is.
        let (history, handover) = {
            let live = lock(&self.inner.live);
            match live.get(session) {
                Some(state) if state.kind == BackendKind::OpenAi || record.remote_id.is_none() => {
                    let before = take_back.map(|from| {
                        let mut thread = state.thread.clone();
                        thread.apply(&StoredEvent {
                            seq: state.last_seq + 1,
                            remote_seq: None,
                            at_ms: self.now(),
                            event: BackendEvent::TakenBack { from },
                        });
                        thread
                    });
                    let thread = before.as_ref().unwrap_or(&state.thread);
                    if state.kind == BackendKind::OpenAi {
                        let read =
                            |text: &str, attachments: &[Attachment]| self.expand(text, attachments);
                        (thread.history_with(read)?, None)
                    } else {
                        (Vec::new(), handover::compose(thread.items()))
                    }
                }
                _ => (Vec::new(), None),
            }
        };

        if let Some(from) = take_back {
            self.ingest(session, &BackendEvent::TakenBack { from })?;
            for moved in &moves {
                self.ingest(session, moved)?;
            }
            if redo.is_some_and(|redo| redo.first) {
                record.title.clear();
            }
        }
        if record.title.is_empty() {
            record.title = title_of(&first, &first_attachments);
            changed = true;
        }
        if changed {
            record.updated_at_ms = self.now();
            self.inner.store.save_session(&record)?;
        }
        // The first message starts the turn and any others join it.
        let message = BackendEvent::UserMessage {
            text: first.clone(),
            attachments: first_attachments.clone(),
            from: first_from,
        };
        let joined = (messages.len() > 1).then(|| BackendEvent::Interjected {
            texts: messages[1..].iter().map(|(text, _)| text.clone()).collect(),
            cut: None,
            attachments: messages[1..].iter().map(|(_, a)| a.clone()).collect(),
        });
        match landing.split_first() {
            None => {
                self.ingest(session, &message)?;
                if let Some(joined) = &joined {
                    self.ingest(session, joined)?;
                }
            }
            Some((head, rest)) => {
                self.record(session, &message, None, &[*head])?;
                if let Some(joined) = &joined {
                    self.record(session, joined, None, rest)?;
                }
            }
        }
        // The message's attachments now belong to it, from the draft or from the edit.
        if matches!(outgoing, Outgoing::New(_) | Outgoing::Edited(..)) {
            let ids: Vec<&AttachmentId> = first_attachments.iter().map(|a| &a.id).collect();
            self.inner
                .store
                .set_attachment_place(&ids, AttachmentPlace::Kept)?;
        }
        // A message sent again or edited never came from the draft, so the draft stays.
        if matches!(outgoing, Outgoing::New(_)) {
            self.inner.store.set_draft(session, "")?;
        }
        if let Some(state) = lock(&self.inner.live).get_mut(session) {
            state.told = peers
                .iter()
                .map(|b| (b.id.clone(), b.name.clone()))
                .collect();
        }
        self.transition(session, Input::Submitted)?;

        let mut text = parts.join("\n\n");
        if let Some(handover) = handover {
            text = if text.is_empty() {
                handover
            } else {
                format!("{handover}\n\n{text}")
            };
        }
        let request = TurnRequest {
            session: record.remote_id.clone().map(SessionId::new),
            history,
            text,
            images,
            instructions,
            model: who.model,
            reasoning_effort,
            max_output_tokens: None,
            codex,
            agent,
        };
        Ok(Begun::Turn(Box::new((record, request))))
    }

    /// The attachments an edit sends, by id: any of the message's own, and any attached
    /// while editing.
    fn edited_set(
        &self,
        session: &SessionId,
        ids: &[AttachmentId],
        own: &[Attachment],
    ) -> Result<Vec<Attachment>, EngineError> {
        ids.iter()
            .map(|id| {
                if let Some(found) = own.iter().find(|a| &a.id == id) {
                    return Ok(found.clone());
                }
                match self.inner.store.attachment(id)? {
                    Some((owner, found, AttachmentPlace::Loose)) if &owner == session => Ok(found),
                    _ => Err(EngineError::Invalid(
                        "One of the attachments is no longer there. Attach it again.".into(),
                    )),
                }
            })
            .collect()
    }

    /// Keeps a message sent while a turn runs, and says whether it can go to the run now.
    /// Once one of the person's messages is held, the ones after it are held too, so their
    /// order holds. Hermes can't take an image into a running turn, so a message with one is
    /// held.
    fn queue(
        &self,
        session: &SessionId,
        state: &mut Live,
        text: &str,
        attachments: Vec<Attachment>,
    ) -> Result<bool, EngineError> {
        let images = attachment::has_images(&attachments);
        let held = state.carry
            || state.steer == Some(false)
            || images
            || state
                .waiting
                .iter()
                .any(|w| w.stage == WaitingStage::Held && w.from.is_none());
        // Held messages go out together as the next turn, so their images count together.
        if held && images {
            let mut together: Vec<Attachment> = state
                .waiting
                .iter()
                .filter(|w| w.stage == WaitingStage::Held && w.from.is_none())
                .flat_map(|w| w.attachments.iter().cloned())
                .collect();
            together.extend(attachments.iter().cloned());
            if attachment::image_bytes(&together) > attachment::MAX_IMAGES_BYTES {
                return Err(EngineError::Invalid(attachment::TOO_LARGE_TOGETHER.into()));
            }
        }
        if held && state.kind == BackendKind::Hermes {
            self.check_held_size(session, state, text, &attachments)?;
        }
        let stage = if held {
            WaitingStage::Held
        } else {
            WaitingStage::Queued
        };
        let at_ms = self.now();
        let id = self
            .inner
            .store
            .add_waiting_with(session, text, &attachments, stage, at_ms)?;
        self.inner.store.set_draft(session, "")?;
        state.waiting.push(Waiting {
            id,
            text: text.to_owned(),
            attachments,
            at_ms,
            stage,
            after_tool: false,
            sending: false,
            from: None,
        });
        self.send_waiting(session, state);
        Ok(stage == WaitingStage::Queued && state.turn.is_some())
    }

    /// Keeps another bot's message for the next turn. It never goes to the running turn.
    fn hold_passed(
        &self,
        session: &SessionId,
        state: &mut Live,
        text: &str,
        from: &Sender,
    ) -> Result<(), EngineError> {
        let at_ms = self.now();
        let id = self.inner.store.add_passed(session, text, from, at_ms)?;
        state.waiting.push(Waiting {
            id,
            text: text.to_owned(),
            attachments: Vec::new(),
            at_ms,
            stage: WaitingStage::Held,
            after_tool: false,
            sending: false,
            from: Some(from.clone()),
        });
        self.send_waiting(session, state);
        Ok(())
    }

    /// Refuses a message that would make the held messages, which go out together as the
    /// next turn, too large for Hermes to take.
    fn check_held_size(
        &self,
        session: &SessionId,
        state: &Live,
        text: &str,
        attachments: &[Attachment],
    ) -> Result<(), EngineError> {
        let mut parts = Vec::new();
        let mut images = Vec::new();
        let held = state
            .waiting
            .iter()
            .filter(|w| w.stage == WaitingStage::Held && w.from.is_none())
            .map(|w| (w.text.as_str(), w.attachments.as_slice()));
        for (text, attachments) in held.chain([(text, attachments)]) {
            let (text, found) = self.expand(text, attachments)?;
            if !text.is_empty() {
                parts.push(text);
            }
            images.extend(found);
        }
        let record = self.session_record(session)?;
        let who = self.who(&record)?;
        let request = TurnRequest {
            session: record.remote_id.clone().map(SessionId::new),
            history: Vec::new(),
            text: parts.join("\n\n"),
            images,
            instructions: self.instructions_for(&record, &who, false)?,
            model: None,
            reasoning_effort: None,
            max_output_tokens: None,
            codex: None,
            agent: None,
        };
        if crate::adapters::hermes::too_large(&request) {
            return Err(EngineError::Invalid(attachment::TOO_LARGE_WAITING.into()));
        }
        Ok(())
    }

    /// Removes a held message before it is sent, the person's or another bot's.
    pub fn remove_waiting(&self, session: &SessionId, id: &str) -> Result<(), EngineError> {
        let mut live = lock(&self.inner.live);
        let state = live
            .get_mut(session)
            .ok_or_else(|| not_found("session", session))?;
        let index = state
            .waiting
            .iter()
            .position(|w| w.id.to_string() == id)
            .ok_or_else(|| EngineError::Invalid("That message is no longer waiting.".into()))?;
        let waiting = &state.waiting[index];
        if waiting.stage != WaitingStage::Held || waiting.sending {
            return Err(EngineError::Invalid(format!(
                "{} has this message already, so it can't be removed.",
                state.name
            )));
        }
        self.inner.store.remove_waiting(&[waiting.id])?;
        let ids: Vec<&AttachmentId> = waiting.attachments.iter().map(|a| &a.id).collect();
        self.inner.store.delete_attachments(&ids)?;
        state.waiting.remove(index);
        self.send_waiting(session, state);
        Ok(())
    }

    // Trials

    /// Starts an empty trial on a backend. `handle` names the Hermes bot it runs on, empty for
    /// the server's default agent. A chat backend needs a model.
    pub fn trial_open(
        &self,
        backend: &BackendId,
        handle: &str,
        model: Option<String>,
    ) -> Result<TrialView, EngineError> {
        let record = self.backend_record(backend)?;
        let handle = self.checked_handle(backend, handle)?;
        let model = trial_model(record.kind, model.as_deref(), None)?;
        let now = self.now();
        let session = SessionId::new(self.fresh_id("t"));
        self.inner.store.save_session(&SessionRecord {
            id: session.clone(),
            backend: backend.clone(),
            bot: None,
            remote_id: None,
            name: String::new(),
            title: String::new(),
            model,
            state: RunState::Idle,
            density: Density::Desk,
            created_at_ms: now,
            updated_at_ms: now,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            trial: true,
            handle,
            section: false,
            origin: String::new(),
            schedule: String::new(),
        })?;
        let thread = self.open(&session)?;
        Ok(TrialView {
            bot: self.trial_view(&session)?,
            thread,
        })
    }

    /// Stores a draft identity on a trial, then sends a message with it as `send` does.
    pub async fn trial_send(
        &self,
        trial: &SessionId,
        draft: TrialDraft,
        text: &str,
    ) -> Result<(), EngineError> {
        let mut record = self.session_record(trial)?;
        if !record.trial {
            return Err(EngineError::Invalid(
                "This conversation isn't a trial.".into(),
            ));
        }
        if text.trim().is_empty() {
            return Err(EngineError::Invalid("The message is empty.".into()));
        }
        let name = draft.name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("Give the bot a name.".into()));
        }
        let role = checked_role(&draft.role).map_err(EngineError::Invalid)?;
        let instructions =
            checked_instructions(&draft.instructions).map_err(EngineError::Invalid)?;
        let kind = self.backend_record(&record.backend)?.kind;
        let model = trial_model(kind, draft.model.as_deref(), record.model.as_deref())?;
        self.ensure_live(trial)?;
        if self.turn_active(trial) {
            return Err(EngineError::Busy);
        }

        record.name = name.to_owned();
        record.model = model;
        let change = identity_change(&record.role, &record.instructions, &role, &instructions);
        record.role = role;
        record.instructions = instructions;
        self.inner.store.edit_session(&record)?;
        if matches!(kind, BackendKind::Codex | BackendKind::ClaudeCode) {
            let settings = draft.codex.unwrap_or_default();
            self.check_codex_settings(&settings)?;
            lock(&self.inner.trial_codex).insert(trial.clone(), settings);
        }
        if kind == BackendKind::Acp {
            let settings = draft.agent.unwrap_or_default();
            self.check_agent_settings(&settings)?;
            lock(&self.inner.trial_agent).insert(trial.clone(), settings);
        }
        self.note_identity_change(trial, change)?;
        self.send(trial, text).await
    }

    /// Stops a trial's running turn, then deletes the trial. Its usage still counts in the spend.
    pub async fn trial_close(&self, trial: &SessionId) -> Result<(), EngineError> {
        let Some(record) = self.inner.store.session(trial)? else {
            return Ok(());
        };
        if !record.trial {
            return Err(EngineError::Invalid(
                "This conversation isn't a trial.".into(),
            ));
        }
        self.drop_live(&record).await;
        lock(&self.inner.trial_codex).remove(trial);
        lock(&self.inner.trial_agent).remove(trial);
        self.inner.store.delete_trial(trial)?;
        Ok(())
    }

    /// Asks the backend to stop the running turn. A timer flags a stop nothing confirms.
    pub async fn stop(&self, session: &SessionId) -> Result<(), EngineError> {
        let Some((number, turn)) = self.transition_turn(session, Input::StopRequested)? else {
            return Ok(());
        };
        // The timer starts first so a stop call that never returns is still reported.
        let engine = self.clone();
        let timed = session.clone();
        let wait = self.inner.stop_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = engine.transition(&timed, Input::StopTimedOut { turn: number });
        });
        if let Some(turn) = turn {
            let record = self.session_record(session)?;
            let backend = self.turn_backend(&record).await?;
            // A failed stop call is not an error here: the timer reports it as unconfirmed.
            let _ = backend.stop(&turn).await;
        }
        Ok(())
    }

    pub async fn answer(
        &self,
        session: &SessionId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), EngineError> {
        let turn = lock(&self.inner.live)
            .get(session)
            .and_then(|state| state.turn.clone())
            .ok_or_else(|| EngineError::NotFound("a running turn".into()))?;
        let record = self.session_record(session)?;
        let backend = self.turn_backend(&record).await?;
        backend
            .answer(&turn, request, answer.clone())
            .await
            .map_err(|error| agent_error(&record.handle, error))?;
        match self
            .inner
            .store
            .record_answer(session, request, &answer, self.now())
        {
            Ok(()) | Err(StoreError::AlreadyAnswered) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    // Interview

    /// Asks the model for the questions whose answers would most change how the bot works.
    pub async fn interview_questions(
        &self,
        id: &str,
        context: InterviewContext,
    ) -> Result<Vec<InterviewQuestion>, EngineError> {
        self.interview(id, &context, QUESTIONS_PROMPT, interview::read_questions)
            .await
    }

    /// Asks the model for a role and instructions from what the person has said.
    pub async fn interview_draft(
        &self,
        id: &str,
        context: InterviewContext,
    ) -> Result<InterviewDraft, EngineError> {
        self.interview(id, &context, DRAFT_PROMPT, interview::read_draft)
            .await
    }

    /// Stops the interview call with this id, which then returns `EngineError::Cancelled`.
    pub fn interview_cancel(&self, id: &str) {
        if let Some(call) = lock(&self.inner.interviews).get(id) {
            call.cancel.cancel();
        }
    }

    /// Runs one interview step, asking once more when the first reply can't be read.
    async fn interview<T>(
        &self,
        id: &str,
        context: &InterviewContext,
        system: &str,
        read: fn(&str) -> Option<T>,
    ) -> Result<T, EngineError> {
        let user = interview::user_text(context).ok_or_else(|| {
            EngineError::Invalid("Say in a sentence what you want the bot to do.".into())
        })?;
        let kind = self.backend_record(&context.backend)?.kind;
        let model = trial_model(kind, context.model.as_deref(), None)?;
        let backend = self.agent(&context.backend, "").await?;
        let call = Arc::new(InterviewCall {
            serial: self.inner.next_id.fetch_add(1, Ordering::Relaxed),
            cancel: CancellationToken::new(),
        });
        lock(&self.inner.interviews).insert(id.to_owned(), call.clone());
        let _registered = Registered {
            engine: self,
            id,
            serial: call.serial,
        };

        let model = model.as_deref();
        let claude = self.interviewing_claude(&context.backend)?;
        let asker = Asker {
            backend: &backend,
            claude: claude.as_ref(),
            kind,
            model,
        };
        let reply = self.ask(&asker, system, &user, &call.cancel).await?;
        if let Some(read) = read(&reply) {
            return Ok(read);
        }
        let again = interview::retry_text(&user);
        let reply = self.ask(&asker, system, &again, &call.cancel).await?;
        read(&reply).ok_or(EngineError::Unreadable)
    }

    /// One model call with its own system text, no history and no session. It ends at the
    /// time limit or when cancelled, and asks the backend to stop the turn when it does.
    async fn ask(
        &self,
        asker: &Asker<'_>,
        system: &str,
        user: &str,
        cancel: &CancellationToken,
    ) -> Result<String, EngineError> {
        let Asker {
            backend,
            kind,
            model,
            ..
        } = *asker;
        let codex = match kind {
            BackendKind::Codex | BackendKind::ClaudeCode => Some(self.scratch_run("interview")?),
            _ => None,
        };
        let agent = match kind {
            BackendKind::Acp => Some(self.scratch_agent_run("interview")?),
            _ => None,
        };
        let request = TurnRequest {
            session: None,
            history: Vec::new(),
            text: user.to_owned(),
            images: Vec::new(),
            model: model.map(str::to_owned),
            instructions: sent_as(kind, Some(system.to_owned())),
            reasoning_effort: None,
            max_output_tokens: None,
            codex,
            agent,
        };
        let started = Mutex::new(None);
        let usage_key = TurnId::new(self.fresh_id("i"));
        let reply = self.ask_turn(asker, request, &started, &usage_key);
        tokio::pin!(reply);
        let failure = tokio::select! {
            biased;
            () = cancel.cancelled() => EngineError::Cancelled,
            () = tokio::time::sleep(self.inner.interview_timeout) => EngineError::TimedOut,
            result = &mut reply => return result,
        };
        let turn = lock(&started).clone();
        if let Some(turn) = turn {
            // The call has failed either way, so the outcome of the stop is not reported.
            let _ = tokio::time::timeout(self.inner.stop_timeout, backend.stop(&turn)).await;
        }
        Err(failure)
    }

    /// Submits the turn and reads it to the end, refusing anything the backend asks.
    async fn ask_turn(
        &self,
        asker: &Asker<'_>,
        request: TurnRequest,
        started: &Mutex<Option<TurnId>>,
        usage_key: &TurnId,
    ) -> Result<String, EngineError> {
        let Asker {
            backend,
            claude,
            kind,
            model,
        } = *asker;
        // Claude Code runs an interview reading only, and refuses every request itself.
        let mut turn = match claude {
            Some(claude) => claude.submit_with(request, true).await?,
            None => backend.submit(request).await?,
        };
        *lock(started) = Some(turn.id.clone());
        let mut text = String::new();
        while let Some(item) = turn.events.next().await {
            match item?.event {
                BackendEvent::Text { delta } => text.push_str(&delta),
                BackendEvent::Usage(usage) => {
                    let cost = claude.map(|claude| claude.cost(&turn.id).unwrap_or(Cost::Unknown));
                    self.record_interview_usage(usage_key, kind, model, &usage, cost)?;
                }
                // An interview must never act. If the refusal fails, the time limit ends the call.
                BackendEvent::RequestOpened { id, .. } => {
                    let _ = backend.answer(&turn.id, &id, Answer::Deny).await;
                }
                BackendEvent::TurnEnded {
                    reason: EndReason::Stopped,
                } => {
                    return Err(EngineError::Failed(
                        "The backend stopped before it finished answering.".into(),
                    ));
                }
                BackendEvent::TurnEnded { .. } => return Ok(text),
                BackendEvent::Error { message, .. } => return Err(EngineError::Failed(message)),
                _ => {}
            }
        }
        Err(BackendError::Dropped.into())
    }

    /// Keeps an interview call's usage with no bot, so it counts in the spend. `reported` is
    /// the cost the backend gave for the call, when it gives one.
    fn record_interview_usage(
        &self,
        turn: &TurnId,
        kind: BackendKind,
        model: Option<&str>,
        usage: &Usage,
        reported: Option<Cost>,
    ) -> Result<(), EngineError> {
        let model = price_key(model.map(str::to_owned), kind);
        let cost = match (&model, reported) {
            (_, Some(reported)) => reported,
            _ if matches!(kind, BackendKind::Codex | BackendKind::Acp) => Cost::Subscription,
            (Some(model), None) => lock(&self.inner.prices).cost(model, usage),
            (None, None) => Cost::Unknown,
        };
        let session = SessionId::new(INTERVIEW_USAGE);
        self.inner.store.record_kept_usage(&UsageRecord {
            session: session.clone(),
            turn: turn.clone(),
            model,
            usage: *usage,
            cost,
            at_ms: self.now(),
        })?;
        self.inner.sink.send(ViewUpdate::UsageChanged { session });
        Ok(())
    }

    // Requests

    /// Every request waiting on the user across all bots, oldest first.
    pub fn pending(&self) -> Vec<PendingView> {
        let live = lock(&self.inner.live);
        let mut pending: Vec<PendingView> = live
            .iter()
            .filter(|(_, state)| state.tracker.active() && !state.trial)
            .filter_map(|(session, state)| Some((session, state, state.bot.clone()?)))
            .flat_map(|(session, state, bot)| {
                state
                    .thread
                    .requests()
                    .iter()
                    .map(move |request| PendingView {
                        session: session.clone(),
                        bot: bot.clone(),
                        bot_name: state.name.clone(),
                        request: request.clone(),
                    })
            })
            .collect();
        pending.sort_by(|a, b| (a.request.at_ms, &a.session).cmp(&(b.request.at_ms, &b.session)));
        pending
    }

    /// A session's requests and how each ended, newest first.
    pub fn request_log(&self, session: &SessionId) -> Result<Vec<RequestLogView>, EngineError> {
        let records = self.inner.store.requests(session)?;
        let open = lock(&self.inner.live)
            .get(session)
            .map(open_requests)
            .unwrap_or_default();
        Ok(records
            .into_iter()
            .map(|record| {
                let waiting = open.contains(&record.id);
                request_log_view(record, waiting)
            })
            .collect())
    }

    // Prices

    /// Every price, sorted by model.
    pub fn prices(&self) -> Vec<PriceView> {
        lock(&self.inner.prices)
            .iter()
            .map(|(model, price)| price_view(model, price))
            .collect()
    }

    /// Sets a model's price. Earlier turns that had no price are costed with it.
    pub fn set_price(&self, model: &str, price: Price) -> Result<(), EngineError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(EngineError::Invalid("Enter the model's name.".into()));
        }
        self.inner.store.save_price(model, &price)?;
        lock(&self.inner.prices).set(model, price);
        self.cost_unpriced_turns()
    }

    /// Costs turns recorded with no price. A cost that is already known is never changed.
    fn cost_unpriced_turns(&self) -> Result<(), EngineError> {
        let mut changed = BTreeSet::new();
        for record in self.inner.store.usage_since(i64::MIN)? {
            let (Cost::Unknown, Some(model)) = (record.cost, record.model.as_deref()) else {
                continue;
            };
            let cost = lock(&self.inner.prices).cost(model, &record.usage);
            if cost == Cost::Unknown {
                continue;
            }
            self.inner
                .store
                .set_usage_cost(&record.session, &record.turn, &cost)?;
            changed.insert(record.session);
        }
        for session in changed {
            self.inner.sink.send(ViewUpdate::UsageChanged { session });
        }
        Ok(())
    }

    pub fn delete_price(&self, model: &str) -> Result<(), EngineError> {
        self.inner.store.delete_price(model)?;
        lock(&self.inner.prices).remove(model);
        Ok(())
    }

    /// A session's turns with what each cost, newest first.
    pub fn usage(&self, session: &SessionId) -> Result<Vec<TurnUsageView>, EngineError> {
        let mut records = self.inner.store.usage_for(session)?;
        records.reverse();
        Ok(records.into_iter().map(turn_usage_view).collect())
    }

    /// The spend of every session from `since_ms` on.
    pub fn spend_since(&self, since_ms: i64) -> Result<SpendView, EngineError> {
        Ok(spend_view(&self.inner.store.usage_since(since_ms)?))
    }

    /// The spend of one session across all its turns.
    pub fn session_spend(&self, session: &SessionId) -> Result<SpendView, EngineError> {
        Ok(spend_view(&self.inner.store.usage_for(session)?))
    }

    // Settings

    /// A stored setting, or `None` if it was never set.
    pub fn setting(&self, key: &str) -> Result<Option<String>, EngineError> {
        Ok(self.inner.store.setting(key)?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), EngineError> {
        Ok(self.inner.store.set_setting(key, value)?)
    }

    // Recovery

    /// Picks up the turns that were running when the app last closed. Call once after start.
    pub async fn recover(&self) -> Result<(), EngineError> {
        let (mut picked_up, mut cut_short) = (0, 0);
        for record in self.inner.store.sessions()? {
            if was_running(record.state) {
                if let Err(error) = self.restore(&record) {
                    self.settle_unrestored(&record, &error);
                    cut_short += 1;
                    continue;
                }
                match self.pick_up(&record.id).await {
                    Some(true) => picked_up += 1,
                    Some(false) => cut_short += 1,
                    None => {}
                }
            }
        }
        log::recovered(picked_up, cut_short);
        self.emit_bots();
        self.emit_hermes();
        self.emit_pending();
        Ok(())
    }

    /// Loads a session whose stored state says a turn was running, unless it is live already.
    /// A turn still open is kept for `pick_up`. One that had ended is settled at rest, and only
    /// then do the person's waiting messages go back to the composer.
    fn restore(&self, record: &SessionRecord) -> Result<(), EngineError> {
        let _restoring = lock(&self.inner.restoring);
        if lock(&self.inner.live).contains_key(&record.id) {
            return Ok(());
        }
        let session = record.id.clone();
        let store = &self.inner.store;
        let events = store.events_after(&session, 0, usize::MAX)?;
        // The stored events say whether a turn was really open, whatever state was saved last.
        let mut tracker = RunTracker::new();
        let mut replied = false;
        let mut detail = None;
        for stored in &events {
            match &stored.event {
                BackendEvent::UserMessage { .. } => {
                    replied = false;
                    tracker.apply(Input::Submitted);
                }
                event => {
                    replied |= matches!(
                        event,
                        BackendEvent::Text { .. }
                            | BackendEvent::ToolStarted { .. }
                            | BackendEvent::RequestOpened { .. }
                    );
                    tracker.apply(Input::Event(event));
                }
            }
            if let Some(after) = detail_after(&stored.event) {
                detail = after;
            }
        }
        let open = store.open_turn_of(&session)?;
        let waiting = store.waiting(&session)?;
        let name = self.who(record)?.name;
        let kind = self.backend_record(&record.backend)?.kind;
        if !tracker.active() {
            let resting = tracker.state();
            store.set_session_state(&session, resting, self.now())?;
            store.close_turn(&session)?;
            let passed = self.return_persons(&session, waiting)?;
            let tracker = RunTracker::at_rest(resting);
            self.load_at_rest(record, name, kind, tracker, &events, passed);
            return Ok(());
        }
        let mut state = Live::new(name, record, kind, tracker, &events, waiting);
        state.run = self.run_info(record);
        state.turn = open.as_ref().map(|open| open.turn.clone());
        state.detail = detail;
        lock(&self.inner.live).insert(session.clone(), state);
        lock(&self.inner.pickups).insert(session, Pickup { open, replied });
        Ok(())
    }

    /// Ends the turn of a conversation that couldn't be restored, so it isn't shown as working
    /// for ever. Each part is saved even if another can't be.
    fn settle_unrestored(&self, record: &SessionRecord, error: &EngineError) {
        let _restoring = lock(&self.inner.restoring);
        let session = &record.id;
        if lock(&self.inner.live).contains_key(session) {
            return;
        }
        if let Ok(backend) = self.backend_record(&record.backend) {
            log::turn_stuck(session, backend.kind, Failure::of_engine(error));
        }
        let (store, at_ms) = (&self.inner.store, self.now());
        let event = BackendEvent::Error {
            message: CUT_SHORT.to_owned(),
            code: None,
        };
        let _ = store.append_event(session, None, &event, at_ms);
        let _ = store.close_turn(session);
        let _ = store.close_open_requests(session, RequestOutcome::Withdrawn, at_ms);
        let _ = store.set_session_state(session, RunState::Error, at_ms);
        if !record.schedule.is_empty() {
            let _ = self.run_ended(session, RunOutcome::Stuck, &error_detail(CUT_SHORT));
        }
    }

    /// Reopens the stream of a turn `restore` loaded, or fails the turn when it can't be
    /// followed again. Says whether it was followed again, or nothing when another caller
    /// already took it.
    async fn pick_up(&self, session: &SessionId) -> Option<bool> {
        let pickup = lock(&self.inner.pickups).remove(session)?;
        let record = self.session_record(session).ok()?;
        let backend = match self.session_backend(&record).await {
            Ok(backend) => backend,
            Err(error) => {
                let message =
                    format!("Mosspit couldn't reconnect to this turn after restarting. {error}");
                self.fail_turn(session, &message, Failure::of_engine(&error));
                return Some(false);
            }
        };
        match pickup.open {
            Some(open) if backend.capabilities().replay == ReplaySupport::BySequence => {
                let progress = Progress {
                    cursor: open.cursor,
                    replied: pickup.replied,
                };
                tokio::spawn(
                    self.clone()
                        .reattach(session.clone(), backend, open.turn, progress),
                );
                Some(true)
            }
            // Nothing can replay what the closed connection would have carried.
            _ => {
                self.fail_turn(session, CUT_SHORT, Failure::kind(ErrorKind::CutShort));
                Some(false)
            }
        }
    }

    /// Reopens a turn's stream after a restart and follows it to its end.
    async fn reattach(
        self,
        session: SessionId,
        backend: Arc<dyn Backend>,
        turn: TurnId,
        progress: Progress,
    ) {
        let mut attempts = 0;
        let events = loop {
            // The whole turn is replayed so the adapter relearns it. Events already
            // stored are skipped by their numbers.
            match backend.resume(&turn, None).await {
                Ok(events) => break events,
                Err(error) => {
                    attempts += 1;
                    let lost = matches!(
                        error,
                        BackendError::Unreachable(_)
                            | BackendError::TimedOut
                            | BackendError::Dropped
                    );
                    if !lost || attempts > MAX_RESUMES {
                        self.fail_turn(
                            &session,
                            &self.turn_error(&session, &error),
                            Failure::of(&error),
                        );
                        return;
                    }
                    tokio::time::sleep(self.inner.resume_delay * attempts).await;
                }
            }
        };
        if let Some(state) = lock(&self.inner.live).get_mut(&session) {
            state.adapter = Some(backend.clone());
        }
        self.flush_queued(&session, &backend);
        self.follow(session, backend, turn, events, progress).await;
    }

    // Internals

    async fn run_turn(self, session: SessionId, backend: Arc<dyn Backend>, request: TurnRequest) {
        // A backend stopped by now would start again for this turn.
        if self.closing() {
            self.fail_turn(&session, CUT_SHORT, Failure::kind(ErrorKind::CutShort));
            return;
        }
        let submitted = if backend.drops_unanswered() {
            match self
                .submit_unless_stopped(&session, &backend, request)
                .await
            {
                Unanswered::Answered(result) => result.map(|turn| (turn, true)),
                Unanswered::Stopped => Ok((self.stopped_before_start(), false)),
                Unanswered::Gone => return,
            }
        } else {
            backend.submit(request).await.map(|turn| (turn, true))
        };
        let (turn, reached) = match submitted {
            Ok(submitted) => submitted,
            Err(error) => {
                self.fail_turn(
                    &session,
                    &self.turn_error(&session, &error),
                    Failure::of(&error),
                );
                return;
            }
        };
        self.turn_started(&session, &turn.id, turn.session.as_ref(), &backend);
        // Stop a turn whose stop was pressed before it had an id, or whose session was deleted
        // meanwhile. A turn whose request was dropped never reached the backend, so it isn't told.
        let gone = !lock(&self.inner.live).contains_key(&session);
        if reached && (self.asked_to_stop(&session) || gone) {
            let _ = backend.stop(&turn.id).await;
        }
        // Messages sent before the turn had an id go to it now.
        self.flush_queued(&session, &backend);

        let progress = Progress {
            cursor: None,
            replied: false,
        };
        self.follow(session, backend, turn.id, turn.events, progress)
            .await;
    }

    /// Waits for the backend to accept a turn, dropping the request if the conversation is
    /// stopped or deleted first.
    async fn submit_unless_stopped(
        &self,
        session: &SessionId,
        backend: &Arc<dyn Backend>,
        request: TurnRequest,
    ) -> Unanswered {
        let submit = backend.submit(request);
        tokio::pin!(submit);
        let mut check = tokio::time::interval(STOP_CHECK);
        loop {
            tokio::select! {
                biased;
                result = &mut submit => return Unanswered::Answered(result),
                _ = check.tick() => {
                    if !lock(&self.inner.live).contains_key(session) {
                        return Unanswered::Gone;
                    }
                    if self.asked_to_stop(session) {
                        return Unanswered::Stopped;
                    }
                }
            }
        }
    }

    /// A turn stopped before the backend answered, as if it had accepted it and stopped at once.
    fn stopped_before_start(&self) -> Turn {
        let ended = BackendEvent::TurnEnded {
            reason: EndReason::Stopped,
        };
        Turn {
            id: TurnId::new(self.fresh_id("unanswered")),
            session: None,
            events: Box::pin(futures_util::stream::iter([Ok(Envelope::new(ended))])),
        }
    }

    /// Feeds a turn's events to its session until the turn ends, reopening a lost stream.
    async fn follow(
        self,
        session: SessionId,
        backend: Arc<dyn Backend>,
        turn: TurnId,
        mut events: EventStream,
        progress: Progress,
    ) {
        // The backend's sequence numbers restart with every turn, so the cursor lives here.
        let mut cursor = progress.cursor;
        let mut replied = progress.replied;
        // The sequence number of the last event taken from the current stream. One backend
        // event can become several of ours, which then share its number.
        let mut current: Option<u64> = None;
        let mut resumes = 0;
        loop {
            match events.next().await {
                Some(Ok(envelope)) => {
                    // The engine records the start itself, when the backend accepts the turn.
                    if envelope.event == BackendEvent::TurnStarted {
                        continue;
                    }
                    if let Some(seq) = envelope.remote_seq {
                        let replayed = cursor.is_some_and(|seen| seq <= seen);
                        if replayed && current != Some(seq) {
                            continue;
                        }
                        cursor = Some(cursor.map_or(seq, |seen| seen.max(seq)));
                        current = Some(seq);
                    }
                    resumes = 0;
                    let settled = match &envelope.event {
                        BackendEvent::Settled { output, unread } => {
                            self.settle(&session, &backend, output.as_deref(), unread.as_deref())
                                .await
                        }
                        // A run that said nothing of the messages it was given read them all.
                        BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. } => {
                            self.settle(&session, &backend, None, None).await
                        }
                        BackendEvent::Read => self.land_read(&session),
                        BackendEvent::Charged { micros } => {
                            if let Some(state) = lock(&self.inner.live).get_mut(&session) {
                                state.charged = Some(*micros);
                            }
                            Ok(())
                        }
                        BackendEvent::Text { .. }
                        | BackendEvent::Reasoning { .. }
                        | BackendEvent::ToolStarted { .. }
                            if !backend.reports_reads() =>
                        {
                            self.land_after_tools(&session)
                        }
                        _ => Ok(()),
                    };
                    if let Err(error) = settled {
                        self.fail_turn(&session, &error.to_string(), Failure::of_engine(&error));
                        break;
                    }
                    match envelope.event {
                        BackendEvent::Settled { .. }
                        | BackendEvent::Read
                        | BackendEvent::Charged { .. } => continue,
                        BackendEvent::Text { .. }
                        | BackendEvent::ToolStarted { .. }
                        | BackendEvent::RequestOpened { .. } => replied = true,
                        BackendEvent::TurnEnded {
                            reason: EndReason::Completed,
                        } if !replied => {
                            self.fail_turn(&session, NO_REPLY, Failure::kind(ErrorKind::NoReply));
                            break;
                        }
                        _ => {}
                    }
                    let answered = matches!(envelope.event, BackendEvent::RequestClosed { .. });
                    // A turn the person asked to stop passes nothing on, however it ended.
                    let completed = envelope.event
                        == (BackendEvent::TurnEnded {
                            reason: EndReason::Completed,
                        })
                        && !self.asked_to_stop(&session);
                    let stored = self.ingest_at(&session, &envelope.event, envelope.remote_seq);
                    if let Err(error) = stored {
                        self.fail_turn(&session, &error.to_string(), Failure::of_engine(&error));
                        break;
                    }
                    if !self.turn_active(&session) {
                        // Passed on before the next turn starts, while this one is the last.
                        if completed {
                            self.pass_on(&session).await;
                        }
                        self.carry_on(&session, &backend);
                        break;
                    }
                    // The run goes on, so it can take the messages that waited on the request.
                    if answered {
                        self.flush_queued(&session, &backend);
                    }
                }
                Some(Err(mut error)) => {
                    let mut reopened = None;
                    // Only a lost connection is worth resuming; anything else would fail again.
                    if backend.capabilities().replay == ReplaySupport::BySequence
                        && matches!(error, BackendError::Dropped | BackendError::Stalled)
                    {
                        while resumes < MAX_RESUMES && reopened.is_none() {
                            resumes += 1;
                            tokio::time::sleep(self.inner.resume_delay * resumes).await;
                            match backend.resume(&turn, cursor).await {
                                Ok(stream) => reopened = Some(stream),
                                Err(BackendError::UnknownTurn) => {
                                    error = BackendError::UnknownTurn;
                                    break;
                                }
                                // The last attempt's error says more than the drop did.
                                Err(failed) => error = failed,
                            }
                        }
                    }
                    match reopened {
                        Some(stream) => {
                            events = stream;
                            current = None;
                        }
                        None => {
                            self.fail_turn(
                                &session,
                                &self.turn_error(&session, &error),
                                Failure::of(&error),
                            );
                            break;
                        }
                    }
                }
                None => {
                    if self.turn_active(&session) {
                        let dropped = BackendError::Dropped;
                        self.fail_turn(&session, &dropped.to_string(), Failure::of(&dropped));
                    }
                    break;
                }
            }
        }
    }

    /// Stores an event, applies it to the session and tells the UI what changed.
    fn ingest(&self, session: &SessionId, event: &BackendEvent) -> Result<(), EngineError> {
        self.ingest_at(session, event, None)
    }

    /// As `ingest`, for an event that carries the backend's number for it.
    fn ingest_at(
        &self,
        session: &SessionId,
        event: &BackendEvent,
        cursor: Option<u64>,
    ) -> Result<(), EngineError> {
        self.record(session, event, cursor, &[])
    }

    /// As `ingest_at`, for an event that brings the waiting messages `landed` into the
    /// conversation. The UI hears of both in one update.
    fn record(
        &self,
        session: &SessionId,
        event: &BackendEvent,
        cursor: Option<u64>,
        landed: &[i64],
    ) -> Result<(), EngineError> {
        let at_ms = self.now();
        let store = &self.inner.store;
        let seq = match cursor {
            Some(cursor) => store.append_turn_event(session, event, at_ms, cursor)?,
            None if landed.is_empty() => store.append_event(session, None, event, at_ms)?,
            None => store.append_landing(session, event, at_ms, landed)?,
        };
        if matches!(
            event,
            BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. }
        ) {
            store.close_turn(session)?;
            // A request can't outlive its turn.
            store.close_open_requests(session, RequestOutcome::Withdrawn, at_ms)?;
        }

        let (new_state, turn, pending_changed, moments, run_end, kick) = {
            let mut live = lock(&self.inner.live);
            let Some(state) = live.get_mut(session) else {
                return Ok(());
            };
            state.last_seq = seq;
            let open_before = open_requests(state);
            let was_active = state.tracker.active();
            let asked_to_stop =
                state.tracker.stopping() || state.tracker.state() == RunState::StopUnconfirmed;
            let mut patches = state.thread.apply(&StoredEvent {
                seq,
                remote_seq: None,
                at_ms,
                event: event.clone(),
            });
            if !landed.is_empty() {
                state.waiting.retain(|w| !landed.contains(&w.id));
                patches.push(waiting_patch(state));
            }
            if matches!(event, BackendEvent::ToolFinished { .. }) {
                self.note_tool_finished(state)?;
            }
            let before = (
                state.tracker.state(),
                state.tracker.stopping(),
                state.detail.clone(),
                state.tracker.strained(),
                state.tracker.worked(),
            );
            let after = state.tracker.apply(Input::Event(event));
            if let Some(detail) = detail_after(event) {
                state.detail = detail;
            }
            if after != before.0 {
                state.since_ms = at_ms;
            }
            let turn = state.turn.clone();
            if matches!(
                event,
                BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. }
            ) {
                state.turn = None;
            }
            let changed = before
                != (
                    after,
                    state.tracker.stopping(),
                    state.detail.clone(),
                    state.tracker.strained(),
                    state.tracker.worked(),
                );
            let open_after = open_requests(state);
            let pending_changed = open_after != open_before;
            let ended = was_active && !state.tracker.active();
            if let BackendEvent::Error { code, .. } = event {
                let failure = state.failure.take();
                if ended && !asked_to_stop {
                    let failure = failure.unwrap_or(Failure {
                        kind: ErrorKind::Reported,
                        status: *code,
                    });
                    log::turn_stuck(session, state.kind, failure);
                }
            }
            let (returned, kick) = if ended {
                self.after_turn(session, state, event, asked_to_stop, &mut patches)?
            } else {
                (None, false)
            };
            let last_turn = last_turn_view(state);
            if last_turn != state.last_turn {
                state.last_turn = last_turn;
                patches.push(ThreadPatch::LastTurn { last_turn });
            }
            let moments = moments_of(
                state,
                event,
                &open_before,
                &open_after,
                ended,
                asked_to_stop,
            );
            let run_end = state
                .run
                .as_ref()
                .filter(|_| ended)
                .and_then(|_| run_outcome(event, asked_to_stop));
            if ended && !carries_on_well(state, event, asked_to_stop) {
                state.unannounced = state.carry.then_some(seq + 1);
            }
            // Sent under the lock, so updates reach the UI in the order they happened.
            if !patches.is_empty() {
                self.inner.sink.send(ViewUpdate::Thread {
                    session: session.clone(),
                    seq,
                    patches,
                });
            }
            if let Some(Returned { text, attachments }) = returned {
                self.send_waiting(session, state);
                self.inner.sink.send(ViewUpdate::Returned {
                    session: session.clone(),
                    text,
                    attachments,
                });
            }
            (
                changed.then_some(after),
                turn,
                pending_changed,
                moments,
                run_end,
                kick,
            )
        };

        let mut usage_changed = false;
        match event {
            BackendEvent::Usage(usage) => {
                let record = self.session_record(session)?;
                let kind = self.backend_record(&record.backend)?.kind;
                let model = price_key(self.who(&record)?.model, kind);
                let charged = lock(&self.inner.live)
                    .get_mut(session)
                    .and_then(|state| state.charged.take());
                let cost = match &model {
                    // An agent's price is the one it reports, and its own plan covers the rest.
                    _ if kind == BackendKind::Acp => match charged {
                        Some(micros) => Cost::Known {
                            micros,
                            billing: crate::cost::Billing::Metered,
                        },
                        None => Cost::Subscription,
                    },
                    _ if kind == BackendKind::Codex => Cost::Subscription,
                    // Claude Code says whether the plan covers the turn or what it cost.
                    _ if kind == BackendKind::ClaudeCode => {
                        self.claude_cost(&record.backend, turn.as_ref())
                    }
                    Some(model) => lock(&self.inner.prices).cost(model, usage),
                    None => Cost::Unknown,
                };
                self.inner.store.record_usage(&UsageRecord {
                    session: session.clone(),
                    turn: turn.unwrap_or_else(|| TurnId::new(format!("local-{seq}"))),
                    model,
                    usage: *usage,
                    cost,
                    at_ms,
                })?;
                usage_changed = true;
            }
            BackendEvent::RequestOpened {
                id,
                kind,
                summary,
                command,
                ..
            } => {
                self.inner.store.record_request(&RequestRecord {
                    session: session.clone(),
                    turn,
                    id: id.clone(),
                    kind: *kind,
                    summary: summary.clone(),
                    command: command.clone(),
                    asked_at_ms: at_ms,
                    answer: None,
                    answered_at_ms: None,
                    outcome: None,
                    closed_at_ms: None,
                })?;
            }
            BackendEvent::RequestClosed { id, outcome } => {
                self.inner
                    .store
                    .record_outcome(session, id, *outcome, at_ms)?;
            }
            _ => {}
        }

        if let Some(state) = new_state {
            self.inner.store.set_session_state(session, state, at_ms)?;
            self.emit_session(session);
        }
        if pending_changed {
            self.emit_pending();
        }
        if usage_changed {
            self.inner.sink.send(ViewUpdate::UsageChanged {
                session: session.clone(),
            });
        }
        for moment in moments {
            self.emit_moment(moment);
        }
        if let Some((outcome, reason)) = run_end {
            self.run_ended(session, outcome, &reason)?;
        }
        if kick {
            self.carry_on_soon(session);
        }
        Ok(())
    }

    // Waiting messages

    /// Tells the UI the waiting messages changed. Called under the live lock, so the lists
    /// arrive in the order they were made.
    fn send_waiting(&self, session: &SessionId, state: &mut Live) {
        let ThreadPatch::Waiting { waiting, rev } = waiting_patch(state) else {
            return;
        };
        self.inner.sink.send(ViewUpdate::Waiting {
            session: session.clone(),
            waiting,
            rev,
        });
    }

    /// Settles the waiting messages of a turn that has just ended. After a normal end they
    /// start the next turn. Otherwise the person's go back to the composer, and what went
    /// back is returned for the UI, while other bots' messages start the next turn. Also says
    /// whether that turn has to be started here, since nothing else will.
    fn after_turn(
        &self,
        session: &SessionId,
        state: &mut Live,
        event: &BackendEvent,
        asked_to_stop: bool,
        patches: &mut Vec<ThreadPatch>,
    ) -> Result<(Option<Returned>, bool), EngineError> {
        if state.waiting.is_empty() {
            return Ok((None, false));
        }
        if !ended_well(event, asked_to_stop) {
            let returned = self.return_waiting(session, state)?;
            state.carry = !state.waiting.is_empty();
            return Ok((returned, state.carry));
        }
        state.carry = true;
        if let Some(turn) = state.thread.last_turn() {
            state.unannounced.get_or_insert(turn.start);
        }
        let ids: Vec<i64> = state
            .waiting
            .iter()
            .filter(|w| w.stage != WaitingStage::Held)
            .map(|w| w.id)
            .collect();
        for waiting in &mut state.waiting {
            waiting.stage = WaitingStage::Held;
            waiting.sending = false;
        }
        self.inner
            .store
            .set_waiting_stage(&ids, WaitingStage::Held)?;
        patches.push(waiting_patch(state));
        Ok((None, false))
    }

    /// Puts the person's waiting messages back in the composer, ahead of the draft, and
    /// returns what went back, if anything did. The caller tells the UI. Messages other bots
    /// passed on stay waiting.
    fn return_waiting(
        &self,
        session: &SessionId,
        state: &mut Live,
    ) -> Result<Option<Returned>, EngineError> {
        let records: Vec<WaitingRecord> = state
            .waiting
            .iter()
            .filter(|w| w.from.is_none())
            .map(|w| WaitingRecord {
                id: w.id,
                session: session.clone(),
                text: w.text.clone(),
                attachments: w.attachments.clone(),
                stage: w.stage,
                after_tool: w.after_tool,
                at_ms: w.at_ms,
                from: None,
            })
            .collect();
        if records.is_empty() {
            return Ok(None);
        }
        let returned = self.return_stored(session, &records)?;
        state.waiting.retain(|w| w.from.is_some());
        Ok(Some(returned))
    }

    /// Lets go of stored waiting messages and puts their text ahead of the stored draft,
    /// a blank line apart, and their attachments ahead of the draft's.
    fn return_stored(
        &self,
        session: &SessionId,
        waiting: &[WaitingRecord],
    ) -> Result<Returned, EngineError> {
        if waiting.is_empty() {
            return Ok(Returned {
                text: String::new(),
                attachments: self.inner.store.draft_attachments(session)?,
            });
        }
        let text = waiting
            .iter()
            .map(|w| w.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let draft = self.inner.store.draft(session)?.unwrap_or_default();
        let draft = if draft.trim().is_empty() {
            text.clone()
        } else if text.is_empty() {
            draft
        } else {
            format!("{text}\n\n{draft}")
        };
        let ids: Vec<i64> = waiting.iter().map(|w| w.id).collect();
        let attachments: Vec<&AttachmentId> = waiting
            .iter()
            .flat_map(|w| w.attachments.iter().map(|a| &a.id))
            .collect();
        self.inner
            .store
            .return_waiting_with(session, &ids, &draft, &attachments)?;
        Ok(Returned {
            text,
            attachments: self.inner.store.draft_attachments(session)?,
        })
    }

    /// Marks the messages the run has taken as followed by a finished tool call.
    fn note_tool_finished(&self, state: &mut Live) -> Result<(), EngineError> {
        let mut ids = Vec::new();
        for waiting in &mut state.waiting {
            if waiting.stage == WaitingStage::Sent && !waiting.after_tool {
                waiting.after_tool = true;
                ids.push(waiting.id);
            }
        }
        if !ids.is_empty() {
            self.inner.store.mark_after_tool(&ids)?;
        }
        Ok(())
    }

    /// Starts sending the messages that wait to go to the run, if there are any.
    fn flush_queued(&self, session: &SessionId, backend: &Arc<dyn Backend>) {
        let queued = lock(&self.inner.live).get(session).is_some_and(|state| {
            state
                .waiting
                .iter()
                .any(|w| w.stage == WaitingStage::Queued)
        });
        if queued {
            tokio::spawn(self.clone().flush(session.clone(), backend.clone()));
        }
    }

    /// Sends queued messages to the running turn one at a time, oldest first. A message the
    /// run doesn't take is held, with every one after it.
    async fn flush(self, session: SessionId, backend: Arc<dyn Backend>) {
        let Some((gate, checking)) = lock(&self.inner.live)
            .get(&session)
            .map(|state| (state.gate.clone(), state.checking.clone()))
        else {
            return;
        };
        // Asked before the gate is taken, so a check that hangs never keeps a run from settling.
        let steers = {
            let _checking = checking.lock().await;
            tokio::time::timeout(self.inner.connect_timeout, backend.can_steer())
                .await
                .ok()
        };
        self.learned_steer(&session, steers);
        if steers != Some(true) {
            return;
        }
        let _sending = gate.lock().await;
        loop {
            let next = match lock(&self.inner.live).get_mut(&session) {
                Some(state) => next_to_send(state),
                None => return,
            };
            let Some((id, turn, text, attachments)) = next else {
                return;
            };
            let text = self.steer_text(&text, &attachments);
            // A call that runs out of time may still have reached the run, so its message is
            // neither sent nor refused until the run ends.
            let outcome =
                tokio::time::timeout(self.inner.connect_timeout, backend.steer(&turn, &text)).await;
            let (sent, unknown) = match outcome {
                Ok(result) => (result.is_ok(), false),
                Err(_) => (false, true),
            };
            let mut live = lock(&self.inner.live);
            let Some(state) = live.get_mut(&session) else {
                return;
            };
            // The turn may have ended meanwhile and taken the message with it.
            let Some(index) = state.waiting.iter().position(|w| w.id == id) else {
                continue;
            };
            state.waiting[index].sending = false;
            let (stage, changed) = if sent {
                (WaitingStage::Sent, vec![id])
            } else {
                let rest = state.waiting[index..]
                    .iter()
                    .filter(|w| w.stage == WaitingStage::Queued && (!unknown || w.id != id))
                    .map(|w| w.id)
                    .collect();
                (WaitingStage::Held, rest)
            };
            for waiting in &mut state.waiting {
                if changed.contains(&waiting.id) {
                    waiting.stage = stage;
                }
            }
            // The stored stage only matters after a restart, which sends a queued one again.
            let _ = self.inner.store.set_waiting_stage(&changed, stage);
            if unknown {
                state.waiting[index].stage = WaitingStage::Unknown;
                let _ = self
                    .inner
                    .store
                    .set_waiting_stage(&[id], WaitingStage::Unknown);
            }
            self.send_waiting(&session, state);
            if !sent {
                return;
            }
        }
    }

    /// Notes whether the backend takes messages during a run. When it doesn't, or didn't say
    /// in time, the queued ones are held. Only a real answer is remembered, so a check that
    /// ran out of time is asked again for a later message.
    fn learned_steer(&self, session: &SessionId, steers: Option<bool>) {
        let changed = {
            let mut live = lock(&self.inner.live);
            let Some(state) = live.get_mut(session) else {
                return;
            };
            let mut changed = false;
            if let Some(steers) = steers {
                changed = state.steer.unwrap_or(steers_by_default(state.kind)) != steers;
                state.steer = Some(steers);
            }
            if steers != Some(true) {
                let ids: Vec<i64> = state
                    .waiting
                    .iter()
                    .filter(|w| w.stage == WaitingStage::Queued && !w.sending)
                    .map(|w| w.id)
                    .collect();
                if !ids.is_empty() {
                    for waiting in &mut state.waiting {
                        if ids.contains(&waiting.id) {
                            waiting.stage = WaitingStage::Held;
                        }
                    }
                    let _ = self.inner.store.set_waiting_stage(&ids, WaitingStage::Held);
                    self.send_waiting(session, state);
                }
            }
            changed
        };
        if changed {
            self.emit_session(session);
        }
    }

    /// Takes in how a run ended, before its last events. Messages it read land in the
    /// conversation, cutting its last message before `output` when they came between two
    /// replies. Unread messages are held, as is a timed-out one the server's transcript lacks.
    async fn settle(
        &self,
        session: &SessionId,
        backend: &Arc<dyn Backend>,
        output: Option<&str>,
        unread: Option<&str>,
    ) -> Result<(), EngineError> {
        let Some(gate) = lock(&self.inner.live)
            .get(session)
            .map(|state| state.gate.clone())
        else {
            return Ok(());
        };
        let _settling = gate.lock().await;
        let delivered = self.resolve_unknown(session, backend, unread).await;
        let (ids, texts, attachments, cut) = {
            let mut live = lock(&self.inner.live);
            let Some(state) = live.get_mut(session) else {
                return Ok(());
            };
            let sent: Vec<&Waiting> = state
                .waiting
                .iter()
                .filter(|w| w.stage == WaitingStage::Sent)
                .collect();
            // The run was given each message with its files, so that is what it reports unread.
            let given: Vec<String> = sent
                .iter()
                .map(|w| self.steer_text(&w.text, &w.attachments))
                .collect();
            let given: Vec<&str> = given.iter().map(String::as_str).collect();
            let read = sent.len() - unread.map_or(0, |unread| unread_count(&given, unread));
            let mut ids: Vec<i64> = sent[..read].iter().map(|w| w.id).collect();
            ids.extend(&delivered);
            let landing: Vec<&Waiting> = state
                .waiting
                .iter()
                .filter(|w| ids.contains(&w.id))
                .collect();
            let ids: Vec<i64> = landing.iter().map(|w| w.id).collect();
            let texts: Vec<String> = landing.iter().map(|w| w.text.clone()).collect();
            let attachments: Vec<Vec<Attachment>> =
                landing.iter().map(|w| w.attachments.clone()).collect();
            let held: Vec<i64> = state
                .waiting
                .iter()
                .filter(|w| w.stage != WaitingStage::Held && !ids.contains(&w.id))
                .map(|w| w.id)
                .collect();
            if !held.is_empty() {
                for waiting in &mut state.waiting {
                    if held.contains(&waiting.id) {
                        waiting.stage = WaitingStage::Held;
                    }
                }
                self.inner
                    .store
                    .set_waiting_stage(&held, WaitingStage::Held)?;
                self.send_waiting(session, state);
            }
            let cut = output.and_then(|output| state.thread.cut_before(output));
            (ids, texts, attachments, cut)
        };
        if ids.is_empty() {
            return Ok(());
        }
        let event = BackendEvent::Interjected {
            texts,
            cut,
            attachments,
        };
        self.record(session, &event, None, &ids)
    }

    /// The messages whose sending ran out of time that the run is known to have read: not
    /// listed as unread, and found in the server's transcript after the turn's first message.
    async fn resolve_unknown(
        &self,
        session: &SessionId,
        backend: &Arc<dyn Backend>,
        unread: Option<&str>,
    ) -> Vec<i64> {
        let (unknown, start) = {
            let live = lock(&self.inner.live);
            let Some(state) = live.get(session) else {
                return Vec::new();
            };
            let unknown: Vec<(i64, String)> = state
                .waiting
                .iter()
                .filter(|w| w.stage == WaitingStage::Unknown)
                .map(|w| (w.id, self.steer_text(&w.text, &w.attachments)))
                .filter(|(_, text)| !unread.is_some_and(|unread| unread.contains(text.trim())))
                .collect();
            let start = state.thread.last_turn().map(|turn| turn.text.clone());
            (unknown, start)
        };
        if unknown.is_empty() {
            return Vec::new();
        }
        let Some(texts) = self.sent_texts(session, backend).await else {
            return Vec::new();
        };
        let texts: Vec<&str> = texts.iter().map(|text| text.trim()).collect();
        let from = start
            .and_then(|start| texts.iter().rposition(|text| *text == start.trim()))
            .map_or(0, |at| at + 1);
        unknown
            .into_iter()
            .filter(|(_, text)| texts[from..].contains(&text.trim()))
            .map(|(id, _)| id)
            .collect()
    }

    /// The person's messages in the server's record of a session, oldest first, or none when
    /// it can't be read in time.
    async fn sent_texts(
        &self,
        session: &SessionId,
        backend: &Arc<dyn Backend>,
    ) -> Option<Vec<String>> {
        let remote = self.session_record(session).ok()?.remote_id?;
        let remote = SessionId::new(remote);
        tokio::time::timeout(self.inner.connect_timeout, backend.sent_texts(&remote))
            .await
            .ok()?
            .ok()
    }

    /// Lands the oldest message the run was sent, where the backend says the run read it.
    fn land_read(&self, session: &SessionId) -> Result<(), EngineError> {
        let read = {
            let live = lock(&self.inner.live);
            let Some(state) = live.get(session) else {
                return Ok(());
            };
            state
                .waiting
                .iter()
                .find(|w| {
                    w.sending || matches!(w.stage, WaitingStage::Sent | WaitingStage::Unknown)
                })
                .map(|w| (w.id, w.text.clone(), w.attachments.clone()))
        };
        let Some((id, text, attachments)) = read else {
            return Ok(());
        };
        let event = BackendEvent::Interjected {
            texts: vec![text],
            cut: None,
            attachments: vec![attachments],
        };
        self.record(session, &event, None, &[id])
    }

    /// Lands the messages the run has read at the end of a tool batch, once no tool call
    /// is running. Called just before the bot's next text, reasoning or tool call.
    fn land_after_tools(&self, session: &SessionId) -> Result<(), EngineError> {
        let read: Vec<(i64, String, Vec<Attachment>)> = {
            let live = lock(&self.inner.live);
            let Some(state) = live.get(session) else {
                return Ok(());
            };
            if state.tracker.tools_running() {
                return Ok(());
            }
            state
                .waiting
                .iter()
                .filter(|w| w.stage == WaitingStage::Sent && w.after_tool)
                .map(|w| (w.id, w.text.clone(), w.attachments.clone()))
                .collect()
        };
        if read.is_empty() {
            return Ok(());
        }
        let ids: Vec<i64> = read.iter().map(|(id, ..)| *id).collect();
        let event = BackendEvent::Interjected {
            texts: read.iter().map(|(_, text, _)| text.clone()).collect(),
            cut: None,
            attachments: read.into_iter().map(|(.., a)| a).collect(),
        };
        self.record(session, &event, None, &ids)
    }

    /// Starts the next turn with the messages that waited on the turn that just ended
    /// normally. Messages that can't be sent go back to the composer.
    fn carry_on(&self, session: &SessionId, backend: &Arc<dyn Backend>) {
        let carrying = lock(&self.inner.live)
            .get(session)
            .is_some_and(|state| state.carry);
        if !carrying {
            return;
        }
        match self.begin_turn(session, Outgoing::Waiting) {
            Ok(Begun::Turn(turn)) => {
                let (_, request) = *turn;
                tokio::spawn(
                    self.clone()
                        .run_turn(session.clone(), backend.clone(), request),
                );
            }
            Ok(_) => {}
            // Other bots' messages stay waiting for the end of the next turn.
            Err(_) => {
                // Claude Code may already run what goes back, so its process is let go.
                if let Ok(record) = self.session_record(session)
                    && let Some(remote) = record.remote_id
                {
                    self.let_go(&record.backend, remote);
                }
                let mut live = lock(&self.inner.live);
                let Some(state) = live.get_mut(session) else {
                    return;
                };
                state.unannounced = None;
                state.carry = false;
                if let Ok(Some(Returned { text, attachments })) =
                    self.return_waiting(session, state)
                {
                    self.send_waiting(session, state);
                    self.inner.sink.send(ViewUpdate::Returned {
                        session: session.clone(),
                        text,
                        attachments,
                    });
                }
            }
        }
    }

    /// The runtime to start work on: the caller's, or the engine's own when it has none.
    fn runtime(&self) -> Option<tokio::runtime::Handle> {
        let current = tokio::runtime::Handle::try_current().ok();
        current.or_else(|| self.inner.runtime.clone())
    }

    /// Starts the next turn with the messages that wait, from a task of its own, for a
    /// session no running turn will carry on from.
    fn carry_on_soon(&self, session: &SessionId) {
        let Some(runtime) = self.runtime() else {
            if let Some(state) = lock(&self.inner.live).get_mut(session) {
                state.carry = false;
            }
            return;
        };
        let engine = self.clone();
        let session = session.clone();
        runtime.spawn(async move {
            let backend = match engine.session_record(&session) {
                Ok(record) => engine.session_backend(&record).await,
                Err(error) => Err(error),
            };
            match backend {
                Ok(backend) => engine.carry_on(&session, &backend),
                Err(_) => {
                    if let Some(state) = lock(&engine.inner.live).get_mut(&session) {
                        state.unannounced = None;
                        state.carry = false;
                    }
                }
            }
        });
    }

    /// Applies an input that isn't a stored event, such as a stop request.
    fn transition(&self, session: &SessionId, input: Input<'_>) -> Result<(), EngineError> {
        self.transition_turn(session, input).map(|_| ())
    }

    /// As `transition`. Returns the turn the input reached, as the tracker counts it and by the
    /// backend's id once it has one, or none when no turn runs.
    fn transition_turn(
        &self,
        session: &SessionId,
        input: Input<'_>,
    ) -> Result<Option<(u64, Option<TurnId>)>, EngineError> {
        let at_ms = self.now();
        // Reading a result is not activity, so the row keeps its time and its place.
        let read = matches!(input, Input::Read);
        let (reached, changed) = {
            let mut live = lock(&self.inner.live);
            let Some(state) = live.get_mut(session) else {
                return Ok(None);
            };
            let before = (state.tracker.state(), state.tracker.stopping());
            let was_active = state.tracker.active();
            let after = state.tracker.apply(input);
            if matches!(input, Input::Submitted) {
                state.detail = None;
            }
            if after != before.0 && !read {
                state.since_ms = at_ms;
            }
            // A turn that follows straight on from one never announced as ended starts quietly.
            let started = (!was_active && state.tracker.active() && state.unannounced.is_none())
                .then(|| state.bot.clone().filter(|_| !state.trial))
                .flatten();
            let reached = state
                .tracker
                .active()
                .then(|| (state.tracker.turn(), state.turn.clone()));
            let changed = (before != (after, state.tracker.stopping())).then_some((
                after,
                before.0 != after,
                started,
            ));
            (reached, changed)
        };
        if let Some((state, state_changed, started)) = changed {
            if state_changed && read {
                self.inner.store.mark_read(session)?;
            } else if state_changed {
                self.inner.store.set_session_state(session, state, at_ms)?;
            }
            self.emit_session(session);
            if let Some(bot) = started {
                self.emit_moment(Moment::TurnStarted { bot });
            }
        }
        Ok(reached)
    }

    /// What a backend's failure of a turn says. A Hermes bot whose key was refused points at
    /// the section, where its key is changed.
    fn turn_error(&self, session: &SessionId, error: &BackendError) -> String {
        match self.inner.store.session(session) {
            Ok(Some(record)) => agent_error(&record.handle, error.clone()).to_string(),
            _ => error.to_string(),
        }
    }

    /// Ends the turn with an error the user can read in the thread. `failure` names it in
    /// the log, which never sees the message.
    fn fail_turn(&self, session: &SessionId, message: &str, failure: Failure) {
        if let Some(state) = lock(&self.inner.live).get_mut(session) {
            state.failure = Some(failure);
        }
        let event = BackendEvent::Error {
            message: message.to_owned(),
            code: failure.status,
        };
        // If even this can't be stored there is nowhere left to report it.
        let _ = self.ingest(session, &event);
    }

    fn turn_started(
        &self,
        session: &SessionId,
        turn: &TurnId,
        remote: Option<&SessionId>,
        backend: &Arc<dyn Backend>,
    ) {
        if let Some(state) = lock(&self.inner.live).get_mut(session) {
            state.turn = Some(turn.clone());
            state.adapter = Some(backend.clone());
        }
        // Failing to store this only stops the turn being picked up after a restart.
        let _ = self.inner.store.open_turn(session, turn);
        // This marks the turn as known to the backend, which decides what can be taken back.
        // A session deleted meanwhile, such as a closed trial, can't store it.
        let _ = self.ingest(session, &BackendEvent::TurnStarted);
        let Some(remote) = remote else { return };
        // An agent that couldn't load its session started a new one, which replaces it.
        let replaced = |record: &SessionRecord| {
            record.remote_id.as_deref() != Some(remote.as_str())
                && self
                    .backend_record(&record.backend)
                    .is_ok_and(|backend| backend.kind == BackendKind::Acp)
        };
        if let Ok(mut record) = self.session_record(session)
            && (record.remote_id.is_none() || replaced(&record))
        {
            record.remote_id = Some(remote.as_str().to_owned());
            let _ = self.inner.store.save_session(&record);
        }
    }

    /// Writes a change of role or instructions into a conversation that has already begun.
    fn note_identity_change(
        &self,
        session: &SessionId,
        change: Option<BackendEvent>,
    ) -> Result<(), EngineError> {
        let Some(event) = change else {
            return Ok(());
        };
        if self.inner.store.events_after(session, 0, 1)?.is_empty() {
            return Ok(());
        }
        self.ingest(session, &event)
    }

    /// Whether the person asked the running turn to stop, even if nothing confirmed it in time.
    fn asked_to_stop(&self, session: &SessionId) -> bool {
        lock(&self.inner.live).get(session).is_some_and(|state| {
            state.tracker.stopping() || state.tracker.state() == RunState::StopUnconfirmed
        })
    }

    fn turn_active(&self, session: &SessionId) -> bool {
        lock(&self.inner.live)
            .get(session)
            .is_some_and(|state| state.tracker.active())
    }

    /// Loads a session's thread and state from storage the first time it is needed.
    fn ensure_live(&self, session: &SessionId) -> Result<(), EngineError> {
        if lock(&self.inner.live).contains_key(session) {
            return Ok(());
        }
        let record = self.session_record(session)?;
        // A turn left running at the last close is picked up here when something reaches the
        // session before the recovery pass does.
        if was_running(record.state) {
            self.restore(&record)?;
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let engine = self.clone();
                let session = session.clone();
                runtime.spawn(async move { engine.pick_up(&session).await });
            }
            return Ok(());
        }
        let name = self.who(&record)?.name;
        let kind = self.backend_record(&record.backend)?.kind;
        let events = self.inner.store.events_after(session, 0, usize::MAX)?;
        // No turn runs in a session loaded at rest, so nothing the person sent can still go
        // out with one.
        let passed = self.return_persons(session, self.inner.store.waiting(session)?)?;
        let tracker = RunTracker::at_rest(record.state);
        self.load_at_rest(&record, name, kind, tracker, &events, passed);
        Ok(())
    }

    /// Puts the person's waiting messages back in the composer and returns those other bots
    /// passed on, which stay waiting.
    fn return_persons(
        &self,
        session: &SessionId,
        waiting: Vec<WaitingRecord>,
    ) -> Result<Vec<WaitingRecord>, EngineError> {
        let (passed, persons): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|w| w.from.is_some());
        self.return_stored(session, &persons)?;
        Ok(passed)
    }

    /// Makes a session at rest live, unless it is already. Messages other bots passed on
    /// start the next turn straight away.
    fn load_at_rest(
        &self,
        record: &SessionRecord,
        name: String,
        kind: BackendKind,
        tracker: RunTracker,
        events: &[StoredEvent],
        passed: Vec<WaitingRecord>,
    ) {
        let carry = !passed.is_empty();
        let mut state = Live::new(name, record, kind, tracker, events, passed);
        state.run = self.run_info(record);
        state.carry = carry;
        let inserted = match lock(&self.inner.live).entry(record.id.clone()) {
            std::collections::hash_map::Entry::Occupied(_) => false,
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(state);
                true
            }
        };
        if inserted && carry {
            self.carry_on_soon(&record.id);
        }
    }

    /// The adapter a session's turns go through: its backend, aimed at its Hermes bot.
    async fn session_backend(
        &self,
        record: &SessionRecord,
    ) -> Result<Arc<dyn Backend>, EngineError> {
        self.agent(&record.backend, &record.handle).await
    }

    /// The adapter a session's running turn goes through, or its own when no turn runs.
    pub(super) async fn turn_backend(
        &self,
        record: &SessionRecord,
    ) -> Result<Arc<dyn Backend>, EngineError> {
        let kept = lock(&self.inner.live)
            .get(&record.id)
            .and_then(|state| state.adapter.clone());
        match kept {
            Some(adapter) => Ok(adapter),
            None => self.session_backend(record).await,
        }
    }

    /// Takes a session out of the live set and stops its turn if one runs. The session goes
    /// either way, so the outcome of the stop is not reported.
    pub(super) async fn drop_live(&self, record: &SessionRecord) {
        let taken = lock(&self.inner.live).remove(&record.id);
        self.stop_taken(record, taken).await;
    }

    /// Stops the turn of a session already out of the live set, if one ran.
    async fn stop_taken(&self, record: &SessionRecord, taken: Option<Live>) {
        let running = taken
            .filter(|state| state.tracker.active())
            .and_then(|state| Some((state.turn?, state.adapter)));
        let Some((turn, adapter)) = running else {
            return;
        };
        let adapter = match adapter {
            Some(adapter) => Some(adapter),
            None => self.session_backend(record).await.ok(),
        };
        if let Some(adapter) = adapter {
            let _ = adapter.stop(&turn).await;
        }
    }

    /// The adapter for one agent of a backend. `handle` names a Hermes bot, empty for the
    /// server's default agent.
    async fn agent(&self, id: &BackendId, handle: &str) -> Result<Arc<dyn Backend>, EngineError> {
        let key = (id.clone(), handle.to_owned());
        let dropped = self.inner.dropped.load(Ordering::SeqCst);
        if let Some(backend) = lock(&self.inner.backends).get(&key) {
            return Ok(backend.clone());
        }
        let record = self.backend_record(id)?;
        if record.kind == BackendKind::Codex {
            let codex: Arc<dyn Backend> = self.codex_backend(&record);
            let mut backends = lock(&self.inner.backends);
            return Ok(backends.entry(key).or_insert(codex).clone());
        }
        if record.kind == BackendKind::Acp {
            let agent: Arc<dyn Backend> = self.acp_backend(&record);
            let mut backends = lock(&self.inner.backends);
            return Ok(backends.entry(key).or_insert(agent).clone());
        }
        if record.kind == BackendKind::ClaudeCode {
            let claude: Arc<dyn Backend> = self.claude_backend(&record);
            let mut backends = lock(&self.inner.backends);
            return Ok(backends.entry(key).or_insert(claude).clone());
        }
        // A Hermes bot with a key of its own is sent that key, and the server's otherwise.
        let own = match handle {
            "" => None,
            handle => self.inner.store.hermes_bot_key(id, handle)?,
        };
        let secret = match own.or(record.key_ref) {
            Some(name) => self.with_keys(move |keys| keys.get(&name)).await?,
            None => None,
        };
        let built = build_agent(
            record.kind,
            &record.base_url,
            secret,
            handle,
            self.timeouts(),
        )?;
        match self.keep_agent(id, handle, built, dropped) {
            Some(kept) => Ok(kept),
            // The address or key may have changed meanwhile, so it is built again.
            None => Box::pin(self.agent(id, handle)).await,
        }
    }

    /// Keeps a new adapter for later calls unless one was kept meanwhile. Returns the kept one,
    /// or none when adapters were dropped since the count was `dropped`.
    fn keep_agent(
        &self,
        id: &BackendId,
        handle: &str,
        built: Built,
        dropped: u64,
    ) -> Option<Arc<dyn Backend>> {
        let key = (id.clone(), handle.to_owned());
        let mut backends = lock(&self.inner.backends);
        if self.inner.dropped.load(Ordering::SeqCst) != dropped {
            return None;
        }
        if let Some(kept) = backends.get(&key) {
            return Some(kept.clone());
        }
        if let Some(hermes) = built.1 {
            lock(&self.inner.hermes).insert(key.clone(), hermes);
        }
        backends.insert(key, built.0.clone());
        Some(built.0)
    }

    /// Runs a key store call on a blocking thread, since it can wait on an unlock prompt.
    async fn with_keys<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn KeyStore) -> Result<T, KeyError> + Send + 'static,
    ) -> Result<T, EngineError> {
        let keys = self.inner.keys.clone();
        tokio::task::spawn_blocking(move || call(keys.as_ref()))
            .await
            .map_err(|error| KeyError::Failed(error.to_string()))?
            .map_err(EngineError::from)
    }

    fn backend_record(&self, id: &BackendId) -> Result<BackendRecord, EngineError> {
        self.inner
            .store
            .backends()?
            .into_iter()
            .find(|backend| &backend.id == id)
            .ok_or_else(|| not_found("backend", id))
    }

    fn session_record(&self, id: &SessionId) -> Result<SessionRecord, EngineError> {
        self.inner
            .store
            .session(id)?
            .ok_or_else(|| not_found("session", id))
    }

    fn bot_record(&self, id: &BotId) -> Result<BotRecord, EngineError> {
        self.inner
            .store
            .bot(id)?
            .ok_or_else(|| not_found("bot", id))
    }

    /// The identity a conversation runs with: its bot's, a trial's own draft, or none at all
    /// for a Hermes section conversation, which only has the agent's name.
    fn who(&self, record: &SessionRecord) -> Result<Who, EngineError> {
        Ok(match &record.bot {
            Some(bot) => {
                let bot = self.bot_record(bot)?;
                Who {
                    name: bot.name,
                    model: bot.model,
                    role: bot.role,
                    instructions: bot.instructions,
                }
            }
            None if record.section => Who {
                name: self.agent_name(&record.backend, &record.handle)?,
                model: None,
                role: String::new(),
                instructions: String::new(),
            },
            None => Who {
                name: record.name.clone(),
                model: record.model.clone(),
                role: record.role.clone(),
                instructions: record.instructions.clone(),
            },
        })
    }

    /// A new, empty conversation for a bot. It is not saved.
    fn conversation_record(&self, bot: &BotRecord) -> SessionRecord {
        let now = self.now();
        SessionRecord {
            id: SessionId::new(self.fresh_id("s")),
            backend: bot.backend.clone(),
            bot: Some(bot.id.clone()),
            remote_id: None,
            name: String::new(),
            title: String::new(),
            model: None,
            state: RunState::Idle,
            density: bot.density,
            created_at_ms: now,
            updated_at_ms: now,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            trial: false,
            handle: bot.handle.clone(),
            section: false,
            origin: String::new(),
            schedule: String::new(),
        }
    }

    /// Refuses with a sentence naming the bot while a conversation is not at rest.
    fn ensure_at_rest(
        &self,
        name: &str,
        session: &SessionId,
        then: &str,
    ) -> Result<(), EngineError> {
        let state = lock(&self.inner.live)
            .get(session)
            .filter(|state| state.tracker.active() || state.carry)
            .map(|state| state.tracker.state());
        let doing = match state {
            None => return Ok(()),
            Some(RunState::Waiting) => "is waiting on you in this conversation.",
            Some(_) => "is still working on this conversation.",
        };
        Err(EngineError::Occupied(format!("{name} {doing}{then}")))
    }

    /// A conversation with nothing in it: no events, and nothing typed or attached and left
    /// unsent.
    fn is_empty(&self, session: &SessionId) -> Result<bool, EngineError> {
        let store = &self.inner.store;
        let drafted = store
            .draft(session)?
            .is_some_and(|draft| !draft.trim().is_empty());
        Ok(!drafted
            && store.draft_attachments(session)?.is_empty()
            && store.events_after(session, 0, 1)?.is_empty())
    }

    fn backend_labels(&self) -> Result<HashMap<BackendId, (String, BackendKind)>, EngineError> {
        Ok(self
            .inner
            .store
            .backends()?
            .into_iter()
            .map(|backend| (backend.id, (backend.label, backend.kind)))
            .collect())
    }

    fn bot_view_of(&self, id: &BotId) -> Result<BotView, EngineError> {
        let bot = self.bot_record(id)?;
        let conversations = self.inner.store.conversations(id)?;
        let current = bot
            .current
            .as_ref()
            .and_then(|current| conversations.iter().find(|c| &c.id == current))
            .ok_or_else(|| {
                EngineError::NotFound(format!("the current conversation of bot {id}"))
            })?;
        let backend = self.backend_record(&bot.backend)?;
        let count = u32::try_from(conversations.len()).unwrap_or(u32::MAX);
        let live = lock(&self.inner.live);
        let view = live_view(live.get(&current.id), backend.kind);
        let unmovable = moving::unmovable(&live, &bot);
        let label = backend.label;
        let mut row = bot_view(bot, current, count, label, view);
        row.unmovable = unmovable;
        Ok(row)
    }

    fn emit_bots(&self) {
        if let Ok(bots) = self.bots() {
            self.inner.sink.send(ViewUpdate::Bots { bots });
        }
    }

    /// Tells the UI a session's row changed: the bot list for a bot, its own view for a trial,
    /// the Hermes sections for a section conversation, the schedules for a run.
    fn emit_session(&self, session: &SessionId) {
        let Ok(Some(record)) = self.inner.store.session(session) else {
            return;
        };
        if record.section {
            self.emit_hermes();
        } else if !record.schedule.is_empty() {
            self.emit_schedules();
        } else if !record.trial {
            self.emit_bots();
        } else if let Ok(bot) = self.trial_view(session) {
            self.inner
                .sink
                .send(ViewUpdate::Trial { bot: Box::new(bot) });
        }
    }

    /// A trial's row. It has no bot, so the row's id is the trial's own.
    fn trial_view(&self, trial: &SessionId) -> Result<BotView, EngineError> {
        let record = self.session_record(trial)?;
        let backend = self.backend_record(&record.backend)?;
        let view = live_view(lock(&self.inner.live).get(trial), backend.kind);
        let label = backend.label;
        let bot = BotRecord {
            id: BotId::new(trial.as_str()),
            backend: record.backend.clone(),
            name: record.name.clone(),
            model: record.model.clone(),
            density: record.density,
            role: record.role.clone(),
            instructions: record.instructions.clone(),
            look: record.look.clone(),
            current: Some(trial.clone()),
            created_at_ms: record.created_at_ms,
            handle: record.handle.clone(),
            folder: String::new(),
            access: crate::adapters::codex::Access::Read.word().to_owned(),
            effort: String::new(),
            options: std::collections::BTreeMap::new(),
            group: None,
        };
        Ok(bot_view(bot, &record, 1, label, view))
    }

    fn emit_pending(&self) {
        self.inner.sink.send(ViewUpdate::Pending {
            requests: self.pending(),
        });
    }

    fn emit_moment(&self, moment: Moment) {
        // Quitting ends the turns under way, which is no failure to tell the person about.
        let failed = matches!(moment, Moment::Stuck { .. } | Moment::SchedulePaused { .. });
        if failed && self.closing() {
            return;
        }
        self.inner.sink.send(ViewUpdate::Moment { moment });
    }

    fn closing(&self) -> bool {
        self.inner.closing.load(Ordering::SeqCst)
    }

    fn emit_backends(&self) {
        if let Ok(backends) = self.backends() {
            self.inner.sink.send(ViewUpdate::Backends { backends });
        }
    }

    fn timeouts(&self) -> Timeouts {
        Timeouts {
            connect: self.inner.connect_timeout,
            call: self.inner.call_timeout,
            idle: self.inner.idle_timeout,
            keepalive: self.inner.keepalive_timeout,
        }
    }

    fn now(&self) -> i64 {
        (self.inner.clock)()
    }

    fn fresh_id(&self, prefix: &str) -> String {
        let n = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{:x}-{n}", self.now())
    }
}

/// What one interview call goes through.
#[derive(Clone, Copy)]
struct Asker<'a> {
    backend: &'a Arc<dyn Backend>,
    /// The same adapter when it is Claude Code's, which runs an interview its own way.
    claude: Option<&'a Arc<ClaudeBackend>>,
    kind: BackendKind,
    model: Option<&'a str>,
}

/// Removes an interview call from the list when it ends, unless a newer call took its id.
struct Registered<'a> {
    engine: &'a Engine,
    id: &'a str,
    serial: u64,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let mut calls = lock(&self.engine.inner.interviews);
        if calls
            .get(self.id)
            .is_some_and(|call| call.serial == self.serial)
        {
            calls.remove(self.id);
        }
    }
}

/// The parts of a live session a bot row shows.
struct LiveView {
    kind: BackendKind,
    state: Option<RunState>,
    since_ms: Option<i64>,
    detail: Option<String>,
    stopping: bool,
    strained: bool,
    worked: u32,
    steers: bool,
}

/// Whether a backend of this kind is taken to steer until it has said otherwise.
fn steers_by_default(kind: BackendKind) -> bool {
    matches!(
        kind,
        BackendKind::Hermes | BackendKind::Codex | BackendKind::ClaudeCode
    )
}

/// A row's live parts. Until a Hermes backend has said otherwise, it is taken to steer.
fn live_view(live: Option<&Live>, kind: BackendKind) -> LiveView {
    let assumed = steers_by_default(kind);
    match live {
        Some(state) => LiveView {
            kind,
            state: Some(state.tracker.state()),
            since_ms: Some(state.since_ms),
            detail: state.detail.clone(),
            stopping: state.tracker.stopping(),
            strained: state.tracker.strained(),
            worked: state.tracker.worked(),
            steers: state.steer.unwrap_or(assumed),
        },
        None => LiveView {
            kind,
            state: None,
            since_ms: None,
            detail: None,
            stopping: false,
            strained: false,
            worked: 0,
            steers: assumed,
        },
    }
}

/// What a send carries: a new message, the last one again, the last one changed, the
/// messages that waited on the turn that just ended, or another bot's reply passed on.
#[derive(Clone, Copy)]
enum Outgoing<'a> {
    New(&'a str),
    Again,
    /// The new text, and the attachments to send in place of the message's own when given.
    Edited(&'a str, Option<&'a [AttachmentId]>),
    Waiting,
    Passed(&'a str, &'a Sender),
}

/// Messages put back in the composer: their text, and the draft's attachments after theirs
/// went back into it.
struct Returned {
    text: String,
    attachments: Vec<Attachment>,
}

fn empty_message() -> EngineError {
    EngineError::Invalid("The message is empty.".into())
}

/// A conversation's title from its first message: the first line of its text, or the name
/// of its first attachment when it has no text.
fn title_of(text: &str, attachments: &[Attachment]) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    match attachments.first() {
        Some(first) if line.trim().is_empty() => shorten(&first.name, TITLE_LENGTH),
        _ => shorten(line, TITLE_LENGTH),
    }
}

/// What a send led to.
enum Begun {
    /// A turn ready to be submitted.
    Turn(Box<(SessionRecord, TurnRequest)>),
    /// The message waits on the running turn. `flush` says it can go to the run now.
    Waiting { flush: bool },
    /// There was nothing left to send.
    Nothing,
}

/// What trying again or editing does to the last turn.
#[derive(Debug, PartialEq, Eq)]
struct Redo {
    /// The number of the message the conversation is taken back from, when anything is.
    take_back: Option<u64>,
    /// True when the turn taken back is the conversation's first.
    first: bool,
    /// Whether the next turn starts a new session on the backend. The old one is left alone.
    fresh_session: bool,
}

/// How the last turn can be tried again or edited, or why it can't. A chat backend is sent
/// the history every turn, so a turn can always be left out of it. Hermes keeps its own
/// record, so only a turn it never saw or a first message can be replaced there.
fn redo_plan(
    kind: BackendKind,
    turn: &TurnSummary,
    first: bool,
    edit: bool,
) -> Result<Redo, EngineError> {
    let replace = |fresh_session| {
        Ok(Redo {
            take_back: Some(turn.start),
            first,
            fresh_session,
        })
    };
    match (kind, turn.outcome) {
        (_, TurnOutcome::Open) => Err(EngineError::Busy),
        (BackendKind::OpenAi, _) => replace(false),
        (BackendKind::Hermes, _) if !turn.accepted => replace(false),
        (BackendKind::Hermes, _) if first => replace(true),
        // The same message goes again in the same session, so the agent sees what it did.
        (BackendKind::Hermes, TurnOutcome::Failed) if !edit => Ok(Redo {
            take_back: None,
            first,
            fresh_session: false,
        }),
        (BackendKind::Hermes, _) => Err(EngineError::Invalid(HERMES_KEEPS.into())),
        // Codex keeps its own record of the thread just as Hermes does.
        (BackendKind::Codex, _) if !turn.accepted => replace(false),
        (BackendKind::Codex, _) if first => replace(true),
        (BackendKind::Codex, TurnOutcome::Failed) if !edit => Ok(Redo {
            take_back: None,
            first,
            fresh_session: false,
        }),
        (BackendKind::Codex, _) => Err(EngineError::Invalid(CODEX_KEEPS.into())),
        // So does Claude Code with its session.
        (BackendKind::ClaudeCode, _) if !turn.accepted => replace(false),
        (BackendKind::ClaudeCode, _) if first => replace(true),
        (BackendKind::ClaudeCode, TurnOutcome::Failed) if !edit => Ok(Redo {
            take_back: None,
            first,
            fresh_session: false,
        }),
        (BackendKind::ClaudeCode, _) => Err(EngineError::Invalid(CLAUDE_KEEPS.into())),
        // An agent keeps its own record of the session, so it follows the same rules.
        (BackendKind::Acp, _) if !turn.accepted => replace(false),
        (BackendKind::Acp, _) if first => replace(true),
        (BackendKind::Acp, TurnOutcome::Failed) if !edit => Ok(Redo {
            take_back: None,
            first,
            fresh_session: false,
        }),
        (BackendKind::Acp, _) => Err(EngineError::Invalid(AGENT_KEEPS.into())),
    }
}

/// How a live session's last turn can be tried again or edited. A turn from before a move to a
/// new session was never seen where the conversation is now, so it can always be replaced.
fn plan(state: &Live, turn: &TurnSummary, edit: bool) -> Result<Redo, EngineError> {
    let first = state.thread.turn_count() == 1 && !state.thread.continued();
    if turn.outcome != TurnOutcome::Open && state.thread.before_move(turn) {
        return Ok(Redo {
            take_back: Some(turn.start),
            first,
            fresh_session: false,
        });
    }
    let mut redo = redo_plan(state.kind, turn, state.thread.opens_session(), edit)?;
    redo.first = first;
    Ok(redo)
}

/// What the last turn of a live session allows right now.
fn last_turn_view(state: &Live) -> LastTurn {
    let Some(turn) = state.thread.last_turn() else {
        return LastTurn::default();
    };
    // A turn that answered another bot's message is that bot's to start, not the person's.
    let at_rest =
        !state.tracker.active() && !state.carry && state.waiting.is_empty() && turn.from.is_none();
    let allowed = |edit| at_rest && plan(state, turn, edit).is_ok();
    LastTurn {
        try_again: allowed(false),
        edit: allowed(true) && state.thread.last_joined().is_empty(),
        tools: turn.tools,
        start: Some(turn.start),
    }
}

/// The identity a turn is sent with.
struct Who {
    name: String,
    model: Option<String>,
    role: String,
    instructions: String,
}

/// A bot's row, with the title and run state of its current conversation.
fn bot_view(
    bot: BotRecord,
    current: &SessionRecord,
    conversations: u32,
    backend_label: String,
    live: LiveView,
) -> BotView {
    BotView {
        look: look_of(&bot.look, &bot.name),
        // A session not loaded yet is at rest, unless a turn left running is still to be
        // picked up.
        state: live.state.unwrap_or_else(|| stored_state(current.state)),
        state_since_ms: live.since_ms.unwrap_or(current.updated_at_ms),
        detail: live.detail,
        stopping: live.stopping,
        strained: live.strained,
        worked: live.worked,
        id: bot.id,
        conversation: current.id.clone(),
        conversations,
        name: bot.name,
        title: current.title.clone(),
        density: bot.density,
        backend: bot.backend,
        backend_label,
        model: bot.model,
        role: bot.role,
        group: bot.group,
        steers: live.steers,
        codex: matches!(live.kind, BackendKind::Codex | BackendKind::ClaudeCode).then(|| {
            CodexSettings {
                folder: bot.folder.clone(),
                access: crate::adapters::codex::Access::parse(&bot.access)
                    .unwrap_or(crate::adapters::codex::Access::Read),
                effort: bot.effort.clone(),
            }
        }),
        agent: (live.kind == BackendKind::Acp).then(|| AgentSettings {
            folder: bot.folder.clone(),
            options: bot.options.clone(),
        }),
        effort: if effort::keeps_effort(live.kind) {
            bot.effort.clone()
        } else {
            String::new()
        },
        handle: bot.handle,
        unmovable: None,
    }
}

/// The seed a bot's face is drawn from: its look, or its name when it has none.
fn look_of(look: &str, name: &str) -> String {
    if look.is_empty() { name } else { look }.to_owned()
}

/// The event noting a new role or instructions, or `None` when neither changed.
fn identity_change(
    old_role: &str,
    old_instructions: &str,
    role: &str,
    instructions: &str,
) -> Option<BackendEvent> {
    let role_changed = old_role != role;
    let instructions_changed = old_instructions != instructions;
    (role_changed || instructions_changed).then(|| BackendEvent::IdentityChanged {
        role: role_changed.then(|| role.to_owned()),
        instructions: instructions_changed,
    })
}

/// The model a trial uses: the one given, else the one it had. A Hermes trial has none.
fn trial_model(
    kind: BackendKind,
    given: Option<&str>,
    current: Option<&str>,
) -> Result<Option<String>, EngineError> {
    match kind {
        BackendKind::Hermes => Ok(None),
        // Codex, Claude Code and the agents run their own default model when none is chosen.
        BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::Acp => Ok(given
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or(current)
            .map(str::to_owned)),
        BackendKind::OpenAi => given
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or(current)
            .map(|model| Some(model.to_owned()))
            .ok_or_else(|| EngineError::Invalid("Choose a model for the bot.".into())),
    }
}

/// The text sent ahead of a turn as the backend receives it. An agent gets it inside the
/// prompt, marked as Mosspit's.
fn sent_as(kind: BackendKind, text: Option<String>) -> Option<String> {
    match kind {
        BackendKind::Acp => text.map(|text| situation::for_agent(&text)),
        _ => text,
    }
}

/// The note a backend sends, or none when it is off.
fn note_of(backend: &BackendRecord) -> Option<String> {
    backend.note_on.then(|| {
        backend
            .note
            .clone()
            .unwrap_or_else(|| situation::default_note(backend.kind).to_owned())
    })
}

fn backend_view(
    record: &BackendRecord,
    codex: Option<CodexStatus>,
    claude: Option<ClaudeStatus>,
    acp: Option<AgentBackendView>,
) -> BackendView {
    BackendView {
        codex,
        claude,
        acp,
        note_on: record.note_on,
        note: record
            .note
            .clone()
            .unwrap_or_else(|| situation::default_note(record.kind).to_owned()),
        note_default: situation::default_note(record.kind).to_owned(),
        id: record.id.clone(),
        kind: record.kind,
        label: record.label.clone(),
        base_url: record.base_url.clone(),
        has_key: record.key_ref.is_some(),
        capabilities: record.capabilities.clone(),
    }
}

fn price_view(model: &str, price: &Price) -> PriceView {
    PriceView {
        model: model.to_owned(),
        input_text: format_usd_exact(price.input),
        output_text: format_usd_exact(price.output),
        cached_input_text: price.cached_input.map(format_usd_exact),
        price: price.clone(),
    }
}

fn spend_view(records: &[UsageRecord]) -> SpendView {
    let mut total = CostTotal::default();
    for record in records {
        total.add(record.cost);
    }
    spend_of(total)
}

fn spend_of(total: CostTotal) -> SpendView {
    SpendView {
        known: total.known,
        known_text: format_usd(total.known),
        unknown_turns: total.unknown_turns,
        subscription_turns: total.subscription_turns,
    }
}

fn turn_usage_view(record: UsageRecord) -> TurnUsageView {
    let amount_text = match record.cost {
        Cost::Known { micros, .. } => Some(format_usd(micros)),
        Cost::Subscription | Cost::Unknown => None,
    };
    TurnUsageView {
        at_ms: record.at_ms,
        model: record.model,
        usage: record.usage,
        cost: record.cost,
        amount_text,
    }
}

/// The ids of a session's open requests. None can be answered once its turn has ended.
fn open_requests(state: &Live) -> Vec<RequestId> {
    if !state.tracker.active() {
        return Vec::new();
    }
    state
        .thread
        .requests()
        .iter()
        .map(|request| request.id.clone())
        .collect()
}

/// What an event that has just been applied means for notifications. A trial has none.
fn moments_of(
    state: &Live,
    event: &BackendEvent,
    open_before: &[RequestId],
    open_after: &[RequestId],
    ended: bool,
    asked_to_stop: bool,
) -> Vec<Moment> {
    let Some(bot) = state.bot.clone().filter(|_| !state.trial) else {
        return Vec::new();
    };
    let name = || state.name.clone();
    let schedule = || state.run.as_ref().map(|(_, name)| name.clone());
    let mut moments: Vec<Moment> = open_before
        .iter()
        .filter(|id| !open_after.contains(id))
        .map(|id| Moment::RequestClosed {
            bot: bot.clone(),
            request: id.clone(),
        })
        .collect();
    if let BackendEvent::RequestOpened {
        id,
        summary,
        command,
        ..
    } = event
        && open_after.contains(id)
        && !open_before.contains(id)
    {
        moments.push(Moment::RequestOpened {
            bot: bot.clone(),
            name: name(),
            request: id.clone(),
            summary: summary.clone(),
            command: command.clone(),
            schedule: schedule(),
        });
    }
    // After a turn that ended well the next starts straight away, so the bot is still working.
    if ended && !carries_on_well(state, event, asked_to_stop) {
        let from = state
            .unannounced
            .or_else(|| state.thread.last_turn().map(|turn| turn.start))
            .unwrap_or(0);
        let reply = || turn_reply(state.thread.items(), from);
        match event {
            BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. } if asked_to_stop => {
                moments.push(Moment::TurnEnded {
                    bot,
                    name: name(),
                    reason: EndReason::Stopped,
                    reply: reply(),
                    schedule: schedule(),
                });
            }
            BackendEvent::TurnEnded { reason } => moments.push(Moment::TurnEnded {
                bot,
                name: name(),
                reason: *reason,
                reply: reply(),
                schedule: schedule(),
            }),
            BackendEvent::Error { message, .. } => moments.push(Moment::Stuck {
                bot,
                name: name(),
                message: message.clone(),
                schedule: schedule(),
            }),
            _ => {}
        }
    }
    moments
}

/// Whether an event ends a turn normally, with nobody having asked it to stop.
fn ended_well(event: &BackendEvent, asked_to_stop: bool) -> bool {
    !asked_to_stop
        && matches!(
            event,
            BackendEvent::TurnEnded {
                reason: EndReason::Completed
            }
        )
}

/// Whether a turn ended normally with messages waiting, which start the next turn.
fn carries_on_well(state: &Live, event: &BackendEvent, asked_to_stop: bool) -> bool {
    state.carry && ended_well(event, asked_to_stop)
}

/// How a run's turn that has just ended came out, with the error when it ended stuck.
fn run_outcome(event: &BackendEvent, asked_to_stop: bool) -> Option<(RunOutcome, String)> {
    match event {
        BackendEvent::TurnEnded { .. } | BackendEvent::Error { .. } if asked_to_stop => {
            Some((RunOutcome::Stopped, String::new()))
        }
        BackendEvent::TurnEnded {
            reason: EndReason::Stopped,
        } => Some((RunOutcome::Stopped, String::new())),
        BackendEvent::TurnEnded { .. } => Some((RunOutcome::Finished, String::new())),
        BackendEvent::Error { message, .. } => Some((RunOutcome::Stuck, error_detail(message))),
        _ => None,
    }
}

/// The bot's text from the message numbered `from` on, its messages a paragraph apart.
fn turn_reply(items: &[ThreadItem], from: u64) -> String {
    items
        .iter()
        .filter(|item| item_seq(id_of(item)).is_some_and(|seq| seq >= from))
        .filter_map(|item| match item {
            ThreadItem::Message {
                author: Author::Bot,
                text,
                ..
            } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The next queued message for the running turn, marked as on its way, with the turn.
fn next_to_send(state: &mut Live) -> Option<(i64, TurnId, String, Vec<Attachment>)> {
    if !state.tracker.active() || state.tracker.stopping() || state.carry {
        return None;
    }
    // A run that waits on a request takes no messages until it is answered.
    if !open_requests(state).is_empty() {
        return None;
    }
    let turn = state.turn.clone()?;
    let waiting = state
        .waiting
        .iter_mut()
        .find(|w| w.stage == WaitingStage::Queued && !w.sending)?;
    waiting.sending = true;
    Some((
        waiting.id,
        turn,
        waiting.text.clone(),
        waiting.attachments.clone(),
    ))
}

/// The waiting messages as the UI shows them.
fn waiting_views(state: &Live) -> Vec<WaitingView> {
    state
        .waiting
        .iter()
        .map(|waiting| WaitingView {
            id: waiting.id.to_string(),
            text: waiting.text.clone(),
            attachments: waiting.attachments.clone(),
            at_ms: waiting.at_ms,
            state: match waiting.stage {
                WaitingStage::Held => WaitingState::Held,
                WaitingStage::Queued | WaitingStage::Sent | WaitingStage::Unknown => {
                    WaitingState::Sent
                }
            },
            from: waiting.from.as_ref().map(SenderView::from),
        })
        .collect()
}

/// A patch with the waiting messages as they are now, under a new revision.
fn waiting_patch(state: &mut Live) -> ThreadPatch {
    state.waiting_rev += 1;
    ThreadPatch::Waiting {
        waiting: waiting_views(state),
        rev: state.waiting_rev,
    }
}

/// How many of the newest `sent` texts `unread` stands for. When no run of them matches,
/// all of them count as unread, since sending one twice is better than losing it.
fn unread_count(sent: &[&str], unread: &str) -> usize {
    let unread = unread.trim();
    if unread.is_empty() {
        return 0;
    }
    (1..=sent.len())
        .rev()
        .find(|&count| sent[sent.len() - count..].join("\n") == unread)
        .unwrap_or(sent.len())
}

fn request_log_view(record: RequestRecord, waiting: bool) -> RequestLogView {
    RequestLogView {
        result_text: request_result(record.kind, record.answer.as_ref(), waiting),
        id: record.id,
        asked_at_ms: record.asked_at_ms,
        kind: record.kind,
        summary: reveal(&record.summary),
        command: record.command.as_deref().map(reveal),
        waiting,
        closed_at_ms: record.closed_at_ms,
    }
}

/// How a request ended, in words. Only an answer sent from this client is named.
fn request_result(kind: RequestKind, answer: Option<&Answer>, waiting: bool) -> String {
    if waiting {
        return "Waiting on you".to_owned();
    }
    let words = match (kind, answer) {
        (_, None) => "Closed by the backend",
        (_, Some(Answer::AllowOnce)) => "Allowed once",
        (_, Some(Answer::AllowAlways)) => "Always allowed",
        (RequestKind::Approval, Some(Answer::Deny)) => "Denied",
        (RequestKind::Question, Some(Answer::Deny)) => "Skipped",
        (RequestKind::Approval, Some(Answer::Text { value })) if value == "session" => {
            "Allowed for this session"
        }
        (_, Some(Answer::Text { value })) => {
            let one_line = value.split_whitespace().collect::<Vec<_>>().join(" ");
            return format!("Answered: {}", shorten(&one_line, ANSWER_LENGTH));
        }
    };
    words.to_owned()
}

/// The name a turn's price is looked up by.
fn price_key(model: Option<String>, kind: BackendKind) -> Option<String> {
    match (model, kind) {
        (Some(model), _) => Some(model),
        (None, BackendKind::Hermes) => Some(HERMES_PRICE_KEY.to_owned()),
        (None, BackendKind::OpenAi) => None,
        (None, BackendKind::Codex) => Some(CODEX_PRICE_KEY.to_owned()),
        (None, BackendKind::ClaudeCode) => Some(CLAUDE_PRICE_KEY.to_owned()),
        (None, BackendKind::Acp) => Some(AGENT_PRICE_KEY.to_owned()),
    }
}

/// How often a turn waiting for the backend to answer checks whether it was stopped.
const STOP_CHECK: Duration = Duration::from_millis(100);

/// How waiting for a backend to accept a turn ended.
enum Unanswered {
    Answered(Result<Turn, BackendError>),
    /// The conversation was stopped first, and the request dropped.
    Stopped,
    /// The conversation was deleted first, and the request dropped.
    Gone,
}

#[derive(Clone, Copy)]
struct Timeouts {
    connect: Duration,
    call: Duration,
    idle: Duration,
    keepalive: Duration,
}

fn build_backend(
    kind: BackendKind,
    base_url: &str,
    key: Option<Secret>,
    timeouts: Timeouts,
) -> Result<Arc<dyn Backend>, BackendError> {
    Ok(build_agent(kind, base_url, key, "", timeouts)?.0)
}

/// A new adapter, and the same adapter as Hermes for the calls only Hermes has.
type Built = (Arc<dyn Backend>, Option<Arc<HermesBackend>>);

/// Builds the adapter for one agent of a backend. `handle` is ignored by a chat backend.
fn build_agent(
    kind: BackendKind,
    base_url: &str,
    key: Option<Secret>,
    handle: &str,
    timeouts: Timeouts,
) -> Result<Built, BackendError> {
    match kind {
        BackendKind::OpenAi => Ok((
            Arc::new(OpenAiBackend::new(OpenAiConfig {
                base_url: base_url.trim().to_owned(),
                api_key: key,
                default_model: None,
                connect_timeout: timeouts.connect,
                call_timeout: timeouts.call,
                idle_timeout: timeouts.idle,
            })?),
            None,
        )),
        BackendKind::Codex => Err(BackendError::Unsupported("building Codex here")),
        BackendKind::ClaudeCode => Err(BackendError::Unsupported("building Claude Code here")),
        BackendKind::Acp => Err(BackendError::Unsupported("building an agent here")),
        BackendKind::Hermes => {
            let hermes = Arc::new(HermesBackend::new(HermesConfig {
                base_url: base_url.trim().to_owned(),
                api_key: key,
                connect_timeout: timeouts.connect,
                call_timeout: timeouts.call,
                idle_timeout: timeouts.keepalive,
                handle: (!handle.is_empty()).then(|| handle.to_owned()),
            })?);
            Ok((hermes.clone(), Some(hermes)))
        }
    }
}

/// The state of a session that isn't loaded: running when a turn left running is still to
/// be picked up, and at rest otherwise.
fn stored_state(state: RunState) -> RunState {
    if was_running(state) {
        state
    } else {
        RunTracker::at_rest(state).state()
    }
}

/// Whether a stored state means a turn was under way when it was saved.
fn was_running(state: RunState) -> bool {
    matches!(
        state,
        RunState::Thinking | RunState::Tool | RunState::Waiting | RunState::StopUnconfirmed
    )
}

/// The row a session is shown and notified under.
fn row_of(record: &SessionRecord) -> Option<BotId> {
    match &record.bot {
        Some(_) if !record.schedule.is_empty() => Some(BotId::new(record.id.as_str())),
        Some(bot) => Some(bot.clone()),
        None if record.section => Some(BotId::new(record.id.as_str())),
        None => None,
    }
}

/// The row detail an event sets: `Some(None)` clears it, `None` leaves it alone.
fn detail_after(event: &BackendEvent) -> Option<Option<String>> {
    match event {
        BackendEvent::ToolStarted { name, input, .. } => {
            Some(Some(shorten(&format!("{name}: {input}"), DETAIL_LENGTH)))
        }
        BackendEvent::RequestOpened { summary, .. } => Some(Some(shorten(summary, DETAIL_LENGTH))),
        BackendEvent::Error { message, .. } => Some(Some(error_detail(message))),
        BackendEvent::ToolFinished { .. }
        | BackendEvent::RequestClosed { .. }
        | BackendEvent::TurnEnded { .. }
        | BackendEvent::UserMessage { .. } => Some(None),
        _ => None,
    }
}

/// What the bot row shows for an error: its first sentence, which says what happened.
fn error_detail(message: &str) -> String {
    let message = message.trim();
    let end = message
        .match_indices(['.', '!', '?'])
        .find(|(at, _)| message[at + 1..].starts_with(' '))
        .map_or(message.len(), |(at, _)| at + 1);
    shorten(&message[..end], DETAIL_LENGTH)
}

fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// A Hermes bot's refused key, said as where to change it. Any other failure stays as it is.
fn agent_error(handle: &str, error: BackendError) -> EngineError {
    match error {
        BackendError::Unauthorized if !handle.is_empty() => EngineError::Rejected(format!(
            "{handle}'s key was rejected. Change it under the Hermes section."
        )),
        error => error.into(),
    }
}

fn not_found(what: &str, id: &impl std::fmt::Display) -> EngineError {
    EngineError::NotFound(format!("{what} {id}"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod backend_tests;

#[cfg(test)]
mod fault_tests;

#[cfg(test)]
mod interview_tests;

#[cfg(test)]
mod conversation_tests;

#[cfg(test)]
mod notify_tests;

#[cfg(test)]
mod redo_tests;

#[cfg(test)]
mod waiting_tests;

#[cfg(test)]
mod attachment_tests;

mod hermes;

#[cfg(test)]
mod hermes_tests;

mod acp;
#[cfg(test)]
mod acp_tests;
mod claude;
#[cfg(test)]
mod claude_tests;
mod codex;
mod effort;
#[cfg(test)]
mod group_tests;
mod groups;
mod local;
mod moving;
#[cfg(test)]
mod pass_tests;
mod passing;
pub use acp::{AcpSetup, AgentLaunch, AgentLauncherFor};
pub use claude::{ClaudeLauncherFor, ClaudeSetup};
pub use codex::CodexSetup;
pub use local::NOT_APPROVED;

#[cfg(test)]
mod codex_tests;

mod schedules;

pub use schedules::ScheduleDraft;

#[cfg(test)]
mod schedule_tests;

#[cfg(test)]
mod note_tests;

#[cfg(test)]
mod move_tests;

#[cfg(test)]
mod effort_tests;
