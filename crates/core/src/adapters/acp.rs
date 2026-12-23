//! Adapter for command-line agents that speak the Agent Client Protocol, such as GitHub
//! Copilot, Cursor or opencode. Mosspit starts the vendor's own program, which keeps the
//! person's sign-in, and speaks JSON-RPC to it over the program's pipes.

pub mod agents;
mod turn;

#[cfg(any(test, feature = "testkit"))]
pub mod memory;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

pub use self::agents::{AGENTS, Agent, AgentView, OTHER, agent, agent_views, signed_out};
use self::turn::{Mapper, OpenRequest, Turns};
use super::http::lock;
use super::local::check_folder;
use super::local::rpc::{Answer as RpcAnswer, CallError, Connection, Inbound, Listener, Protocol};
use super::local::transport::{Launcher, Locate, ProcessLauncher};
use crate::backend::{
    Answer, ApprovalSupport, Backend, BackendError, Capabilities, Probe, ReplaySupport,
    SessionSupport, StopOutcome, StopSupport, ToolSupport, Turn, TurnRequest, UsageSupport,
};
use crate::event::{BackendEvent, Envelope, RequestOutcome};
use crate::ids::{RequestId, SessionId, TurnId};
use crate::log;

/// The protocol's error code for a call that needs a sign-in.
pub const AUTH_REQUIRED: i64 = -32000;
const NO_RUN: &str = "A bot on this agent needs a folder to work in.";

/// How Mosspit speaks to an agent.
fn protocol(name: &str) -> Protocol {
    Protocol {
        who: name.to_owned(),
        jsonrpc: true,
        route_key: "sessionId",
        asked: &["session/request_permission"],
        refusal,
    }
}

/// The answer that grants nothing, for a request no conversation can show.
fn refusal(method: &str) -> Option<Value> {
    (method == "session/request_permission").then(cancelled)
}

fn cancelled() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
}

/// What an agent backend starts: a named agent where it usually is, or a command the person
/// allowed.
pub enum AgentLaunch {
    Usual(&'static Agent),
    Approved(crate::adapters::local::command::ApprovedCommand),
}

/// Starts the real agent for a launch, with only its fixed or allowed arguments.
pub fn agent_launcher(launch: AgentLaunch) -> ProcessLauncher {
    match launch {
        AgentLaunch::Usual(agent) => ProcessLauncher::new(
            Locate::Search {
                name: agent.program.to_owned(),
                extra: agent
                    .places
                    .iter()
                    .map(|place| (*place).to_owned())
                    .collect(),
            },
            agent.args.iter().map(|arg| (*arg).to_owned()).collect(),
            agent.name,
            &format!(
                "Mosspit can't find {} on this computer. Install it, or say where it is, then try again.",
                agent.name
            ),
        ),
        AgentLaunch::Approved(command) => ProcessLauncher::new(
            Locate::Given {
                path: command.typed().program.clone(),
                name: String::new(),
            },
            command.args().to_vec(),
            "the agent",
            "Mosspit can't find the agent's program any more. Check the backend in Backends.",
        ),
    }
}

pub struct AcpConfig {
    pub launcher: Arc<dyn Launcher>,
    /// The agent's name as people see it.
    pub name: String,
    /// The named agent, or none for one the person gave by its command line.
    pub agent: Option<&'static Agent>,
    /// How long a call may wait for its answer.
    pub call_timeout: Duration,
    /// How long a stopped turn has to end before Mosspit ends it and the agent with it.
    pub stop_grace: Duration,
    /// Told when what is known of the agent changes.
    pub on_change: Arc<dyn Fn() + Send + Sync>,
}

/// One choice an agent offers for its sessions, such as its model or thinking effort.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentOption {
    pub id: String,
    /// The agent's own name for it.
    pub name: String,
    /// Such as "model", "thought_level" or "mode", when the agent says.
    pub category: Option<String>,
    pub current: String,
    pub choices: Vec<AgentChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentChoice {
    pub value: String,
    pub name: String,
}

/// What Mosspit finds of an agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AcpStatus {
    pub found: bool,
    /// The name and version the agent gives itself.
    pub name: Option<String>,
    pub version: Option<String>,
    /// Whether it can start a session. None until it has been asked.
    pub signed_in: Option<bool>,
    /// What to do about a missing sign-in, in the agent's own words where Mosspit knows them.
    pub sign_in: String,
}

