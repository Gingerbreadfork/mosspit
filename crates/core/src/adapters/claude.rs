//! Adapter for the Claude Code the person installed, signed in through Claude Code itself.
//! Mosspit starts `claude -p` in the bot's folder and speaks JSON lines over its pipes, one
//! process for each conversation. Mosspit never sees or keeps a credential.

mod account;
mod launch;
mod process;
mod turn;

#[cfg(test)]
pub(crate) mod memory;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

pub use account::{ClaudeModel, ClaudeStatus};
pub use launch::{
    INTERVIEW_TOOLS, Launch, Launcher, NOT_FOUND, NoClaude, ProcessLauncher, SESSION_VARIABLES,
    arguments, find_claude, permission_mode,
};
pub use turn::SIGNED_OUT;

use self::account::{Limits, read_account, read_models, version_of};
use self::process::{Inbound, Listener, Process, Sent, Unfinished, deny, is_uuid, new_uuid};
use self::turn::{Asked, Costs, Mapper, REFUSED, STOPPED, TurnState, Turns, allow};
use super::http::lock;
use crate::adapters::codex::{check_effort, check_folder};
use crate::backend::{
    Answer, ApprovalSupport, Backend, BackendError, Capabilities, Probe, ReplaySupport,
    SessionSupport, StopOutcome, StopSupport, ToolSupport, Turn, TurnRequest, UsageSupport,
};
use crate::cost::Cost;
use crate::event::{Envelope, RequestOutcome};
use crate::ids::{RequestId, SessionId, TurnId};
use crate::log;

const NO_RUN: &str = "A bot on Claude Code needs a folder to work in.";
const BAD_MODEL: &str =
    "That model isn't one Claude Code offers. Choose another model for this bot.";
const BAD_EFFORT: &str =
    "That thinking effort isn't one this model offers in Claude Code. Choose another effort.";
const BAD_SESSION: &str = "Mosspit couldn't read this conversation's Claude Code session. Start a new conversation to carry on.";
// Only a trial isn't kept, and its button to begin again says "Start over".
const SESSION_GONE: &str = "Claude Code no longer has this conversation. Start over to try again.";
const NOT_KEPT: &str =
    "Claude Code can't use the changed settings in this conversation. Start over to try them.";
const ENDED_AT_START: &str = "Claude Code stopped as soon as it started. Check that it runs from a terminal, then try again.";
const BUSY: &str = "This conversation already has a turn under way.";

pub struct ClaudeConfig {
    pub launcher: Arc<dyn Launcher>,
    /// How long a control request may wait for its answer.
    pub call_timeout: Duration,
    /// How long a conversation's process is kept after its last turn.
    pub idle: Duration,
    /// How long a stopped turn has to end before its process is stopped.
    pub stop_wait: Duration,
    /// A folder of Mosspit's own, where Claude Code is started to read the account.
    pub folder: PathBuf,
    /// Told when the account, its plan or its usage changes.
    pub on_change: Arc<dyn Fn() + Send + Sync>,
}

pub struct ClaudeBackend {
    launcher: Arc<dyn Launcher>,
    call_timeout: Duration,
    idle: Duration,
    stop_wait: Duration,
    folder: PathBuf,
    capabilities: Capabilities,
    processes: Mutex<Processes>,
    account: Arc<Mutex<Account>>,
    turns: Arc<Mutex<Turns>>,
    costs: Costs,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

/// The processes a backend runs. Locked only to look one up or note a change, never while one
/// starts, is written to or ends.
#[derive(Default)]
struct Processes {
    /// Each conversation's running process, by its session id.
    kept: HashMap<String, Arc<Process>>,
    /// Every process started, until a later start finds it ended.
    started: Vec<Arc<Process>>,
    /// The sessions a turn is being started in.
    starting: HashSet<String>,
    /// How many times every process was stopped, so a start under way can tell.
    shutdowns: u64,
}

/// Holds a session's place while a turn starts in it, so no other turn starts there too.
struct Starting<'a> {
    processes: &'a Mutex<Processes>,
    session: String,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        lock(self.processes).starting.remove(&self.session);
    }
}

