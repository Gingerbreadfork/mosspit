//! The commands the UI calls. Each one hands its work to the session engine.

use std::collections::BTreeMap;

use mosspit_core::adapters::acp::{AcpStatus, AgentOption, AgentSettings, AgentView, agent_views};
use mosspit_core::adapters::claude::{ClaudeModel, ClaudeStatus};
use mosspit_core::adapters::codex::{CodexModel, CodexSettings, CodexStatus};
use mosspit_core::attachment::Attachment;
use mosspit_core::backend::{Answer, BackendKind, Probe, Secret};
use mosspit_core::cost::{Billing, Micros, Price};
use mosspit_core::engine::{
    AttachTo, BackendChange, EditBot, Engine, EngineError, MoveBot, NewBackend, NewBot,
    ScheduleDraft, TrialDraft,
};
use mosspit_core::ids::{
    AttachmentId, BackendId, BotId, GroupId, RequestId, ScheduleId, SessionId,
};
use mosspit_core::interview::{InterviewContext, InterviewDraft, InterviewQuestion};
use mosspit_core::log::{self, UpdateNote, WindowError};
use mosspit_core::notify::NotificationSettings;
use mosspit_core::schedule::{CatchUp, Repeat};
use mosspit_core::store::Density;
use mosspit_core::thread::ThreadItem;
use mosspit_core::view::{
    AbilitiesView, BackendView, BotView, ConversationView, GroupView, HermesConversationView,
    HermesSectionView, IdentityView, PendingView, PriceView, RemoteConversationView,
    RequestLogView, SchedulePreview, ScheduleRunsView, ScheduleView, SpendView, ThreadView,
    TrialView, TurnUsageView, ViewUpdate,
};
use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeBody, Request, Response};
use tauri::{AppHandle, State};
use ts_rs::TS;

use crate::approve;
use crate::copied;
use crate::engine::Core;
use crate::error::{CommandError, ErrorCode};
use crate::flatpak;
use crate::logfile;
use crate::notify::{BotFaces, Notifications, UNSUPPORTED};
use crate::problems::{self, Counts, Problems, Switches};
use crate::running::{self, Quitting, RunningSettings, RunningView};

type CommandResult<T> = Result<T, CommandError>;

/// Everything the UI needs to draw before any update arrives.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export)]
pub struct Snapshot {
    pub bots: Vec<BotView>,
    pub backends: Vec<BackendView>,
    /// Every request waiting on the user, oldest first.
    pub pending: Vec<PendingView>,
    /// Every Hermes server's section, with Mosspit's own conversations in each.
    pub hermes: Vec<HermesSectionView>,
    /// Every schedule, the oldest first.
    pub schedules: Vec<ScheduleView>,
    /// Every group, in the person's order.
    pub groups: Vec<GroupView>,
}

/// Sends future updates to `channel` and returns the current lists.
#[tauri::command]
pub fn subscribe(core: State<'_, Core>, channel: Channel<ViewUpdate>) -> CommandResult<Snapshot> {
    // Subscribe first so a change made while reading the lists still reaches the UI.
    core.sink.set(channel);
    Ok(Snapshot {
        bots: core.engine.bots()?,
        backends: core.engine.backends()?,
        pending: core.engine.pending(),
        hermes: core.engine.hermes_sections()?,
        schedules: core.engine.schedules()?,
        groups: core.engine.groups()?,
    })
}

#[tauri::command]
pub async fn test_backend(
    app: AppHandle,
    core: State<'_, Core>,
    kind: BackendKind,
    base_url: String,
    key: Option<String>,
) -> CommandResult<Probe> {
    codex_allowed(kind)?;
    approve::typed_command(&app, &core, kind, "", &base_url, "").await?;
    Ok(core
        .engine
        .test_backend(kind, &base_url, secret(key))
        .await?)
}

/// Saves a backend. A program the person typed for it must first be allowed in the shell's
/// own dialog.
#[tauri::command]
pub async fn add_backend(
    app: AppHandle,
    core: State<'_, Core>,
    kind: BackendKind,
    label: String,
    base_url: String,
    key: Option<String>,
    agent: Option<String>,
) -> CommandResult<BackendView> {
    codex_allowed(kind)?;
    let agent = agent.unwrap_or_default();
    approve::typed_command(&app, &core, kind, &agent, &base_url, &label).await?;
    let new = NewBackend {
        kind,
        label,
        base_url,
        key: secret(key),
        agent,
    };
    Ok(core.engine.add_backend(new).await?)
}

/// Changes a backend's name and, for a Hermes or OpenAI-compatible one, its address and key.
/// No key keeps the stored one unless `forget_key` is set.
#[tauri::command]
pub async fn update_backend(
    core: State<'_, Core>,
    backend: BackendId,
    label: String,
    base_url: String,
    key: Option<String>,
    forget_key: bool,
) -> CommandResult<BackendView> {
    let change = BackendChange {
        label,
        base_url,
        key: secret(key),
        forget_key,
    };
    Ok(core.engine.update_backend(&backend, change).await?)
}

#[tauri::command]
pub async fn remove_backend(core: State<'_, Core>, backend: BackendId) -> CommandResult<()> {
    Ok(core.engine.remove_backend(&backend).await?)
}