/// Where a bot on an agent works and the options it chose, as the person set them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSettings {
    /// The folder the bot works in, empty for its own empty folder.
    pub folder: String,
    /// The value chosen for each of the agent's options, by the option's id. An option left
    /// out keeps the agent's own default.
    pub options: BTreeMap<String, String>,
}

/// What a backend's row shows of its agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentBackendView {
    /// The named agent's id, or "other".
    pub agent: String,
    /// The agent's name as people see it.
    pub name: String,
    /// Whether a schedule may send its bots messages.
    pub schedules: bool,
    /// The program and arguments the person allowed, when they typed one.
    pub command: Option<crate::adapters::local::command::TypedCommand>,
    pub status: AcpStatus,
}

/// How one turn on an agent runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRun {
    /// The folder the bot works in. It must exist and be a folder.
    pub folder: PathBuf,
    /// The value chosen for each of the agent's options, by the option's id.
    pub options: BTreeMap<String, String>,
}

/// Where a session stands in the running agent.
#[derive(Default)]
struct SessionState {
    options: Vec<AgentOption>,
    /// Each option's value when the session was new, by its id. Empty for a loaded session.
    defaults: BTreeMap<String, String>,
    /// The options set to the bot's choice here, by their ids.
    set: BTreeSet<String>,
    /// The folder the session was opened in.
    folder: PathBuf,
    /// The note from Mosspit last sent in this session.
    told: Option<String>,
    busy: bool,
    /// The cost the agent last reported for the whole session, when known.
    spent: Option<f64>,
}

impl SessionState {
    /// The options the bot no longer chooses, in the agent's order, with the value each had
    /// when the session was new.
    fn dropped(&self, chosen: &BTreeMap<String, String>) -> Vec<(String, String)> {
        self.options
            .iter()
            .filter(|option| self.set.contains(&option.id) && !chosen.contains_key(&option.id))
            .filter_map(|option| self.defaults.get_key_value(&option.id))
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect()
    }
}

/// One running agent and what it said of itself.
pub(crate) struct Running {
    connection: Arc<Connection>,
    load: bool,
    images: bool,
    /// How a session opened only to read the options is let go of, when the agent can.
    discard: Option<&'static str>,
    sessions: Mutex<HashMap<String, SessionState>>,
}

impl Running {
    fn session<R>(&self, id: &str, f: impl FnOnce(&mut SessionState) -> R) -> R {
        f(lock(&self.sessions).entry(id.to_owned()).or_default())
    }

    /// The session's cost before a turn and the turn's own reported cost, if it can be told.
    pub(crate) fn charge(&self, id: &str, total: Option<f64>) -> Option<f64> {
        let total = total?;
        self.session(id, |state| {
            let before = state.spent.replace(total);
            before.map(|before| (total - before).max(0.0))
        })
    }

    pub(crate) fn rest(&self, id: &str) {
        self.session(id, |state| state.busy = false);
    }
}

#[derive(Default)]
struct Known {
    found: Option<bool>,
    name: Option<String>,
    version: Option<String>,
    signed_in: Option<bool>,
}

pub struct AcpBackend {
    launcher: Arc<dyn Launcher>,
    name: String,
    agent: Option<&'static Agent>,
    call_timeout: Duration,
    stop_grace: Duration,
    capabilities: Capabilities,
    running: tokio::sync::Mutex<Option<Arc<Running>>>,
    /// Set once the agent is stopped for good, which also ends a start still under way.
    ended: CancellationToken,
    known: Arc<Mutex<Known>>,
    turns: Arc<Mutex<Turns>>,
    next_turn: AtomicU64,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl AcpBackend {
    pub fn new(config: AcpConfig) -> Self {
        Self {
            launcher: config.launcher,
            name: config.name,
            agent: config.agent,
            call_timeout: config.call_timeout,
            stop_grace: config.stop_grace,
            capabilities: Capabilities {
                tools: ToolSupport::OnThisComputer,
                approvals: ApprovalSupport::WhileAttached,
                stop: StopSupport::Endpoint,
                replay: ReplaySupport::None,
                sessions: SessionSupport::Server,
                usage: UsageSupport::Tokens,
            },
            running: tokio::sync::Mutex::new(None),
            ended: CancellationToken::new(),
            known: Arc::new(Mutex::new(Known::default())),
            turns: Arc::new(Mutex::new(Turns::default())),
            next_turn: AtomicU64::new(1),
            on_change: config.on_change,
        }
    }

    fn log_id(&self) -> &'static str {
        self.agent.map_or(OTHER, |agent| agent.id)
    }