/// What is known of Claude Code and the account. Kept in memory only.
#[derive(Default)]
struct Account {
    found: Option<bool>,
    version: Option<String>,
    signed_in: Option<bool>,
    plan: Option<String>,
    subscription: bool,
    models: Vec<ClaudeModel>,
    limits: Limits,
    plan_word: Option<&'static str>,
    /// What was last logged, so a repeated check doesn't log again.
    logged: Option<(bool, Option<bool>, &'static str)>,
}

impl ClaudeBackend {
    pub fn new(config: ClaudeConfig) -> Self {
        Self {
            launcher: config.launcher,
            call_timeout: config.call_timeout,
            idle: config.idle,
            stop_wait: config.stop_wait,
            folder: config.folder,
            capabilities: Capabilities {
                tools: ToolSupport::OnThisComputer,
                approvals: ApprovalSupport::WhileAttached,
                stop: StopSupport::Endpoint,
                replay: ReplaySupport::None,
                sessions: SessionSupport::Server,
                usage: UsageSupport::Tokens,
            },
            processes: Mutex::new(Processes::default()),
            account: Arc::new(Mutex::new(Account::default())),
            turns: Arc::new(Mutex::new(Turns::default())),
            costs: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            on_change: config.on_change,
        }
    }

    /// Starts a process and reads its `initialize` answer. `shutdowns` is the count when the
    /// caller began: a process that comes up after a later shutdown is stopped again.
    async fn start(&self, launch: Launch, shutdowns: u64) -> Result<Arc<Process>, BackendError> {
        if !self.launcher.found() {
            lock(&self.account).found = Some(false);
            self.note();
            return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
        }
        let pipes = self.launcher.launch(&launch).await?;
        let watcher = Arc::new(Watcher {
            account: self.account.clone(),
            on_change: self.on_change.clone(),
        });
        let process = Process::start(pipes, launch, self.call_timeout, watcher);
        let unfinished = Unfinished::new(&process);
        tokio::spawn(reap(process.clone(), self.idle));
        let shut_down = {
            let mut processes = lock(&self.processes);
            processes.started.retain(|started| !started.is_closed());
            processes.started.push(process.clone());
            processes.shutdowns != shutdowns
        };
        if shut_down {
            process.stop().await;
            return Err(BackendError::Dropped);
        }
        let answer = match process.control(json!({ "subtype": "initialize" })).await {
            Ok(answer) => answer,
            Err(_) if process.is_closed() => {
                return Err(BackendError::InvalidRequest(ENDED_AT_START.to_owned()));
            }
            Err(error) => {
                process.stop().await;
                return Err(error);
            }
        };
        self.learn(&answer);
        unfinished.done();
        Ok(process)
    }

    /// Takes in what an `initialize` answer says, keeping no e-mail address or organisation.
    fn learn(&self, answer: &Value) {
        let facts = read_account(answer);
        let models = read_models(answer);
        {
            let mut account = lock(&self.account);
            account.found = Some(true);
            account.version = version_of(answer).or(account.version.take());
            account.signed_in = Some(facts.signed_in);
            account.plan = facts.plan;
            account.subscription = facts.subscription;
            account.plan_word = facts.plan_word;
            if !models.is_empty() {
                account.models = models;
            }
        }
        self.note();
        (self.on_change)();
    }

    /// Logs what was found of Claude Code and the account when it differs from what was
    /// logged: found or not, its version, signed in or not, and the plan as a fixed word.
    fn note(&self) {
        let mut account = lock(&self.account);
        let found = account.found != Some(false);
        let plan = match (account.signed_in, account.plan_word) {
            (Some(true), Some(word)) => word,
            (Some(true), None) => "per_token",
            _ => "none",
        };
        let now = (found, account.signed_in, plan);
        if account.logged == Some(now) {
            return;
        }
        account.logged = Some(now);
        let version = account.version.as_deref().and_then(log::Version::parse);
        let signed_in = account.signed_in.filter(|_| found);
        drop(account);
        log::claude_checked(
            found,
            version.as_ref(),
            signed_in,
            (plan != "none").then_some(plan),
        );
    }