/// Sets whether a backend's note about Mosspit is sent, and its text.
#[tauri::command]
pub fn set_backend_note(
    core: State<'_, Core>,
    backend: BackendId,
    on: bool,
    note: String,
) -> CommandResult<BackendView> {
    Ok(core.engine.set_backend_note(&backend, on, &note)?)
}

#[tauri::command]
pub async fn models(core: State<'_, Core>, backend: BackendId) -> CommandResult<Vec<String>> {
    Ok(core.engine.models(&backend).await?)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn new_bot(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
    name: String,
    model: Option<String>,
    density: Density,
    role: String,
    instructions: String,
    look: String,
    codex: Option<CodexSettings>,
    agent: Option<AgentSettings>,
    group: Option<GroupId>,
) -> CommandResult<BotView> {
    let new = NewBot {
        backend,
        handle,
        name,
        model,
        density,
        role,
        instructions,
        look,
        codex,
        agent,
        group,
    };
    Ok(core.engine.new_bot(new)?)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn edit_bot(
    core: State<'_, Core>,
    bot: BotId,
    backend: Option<BackendId>,
    handle: String,
    name: String,
    model: Option<String>,
    role: String,
    instructions: String,
    look: String,
    codex: Option<CodexSettings>,
    agent: Option<AgentSettings>,
) -> CommandResult<BotView> {
    let edit = EditBot {
        backend,
        handle,
        name,
        model,
        role,
        instructions,
        look,
        codex,
        agent,
    };
    Ok(core.engine.edit_bot(&bot, edit)?)
}

/// Moves a bot to another backend or model, keeping what else it had that still applies.
#[tauri::command]
pub fn move_bot(
    core: State<'_, Core>,
    bot: BotId,
    backend: BackendId,
    handle: Option<String>,
    model: Option<String>,
    options: Option<BTreeMap<String, String>>,
) -> CommandResult<BotView> {
    let to = MoveBot {
        backend,
        handle,
        model,
        options,
    };
    Ok(core.engine.move_bot(&bot, to)?)
}

/// Sets a bot's thinking effort alone, empty for the default. It applies from the next turn.
#[tauri::command]
pub async fn set_effort(
    core: State<'_, Core>,
    bot: BotId,
    effort: String,
) -> CommandResult<BotView> {
    Ok(core.engine.set_effort(&bot, &effort).await?)
}

#[tauri::command]
pub fn identity(core: State<'_, Core>, bot: BotId) -> CommandResult<IdentityView> {
    Ok(core.engine.identity(&bot)?)
}

/// The text a draft identity would send to the model on a backend now, or none.
#[tauri::command]
pub fn compose_identity(
    core: State<'_, Core>,
    name: String,
    role: String,
    instructions: String,
    backend: Option<BackendId>,
) -> CommandResult<Option<String>> {
    Ok(core
        .engine
        .compose_identity(&name, &role, &instructions, backend.as_ref())?)
}

#[tauri::command]
pub fn trial_open(
    core: State<'_, Core>,
    backend: BackendId,
    model: Option<String>,
) -> CommandResult<TrialView> {
    Ok(core.engine.trial_open(&backend, model)?)
}

/// Saves the draft identity on the trial and sends a message with it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn trial_send(
    core: State<'_, Core>,
    trial: SessionId,
    name: String,
    role: String,
    instructions: String,
    model: Option<String>,
    codex: Option<CodexSettings>,
    agent: Option<AgentSettings>,
    text: String,
) -> CommandResult<()> {
    let draft = TrialDraft {
        name,
        role,
        instructions,
        model,
        codex,
        agent,
    };
    Ok(core.engine.trial_send(&trial, draft, &text).await?)
}

#[tauri::command]
pub async fn trial_close(core: State<'_, Core>, trial: SessionId) -> CommandResult<()> {
    Ok(core.engine.trial_close(&trial).await?)
}

/// Asks the model for questions about the bot being set up. `id` names the call for cancelling.
#[tauri::command]
pub async fn interview_questions(
    core: State<'_, Core>,
    id: String,
    context: InterviewContext,
) -> CommandResult<Vec<InterviewQuestion>> {
    Ok(core.engine.interview_questions(&id, context).await?)
}

/// Asks the model for a role and instructions from the answers so far.
#[tauri::command]
pub async fn interview_draft(
    core: State<'_, Core>,
    id: String,
    context: InterviewContext,
) -> CommandResult<InterviewDraft> {
    Ok(core.engine.interview_draft(&id, context).await?)
}

/// Stops an interview call, which then fails with the `cancelled` code.
#[tauri::command]
pub fn interview_cancel(core: State<'_, Core>, id: String) {
    core.engine.interview_cancel(&id);
}

#[tauri::command]
pub async fn delete_bot(core: State<'_, Core>, bot: BotId) -> CommandResult<()> {
    Ok(core.engine.delete_bot(&bot).await?)
}

#[tauri::command]
pub fn new_group(core: State<'_, Core>, name: String) -> CommandResult<GroupView> {
    Ok(core.engine.new_group(&name)?)
}

#[tauri::command]
pub fn rename_group(
    core: State<'_, Core>,
    group: GroupId,
    name: String,
) -> CommandResult<GroupView> {
    Ok(core.engine.rename_group(&group, &name)?)
}

/// Deletes a group. Its bots stay, in no group.
#[tauri::command]
pub fn delete_group(core: State<'_, Core>, group: GroupId) -> CommandResult<()> {
    Ok(core.engine.delete_group(&group)?)
}

/// Puts the groups in the given order. A group left out follows them in its old order.
#[tauri::command]
pub fn order_groups(core: State<'_, Core>, groups: Vec<GroupId>) -> CommandResult<Vec<GroupView>> {
    Ok(core.engine.order_groups(&groups)?)
}

/// Puts a bot in a group, or in none.
#[tauri::command]
pub fn set_bot_group(
    core: State<'_, Core>,
    bot: BotId,
    group: Option<GroupId>,
) -> CommandResult<BotView> {
    Ok(core.engine.set_bot_group(&bot, group.as_ref())?)
}

/// Starts a fresh conversation for a bot and makes it the current one.
#[tauri::command]
pub fn new_conversation(core: State<'_, Core>, bot: BotId) -> CommandResult<BotView> {
    Ok(core.engine.new_conversation(&bot)?)
}

/// A bot's conversations, the most recently active first.
#[tauri::command]
pub fn conversations(core: State<'_, Core>, bot: BotId) -> CommandResult<Vec<ConversationView>> {
    Ok(core.engine.conversations(&bot)?)
}

/// Makes one of a bot's conversations its current one.
#[tauri::command]
pub fn open_conversation(
    core: State<'_, Core>,
    bot: BotId,
    session: SessionId,
) -> CommandResult<BotView> {
    Ok(core.engine.open_conversation(&bot, &session)?)
}

/// Deletes a conversation and returns its bot. Its spend still counts.
#[tauri::command]
pub fn delete_conversation(core: State<'_, Core>, session: SessionId) -> CommandResult<BotView> {
    Ok(core.engine.delete_conversation(&session)?)
}

/// The conversations a Hermes agent holds from elsewhere, the most recently active first.
#[tauri::command]
pub async fn hermes_list(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
) -> CommandResult<Vec<RemoteConversationView>> {
    Ok(core.engine.hermes_list(&backend, &handle).await?)
}

/// What a Hermes agent can use, read from its server. A chat backend has nothing to read.
#[tauri::command]
pub async fn agent_abilities(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
) -> CommandResult<AbilitiesView> {
    Ok(core.engine.abilities(&backend, &handle).await?)
}

/// A conversation held elsewhere, read from the server.
#[tauri::command]
pub async fn hermes_read(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
    id: String,
) -> CommandResult<Vec<ThreadItem>> {
    Ok(core.engine.hermes_read(&backend, &handle, &id).await?)
}

/// Continues a conversation held elsewhere as a copy Mosspit owns.
#[tauri::command]
pub async fn hermes_continue(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
    id: String,
) -> CommandResult<HermesConversationView> {
    Ok(core.engine.hermes_continue(&backend, &handle, &id).await?)
}

/// Starts a plain conversation with a Hermes agent.
#[tauri::command]
pub fn hermes_new(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
) -> CommandResult<HermesConversationView> {
    Ok(core.engine.hermes_new(&backend, &handle)?)
}

/// Removes one of Mosspit's own section conversations. The server's copy stays.
#[tauri::command]
pub fn hermes_remove(core: State<'_, Core>, session: SessionId) -> CommandResult<()> {
    Ok(core.engine.hermes_remove(&session)?)
}

/// Adds a Hermes bot to a server's list, or changes its key, once the server accepts them.
#[tauri::command]
pub async fn hermes_add_bot(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
    key: Option<String>,
) -> CommandResult<()> {
    Ok(core
        .engine
        .hermes_add_bot(&backend, &handle, secret(key))
        .await?)
}

/// Takes a Hermes bot off a server's list. The server is never told.
#[tauri::command]
pub async fn hermes_remove_bot(
    core: State<'_, Core>,
    backend: BackendId,
    handle: String,
) -> CommandResult<()> {
    Ok(core.engine.hermes_remove_bot(&backend, &handle).await?)
}

/// Makes a schedule for a bot.
#[tauri::command]
pub fn new_schedule(
    core: State<'_, Core>,
    bot: BotId,
    name: String,
    message: String,
    repeat: Repeat,
    catch_up: CatchUp,
) -> CommandResult<ScheduleView> {
    let draft = ScheduleDraft {
        bot,
        name,
        message,
        repeat,
        catch_up,
    };
    Ok(core.engine.new_schedule(draft)?)
}

/// Changes a schedule. Only its future runs follow the change.
#[tauri::command]
pub fn edit_schedule(
    core: State<'_, Core>,
    schedule: ScheduleId,
    bot: BotId,
    name: String,
    message: String,
    repeat: Repeat,
    catch_up: CatchUp,
) -> CommandResult<ScheduleView> {
    let draft = ScheduleDraft {
        bot,
        name,
        message,
        repeat,
        catch_up,
    };
    Ok(core.engine.edit_schedule(&schedule, draft)?)
}

/// Deletes a schedule and its runs, stopping one that is under way.
#[tauri::command]
pub async fn delete_schedule(core: State<'_, Core>, schedule: ScheduleId) -> CommandResult<()> {
    Ok(core.engine.delete_schedule(&schedule).await?)
}

#[tauri::command]
pub fn pause_schedule(core: State<'_, Core>, schedule: ScheduleId) -> CommandResult<ScheduleView> {
    Ok(core.engine.pause_schedule(&schedule)?)
}

#[tauri::command]
pub fn resume_schedule(core: State<'_, Core>, schedule: ScheduleId) -> CommandResult<ScheduleView> {
    Ok(core.engine.resume_schedule(&schedule)?)
}

/// Starts a run at once, leaving the next due time where it is.
#[tauri::command]
pub async fn run_schedule_now(core: State<'_, Core>, schedule: ScheduleId) -> CommandResult<()> {
    Ok(core.engine.run_schedule_now(&schedule).await?)
}

/// A schedule's runs, the newest first, and what they cost in all.
#[tauri::command]
pub fn schedule_runs(
    core: State<'_, Core>,
    schedule: ScheduleId,
) -> CommandResult<ScheduleRunsView> {
    Ok(core.engine.schedule_runs(&schedule)?)
}

/// When a rule would first run if saved now, and the rule in words.
#[tauri::command]
pub fn schedule_preview(core: State<'_, Core>, repeat: Repeat) -> CommandResult<SchedulePreview> {
    Ok(core.engine.schedule_preview(repeat)?)
}

/// Tells the core whether the system writes times on a 12-hour clock.
#[tauri::command]
pub fn set_hour12(core: State<'_, Core>, hour12: bool) {
    core.engine.set_hour12(hour12);
}

#[tauri::command]
pub fn open_session(core: State<'_, Core>, session: SessionId) -> CommandResult<ThreadView> {
    Ok(core.engine.open(&session)?)
}

#[tauri::command]
pub async fn send(core: State<'_, Core>, session: SessionId, text: String) -> CommandResult<()> {
    Ok(core.engine.send(&session, &text).await?)
}

/// Takes back the last turn and sends its message again, or `text` in its place. An edit
/// sends `attachments` in place of the message's own when given.
#[tauri::command]
pub async fn redo(
    core: State<'_, Core>,
    session: SessionId,
    text: Option<String>,
    attachments: Option<Vec<AttachmentId>>,
) -> CommandResult<()> {
    Ok(core
        .engine
        .redo_with(&session, text.as_deref(), attachments.as_deref())
        .await?)
}

/// Attaches a file. Its bytes are the raw request body, and the headers say which
/// conversation it is for, its name and type, and whether it is for the message being edited.
#[tauri::command]
pub async fn attach(core: State<'_, Core>, request: Request<'_>) -> CommandResult<Attachment> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(invalid("The file didn't arrive as raw bytes."));
    };
    let headers = request.headers();
    let header = |name: &str| -> CommandResult<String> {
        let value = headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        percent_decode(value).ok_or_else(|| invalid("A file's details couldn't be read."))
    };
    let session = SessionId::new(header("x-session")?);
    let to = match header("x-to")?.as_str() {
        "edit" => AttachTo::Edit,
        _ => AttachTo::Draft,
    };
    let name = header("x-name")?;
    let media_type = header("x-type")?;
    Ok(core
        .engine
        .attach(&session, &name, &media_type, bytes, to)?)
}