    fn not_found(&self) -> String {
        format!(
            "Mosspit can't find {} on this computer. Install it, or say where it is, then try again.",
            self.name
        )
    }

    fn signed_out(&self) -> String {
        signed_out(&self.name, self.agent)
    }

    /// The running agent, started when there is none or the last one is gone.
    async fn running(&self) -> Result<Arc<Running>, BackendError> {
        let mut held = self.running.lock().await;
        if let Some(running) = held.as_ref().filter(|r| !r.connection.is_closed()) {
            return Ok(running.clone());
        }
        if !self.launcher.found() {
            lock(&self.known).found = Some(false);
            return Err(BackendError::InvalidRequest(self.not_found()));
        }
        if self.ended.is_cancelled() {
            return Err(BackendError::Dropped);
        }
        let pipes = self.launcher.launch().await?;
        let watcher = Arc::new(Watcher {
            agent: self.log_id(),
        });
        let connection = Connection::start(pipes, self.call_timeout, watcher, protocol(&self.name));
        let params = json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
            },
            "clientInfo": {
                "name": "mosspit",
                "title": "Mosspit",
                "version": env!("CARGO_PKG_VERSION"),
            },
        });
        let starting = connection.call("initialize", params);
        let started = self.ended.run_until_cancelled(starting).await;
        let started = match started.unwrap_or(Err(CallError::Failed(BackendError::Dropped))) {
            Ok(started) => started,
            Err(error) => {
                connection.stop().await;
                return Err(error.into());
            }
        };
        let info = started.get("agentInfo");
        let text = |key: &str| {
            info.and_then(|info| info.get(key))
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(|text| text.trim().to_owned())
        };
        let version = text("version");
        {
            let mut known = lock(&self.known);
            known.found = Some(true);
            known.name = text("title").or_else(|| text("name"));
            known.version = version.clone();
        }
        log::acp_server(
            log::AgentServer::Started,
            self.log_id(),
            version.as_deref().and_then(log::Version::parse).as_ref(),
        );
        let capabilities = started.get("agentCapabilities");
        let flag = |pointer: &str| {
            capabilities
                .and_then(|c| c.pointer(pointer))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let offered = |name: &str| {
            capabilities
                .and_then(|c| c.get("sessionCapabilities"))
                .and_then(|c| c.get(name))
                .is_some_and(Value::is_object)
        };
        let discard = if offered("delete") {
            Some("session/delete")
        } else if offered("close") {
            Some("session/close")
        } else {
            None
        };
        let running = Arc::new(Running {
            connection,
            load: flag("/loadSession"),
            images: flag("/promptCapabilities/image"),
            discard,
            sessions: Mutex::new(HashMap::new()),
        });
        *held = Some(running.clone());
        Ok(running)
    }

    /// What Mosspit finds of the agent now: it starts the agent and opens a session in
    /// `folder`, which says whether it is signed in and what it offers.
    pub async fn status(
        &self,
        folder: &std::path::Path,
    ) -> Result<(AcpStatus, Vec<AgentOption>), BackendError> {
        if !self.launcher.found() {
            lock(&self.known).found = Some(false);
            return Ok((self.known(), Vec::new()));
        }
        let running = self.running().await?;
        let options = match self.new_session(&running, folder).await {
            Ok((session, options)) => {
                self.discard(&running, &session).await;
                options
            }
            Err(BackendError::InvalidRequest(message)) if message == self.signed_out() => {
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        (self.on_change)();
        Ok((self.known(), options))
    }

    /// Removes a session opened only to read the options, or closes it when the agent can only
    /// close sessions, so it doesn't stay in the agent's own history. A refusal changes nothing.
    async fn discard(&self, running: &Running, session: &str) {
        let Some(method) = running.discard else {
            return;
        };
        let _ = running
            .connection
            .call(method, json!({ "sessionId": session }))
            .await;
        lock(&running.sessions).remove(session);
    }

    /// What is known now, without asking the agent.
    pub fn known(&self) -> AcpStatus {
        let known = lock(&self.known);
        AcpStatus {
            found: known.found.unwrap_or(true),
            name: known.name.clone(),
            version: known.version.clone(),
            signed_in: known.signed_in,
            sign_in: self.signed_out(),
        }
    }

    /// Stops the agent for good, as when Mosspit quits, even while it is starting.
    pub async fn shutdown(&self) {
        self.ended.cancel();
        if let Some(running) = self.running.lock().await.take() {
            running.connection.stop().await;
        }
    }

    async fn new_session(
        &self,
        running: &Running,
        folder: &std::path::Path,
    ) -> Result<(String, Vec<AgentOption>), BackendError> {
        let params = json!({ "cwd": folder, "mcpServers": [] });
        let answer = match running.connection.call("session/new", params).await {
            Ok(answer) => answer,
            Err(CallError::Refused(error)) if error.code == AUTH_REQUIRED => {
                self.set_signed_in(false);
                return Err(BackendError::InvalidRequest(self.signed_out()));
            }
            Err(error) => return Err(error.into()),
        };
        self.set_signed_in(true);
        let session = answer
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| BackendError::Protocol("the new session has no id".to_owned()))?
            .to_owned();
        let options = read_options(&answer);
        running.connection.mark_loaded(&session);
        running.session(&session, |state| {
            state.options = options.clone();
            state.defaults = options
                .iter()
                .map(|option| (option.id.clone(), option.current.clone()))
                .collect();
            state.folder = folder.to_path_buf();
            state.spent = Some(0.0);
        });
        Ok((session, options))
    }

    fn set_signed_in(&self, signed_in: bool) {
        let changed = {
            let mut known = lock(&self.known);
            let changed = known.signed_in != Some(signed_in);
            known.signed_in = Some(signed_in);
            changed
        };
        if changed {
            (self.on_change)();
        }
    }

    /// The session a turn goes to, opened in the bot's folder, and whether it is a new one
    /// standing in for a session the agent could not load.
    async fn session_for(
        &self,
        running: &Running,
        request: &TurnRequest,
        run: &AgentRun,
    ) -> Result<(String, bool), BackendError> {
        let Some(session) = &request.session else {
            return Ok((self.new_session(running, &run.folder).await?.0, false));
        };
        let session = session.as_str();
        // Only opening a session names its folder, so one in another folder is loaded again.
        if running.connection.is_loaded(session)
            && running.session(session, |state| state.folder == run.folder)
        {
            return Ok((session.to_owned(), false));
        }
        if !running.load {
            return Ok((self.new_session(running, &run.folder).await?.0, true));
        }
        // What the agent plays back while it loads reaches no conversation, so it is dropped.
        let params = json!({ "sessionId": session, "cwd": run.folder, "mcpServers": [] });
        match running.connection.call("session/load", params).await {
            Ok(answer) => {
                running.connection.mark_loaded(session);
                running.session(session, |state| {
                    state.options = read_options(&answer);
                    state.folder = run.folder.clone();
                });
                Ok((session.to_owned(), false))
            }
            Err(CallError::Refused(error)) if error.code == AUTH_REQUIRED => {
                self.set_signed_in(false);
                Err(BackendError::InvalidRequest(self.signed_out()))
            }
            Err(CallError::Refused(_)) => {
                Ok((self.new_session(running, &run.folder).await?.0, true))
            }
            Err(CallError::Failed(error)) => Err(error),
        }
    }

    /// Sets each option the bot chose that the session doesn't have yet, and puts back each one
    /// it no longer chooses. Only a value the agent offers is ever sent.
    async fn apply_options(
        &self,
        running: &Running,
        session: &str,
        chosen: &BTreeMap<String, String>,
    ) -> Result<(), BackendError> {
        let dropped = running.session(session, |state| state.dropped(chosen));
        let dropped = dropped.iter().map(|(id, value)| (id, value));
        for (id, value) in dropped.chain(chosen) {
            let wanted = running.session(session, |state| {
                state.options.iter().any(|option| {
                    option.id == *id
                        && option.current != *value
                        && option.choices.iter().any(|choice| choice.value == *value)
                })
            });
            if !wanted {
                continue;
            }
            let params = json!({ "sessionId": session, "configId": id, "value": value });
            let answer = running
                .connection
                .call("session/set_config_option", params)
                .await?;
            let options = read_options(&answer);
            running.session(session, |state| {
                if !options.is_empty() {
                    state.options = options;
                }
                if chosen.contains_key(id) {
                    state.set.insert(id.clone());
                }
            });
        }
        // An option back at its first value is the agent's own to change again.
        running.session(session, |state| {
            for option in &state.options {
                let back = state.defaults.get(&option.id) == Some(&option.current);
                if back && !chosen.contains_key(&option.id) {
                    state.set.remove(&option.id);
                }
            }
        });
        Ok(())
    }

    /// The running agent that holds a turn, and the turn's session.
    async fn turn_place(&self, turn: &TurnId) -> Result<(String, Arc<Running>), BackendError> {
        let session = lock(&self.turns)
            .states
            .get(turn)
            .map(|state| state.session.clone())
            .ok_or(BackendError::UnknownTurn)?;
        let running = self
            .running
            .lock()
            .await
            .clone()
            .filter(|running| !running.connection.is_closed())
            .ok_or(BackendError::UnknownTurn)?;
        Ok((session, running))
    }
}