    /// What Mosspit finds of Claude Code and the account now. Starts Claude Code in
    /// Mosspit's own folder to ask, unless a conversation's process already said that the
    /// person is signed in.
    pub async fn status(&self) -> Result<ClaudeStatus, BackendError> {
        if !self.launcher.found() {
            lock(&self.account).found = Some(false);
            self.note();
            return Ok(ClaudeStatus::default());
        }
        let (live, shutdowns) = {
            let processes = lock(&self.processes);
            let live = processes.kept.values().any(|process| !process.is_closed());
            (live, processes.shutdowns)
        };
        if !live || lock(&self.account).signed_in != Some(true) {
            std::fs::create_dir_all(&self.folder).map_err(|_| {
                BackendError::InvalidRequest(
                    "Mosspit couldn't make its folder for Claude Code.".to_owned(),
                )
            })?;
            let probe = self.start(Launch::probe(&self.folder), shutdowns).await?;
            probe.stop().await;
        }
        Ok(self.known())
    }

    /// What is known now, without starting anything.
    pub fn known(&self) -> ClaudeStatus {
        let account = lock(&self.account);
        let signed_in = account.signed_in == Some(true);
        ClaudeStatus {
            found: account.found != Some(false),
            version: account.version.clone(),
            signed_in,
            plan: account.plan.clone().filter(|_| signed_in),
            models: account.models.clone(),
            usage: if signed_in {
                account.limits.windows()
            } else {
                Vec::new()
            },
        }
    }

    /// What a finished turn cost: covered by the plan on a subscription, else what Claude
    /// Code reported for that turn.
    pub fn cost(&self, turn: &TurnId) -> Option<Cost> {
        lock(&self.costs)
            .iter()
            .rev()
            .find(|(id, _)| id == turn)
            .map(|(_, cost)| *cost)
    }

    /// Stops every process, those still starting too, as when Mosspit quits.
    pub async fn shutdown(&self) {
        let running = {
            let mut processes = lock(&self.processes);
            processes.shutdowns += 1;
            processes.kept.clear();
            std::mem::take(&mut processes.started)
        };
        for process in running {
            process.stop().await;
        }
    }

    /// Stops the process kept for a session when no turn runs in it, at once if it runs a
    /// message the last turn left. Claude Code keeps the session itself, so it can still be
    /// carried on later.
    pub async fn let_go(&self, session: &str) {
        let idle = {
            let mut processes = lock(&self.processes);
            let in_use = processes.starting.contains(session)
                || processes.kept.get(session).is_some_and(|kept| kept.busy());
            if in_use {
                None
            } else {
                processes.kept.remove(session)
            }
        };
        if let Some(process) = idle {
            if lock(&process.live).carried.is_empty() {
                process.stop().await;
            } else {
                process.kill().await;
            }
        }
    }

    /// The models Claude Code offers, asking it when none are known yet or the person isn't
    /// known to be signed in.
    async fn models(&self) -> Result<Vec<ClaudeModel>, BackendError> {
        let known = {
            let account = lock(&self.account);
            account.signed_in == Some(true) && !account.models.is_empty()
        };
        if !known {
            let status = self.status().await?;
            if !status.found {
                return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
            }
        }
        let account = lock(&self.account);
        if account.signed_in == Some(false) {
            return Err(BackendError::InvalidRequest(SIGNED_OUT.to_owned()));
        }
        Ok(account.models.clone())
    }

    /// Starts a turn. An interview reads only and refuses every request itself.
    pub async fn submit_with(
        &self,
        request: TurnRequest,
        interview: bool,
    ) -> Result<Turn, BackendError> {
        let invalid = |message: &str| BackendError::InvalidRequest(message.to_owned());
        let run = request.codex.clone().ok_or_else(|| invalid(NO_RUN))?;
        check_folder(&run.folder).map_err(invalid)?;
        let effort = match &run.effort {
            Some(effort) => check_effort(effort).map_err(|_| invalid(BAD_EFFORT))?,
            None => None,
        };
        let session = match &request.session {
            Some(session) if is_uuid(session.as_str()) => Some(session.as_str().to_owned()),
            Some(_) => return Err(invalid(BAD_SESSION)),
            None => None,
        };
        let shutdowns = lock(&self.processes).shutdowns;
        let models = self.models().await?;
        let model = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty());
        let entry = match model {
            Some(model) => Some(
                models
                    .iter()
                    .find(|known| known.id == model && plain_value(&known.id))
                    .ok_or_else(|| invalid(BAD_MODEL))?,
            ),
            None => models.iter().find(|known| known.id == "default"),
        };
        if let Some(effort) = &effort
            && !entry.is_some_and(|entry| entry.efforts.contains(effort))
        {
            return Err(invalid(BAD_EFFORT));
        }
        let instructions = request
            .instructions
            .clone()
            .filter(|text| !text.trim().is_empty());
        let mut wanted = Launch {
            folder: run.folder.clone(),
            access: run.access,
            model: model.filter(|model| *model != "default").map(str::to_owned),
            effort,
            instructions,
            resume: session.clone(),
            keep: run.keep,
            interview,
        };