/// Takes an attachment out of the draft, or one added while editing.
#[tauri::command]
pub fn remove_attachment(
    core: State<'_, Core>,
    session: SessionId,
    id: AttachmentId,
) -> CommandResult<()> {
    Ok(core.engine.remove_attachment(&session, &id)?)
}

/// An attachment's bytes, as a raw response.
#[tauri::command]
pub async fn attachment(core: State<'_, Core>, id: AttachmentId) -> CommandResult<Response> {
    let (_, bytes) = core.engine.attachment(&id)?;
    Ok(Response::new(bytes))
}

/// A file the person copied in a file manager.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export)]
pub struct CopiedFile {
    pub name: String,
    pub size: u64,
}

/// The files on the clipboard, for a paste the webview received only as paths.
#[tauri::command]
pub async fn copied_files(app: AppHandle) -> CommandResult<Vec<CopiedFile>> {
    Ok(copied::files(&app)
        .await
        .into_iter()
        .map(|file| CopiedFile {
            name: file.name,
            size: file.size,
        })
        .collect())
}

/// One copied file's bytes, as a raw response. `index` counts in the order `copied_files` gave.
#[tauri::command]
pub async fn copied_file(app: AppHandle, index: usize) -> CommandResult<Response> {
    let file = copied::files(&app)
        .await
        .into_iter()
        .nth(index)
        .ok_or_else(|| invalid("That file is no longer on the clipboard. Copy it again."))?;
    if file.size > copied::MAX_BYTES {
        return Err(invalid(&format!("{} is too large to attach.", file.name)));
    }
    let name = file.name;
    tauri::async_runtime::spawn_blocking(move || std::fs::read(file.path))
        .await
        .ok()
        .and_then(Result::ok)
        .map(Response::new)
        .ok_or_else(|| invalid(&format!("{name} couldn't be read.")))
}

