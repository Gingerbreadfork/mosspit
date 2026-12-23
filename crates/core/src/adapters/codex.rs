//! Adapter for OpenAI's Codex tool, whose app server reaches the person's ChatGPT
//! subscription. Mosspit starts `codex app-server` and speaks its JSON-RPC protocol over the
//! process's pipes. Codex runs the agent's commands on this computer, inside its own sandbox.

mod account;
mod rpc;
mod settings;
mod transport;
mod turn;

#[cfg(any(test, feature = "testkit"))]
pub mod memory;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use account::{CodexModel, CodexStatus, UsageWindow};
pub use settings::{Access, CodexRun, CodexSettings, check_effort, check_folder};
pub use transport::{
    ARGUMENTS, Launcher, NO_CODEX, Pipes, ProcessLauncher, codex_candidates, codex_launcher,
    find_codex,
};

use self::account::{Limits, plan_word, read_account, read_models, version_of};
use self::rpc::{CallError, Connection, Inbound, Listener, protocol, refusal};
pub use self::transport::NOT_FOUND;
use self::turn::{Asked, Mapper, TurnState, Turns, rpc_key};
use super::http::lock;
use crate::backend::{
    Answer, ApprovalSupport, Backend, BackendError, Capabilities, Probe, ReplaySupport,
    SessionSupport, StopOutcome, StopSupport, ToolSupport, Turn, TurnRequest, UsageSupport,
};
use crate::event::{Envelope, RequestOutcome};
use crate::ids::{RequestId, SessionId, TurnId};
use crate::log;

pub const SIGNED_OUT: &str =
    "Codex isn't signed in to ChatGPT. Sign in from the backend's settings in Backends.";
const NO_RUN: &str = "A bot on Codex needs a folder to work in.";
const THREAD_GONE: &str =
    "Codex no longer has this conversation. Start a new conversation to carry on.";
/// What goes ahead of instructions given to a thread that has begun. They may be the same as
/// before, so it doesn't say they changed.
const CURRENT_INSTRUCTIONS: &str =
    "These are your current instructions. They replace any earlier ones:";
const NO_INSTRUCTIONS: &str = "You have no instructions now. Any earlier ones no longer apply.";
/// The most pages of models read.
const MODEL_PAGES: usize = 20;

pub struct CodexConfig {
    pub launcher: Arc<dyn Launcher>,
    /// How long a call may wait for its answer.
    pub call_timeout: Duration,
    /// Told when the account, its plan or its usage changes, or a sign-in ends.
    pub on_change: Arc<dyn Fn() + Send + Sync>,
}

pub struct CodexBackend {
    launcher: Arc<dyn Launcher>,
    call_timeout: Duration,
    capabilities: Capabilities,
    connection: tokio::sync::Mutex<Option<Arc<Connection>>>,
    /// Set once Codex is stopped for good, which also ends a start still under way.
    ended: CancellationToken,
    account: Arc<Mutex<Account>>,
    turns: Arc<Mutex<Turns>>,
    /// The threads loaded into the app server, by their ids.
    threads: Mutex<HashMap<String, ThreadState>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

/// What is known of the account. Kept in memory only.
#[derive(Default)]
struct Account {
    version: Option<String>,
    signed_in: Option<bool>,
    plan: Option<String>,
    limits: Limits,
    /// The sign-in waiting on the browser.
    login: Option<String>,
    /// What was last logged, so a repeated check doesn't log again.
    logged: Option<(bool, Option<bool>, &'static str)>,
}

/// A model and a thinking effort, each `None` when it is Codex's to choose or isn't known.
#[derive(Clone, Default, PartialEq, Eq)]
struct Choice {
    model: Option<String>,
    effort: Option<String>,
}

/// What a thread was last told and put on in this app server.
#[derive(Clone, Default)]
struct ThreadState {
    /// Its instructions, empty for none. `None` while they aren't known.
    told: Option<String>,
    /// What it was put on, or was on when it was loaded.
    on: Choice,
    /// What the bot itself chose then. `None` while that isn't known.
    chosen: Option<Choice>,
}

impl ThreadState {
    /// Whether the thread may still be on a model, and on an effort, the bot doesn't choose.
    fn left_on(&self, chosen: &Choice) -> (bool, bool) {
        let before = self.chosen.as_ref();
        let model = chosen.model.is_none()
            && self.on.model.is_some()
            && before.is_none_or(|before| before.model.is_some());
        // A default effort can be the model's own, so it is looked up again with the model.
        let effort = chosen.effort.is_none() && self.on.effort.is_some() && before != Some(chosen);
        (model, effort)
    }
}

impl CodexBackend {
    pub fn new(config: CodexConfig) -> Self {
        Self {
            launcher: config.launcher,
            call_timeout: config.call_timeout,
            capabilities: Capabilities {
                tools: ToolSupport::OnThisComputer,
                approvals: ApprovalSupport::WhileAttached,
                stop: StopSupport::Endpoint,
                replay: ReplaySupport::None,
                sessions: SessionSupport::Server,
                usage: UsageSupport::Tokens,
            },
            connection: tokio::sync::Mutex::new(None),
            ended: CancellationToken::new(),
            account: Arc::new(Mutex::new(Account::default())),
            turns: Arc::new(Mutex::new(Turns::default())),
            threads: Mutex::new(HashMap::new()),
            on_change: config.on_change,
        }
    }