/// The time in milliseconds, which keeps turn ids apart across restarts.
fn started_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default()
}

/// The agent's options that are selects, with grouped choices laid flat.
fn read_options(answer: &Value) -> Vec<AgentOption> {
    let Some(options) = answer.get("configOptions").and_then(Value::as_array) else {
        return Vec::new();
    };
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    options
        .iter()
        .filter(|option| option.get("type").and_then(Value::as_str) == Some("select"))
        .filter_map(|option| {
            let mut choices = Vec::new();
            for entry in option.get("options").and_then(Value::as_array)? {
                let grouped = entry.get("options").and_then(Value::as_array);
                for choice in grouped.map_or_else(|| vec![entry], |inner| inner.iter().collect()) {
                    let value = text(choice, "value");
                    if !value.is_empty() {
                        let name = text(choice, "name");
                        let name = if name.is_empty() { value.clone() } else { name };
                        choices.push(AgentChoice { value, name });
                    }
                }
            }
            let id = text(option, "id");
            (!id.is_empty()).then(|| AgentOption {
                name: text(option, "name"),
                category: option
                    .get("category")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                current: text(option, "currentValue"),
                choices,
                id,
            })
        })
        .collect()
}

/// The prompt's content: the note from Mosspit when it goes, the text, then the images.
fn prompt(told: Option<&str>, request: &TurnRequest) -> Value {
    let mut blocks = Vec::new();
    if let Some(told) = told {
        blocks.push(json!({ "type": "text", "text": told }));
    }
    if !request.text.is_empty() || request.images.is_empty() {
        blocks.push(json!({ "type": "text", "text": request.text }));
    }
    for image in &request.images {
        blocks.push(json!({
            "type": "image",
            "mimeType": image.media_type,
            "data": crate::attachment::base64(&image.bytes),
        }));
    }
    Value::Array(blocks)
}