/// Removes a message held for the next turn, before it is sent.
#[tauri::command]
pub fn remove_waiting(core: State<'_, Core>, session: SessionId, id: String) -> CommandResult<()> {
    Ok(core.engine.remove_waiting(&session, &id)?)
}

#[tauri::command]
pub async fn stop(core: State<'_, Core>, session: SessionId) -> CommandResult<()> {
    Ok(core.engine.stop(&session).await?)
}

#[tauri::command]
pub async fn answer(
    core: State<'_, Core>,
    session: SessionId,
    request: RequestId,
    answer: Answer,
) -> CommandResult<()> {
    Ok(core.engine.answer(&session, &request, answer).await?)
}

/// A conversation's requests and how each ended, newest first.
#[tauri::command]
pub fn request_log(
    core: State<'_, Core>,
    session: SessionId,
) -> CommandResult<Vec<RequestLogView>> {
    Ok(core.engine.request_log(&session)?)
}

#[tauri::command]
pub fn set_draft(core: State<'_, Core>, session: SessionId, text: String) -> CommandResult<()> {
    Ok(core.engine.set_draft(&session, &text)?)
}

#[tauri::command]
pub fn prices(core: State<'_, Core>) -> CommandResult<Vec<PriceView>> {
    Ok(core.engine.prices())
}