    /// The running app server, started when there is none.
    async fn connection(&self) -> Result<Arc<Connection>, BackendError> {
        let mut held = self.connection.lock().await;
        if let Some(connection) = held.as_ref().filter(|c| !c.is_closed()) {
            return Ok(connection.clone());
        }
        if !self.launcher.found() {
            self.note(false, None, None);
            return Err(BackendError::InvalidRequest(NOT_FOUND.to_owned()));
        }
        if self.ended.is_cancelled() {
            return Err(BackendError::Dropped);
        }
        let pipes = self.launcher.launch().await?;
        let watcher = Arc::new(Watcher {
            account: self.account.clone(),
            on_change: self.on_change.clone(),
        });
        let connection = Connection::start(pipes, self.call_timeout, watcher, protocol());
        let info = json!({
            "clientInfo": {
                "name": "mosspit",
                "title": "Mosspit",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        let starting = async {
            let started = connection.call("initialize", info).await?;
            connection.notify("initialized", None).await?;
            Ok(started)
        };
        let started = self.ended.run_until_cancelled(starting).await;
        let started = match started.unwrap_or(Err(BackendError::Dropped)) {
            Ok(started) => started,
            Err(error) => {
                connection.stop().await;
                return Err(error);
            }
        };
        let version = started
            .get("userAgent")
            .and_then(Value::as_str)
            .and_then(version_of);
        log::codex_server(
            log::CodexServer::Started,
            version.as_deref().and_then(log::Version::parse).as_ref(),
        );
        lock(&self.account).version = version;
        *held = Some(connection.clone());
        Ok(connection)
    }

    /// Logs what was found of Codex and its account when it differs from what was logged.
    fn note(&self, found: bool, signed_in: Option<bool>, plan: Option<&'static str>) {
        let mut account = lock(&self.account);
        let now = (found, signed_in, plan.unwrap_or("none"));
        if account.logged == Some(now) {
            return;
        }
        account.logged = Some(now);
        let version = account.version.as_deref().and_then(log::Version::parse);
        drop(account);
        log::codex_checked(found, version.as_ref(), signed_in, plan);
    }

    /// What Mosspit finds of Codex and the account now. Starts the app server when Codex is
    /// there, and reads the usage windows when signed in.
    pub async fn status(&self) -> Result<CodexStatus, BackendError> {
        if !self.launcher.found() {
            self.note(false, None, None);
            return Ok(CodexStatus::default());
        }
        let connection = self.connection().await?;
        let answer = connection
            .call("account/read", json!({ "refreshToken": false }))
            .await?;
        let (signed_in, plan) = read_account(&answer);
        let plan_type = answer
            .pointer("/account/planType")
            .and_then(Value::as_str)
            .map(plan_word);
        if signed_in
            && let Ok(limits) = connection.call("account/rateLimits/read", json!({})).await
            && let Some(snapshot) = limits.get("rateLimits")
        {
            lock(&self.account).limits.merge(snapshot);
        }
        {
            let mut account = lock(&self.account);
            account.signed_in = Some(signed_in);
            account.plan = plan;
            if signed_in {
                account.login = None;
            }
        }
        self.note(true, Some(signed_in), plan_type.filter(|_| signed_in));
        Ok(self.known())
    }

    /// What is known now, without asking the app server.
    pub fn known(&self) -> CodexStatus {
        let account = lock(&self.account);
        let signed_in = account.signed_in == Some(true);
        CodexStatus {
            found: account.logged.is_none_or(|(found, ..)| found),
            version: account.version.clone(),
            signed_in,
            plan: account.plan.clone().filter(|_| signed_in),
            signing_in: account.login.is_some(),
            usage: if signed_in {
                account.limits.windows()
            } else {
                Vec::new()
            },
        }
    }

    /// Starts signing in with ChatGPT and returns the page to open in the browser.
    pub async fn sign_in(&self) -> Result<String, BackendError> {
        let connection = self.connection().await?;
        let answer = connection
            .call("account/login/start", json!({ "type": "chatgpt" }))
            .await?;
        let url = answer
            .get("authUrl")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let login = answer
            .get("loginId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !url.starts_with("https://") || login.is_empty() {
            return Err(BackendError::Protocol(
                "the sign-in has no page to open".to_owned(),
            ));
        }
        lock(&self.account).login = Some(login.to_owned());
        Ok(url.to_owned())
    }

    /// Gives up on the sign-in that waits on the browser.
    pub async fn cancel_sign_in(&self) -> Result<(), BackendError> {
        let Some(login) = lock(&self.account).login.take() else {
            return Ok(());
        };
        let connection = self.connection().await?;
        // The sign-in is forgotten here either way, so a refusal changes nothing.
        let _ = connection
            .call("account/login/cancel", json!({ "loginId": login }))
            .await;
        (self.on_change)();
        Ok(())
    }

    /// The models the subscription offers, the default first.
    pub async fn models(&self) -> Result<Vec<CodexModel>, BackendError> {
        let connection = self.connection().await?;
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MODEL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let page = connection.call("model/list", params).await?;
            found.extend(read_models(&page));
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|cursor| !cursor.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        found.sort_by_key(|(default, _)| !*default);
        Ok(found.into_iter().map(|(_, model)| model).collect())
    }

    /// Stops the app server for good, as when Mosspit quits, even while it is starting.
    pub async fn shutdown(&self) {
        self.ended.cancel();
        if let Some(connection) = self.connection.lock().await.take() {
            connection.stop().await;
        }
    }

    fn thread_state<R>(&self, thread: &str, f: impl FnOnce(&mut ThreadState) -> R) -> R {
        f(lock(&self.threads).entry(thread.to_owned()).or_default())
    }

    /// The thread a turn goes to: the conversation's own, loaded into this app server when
    /// it isn't yet, or a new one.
    async fn thread(
        &self,
        connection: &Connection,
        request: &TurnRequest,
        run: &CodexRun,
    ) -> Result<String, BackendError> {
        let mut params = Map::new();
        params.insert("cwd".into(), json!(run.folder));
        params.insert("sandbox".into(), json!(run.access.sandbox_mode()));
        params.insert("approvalPolicy".into(), json!(run.access.approval_policy()));
        if let Some(instructions) = &request.instructions {
            params.insert("developerInstructions".into(), json!(instructions));
        }
        if let Some(model) = &request.model {
            params.insert("model".into(), json!(model));
        }
        match &request.session {
            Some(thread) if connection.is_loaded(thread.as_str()) => Ok(thread.as_str().to_owned()),
            Some(thread) => {
                params.insert("threadId".into(), json!(thread));
                params.insert("excludeTurns".into(), json!(true));
                match connection
                    .call("thread/resume", Value::Object(params))
                    .await
                {
                    Ok(answer) => {
                        let on = Choice {
                            model: named(&answer, "/model"),
                            effort: named(&answer, "/reasoningEffort"),
                        };
                        self.thread_state(thread.as_str(), |state| {
                            *state = ThreadState {
                                on,
                                ..ThreadState::default()
                            };
                        });
                    }
                    Err(CallError::Refused(_)) => {
                        return Err(BackendError::InvalidRequest(THREAD_GONE.to_owned()));
                    }
                    Err(CallError::Failed(error)) => return Err(error),
                }
                connection.mark_loaded(thread.as_str());
                Ok(thread.as_str().to_owned())
            }
            None => {
                params.insert("ephemeral".into(), json!(!run.keep));
                let answer = connection
                    .call("thread/start", Value::Object(params))
                    .await?;
                let thread = named(&answer, "/thread/id")
                    .ok_or_else(|| BackendError::Protocol("the new thread has no id".to_owned()))?;
                let on = Choice {
                    model: request.model.clone(),
                    effort: None,
                };
                self.thread_state(&thread, |state| {
                    *state = ThreadState {
                        told: Some(request.instructions.clone().unwrap_or_default()),
                        on: on.clone(),
                        chosen: Some(on),
                    };
                });
                connection.mark_loaded(&thread);
                Ok(thread)
            }
        }
    }

    /// Gives a thread the bot's instructions unless it is known to have them. Codex takes no
    /// new ones on `thread/resume` once a thread has history, so they go in as a message.
    async fn tell(
        &self,
        connection: &Connection,
        thread: &str,
        instructions: &str,
    ) -> Result<(), BackendError> {
        if self.thread_state(thread, |state| state.told.as_deref() == Some(instructions)) {
            return Ok(());
        }
        let text = if instructions.is_empty() {
            NO_INSTRUCTIONS.to_owned()
        } else {
            format!("{CURRENT_INSTRUCTIONS}\n\n{instructions}")
        };
        let params = json!({
            "threadId": thread,
            "items": [{
                "type": "message",
                "role": "developer",
                "content": [{ "type": "input_text", "text": text }],
            }],
        });
        match connection.call("thread/inject_items", params).await {
            Ok(_) => {
                self.thread_state(thread, |state| state.told = Some(instructions.to_owned()));
                Ok(())
            }
            // An older Codex may not know the call. The next turn tries again.
            Err(CallError::Refused(_)) => Ok(()),
            Err(CallError::Failed(error)) => Err(error),
        }
    }

    /// The model and effort to send with a turn: the bot's own, and Codex's default for one it
    /// no longer chooses, since Codex keeps what it was last sent. False when Codex wouldn't
    /// say what the default is.
    async fn to_send(
        &self,
        connection: &Connection,
        thread: &str,
        folder: &Path,
        chosen: &Choice,
    ) -> Result<(Choice, bool), BackendError> {
        let mut send = chosen.clone();
        let state = self.thread_state(thread, |state| state.clone());
        let (model, effort) = state.left_on(chosen);
        if !model && !effort {
            return Ok((send, true));
        }
        let Some(default) = self.defaults(connection, folder, chosen, effort).await? else {
            return Ok((send, false));
        };
        if model && default.model != state.on.model {
            send.model = default.model;
        }
        if effort && default.effort != state.on.effort {
            send.effort = default.effort;
        }
        Ok((send, true))
    }

    /// What Codex runs a new thread on when the bot leaves its model or effort open: the
    /// person's own Codex configuration, then the list of models. `None` when Codex won't say.
    async fn defaults(
        &self,
        connection: &Connection,
        folder: &Path,
        chosen: &Choice,
        effort: bool,
    ) -> Result<Option<Choice>, BackendError> {
        let config = match connection
            .call("config/read", json!({ "cwd": folder }))
            .await
        {
            Ok(config) => config,
            Err(CallError::Refused(_)) => return Ok(None),
            Err(CallError::Failed(error)) => return Err(error),
        };
        let mut default = Choice {
            model: chosen
                .model
                .clone()
                .or_else(|| named(&config, "/config/model")),
            effort: named(&config, "/config/model_reasoning_effort"),
        };
        if default.model.is_none() || (effort && default.effort.is_none()) {
            let models = match self.models().await {
                Ok(models) => models,
                Err(BackendError::InvalidRequest(_)) => return Ok(None),
                Err(error) => return Err(error),
            };
            let used = match &default.model {
                Some(model) => models.iter().find(|known| known.id == *model),
                None => models.first(),
            };
            if let Some(used) = used {
                default.model = Some(used.id.clone());
                default.effort = default.effort.or_else(|| used.default_effort.clone());
            }
        }
        Ok(Some(default))
    }

    /// The thread a turn runs in and the app server that holds it.
    async fn turn_place(&self, turn: &TurnId) -> Result<(String, Arc<Connection>), BackendError> {
        let thread = lock(&self.turns)
            .states
            .get(turn)
            .map(|state| state.thread.clone())
            .ok_or(BackendError::UnknownTurn)?;
        let connection = self
            .connection
            .lock()
            .await
            .clone()
            .filter(|connection| !connection.is_closed())
            .ok_or(BackendError::UnknownTurn)?;
        Ok((thread, connection))
    }
}

/// The text at `pointer` in an answer, unless it is empty.
fn named(answer: &Value, pointer: &str) -> Option<String> {
    answer
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// The turn's input: its text and its images.
fn input(request: &TurnRequest) -> Value {
    let mut input = Vec::new();
    if !request.text.is_empty() || request.images.is_empty() {
        input.push(json!({ "type": "text", "text": request.text }));
    }
    for image in &request.images {
        input.push(json!({ "type": "image", "url": image.data_url() }));
    }
    Value::Array(input)
}

#[async_trait]
impl Backend for CodexBackend {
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
        let models = self
            .models()
            .await?
            .into_iter()
            .map(|model| model.id)
            .collect();
        Ok(Probe {
            models,
            version: status.version,
        })
    }

    async fn submit(&self, request: TurnRequest) -> Result<Turn, BackendError> {
        let run = request
            .codex
            .clone()
            .ok_or_else(|| BackendError::InvalidRequest(NO_RUN.to_owned()))?;
        check_folder(&run.folder)
            .map_err(|message| BackendError::InvalidRequest(message.to_owned()))?;
        let effort = match &run.effort {
            Some(effort) => check_effort(effort)
                .map_err(|message| BackendError::InvalidRequest(message.to_owned()))?,
            None => None,
        };
        let connection = self.connection().await?;
        let thread = self.thread(&connection, &request, &run).await?;
        let instructions = request.instructions.as_deref().unwrap_or_default();
        self.tell(&connection, &thread, instructions).await?;
        let chosen = Choice {
            model: request.model.clone(),
            effort,
        };
        let (send, settled) = self
            .to_send(&connection, &thread, &run.folder, &chosen)
            .await?;

        // Listening starts before the turn does, since its first messages can come first.
        let (sender, receiver) = mpsc::unbounded_channel();
        let route = connection.route(&thread, sender);
        let mut params = Map::new();
        params.insert("threadId".into(), json!(thread));
        params.insert("input".into(), input(&request));
        params.insert("cwd".into(), json!(run.folder));
        params.insert("approvalPolicy".into(), json!(run.access.approval_policy()));
        params.insert("sandboxPolicy".into(), run.access.sandbox_policy());
        params.insert("summary".into(), json!("auto"));
        if let Some(model) = &send.model {
            params.insert("model".into(), json!(model));
        }
        if let Some(effort) = &send.effort {
            params.insert("effort".into(), json!(effort));
        }
        let started = match connection.call("turn/start", Value::Object(params)).await {
            Ok(started) => started,
            Err(error) => {
                connection.unroute(&thread, route);
                return Err(error.into());
            }
        };
        self.thread_state(&thread, |state| {
            state.on.model = send.model.or(state.on.model.take());
            state.on.effort = send.effort.or(state.on.effort.take());
            if settled {
                state.chosen = Some(chosen);
            }
        });
        let Some(id) = named(&started, "/turn/id") else {
            connection.unroute(&thread, route);
            return Err(BackendError::Protocol("the new turn has no id".to_owned()));
        };
        let id = TurnId::new(id);
        lock(&self.turns)
            .states
            .insert(id.clone(), TurnState::new(&thread));
        let stream = TurnStream {
            receiver,
            mapper: Mapper::new(id.clone(), self.turns.clone(), run.folder.clone()),
            connection,
            thread: thread.clone(),
            route,
        };
        let events = futures_util::stream::unfold(stream, |mut stream| async move {
            let item = stream.next_item().await?;
            Some((item, stream))
        });
        Ok(Turn {
            id,
            session: Some(SessionId::new(thread)),
            events: Box::pin(events),
        })
    }

    /// Cancels what the turn still waits on the person for, then interrupts it.
    async fn stop(&self, turn: &TurnId) -> Result<StopOutcome, BackendError> {
        let (thread, connection) = self.turn_place(turn).await?;
        let waiting: Vec<(Value, &'static str)> = {
            let mut turns = lock(&self.turns);
            let Some(state) = turns.states.get_mut(turn) else {
                return Err(BackendError::UnknownTurn);
            };
            let mut waiting: Vec<(Value, &'static str)> = Vec::new();
            for request in &mut state.requests {
                if request.answered.is_some() {
                    continue;
                }
                request.answered = Some(RequestOutcome::Withdrawn);
                let method = match request.asked {
                    Asked::Approval { .. } => "item/commandExecution/requestApproval",
                    Asked::Question { .. } => "item/tool/requestUserInput",
                };
                if !waiting.iter().any(|(rpc, _)| *rpc == request.rpc) {
                    waiting.push((request.rpc.clone(), method));
                }
            }
            waiting
        };
        for (rpc, method) in waiting {
            if let Some(result) = refusal(method) {
                let _ = connection.respond(&rpc, result).await;
            }
        }
        let params = json!({ "threadId": thread, "turnId": turn });
        match connection.call("turn/interrupt", params).await {
            Ok(_) => Ok(StopOutcome::Requested),
            Err(CallError::Refused(_)) => Err(BackendError::UnknownTurn),
            Err(CallError::Failed(error)) => Err(error),
        }
    }

    async fn answer(
        &self,
        turn: &TurnId,
        request: &RequestId,
        answer: Answer,
    ) -> Result<(), BackendError> {
        let (thread, connection) = self.turn_place(turn).await?;
        let refused = |text: &str| Err(BackendError::InvalidRequest(text.to_owned()));
        let (rpc, result, question) = {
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
            let rpc = open.rpc.clone();
            let question = matches!(open.asked, Asked::Question { .. });
            let (rpc, result) = match (&open.asked, answer) {
                (Asked::Approval { .. }, Answer::AllowOnce) => {
                    open.answered = Some(RequestOutcome::Allowed);
                    (rpc, Some(json!({ "decision": "accept" })))
                }
                (Asked::Approval { .. }, Answer::Text { value })
                    if value == "session" && open.choices.iter().any(|c| c == "session") =>
                {
                    open.answered = Some(RequestOutcome::Allowed);
                    (rpc, Some(json!({ "decision": "acceptForSession" })))
                }
                (Asked::Approval { decline }, Answer::Deny) => {
                    let decision = if *decline { "decline" } else { "cancel" };
                    open.answered = Some(RequestOutcome::Denied);
                    (rpc, Some(json!({ "decision": decision })))
                }
                (Asked::Approval { .. }, Answer::AllowAlways) => {
                    return refused(
                        "Codex doesn't offer always allowing this. Allow it once or for this session.",
                    );
                }
                (Asked::Approval { .. }, Answer::Text { .. }) => {
                    return refused("That answer isn't one of the request's choices.");
                }
                (
                    Asked::Question { question, all },
                    answer @ (Answer::Text { .. } | Answer::Deny),
                ) => {
                    let (given, outcome) = match answer {
                        Answer::Text { value } => (vec![value], RequestOutcome::Answered),
                        _ => (Vec::new(), RequestOutcome::Denied),
                    };
                    let (question, all) = (question.clone(), all.clone());
                    open.answered = Some(outcome);
                    let gathered = state.answers.entry(rpc_key(&rpc)).or_default();
                    gathered.insert(question, json!({ "answers": given }));
                    let complete = all.iter().all(|id| gathered.contains_key(id));
                    let result = complete.then(|| json!({ "answers": gathered.clone() }));
                    (rpc, result)
                }
                (Asked::Question { .. }, _) => {
                    return refused("A question takes a written answer.");
                }
            };
            (rpc, result, question)
        };
        if let Some(result) = result
            && let Err(error) = connection.respond(&rpc, result).await
        {
            let mut turns = lock(&self.turns);
            if let Some(open) = turns
                .states
                .get_mut(turn)
                .and_then(|state| state.requests.iter_mut().find(|open| open.id == *request))
            {
                open.answered = None;
            }
            return Err(error);
        }
        // Codex settles questions asked together only once all are answered, so each closes here.
        if question {
            let id = json!(request);
            connection.tell(&thread, Inbound::Answered { id });
        }
        Ok(())
    }

    async fn can_steer(&self) -> bool {
        true
    }

    async fn steer(&self, turn: &TurnId, text: &str) -> Result<(), BackendError> {
        let (thread, connection) = self.turn_place(turn).await?;
        // Noted first, since the turn can show the message before the call returns.
        if let Some(state) = lock(&self.turns).states.get_mut(turn) {
            state.steered.push(text.to_owned());
        }
        let params = json!({
            "threadId": thread,
            "expectedTurnId": turn,
            "input": [{ "type": "text", "text": text }],
        });
        let sent = connection.call("turn/steer", params).await;
        if sent.is_err()
            && let Some(state) = lock(&self.turns).states.get_mut(turn)
            && let Some(at) = state.steered.iter().rposition(|sent| sent == text)
        {
            state.steered.remove(at);
        }
        match sent {
            Ok(_) => Ok(()),
            Err(CallError::Refused(_)) => Err(BackendError::UnknownTurn),
            Err(CallError::Failed(error)) => Err(error),
        }
    }
}

/// Keeps the account view up to date from what the app server says on its own.
struct Watcher {
    account: Arc<Mutex<Account>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl Listener for Watcher {
    fn notification(&self, method: &str, params: &Value) {
        match method {
            "account/rateLimits/updated" => {
                if let Some(snapshot) = params.get("rateLimits") {
                    lock(&self.account).limits.merge(snapshot);
                }
            }
            "account/updated" => {
                let mut account = lock(&self.account);
                let chatgpt = params.get("authMode").and_then(Value::as_str) == Some("chatgpt");
                account.signed_in = Some(chatgpt);
                account.plan = params
                    .get("planType")
                    .and_then(Value::as_str)
                    .map(account::plan_words)
                    .filter(|_| chatgpt);
            }
            "account/login/completed" => {
                let mut account = lock(&self.account);
                account.login = None;
                if params.get("success").and_then(Value::as_bool) == Some(true) {
                    account.signed_in = Some(true);
                }
            }
            _ => return,
        }
        (self.on_change)();
    }

    fn closed(&self, asked: bool) {
        let event = if asked {
            log::CodexServer::Stopped
        } else {
            log::CodexServer::Died
        };
        log::codex_server(event, None);
        lock(&self.account).login = None;
    }
}

/// The state behind one turn's event stream.
struct TurnStream {
    receiver: mpsc::UnboundedReceiver<Inbound>,
    mapper: Mapper,
    connection: Arc<Connection>,
    thread: String,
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
        self.connection.unroute(&self.thread, self.route);
    }
}