#[async_trait]
impl Backend for AcpBackend {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Starts the agent and says what it is. Whether it is signed in shows on the first
    /// session, which needs a folder the probe doesn't have.
    async fn probe(&self) -> Result<Probe, BackendError> {
        self.running().await?;
        let known = self.known();
        if known.signed_in == Some(false) {
            return Err(BackendError::InvalidRequest(self.signed_out()));
        }
        Ok(Probe {
            models: Vec::new(),
            version: known.version,
        })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        let run = request
            .agent
            .clone()
            .ok_or_else(|| BackendError::InvalidRequest(NO_RUN.to_owned()))?;
        check_folder(&run.folder)
            .map_err(|message| BackendError::InvalidRequest(message.to_owned()))?;
        let running = self.running().await?;
        if !request.images.is_empty() && !running.images {
            return Err(BackendError::InvalidRequest(format!(
                "{} doesn't take images. Send the message without them.",
                self.name
            )));
        }
        // The agent refuses a second prompt while one runs, so it is never sent.
        if let Some(session) = &request.session
            && running.session(session.as_str(), |state| state.busy)
        {
            return Err(BackendError::InvalidRequest(format!(
                "{} is still working on the last message.",
                self.name
            )));
        }
        let (session, fresh) = self.session_for(&running, &request, &run).await?;
        self.apply_options(&running, &session, &run.options).await?;
        let told = request.instructions.as_deref().filter(|instructions| {
            running.session(&session, |state| {
                state.told.as_deref() != Some(*instructions)
            })
        });

        let (sender, receiver) = mpsc::unbounded_channel();
        let route = running.connection.route(&session, sender);
        let params = json!({ "sessionId": session, "prompt": prompt(told, &request) });
        running.session(&session, |state| state.busy = true);
        let answer = match running
            .connection
            .start_call("session/prompt", params)
            .await
        {
            Ok(answer) => answer,
            Err(error) => {
                running.rest(&session);
                running.connection.unroute(&session, route);
                return Err(error);
            }
        };
        if let Some(told) = told {
            running.session(&session, |state| state.told = Some(told.to_owned()));
        }
        let number = self.next_turn.fetch_add(1, Ordering::Relaxed);
        let id = TurnId::new(format!("acp-{}-{number}", started_ms()));
        lock(&self.turns)
            .states
            .insert(id.clone(), turn::TurnState::new(&session));
        let mut mapper = Mapper::new(
            id.clone(),
            self.turns.clone(),
            running.clone(),
            session.clone(),
            run.folder.clone(),
            self.name.clone(),
            self.signed_out(),
        );
        if fresh {
            mapper
                .out
                .push_back(Ok(Envelope::new(BackendEvent::StartedFresh)));
        }
        let stream = TurnStream {
            receiver,
            answer: Some(answer),
            mapper,
            connection: running.connection.clone(),
            session: session.clone(),
            route,
        };
        let events = futures_util::stream::unfold(stream, |mut stream| async move {
            let item = stream.next_item().await?;
            Some((item, stream))
        });
        Ok(Turn {
            id,
            session: Some(SessionId::new(session)),
            events: Box::pin(events),
        })
    }