        let (running, _starting) = match &session {
            Some(session) => {
                let mut processes = lock(&self.processes);
                if !processes.starting.insert(session.clone()) {
                    return Err(invalid(BUSY));
                }
                let running = processes.kept.get(session).cloned();
                let starting = Starting {
                    processes: &self.processes,
                    session: session.clone(),
                };
                (running, Some(starting))
            }
            None => (None, None),
        };
        let running = running.filter(|process| !process.is_closed());
        // A process already running a carried message keeps its effort for that turn, and a
        // changed effort waits for the turn after.
        if let Some(process) = &running
            && !lock(&process.live).carried.is_empty()
        {
            wanted.effort.clone_from(&process.launch.effort);
        }
        let process = match running {
            Some(process) if process.busy() => return Err(invalid(BUSY)),
            Some(process) if process.launch.needs_restart(&wanted) => {
                if !wanted.keep {
                    return Err(invalid(NOT_KEPT));
                }
                process.stop().await;
                self.start(wanted, shutdowns).await?
            }
            Some(process) => {
                self.adjust(&process, &wanted).await?;
                process
            }
            None if session.is_some() && !wanted.keep => return Err(invalid(SESSION_GONE)),
            None => self.start(wanted, shutdowns).await?,
        };

        // Given up or failed from here on, the message would run with no turn to follow it.
        let unfinished = Unfinished::new(&process);
        let carried = std::mem::take(&mut lock(&process.live).carried);
        let (sender, receiver) = mpsc::unbounded_channel();
        let (opening, route) = match carried_rest(&carried, &request) {
            // Claude Code already runs these, so the turn follows them instead of writing again.
            Some(None) => {
                let (route, _) = process.route(sender, true);
                (carried.into_iter().map(|sent| sent.uuid).collect(), route)
            }
            // Only what came after them is written, and the turn follows both.
            Some(Some(rest)) => {
                let uuid = new_uuid();
                let (route, _) = process.route(sender, true);
                if let Err(error) = process.send_user(&uuid, content_of(&rest, &request)).await {
                    process.unroute(route);
                    return Err(error);
                }
                let mut opening: Vec<String> = carried.into_iter().map(|sent| sent.uuid).collect();
                opening.push(uuid);
                (opening, route)
            }
            None => {
                let uuid = new_uuid();
                let (route, dropped) = process.route(sender, false);
                for id in dropped {
                    let _ = process.respond(&id, deny(process::NOBODY)).await;
                }
                if let Err(error) = process.send_user(&uuid, content(&request)).await {
                    process.unroute(route);
                    return Err(error);
                }
                (vec![uuid], route)
            }
        };
        let session = match self.session_of(&process).await {
            Ok(session) => session,
            Err(error) => {
                process.unroute(route);
                return Err(error);
            }
        };
        lock(&self.processes)
            .kept
            .insert(session.clone(), process.clone());