/// Sets a model's price from dollar amounts per million tokens, typed by the user.
#[tauri::command]
pub fn set_price(
    core: State<'_, Core>,
    model: String,
    input_usd: String,
    output_usd: String,
    cached_input_usd: Option<String>,
    billing: Billing,
) -> CommandResult<()> {
    let cached_input = match cached_input_usd.filter(|text| !text.trim().is_empty()) {
        Some(text) => Some(amount(&text, "cached input")?),
        None => None,
    };
    let price = Price {
        input: amount(&input_usd, "input")?,
        output: amount(&output_usd, "output")?,
        cached_input,
        billing,
        source: "user".to_owned(),
    };
    Ok(core.engine.set_price(&model, price)?)
}

#[tauri::command]
pub fn delete_price(core: State<'_, Core>, model: String) -> CommandResult<()> {
    Ok(core.engine.delete_price(&model)?)
}

#[tauri::command]
pub fn usage(core: State<'_, Core>, session: SessionId) -> CommandResult<Vec<TurnUsageView>> {
    Ok(core.engine.usage(&session)?)
}

#[tauri::command]
pub fn session_spend(core: State<'_, Core>, session: SessionId) -> CommandResult<SpendView> {
    Ok(core.engine.session_spend(&session)?)
}

/// The spend of one bot across all its conversations.
#[tauri::command]
pub fn bot_spend(core: State<'_, Core>, bot: BotId) -> CommandResult<SpendView> {
    Ok(core.engine.bot_spend(&bot)?)
}

#[tauri::command]
pub fn spend_since(core: State<'_, Core>, since_ms: i64) -> CommandResult<SpendView> {
    Ok(core.engine.spend_since(since_ms)?)
}

/// The running version, and whether the app installs its own updates.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export)]
pub struct AppInfo {
    pub version: String,
    /// False under Flatpak and on mobile, where the store the app came from updates it.
    pub self_updates: bool,
    /// False under Flatpak, whose sandbox can't start Codex or any other agent.
    pub codex: bool,
    /// The command-line agents Mosspit knows by name.
    pub agents: Vec<AgentView>,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        self_updates: cfg!(desktop) && flatpak::app_id().is_none(),
        codex: flatpak::app_id().is_none(),
        agents: agent_views(),
    }
}

/// Refuses a backend that runs a program on this computer where the program can't be started.
fn codex_allowed(kind: BackendKind) -> CommandResult<()> {
    if flatpak::app_id().is_some() {
        let message = match kind {
            BackendKind::Codex => flatpak::NO_CODEX,
            BackendKind::ClaudeCode => flatpak::NO_CLAUDE,
            BackendKind::Acp => flatpak::NO_AGENTS,
            BackendKind::Hermes | BackendKind::OpenAi => return Ok(()),
        };
        return Err(CommandError {
            code: ErrorCode::Unsupported,
            message: message.to_owned(),
        });
    }
    Ok(())
}

/// What Mosspit finds of Codex at the path given, or where it usually is when it is empty.
#[tauri::command]
pub async fn codex_status(
    app: AppHandle,
    core: State<'_, Core>,
    path: String,
) -> CommandResult<CodexStatus> {
    codex_allowed(BackendKind::Codex)?;
    approve::typed_command(&app, &core, BackendKind::Codex, "", &path, "ChatGPT").await?;
    Ok(core.engine.codex_status(&path).await?)
}

/// Starts signing in to ChatGPT through Codex and opens the sign-in page in the browser.
#[tauri::command]
pub async fn codex_sign_in(
    app: AppHandle,
    core: State<'_, Core>,
    path: String,
) -> CommandResult<()> {
    use tauri_plugin_opener::OpenerExt;

    codex_allowed(BackendKind::Codex)?;
    let page = core.engine.codex_sign_in(&path).await?;
    app.opener()
        .open_url(page, None::<&str>)
        .map_err(|_| CommandError {
            code: ErrorCode::Desktop,
            message: "The sign-in page couldn't be opened in your browser. Try again.".to_owned(),
        })
}

#[tauri::command]
pub async fn codex_cancel_sign_in(core: State<'_, Core>, path: String) -> CommandResult<()> {
    Ok(core.engine.codex_cancel_sign_in(&path).await?)
}