    /// Cancels every request still waiting on the person, then asks the agent to stop. A turn
    /// that hasn't ended a few seconds later is ended with the agent itself.
    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        let (session, running) = self.turn_place(turn).await?;
        let waiting: Vec<OpenRequest> = {
            let mut turns = lock(&self.turns);
            let state = turns
                .states
                .get_mut(turn)
                .ok_or(BackendError::UnknownTurn)?;
            state.stopping = true;
            state
                .requests
                .iter_mut()
                .filter(|request| request.answered.is_none())
                .map(|request| {
                    request.answered = Some(RequestOutcome::Withdrawn);
                    request.clone()
                })
                .collect()
        };
        for request in waiting {
            let _ = running.connection.respond(&request.rpc, cancelled()).await;
            running
                .connection
                .tell(&session, Inbound::Answered { id: request.rpc });
        }
        running
            .connection
            .notify("session/cancel", Some(json!({ "sessionId": session })))
            .await?;
        let turns = self.turns.clone();
        let turn = turn.clone();
        let grace = self.stop_grace;
        let agent = self.log_id();
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let still = lock(&turns).states.contains_key(&turn);
            if still && !running.connection.is_closed() {
                log::acp_server(log::AgentServer::Ended, agent, None);
                running.connection.stop().await;
            }
        });
        Ok(StopOutcome::Requested)
    }

    async fn answer(
        &self,
        turn: &TurnId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), BackendError> {
        let (session, running) = self.turn_place(turn).await?;
        let refused = |text: &str| Err(BackendError::InvalidRequest(text.to_owned()));
        let (rpc, result) = {
            let mut turns = lock(&self.turns);
            let state = turns
                .states
                .get_mut(turn)
                .ok_or(BackendError::UnknownTurn)?;
            let Some(open) = state
                .requests
                .iter_mut()
                .find(|open| open.id == *request && open.answered.is_none())
            else {
                return refused("That request is no longer open.");
            };
            let wanted = match &answer {
                Answer::AllowOnce => "allow_once",
                Answer::AllowAlways => "allow_always",
                Answer::Deny => "reject_once",
                Answer::Text { value } if value == "deny_always" => "reject_always",
                Answer::Text { .. } => {
                    return refused("That answer isn't one of the request's choices.");
                }
            };
            let chosen = open
                .options
                .iter()
                .find(|(kind, _)| kind == wanted)
                .map(|(_, option)| option.clone());
            let (result, outcome) = match (chosen, &answer) {
                (Some(option), Answer::AllowOnce | Answer::AllowAlways) => (
                    json!({ "outcome": { "outcome": "selected", "optionId": option } }),
                    RequestOutcome::Allowed,
                ),
                (Some(option), _) => (
                    json!({ "outcome": { "outcome": "selected", "optionId": option } }),
                    RequestOutcome::Denied,
                ),
                // Turning down a request the agent offers no way to refuse cancels it, which
                // grants nothing.
                (None, Answer::Deny) => (cancelled(), RequestOutcome::Denied),
                (None, _) => {
                    return refused(&format!(
                        "{} doesn't offer that for this request.",
                        self.name
                    ));
                }
            };
            open.answered = Some(outcome);
            (open.rpc.clone(), result)
        };
        if let Err(error) = running.connection.respond(&rpc, result).await {
            if let Some(open) = lock(&self.turns)
                .states
                .get_mut(turn)
                .and_then(|state| state.requests.iter_mut().find(|open| open.id == *request))
            {
                open.answered = None;
            }
            return Err(error);
        }
        running
            .connection
            .tell(&session, Inbound::Answered { id: rpc });
        Ok(())
    }
}