        let id = TurnId::new(opening[0].clone());
        lock(&self.turns).states.insert(
            id.clone(),
            TurnState::new(process.clone(), opening, interview),
        );
        let subscription = lock(&self.account).subscription;
        unfinished.done();
        let stream = TurnStream {
            receiver,
            mapper: Mapper::new(
                id.clone(),
                self.turns.clone(),
                run.folder.clone(),
                subscription,
                self.costs.clone(),
            ),
            process,
            route,
            released: false,
            account: self.account.clone(),
            on_change: self.on_change.clone(),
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

    /// Sends a running process the bot's mode and model when they changed.
    async fn adjust(&self, process: &Process, wanted: &Launch) -> Result<(), BackendError> {
        let (access, model) = {
            let live = lock(&process.live);
            (live.access, live.model.clone())
        };
        if access != wanted.access {
            let mode = permission_mode(wanted.access);
            process
                .control(json!({ "subtype": "set_permission_mode", "mode": mode }))
                .await?;
            lock(&process.live).access = wanted.access;
        }
        if model != wanted.model
            && let Some(model) = &wanted.model
        {
            process
                .control(json!({ "subtype": "set_model", "model": model }))
                .await?;
            lock(&process.live).model = Some(model.clone());
        }
        Ok(())
    }

    /// The process's session id, which Claude Code says with its first lines.
    async fn session_of(&self, process: &Process) -> Result<String, BackendError> {
        let started = tokio::time::Instant::now();
        loop {
            if let Some(session) = process.session() {
                return Ok(session);
            }
            if process.is_closed() {
                return Err(BackendError::InvalidRequest(turn::DIED.to_owned()));
            }
            if started.elapsed() > self.call_timeout {
                return Err(BackendError::TimedOut);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Ends the process that runs what `turn` left queued, unless a newer turn follows it.
    async fn end_carried(&self, turn: &TurnId) {
        let carrying = lock(&self.processes)
            .kept
            .values()
            .find(|process| {
                let live = lock(&process.live);
                live.carried_from.as_ref() == Some(turn) && !live.carried.is_empty()
            })
            .cloned();
        if let Some(process) = carrying {
            process.kill().await;
        }
    }

    fn process_of(&self, turn: &TurnId) -> Result<Arc<Process>, BackendError> {
        lock(&self.turns)
            .states
            .get(turn)
            .map(|state| state.process.clone())
            .filter(|process| !process.is_closed())
            .ok_or(BackendError::UnknownTurn)
    }
}

/// A value that can follow a flag without being read as one.
fn plain_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && !value.starts_with('-')
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// How a turn's text stands to the messages Claude Code carried over and runs by itself.
/// `Some(None)` when the turn is exactly those, `Some(Some(rest))` when it starts with them and
/// goes on, and `None` when it doesn't start with them. The engine joins the messages of one
/// turn with a blank line between them, so they are compared joined the same way.
fn carried_rest(carried: &[Sent], request: &TurnRequest) -> Option<Option<String>> {
    if carried.is_empty() {
        return None;
    }
    let joined = carried
        .iter()
        .map(|sent| sent.text.trim())
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = request.text.trim();
    if text == joined {
        return Some((!request.images.is_empty()).then(String::new));
    }
    let rest = text.strip_prefix(&joined)?.strip_prefix("\n\n")?;
    Some(Some(rest.trim().to_owned()))
}

/// The message's content: its text and its images.
fn content(request: &TurnRequest) -> Value {
    content_of(&request.text, request)
}

/// A message's content: `text` and the request's images.
fn content_of(text: &str, request: &TurnRequest) -> Value {
    let mut parts = Vec::new();
    if !text.is_empty() || request.images.is_empty() {
        parts.push(json!({ "type": "text", "text": text }));
    }
    for image in &request.images {
        parts.push(json!({ "type": "image", "source": {
            "type": "base64",
            "media_type": image.media_type,
            "data": crate::attachment::base64(&image.bytes),
        } }));
    }
    Value::Array(parts)
}

/// Stops a process once it has had no turn for `idle`.
async fn reap(process: Arc<Process>, idle: Duration) {
    let tick = (idle / 4).max(Duration::from_millis(10));
    loop {
        tokio::time::sleep(tick).await;
        if process.is_closed() {
            return;
        }
        if process.busy() {
            continue;
        }
        if lock(&process.live).last_used.elapsed() >= idle {
            process.stop().await;
            return;
        }
    }
}

#[async_trait]
impl Backend for ClaudeBackend {
    fn reports_reads(&self) -> bool {
        true
    }

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    async fn probe(&self) -> Result<Probe, BackendError> {
        let status = self.status().await?;
        if !status.found {
            return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
        }
        if !status.signed_in {
            return Err(BackendError::InvalidRequest(SIGNED_OUT.to_owned()));
        }
        Ok(Probe {
            models: status.models.into_iter().map(|model| model.id).collect(),
            version: status.version,
        })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        self.submit_with(request, false).await
    }

    /// Refuses what the turn still waits on the person for, then interrupts it. A turn that
    /// hasn't ended a moment later has its process stopped.
    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        let process = match self.process_of(turn) {
            Ok(process) => process,
            Err(error) => {
                self.end_carried(turn).await;
                return Err(error);
            }
        };
        let waiting: Vec<String> = {
            let mut turns = lock(&self.turns);
            let Some(state) = turns.states.get_mut(turn) else {
                return Err(BackendError::UnknownTurn);
            };
            state.stopping = true;
            let mut waiting: Vec<String> = Vec::new();
            for request in &mut state.requests {
                if request.answered.is_some() {
                    continue;
                }
                request.answered = Some(RequestOutcome::Withdrawn);
                if !waiting.contains(&request.control) {
                    waiting.push(request.control.clone());
                }
            }
            waiting
        };
        // The timer starts first, since a process that no longer reads holds up what follows.
        let turns = self.turns.clone();
        let stopping = turn.clone();
        let wait = self.stop_wait;
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let still = lock(&turns)
                .states
                .get(&stopping)
                .map(|state| state.process.clone());
            if let Some(process) = still {
                process.kill().await;
            }
        });
        for control in waiting {
            let _ = process.respond(&control, deny(STOPPED)).await;
            let _ = process.deliver(Inbound::Answered { id: control });
        }
        match process.control(json!({ "subtype": "interrupt" })).await {
            Ok(_) | Err(BackendError::TimedOut) => Ok(StopOutcome::Requested),
            Err(_) if process.is_closed() => Err(BackendError::UnknownTurn),
            Err(error) => Err(error),
        }
    }

    async fn answer(
        &self,
        turn: &TurnId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), BackendError> {
        let refused = |text: &str| Err(BackendError::InvalidRequest(text.to_owned()));
        let (process, control, response) = {
            let mut turns = lock(&self.turns);
            let state = turns
                .states
                .get_mut(turn)
                .ok_or(BackendError::UnknownTurn)?;
            let process = state.process.clone();
            let Some(open) = state
                .requests
                .iter_mut()
                .find(|open| open.id == *request && open.answered.is_none())
            else {
                return refused("That request is no longer open.");
            };
            let control = open.control.clone();
            let response = match (&open.asked, answer) {
                (Asked::Approval { input, .. }, Answer::AllowOnce) => {
                    let response = allow(input, &[]);
                    open.answered = Some(RequestOutcome::Allowed);
                    Some(response)
                }
                (Asked::Approval { input, session }, Answer::Text { value })
                    if value == "session" && !session.is_empty() =>
                {
                    let response = allow(input, session);
                    open.answered = Some(RequestOutcome::Allowed);
                    Some(response)
                }
                (Asked::Approval { .. }, Answer::Deny) => {
                    open.answered = Some(RequestOutcome::Denied);
                    Some(deny(REFUSED))
                }
                (Asked::Approval { .. }, Answer::AllowAlways) => {
                    return refused(
                        "Mosspit doesn't always allow a tool on Claude Code. Allow it once or for this session.",
                    );
                }
                (Asked::Approval { .. }, Answer::Text { .. }) => {
                    return refused("That answer isn't one of the request's choices.");
                }
                (
                    Asked::Question {
                        question,
                        count,
                        input,
                    },
                    answer @ (Answer::Text { .. } | Answer::Deny),
                ) => {
                    let (question, count, input) = (question.clone(), *count, input.clone());
                    let given = match answer {
                        Answer::Text { value } => {
                            open.answered = Some(RequestOutcome::Answered);
                            Some(value)
                        }
                        _ => {
                            open.answered = Some(RequestOutcome::Denied);
                            None
                        }
                    };
                    let settled = state
                        .requests
                        .iter()
                        .filter(|other| other.control == control && other.answered.is_some())
                        .count();
                    let gathered = state.answers.entry(control.clone()).or_default();
                    if let Some(value) = given {
                        gathered.insert(question, Value::String(value));
                    }
                    (settled >= count).then(|| question_answer(&input, gathered))
                }
                (Asked::Question { .. }, _) => {
                    return refused("A question takes a written answer.");
                }
            };
            (process, control, response)
        };
        let Some(response) = response else {
            let _ = process.deliver(Inbound::QuestionAnswered {
                id: request.clone(),
            });
            return Ok(());
        };
        if let Err(error) = process.respond(&control, response).await {
            // The questions answered before this one are closed, so they keep their answers.
            let mut turns = lock(&self.turns);
            if let Some(state) = turns.states.get_mut(turn)
                && let Some(open) = state.requests.iter_mut().find(|open| open.id == *request)
            {
                open.answered = None;
                if let Asked::Question { question, .. } = &open.asked
                    && let Some(gathered) = state.answers.get_mut(&control)
                {
                    gathered.remove(question);
                }
            }
            return Err(error);
        }
        let _ = process.deliver(Inbound::Answered { id: control });
        Ok(())
    }

    async fn can_steer(&self) -> bool {
        true
    }

    async fn steer(&self, turn: &TurnId, text: &str) -> Result<(), BackendError> {
        let process = self.process_of(turn)?;
        let uuid = new_uuid();
        // Noted first, since the turn can show the message before the write returns.
        if let Some(state) = lock(&self.turns).states.get_mut(turn) {
            state.steered.push(Sent {
                uuid: uuid.clone(),
                text: text.to_owned(),
            });
        }
        let sent = process
            .send_user(&uuid, json!([{ "type": "text", "text": text }]))
            .await;
        if sent.is_err()
            && let Some(state) = lock(&self.turns).states.get_mut(turn)
        {
            state.steered.retain(|sent| sent.uuid != uuid);
        }
        sent
    }
}

/// The answer to an `AskUserQuestion` call: its questions with the person's answers, or a
/// refusal when every question went unanswered.
fn question_answer(input: &Value, gathered: &Map<String, Value>) -> Value {
    if gathered.is_empty() {
        return deny("The person chose not to answer.");
    }
    let mut updated = input.clone();
    if let Some(fields) = updated.as_object_mut() {
        fields.insert("answers".into(), Value::Object(gathered.clone()));
    }
    allow(&updated, &[])
}

/// Keeps the usage windows up to date from what Claude Code says on its own.
struct Watcher {
    account: Arc<Mutex<Account>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl Listener for Watcher {
    fn rate_limits(&self, event: &Value) {
        lock(&self.account).limits.merge(event);
        (self.on_change)();
    }
}

/// The state behind one turn's event stream.
struct TurnStream {
    receiver: mpsc::UnboundedReceiver<Inbound>,
    mapper: Mapper,
    process: Arc<Process>,
    route: u64,
    /// Whether the ended turn has let go of the process.
    released: bool,
    account: Arc<Mutex<Account>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl TurnStream {
    async fn next_item(&mut self) -> Option<Result<Envelope, BackendError>> {
        loop {
            while let Some((control, message)) = self.mapper.writes.pop_front() {
                if control.is_empty() {
                    let _ = self.process.control_unanswered(message).await;
                } else {
                    let _ = self.process.respond(&control, message).await;
                }
            }
            let signed_out = std::mem::take(&mut self.mapper.signed_out);
            if signed_out {
                lock(&self.account).signed_in = Some(false);
                (self.on_change)();
            }
            if self.mapper.done && !self.released {
                self.released = true;
                if self.mapper.leftover {
                    self.process.kill().await;
                } else if signed_out && self.process.launch.keep {
                    // It may never notice a new sign-in, and a new process can carry on.
                    self.process.stop().await;
                }
                for id in self.process.release(self.route, &mut self.receiver) {
                    let _ = self.process.respond(&id, deny(process::NOBODY)).await;
                }
            }
            if let Some(item) = self.mapper.out.pop_front() {
                return Some(item);
            }
            if self.mapper.done {
                return None;
            }
            let inbound = self
                .receiver
                .recv()
                .await
                .unwrap_or(Inbound::Closed { too_long: false });
            self.mapper.take(inbound);
        }
    }
}

impl Drop for TurnStream {
    fn drop(&mut self) {
        self.process.unroute(self.route);
    }
}