/// Reads a ChatGPT backend's account and usage again.
#[tauri::command]
pub async fn codex_check(core: State<'_, Core>, backend: BackendId) -> CommandResult<BackendView> {
    Ok(core.engine.codex_check(&backend).await?)
}

/// The models a ChatGPT backend's subscription offers, the default first.
#[tauri::command]
pub async fn codex_models(
    core: State<'_, Core>,
    backend: BackendId,
) -> CommandResult<Vec<CodexModel>> {
    Ok(core.engine.codex_models(&backend).await?)
}

/// What Mosspit finds of Claude Code at the path given, or where it usually is when it is
/// empty. A typed path is allowed in the native dialog first.
#[tauri::command]
pub async fn claude_status(
    app: AppHandle,
    core: State<'_, Core>,
    path: String,
) -> CommandResult<ClaudeStatus> {
    codex_allowed(BackendKind::ClaudeCode)?;
    approve::typed_command(
        &app,
        &core,
        BackendKind::ClaudeCode,
        "",
        &path,
        "Claude Code",
    )
    .await?;
    Ok(core.engine.claude_status(&path).await?)
}

/// Reads a Claude Code backend's account again.
#[tauri::command]
pub async fn claude_check(core: State<'_, Core>, backend: BackendId) -> CommandResult<BackendView> {
    Ok(core.engine.claude_check(&backend).await?)
}

/// The models Claude Code offers, its default first.
#[tauri::command]
pub async fn claude_models(
    core: State<'_, Core>,
    backend: BackendId,
) -> CommandResult<Vec<ClaudeModel>> {
    Ok(core.engine.claude_models(&backend).await?)
}

/// What Mosspit finds of an agent: a named one where it usually is or at `path`, or another
/// agent from the command line in `path`. A typed program is allowed in the native dialog first.
#[tauri::command]
pub async fn acp_status(
    app: AppHandle,
    core: State<'_, Core>,
    agent: String,
    path: String,
    label: String,
) -> CommandResult<AcpStatus> {
    codex_allowed(BackendKind::Acp)?;
    approve::typed_command(&app, &core, BackendKind::Acp, &agent, &path, &label).await?;
    Ok(core.engine.acp_status(&agent, &path, &label).await?)
}

/// Asks a saved agent again whether it is there and signed in.
#[tauri::command]
pub async fn acp_check(core: State<'_, Core>, backend: BackendId) -> CommandResult<BackendView> {
    Ok(core.engine.acp_check(&backend).await?)
}

/// The options a saved agent offers its sessions, such as its models.
#[tauri::command]
pub async fn acp_options(
    core: State<'_, Core>,
    backend: BackendId,
) -> CommandResult<Vec<AgentOption>> {
    Ok(core.engine.acp_options(&backend).await?)
}

/// Opens the system's folder picker and returns the folder chosen, or none when the person
/// cancelled.
#[tauri::command]
pub async fn choose_folder(app: AppHandle) -> CommandResult<Option<String>> {
    crate::folder::choose(&app)
        .await
        .map_err(|message| CommandError {
            code: ErrorCode::Desktop,
            message,
        })
}

const CHECK_UPDATES: &str = "updates.check";
const INSTALL_UPDATES: &str = "updates.install";

/// Whether the app looks for new releases on its own, and installs them without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateSettings {
    pub check: bool,
    pub install: bool,
}

impl UpdateSettings {
    fn load(engine: &Engine) -> Result<Self, EngineError> {
        Ok(Self {
            check: flag(engine, CHECK_UPDATES, true)?,
            install: flag(engine, INSTALL_UPDATES, false)?,
        })
    }

    fn save(self, engine: &Engine) -> Result<(), EngineError> {
        engine.set_setting(CHECK_UPDATES, &self.check.to_string())?;
        engine.set_setting(INSTALL_UPDATES, &self.install.to_string())
    }
}

/// A stored yes or no. Anything else reads as `default`.
pub(crate) fn flag(engine: &Engine, key: &str, default: bool) -> Result<bool, EngineError> {
    Ok(match engine.setting(key)?.as_deref() {
        Some("true") => true,
        Some("false") => false,
        _ => default,
    })
}

#[tauri::command]
pub fn update_settings(core: State<'_, Core>) -> CommandResult<UpdateSettings> {
    Ok(UpdateSettings::load(&core.engine)?)
}

#[tauri::command]
pub fn set_update_settings(core: State<'_, Core>, settings: UpdateSettings) -> CommandResult<()> {
    Ok(settings.save(&core.engine)?)
}

/// The notification switches, and whether this system can show notifications at all.
#[derive(Clone, Copy, Debug, Serialize, TS)]
#[ts(export)]
pub struct NotificationSettingsView {
    pub settings: NotificationSettings,
    pub supported: bool,
}

#[tauri::command]
pub fn notification_settings(
    core: State<'_, Core>,
    notifications: State<'_, Notifications>,
) -> CommandResult<NotificationSettingsView> {
    Ok(NotificationSettingsView {
        settings: NotificationSettings::load(&core.engine)?,
        supported: notifications.supported(),
    })
}

#[tauri::command]
pub fn set_notification_settings(
    core: State<'_, Core>,
    notifications: State<'_, Notifications>,
    settings: NotificationSettings,
) -> CommandResult<()> {
    settings.save(&core.engine)?;
    notifications.settings(settings);
    Ok(())
}