/// Logs the agent's end. Nothing else it says outside a conversation is used.
struct Watcher {
    agent: &'static str,
}

impl Listener for Watcher {
    fn notification(&self, _method: &str, _params: &Value) {}

    fn closed(&self, asked: bool) {
        let event = if asked {
            log::AgentServer::Stopped
        } else {
            log::AgentServer::Died
        };
        log::acp_server(event, self.agent, None);
    }
}

/// The state behind one turn's event stream.
struct TurnStream {
    receiver: mpsc::UnboundedReceiver<Inbound>,
    /// The answer to the prompt, which ends the turn.
    answer: Option<oneshot::Receiver<RpcAnswer>>,
    mapper: Mapper,
    connection: Arc<Connection>,
    session: String,
    route: u64,
}

impl TurnStream {
    async fn next_item(&mut self) -> Option<Result<Envelope, BackendError>> {
        loop {
            if let Some(item) = self.mapper.out.pop_front() {
                return Some(item);
            }
            if self.mapper.done {
                return None;
            }
            let answered = match self.answer.as_mut() {
                Some(answer) => tokio::select! {
                    biased;
                    inbound = self.receiver.recv() => {
                        self.mapper.take(inbound.unwrap_or(Inbound::Closed { too_long: false }));
                        None
                    }
                    answer = answer => Some(answer),
                },
                None => {
                    let inbound = self.receiver.recv().await;
                    self.mapper
                        .take(inbound.unwrap_or(Inbound::Closed { too_long: false }));
                    None
                }
            };
            if let Some(answer) = answered {
                self.answer = None;
                // Everything the agent sent before its answer was routed first.
                while let Ok(inbound) = self.receiver.try_recv() {
                    self.mapper.take(inbound);
                }
                match answer {
                    Ok(answer) => self.mapper.answered(answer),
                    Err(_) => self.mapper.take(Inbound::Closed { too_long: false }),
                }
            }
        }
    }
}

impl Drop for TurnStream {
    fn drop(&mut self) {
        self.connection.unroute(&self.session, self.route);
        // A stream let go of before its end still answers every request it left open.
        let left = self.mapper.abandon();
        if !left.is_empty() {
            let connection = self.connection.clone();
            tokio::spawn(async move {
                for rpc in left {
                    let _ = connection.respond(&rpc, cancelled()).await;
                }
            });
        }
    }
}