/// Replaces every bot's notification faces with this set.
#[tauri::command]
pub fn set_faces(notifications: State<'_, Notifications>, faces: Vec<BotFaces>) {
    notifications.faces(faces);
}

/// The bot shown in the window, or none.
#[tauri::command]
pub fn set_bot_on_screen(notifications: State<'_, Notifications>, bot: Option<BotId>) {
    notifications.on_screen(bot);
}

/// Shows what the first bot looks like when it needs you. Fails with the desktop's reason.
#[tauri::command]
pub async fn test_notification(
    core: State<'_, Core>,
    notifications: State<'_, Notifications>,
) -> CommandResult<()> {
    let (name, bot) = match core.engine.bots()?.into_iter().next() {
        Some(bot) => (bot.name, Some(bot.id)),
        None => ("Mosspit".to_owned(), None),
    };
    let answer = notifications.test(name, bot);
    let result = tauri::async_runtime::spawn_blocking(move || answer.recv())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| Err("The notification thread stopped.".to_owned()));
    result.map_err(|message| CommandError {
        code: if message == UNSUPPORTED {
            ErrorCode::Unsupported
        } else {
            ErrorCode::Desktop
        },
        message,
    })
}

#[tauri::command]
pub fn running_settings(app: AppHandle, core: State<'_, Core>) -> CommandResult<RunningView> {
    let switches = running::switches();
    let start_at_login = match running::login_entry(&app) {
        Some(entry) => entry.map_err(|error| login_entry_error("read", &error))?,
        None => false,
    };
    Ok(RunningView {
        keep_running: switches && RunningSettings::load(&core.engine)?.keep_running,
        start_at_login: switches && start_at_login,
        switches,
        can_quit: cfg!(desktop),
    })
}

#[tauri::command]
pub fn set_keep_running(core: State<'_, Core>, on: bool) -> CommandResult<()> {
    if !running::switches() {
        return Err(managed_by_system());
    }
    Ok(RunningSettings::set_keep_running(&core.engine, on)?)
}

/// Adds or removes the login entry, and returns whether it is there afterwards.
#[tauri::command]
pub fn set_start_at_login(app: AppHandle, on: bool) -> CommandResult<bool> {
    if !running::switches() {
        return Err(managed_by_system());
    }
    running::set_login_entry(&app, on)
        .ok_or_else(managed_by_system)?
        .map_err(|error| login_entry_error("change", &error))
}

/// Ends the app. Unless `anyway`, returns the question to ask first when a bot is working.
#[tauri::command]
pub fn quit(
    app: AppHandle,
    core: State<'_, Core>,
    quitting: State<'_, Quitting>,
    anyway: bool,
) -> CommandResult<Option<String>> {
    if !anyway {
        let rows = running::rows(&core.engine)?;
        if let Some(question) = running::quit_question(&running::mid_turn(&rows)) {
            return Ok(Some(question));
        }
    }
    quitting.set();
    app.exit(0);
    Ok(None)
}

/// The block of details a problem report needs. It never holds messages, files, keys or addresses.
#[tauri::command]
pub async fn problem_details(
    app: AppHandle,
    core: State<'_, Core>,
    problems: State<'_, Problems>,
) -> CommandResult<String> {
    let engine = &core.engine;
    let mut counts = Counts::default();
    for backend in engine.backends()? {
        counts.backend(backend.kind);
    }
    counts.bots = engine.bots()?.len();
    counts.schedules = engine.schedules()?.len();
    let switches_shown = running::switches();
    let keep_running = if switches_shown {
        Some(RunningSettings::load(engine)?.keep_running)
    } else {
        None
    };
    let start_at_login = running::login_entry(&app)
        .and_then(Result::ok)
        .filter(|_| switches_shown);
    let updates = if cfg!(desktop) && flatpak::app_id().is_none() {
        let settings = UpdateSettings::load(engine)?;
        Some((settings.check, settings.install))
    } else {
        None
    };
    let switches = Switches {
        notifications: NotificationSettings::load(engine)?,
        keep_running,
        start_at_login,
        updates,
    };
    let folder = problems.folder.clone();
    let tail =
        tauri::async_runtime::spawn_blocking(move || logfile::tail(&folder, problems::TAIL_LINES))
            .await
            .unwrap_or_default();
    Ok(problems::details(&problems.facts, counts, switches, &tail))
}

/// Shows the log folder in the file manager. The folder is the only one it can open.
#[tauri::command]
pub fn open_log_folder(app: AppHandle, problems: State<'_, Problems>) -> CommandResult<()> {
    use tauri_plugin_opener::OpenerExt;

    let folder = &problems.folder;
    let opened = std::fs::create_dir_all(folder).is_ok()
        && app
            .opener()
            .open_path(folder.to_string_lossy(), None::<&str>)
            .is_ok();
    if opened {
        Ok(())
    } else {
        Err(CommandError {
            code: ErrorCode::Desktop,
            message: format!(
                "The log folder couldn't be opened. You can find it at {}.",
                folder.display()
            ),
        })
    }
}

/// Writes an error from the window that nothing caught, cleaned and cut, up to a limit a run.
#[tauri::command]
pub fn report_window_error(
    problems: State<'_, Problems>,
    message: String,
    source: String,
    line: u32,
    column: u32,
) {
    if problems.window_errors.admit() {
        log::window_error(&WindowError::new(&message, &source, line, column));
    }
}

/// Writes what happened to an update, which the window's updater reports.
#[tauri::command]
pub fn note_update(note: UpdateNote) {
    log::update(&note);
}

fn managed_by_system() -> CommandError {
    CommandError {
        code: ErrorCode::Unsupported,
        message: "The system decides when Mosspit runs for an app installed this way.".to_owned(),
    }
}

fn login_entry_error(action: &str, error: &str) -> CommandError {
    CommandError {
        code: ErrorCode::Desktop,
        message: format!("Mosspit couldn't {action} its login entry. {error}"),
    }
}

/// Reads one price field, naming it in the error.
fn amount(text: &str, field: &str) -> Result<Micros, CommandError> {
    Micros::parse_usd(text).map_err(|_| CommandError {
        code: ErrorCode::Invalid,
        message: format!("The {field} price isn't a valid amount."),
    })
}

fn invalid(message: &str) -> CommandError {
    CommandError {
        code: ErrorCode::Invalid,
        message: message.to_owned(),
    }
}

/// Decodes the `%XX` escapes the UI puts in header values, which carry only ASCII.
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Wraps a key from the UI at once. A blank key means no key.
fn secret(key: Option<String>) -> Option<Secret> {
    key.map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
        .map(Secret::new)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use mosspit_core::engine::EngineConfig;
    use mosspit_core::keys::MemoryKeys;
    use mosspit_core::store::Store;

    use super::*;
    use crate::engine::ChannelSink;

    pub(crate) fn engine() -> Engine {
        Engine::new(EngineConfig {
            store: Store::open_in_memory().unwrap(),
            keys: Arc::new(MemoryKeys::new()),
            sink: Arc::new(ChannelSink::default()),
            clock: Arc::new(|| 0),
            zone: Arc::new(|| {
                mosspit_core::schedule::TimeZone::get("Australia/Melbourne").unwrap()
            }),
            start_gap: Duration::from_millis(1),
            connect_timeout: Duration::from_secs(1),
            call_timeout: Duration::from_secs(5),
            stop_timeout: Duration::from_secs(1),
            resume_delay: Duration::from_millis(10),
            idle_timeout: Duration::from_secs(1),
            keepalive_timeout: Duration::from_secs(1),
            interview_timeout: Duration::from_secs(1),
            codex: mosspit_core::engine::CodexSetup::off(),
            acp: mosspit_core::engine::AcpSetup::off(),
            claude: mosspit_core::engine::ClaudeSetup::off(),
        })
        .unwrap()
    }

    #[test]
    fn update_settings_default_to_checking_without_installing() {
        let settings = UpdateSettings::load(&engine()).unwrap();
        assert_eq!(
            settings,
            UpdateSettings {
                check: true,
                install: false,
            }
        );
    }

    #[test]
    fn update_settings_are_saved_and_read_back() {
        let engine = engine();
        for (check, install) in [(false, true), (true, true), (false, false)] {
            let settings = UpdateSettings { check, install };
            settings.save(&engine).unwrap();
            assert_eq!(UpdateSettings::load(&engine).unwrap(), settings);
        }
    }

    #[test]
    fn an_unreadable_update_setting_falls_back_to_its_default() {
        let engine = engine();
        engine.set_setting(CHECK_UPDATES, "maybe").unwrap();
        engine.set_setting(INSTALL_UPDATES, "").unwrap();
        let settings = UpdateSettings::load(&engine).unwrap();
        assert!(settings.check);
        assert!(!settings.install);
    }

    #[test]
    fn update_settings_use_the_field_names_the_ui_sends() {
        let settings: UpdateSettings =
            serde_json::from_value(serde_json::json!({ "check": false, "install": true })).unwrap();
        assert_eq!(
            settings,
            UpdateSettings {
                check: false,
                install: true,
            }
        );
    }

    #[test]
    fn blank_keys_mean_no_key() {
        assert_eq!(secret(None), None);
        assert_eq!(secret(Some(String::new())), None);
        assert_eq!(secret(Some(" \n\t".into())), None);
    }

    #[test]
    fn a_bad_amount_names_its_field() {
        assert_eq!(amount(" $0.25 ", "input"), Ok(Micros(250_000)));
        assert_eq!(
            amount("1,000", "cached input"),
            Err(CommandError {
                code: ErrorCode::Invalid,
                message: "The cached input price isn't a valid amount.".into(),
            })
        );
    }

    #[test]
    fn keys_lose_surrounding_whitespace() {
        assert_eq!(
            secret(Some(" sk-123\n".into())),
            Some(Secret::new("sk-123"))
        );
    }

    #[test]
    fn header_values_are_percent_decoded() {
        assert_eq!(
            percent_decode("build%20log%20%C3%A9t%C3%A9.txt").as_deref(),
            Some("build log été.txt")
        );
        assert_eq!(percent_decode("plain").as_deref(), Some("plain"));
        assert_eq!(percent_decode("cut%2"), None);
        assert_eq!(percent_decode("bad%zz"), None);
        assert_eq!(percent_decode("%FF"), None);
    }
}
