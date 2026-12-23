// Typed calls into the Rust core. Each function matches one Tauri command.

import { Channel, invoke } from '@tauri-apps/api/core';
import type {
	AbilitiesView,
	AcpStatus,
	AgentOption,
	AgentSettings,
	Answer,
	AppInfo,
	Attachment,
	AttachmentId,
	BackendId,
	BackendKind,
	BackendView,
	Billing,
	BotFaces,
	BotId,
	BotView,
	CatchUp,
	ClaudeModel,
	ClaudeStatus,
	CodexModel,
	CodexSettings,
	CodexStatus,
	CommandError,
	CopiedFile,
	ConversationView,
	Density,
	ErrorCode,
	GroupId,
	GroupView,
	HermesConversationView,
	IdentityView,
	InterviewContext,
	InterviewDraft,
	InterviewQuestion,
	NotificationSettings,
	NotificationSettingsView,
	PriceView,
	Probe,
	RemoteConversationView,
	Repeat,
	RequestId,
	RequestLogView,
	RunningView,
	ScheduleId,
	SchedulePreview,
	ScheduleRunsView,
	ScheduleView,
	SessionId,
	Snapshot,
	SpendView,
	ThreadItem,
	ThreadView,
	TrialView,
	TurnUsageView,
	UpdateNote,
	UpdateSettings,
	ViewUpdate
} from './index';

/** True inside the Tauri app. In a plain browser there is no core to call. */
export const inTauri: boolean = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const errorCodes: Record<ErrorCode, true> = {
	busy: true,
	not_found: true,
	invalid: true,
	unreachable: true,
	unauthorized: true,
	backend_status: true,
	dropped: true,
	protocol: true,
	unsupported: true,
	key_store_unavailable: true,
	key_store: true,
	storage: true,
	cancelled: true,
	desktop: true
};

/** Whether a rejected command came back as the core's own error. */
export function isCommandError(value: unknown): value is CommandError {
	if (typeof value !== 'object' || value === null) return false;
	const { code, message } = value as Record<string, unknown>;
	return typeof code === 'string' && Object.hasOwn(errorCodes, code) && typeof message === 'string';
}

/** Sends every later change to `onUpdate` and returns the current lists. */
export async function subscribe(onUpdate: (update: ViewUpdate) => void): Promise<Snapshot> {
	const channel = new Channel<ViewUpdate>();
	channel.onmessage = onUpdate;
	return invoke<Snapshot>('subscribe', { channel });
}

/** Checks an address and key without saving anything. */
export async function testBackend(
	kind: BackendKind,
	baseUrl: string,
	key: string | null
): Promise<Probe> {
	return invoke<Probe>('test_backend', { kind, baseUrl, key });
}

/** For an agent backend, `baseUrl` is where the agent is or its whole command line, and `agent` its id or "other". */
export async function addBackend(
	kind: BackendKind,
	label: string,
	baseUrl: string,
	key: string | null,
	agent: string | null = null
): Promise<BackendView> {
	return invoke<BackendView>('add_backend', { kind, label, baseUrl, key, agent });
}

/** Changes a backend's name and, for a Hermes or OpenAI-compatible one, its address and key. `key` null keeps the stored key. */
export async function updateBackend(
	backend: BackendId,
	label: string,
	baseUrl: string,
	key: string | null,
	forgetKey: boolean
): Promise<BackendView> {
	return invoke<BackendView>('update_backend', { backend, label, baseUrl, key, forgetKey });
}

export async function removeBackend(backend: BackendId): Promise<void> {
	return invoke<void>('remove_backend', { backend });
}

/** Sets whether a backend's note about Mosspit is sent, and its text. */
export async function setBackendNote(backend: BackendId, on: boolean, note: string): Promise<BackendView> {
	return invoke<BackendView>('set_backend_note', { backend, on, note });
}

export async function models(backend: BackendId): Promise<string[]> {
	return invoke<string[]>('models', { backend });
}

/** A bot's role, instructions and look. An empty look means the face is drawn from the name. */
export interface Identity {
	role: string;
	instructions: string;
	look: string;
}

/** `handle` names the Hermes bot it runs on, empty for the server's default agent. */
export async function newBot(
	backend: BackendId,
	handle: string,
	name: string,
	model: string | null,
	density: Density,
	identity: Identity,
	codex: CodexSettings | null = null,
	agent: AgentSettings | null = null,
	group: GroupId | null = null
): Promise<BotView> {
	return invoke<BotView>('new_bot', { backend, handle, name, model, density, ...identity, codex, agent, group });
}

export async function newGroup(name: string): Promise<GroupView> {
	return invoke<GroupView>('new_group', { name });
}

export async function renameGroup(group: GroupId, name: string): Promise<GroupView> {
	return invoke<GroupView>('rename_group', { group, name });
}

/** Deletes a group. Its bots stay, in no group. */
export async function deleteGroup(group: GroupId): Promise<void> {
	return invoke<void>('delete_group', { group });
}

/** Puts the groups in the given order and returns them all. */
export async function orderGroups(groups: GroupId[]): Promise<GroupView[]> {
	return invoke<GroupView[]>('order_groups', { groups });
}

/** Puts a bot in a group, or in none. */
export async function setBotGroup(bot: BotId, group: GroupId | null): Promise<BotView> {
	return invoke<BotView>('set_bot_group', { bot, group });
}

/**
 * Sets a bot's name, identity, backend, model and Hermes bot. A Hermes bot ignores the model.
 * A change of backend or model is refused while the bot works.
 */
export async function editBot(
	bot: BotId,
	backend: BackendId,
	handle: string,
	name: string,
	model: string | null,
	identity: Identity,
	codex: CodexSettings | null = null,
	agent: AgentSettings | null = null
): Promise<BotView> {
	return invoke<BotView>('edit_bot', { bot, backend, handle, name, model, ...identity, codex, agent });
}

/**
 * Moves a bot to another backend or model, keeping what else it had that still applies.
 * `handle` and `options` left null keep the bot's own on the same backend.
 */
export async function moveBot(
	bot: BotId,
	backend: BackendId,
	model: string | null,
	handle: string | null = null,
	options: Record<string, string> | null = null
): Promise<BotView> {
	return invoke<BotView>('move_bot', { bot, backend, handle, model, options });
}

/**
 * Sets a bot's thinking effort alone, empty for the default. Only a level its model, agent or
 * server offers is taken. It applies from the next message.
 */
export async function setEffort(bot: BotId, effort: string): Promise<BotView> {
	return invoke<BotView>('set_effort', { bot, effort });
}

/** A bot's identity and the exact text it sends to the model. */
export async function identity(bot: BotId): Promise<IdentityView> {
	return invoke<IdentityView>('identity', { bot });
}

/** The text a draft identity would send on a backend now, or null when it would send nothing. */
export async function composeIdentity(
	name: string,
	role: string,
	instructions: string,
	backend: BackendId | null
): Promise<string | null> {
	return invoke<string | null>('compose_identity', { name, role, instructions, backend });
}

/** Starts a scratch conversation for trying a draft identity, on a Hermes bot when `handle` names one. A chat backend needs a model. */
export async function trialOpen(backend: BackendId, handle: string, model: string | null): Promise<TrialView> {
	return invoke<TrialView>('trial_open', { backend, handle, model });
}

/** Saves the draft on the trial and sends a message with it. The reply arrives through `subscribe`. */
export async function trialSend(
	trial: SessionId,
	draft: {
		name: string;
		role: string;
		instructions: string;
		model: string | null;
		codex?: CodexSettings | null;
		agent?: AgentSettings | null;
	},
	text: string
): Promise<void> {
	return invoke<void>('trial_send', { trial, ...draft, codex: draft.codex ?? null, agent: draft.agent ?? null, text });
}

/** Stops the trial's turn and deletes the trial. Its spend still counts. */
export async function trialClose(trial: SessionId): Promise<void> {
	return invoke<void>('trial_close', { trial });
}

/** Asks the model for three or four questions about the bot. `id` names the call for `interviewCancel`. */
export async function interviewQuestions(
	id: string,
	context: InterviewContext
): Promise<InterviewQuestion[]> {
	return invoke<InterviewQuestion[]>('interview_questions', { id, context });
}

/** Asks the model for a role and instructions from the goal and answers. */
export async function interviewDraft(id: string, context: InterviewContext): Promise<InterviewDraft> {
	return invoke<InterviewDraft>('interview_draft', { id, context });
}

/** Stops an interview call. It then rejects with the `cancelled` code. */
export async function interviewCancel(id: string): Promise<void> {
	return invoke<void>('interview_cancel', { id });
}

/** Deletes a bot and every one of its conversations. */
export async function deleteBot(bot: BotId): Promise<void> {
	return invoke<void>('delete_bot', { bot });
}

/**
 * Starts a fresh conversation and makes it the bot's current one. Does nothing while the current
 * one is empty, and rejects with the `busy` code while it is working or waiting.
 */
export async function newConversation(bot: BotId): Promise<BotView> {
	return invoke<BotView>('new_conversation', { bot });
}

/** A bot's conversations, the most recently active first. */
export async function conversations(bot: BotId): Promise<ConversationView[]> {
	return invoke<ConversationView[]>('conversations', { bot });
}

/** Makes one of a bot's conversations its current one. Rejects with `busy` as `newConversation` does. */
export async function openConversation(bot: BotId, session: SessionId): Promise<BotView> {
	return invoke<BotView>('open_conversation', { bot, session });
}

/** Deletes a conversation that is at rest and returns its bot. Its spend still counts. */
export async function deleteConversation(session: SessionId): Promise<BotView> {
	return invoke<BotView>('delete_conversation', { session });
}

/** What a Hermes agent can use. A chat backend answers at once with nothing. */
export async function agentAbilities(backend: BackendId, handle: string): Promise<AbilitiesView> {
	return invoke<AbilitiesView>('agent_abilities', { backend, handle });
}

/** The conversations a Hermes agent holds from elsewhere, the most recently active first. */
export async function hermesList(backend: BackendId, handle: string): Promise<RemoteConversationView[]> {
	return invoke<RemoteConversationView[]>('hermes_list', { backend, handle });
}

/** A conversation held elsewhere, read from the server as it is now. */
export async function hermesRead(backend: BackendId, handle: string, id: string): Promise<ThreadItem[]> {
	return invoke<ThreadItem[]>('hermes_read', { backend, handle, id });
}

/** Continues a conversation held elsewhere as a copy Mosspit owns, with the whole history. */
export async function hermesContinue(backend: BackendId, handle: string, id: string): Promise<HermesConversationView> {
	return invoke<HermesConversationView>('hermes_continue', { backend, handle, id });
}

/** Starts a plain conversation with a Hermes agent, or hands back an empty one already there. */
export async function hermesNew(backend: BackendId, handle: string): Promise<HermesConversationView> {
	return invoke<HermesConversationView>('hermes_new', { backend, handle });
}

/** Removes one of Mosspit's own section conversations. The server's copy stays. */
export async function hermesRemove(session: SessionId): Promise<void> {
	return invoke<void>('hermes_remove', { session });
}

/**
 * Adds a Hermes bot by its handle, or changes the key of one already added. A null key means
 * it uses the server's. Rejects with the `unauthorized` code when the key is refused.
 */
export async function hermesAddBot(backend: BackendId, handle: string, key: string | null): Promise<void> {
	return invoke<void>('hermes_add_bot', { backend, handle, key });
}

/** Takes a Hermes bot off the list. The server is never told. */
export async function hermesRemoveBot(backend: BackendId, handle: string): Promise<void> {
	return invoke<void>('hermes_remove_bot', { backend, handle });
}

/** A schedule's fields as the dialog sends them. */
export interface ScheduleFields {
	bot: BotId;
	name: string;
	message: string;
	repeat: Repeat;
	catchUp: CatchUp;
}

/** Makes a schedule. Rejects with a sentence when a field can't be used. */
export async function newSchedule(fields: ScheduleFields): Promise<ScheduleView> {
	return invoke<ScheduleView>('new_schedule', { ...fields });
}

/** Changes a schedule. Only its future runs follow the change. */
export async function editSchedule(schedule: ScheduleId, fields: ScheduleFields): Promise<ScheduleView> {
	return invoke<ScheduleView>('edit_schedule', { schedule, ...fields });
}

/** Deletes a schedule and its runs, stopping one that is under way. */
export async function deleteSchedule(schedule: ScheduleId): Promise<void> {
	return invoke<void>('delete_schedule', { schedule });
}

export async function pauseSchedule(schedule: ScheduleId): Promise<ScheduleView> {
	return invoke<ScheduleView>('pause_schedule', { schedule });
}

export async function resumeSchedule(schedule: ScheduleId): Promise<ScheduleView> {
	return invoke<ScheduleView>('resume_schedule', { schedule });
}

/** Starts a run at once. Rejects with the `busy` code while the last run is still going. */
export async function runScheduleNow(schedule: ScheduleId): Promise<void> {
	return invoke<void>('run_schedule_now', { schedule });
}

/** A schedule's newest runs, at most `limit` of them, the newest first, and what all its runs cost. */
export async function scheduleRuns(schedule: ScheduleId, limit: number): Promise<ScheduleRunsView> {
	return invoke<ScheduleRunsView>('schedule_runs', { schedule, limit });
}

/** When a rule would first run if saved now, and the rule in words. */
export async function schedulePreview(repeat: Repeat): Promise<SchedulePreview> {
	return invoke<SchedulePreview>('schedule_preview', { repeat });
}

/** Tells the core whether times are written on a 12-hour clock. */
export async function setHour12(hour12: boolean): Promise<void> {
	return invoke<void>('set_hour12', { hour12 });
}

/** Opens a conversation and marks its result as read. */
export async function openSession(session: SessionId): Promise<ThreadView> {
	return invoke<ThreadView>('open_session', { session });
}

/**
 * Starts a turn in a bot's current conversation. While a turn runs the message waits on it
 * instead. The reply arrives through `subscribe`.
 */
export async function send(session: SessionId, text: string): Promise<void> {
	return invoke<void>('send', { session, text });
}

/** Removes a message held for the next turn, before it is sent. */
export async function removeWaiting(session: SessionId, id: string): Promise<void> {
	return invoke<void>('remove_waiting', { session, id });
}

/**
 * Takes back the last turn and sends its message again, or `text` in its place. An edit sends
 * `attachments` in place of the message's own when given. Rejects with a sentence when the
 * backend can't take that turn back.
 */
export async function redo(
	session: SessionId,
	text: string | null,
	attachments: AttachmentId[] | null = null
): Promise<void> {
	return invoke<void>('redo', { session, text, attachments });
}

/** Where a new attachment goes: the draft, or the message being edited. */
export type AttachTo = 'draft' | 'edit';

/**
 * Attaches a file's bytes to a conversation. The bytes travel as the raw request body and the
 * details as headers. Rejects with the sentence to show when the file can't be attached.
 */
export async function attach(
	session: SessionId,
	file: { name: string; type: string; bytes: Uint8Array },
	to: AttachTo
): Promise<Attachment> {
	return invoke<Attachment>('attach', file.bytes, {
		headers: {
			'x-session': encodeURIComponent(session),
			'x-name': encodeURIComponent(file.name),
			'x-type': encodeURIComponent(file.type),
			'x-to': to
		}
	});
}

/** Takes an attachment out of the draft, or one added while editing. */
export async function removeAttachment(session: SessionId, id: AttachmentId): Promise<void> {
	return invoke<void>('remove_attachment', { session, id });
}

/** An attachment's bytes. */
export async function attachmentBytes(id: AttachmentId): Promise<ArrayBuffer> {
	return invoke<ArrayBuffer>('attachment', { id });
}

/** The files the person copied in a file manager, which a paste here carries only as paths. */
export async function copiedFiles(): Promise<CopiedFile[]> {
	return invoke<CopiedFile[]>('copied_files');
}

/** The bytes of a file `copiedFiles` listed. The core gives each only once. */
export async function copiedFileBytes(id: number): Promise<ArrayBuffer> {
	return invoke<ArrayBuffer>('copied_file', { id });
}

export async function stop(session: SessionId): Promise<void> {
	return invoke<void>('stop', { session });
}

export async function answer(
	session: SessionId,
	request: RequestId,
	answer: Answer
): Promise<void> {
	return invoke<void>('answer', { session, request, answer });
}

/** A conversation's requests and how each ended, newest first. */
export async function requestLog(session: SessionId): Promise<RequestLogView[]> {
	return invoke<RequestLogView[]>('request_log', { session });
}

export async function setDraft(session: SessionId, text: string): Promise<void> {
	return invoke<void>('set_draft', { session, text });
}

export async function prices(): Promise<PriceView[]> {
	return invoke<PriceView[]>('prices');
}

/** Sets a model's price. Amounts are dollars per million tokens as the user typed them. */
export async function setPrice(
	model: string,
	inputUsd: string,
	outputUsd: string,
	cachedInputUsd: string | null,
	billing: Billing
): Promise<void> {
	return invoke<void>('set_price', { model, inputUsd, outputUsd, cachedInputUsd, billing });
}

export async function deletePrice(model: string): Promise<void> {
	return invoke<void>('delete_price', { model });
}

/** A conversation's turns with what each cost, newest first. */
export async function usage(session: SessionId): Promise<TurnUsageView[]> {
	return invoke<TurnUsageView[]>('usage', { session });
}

/** The spend of one conversation across all its turns. */
export async function sessionSpend(session: SessionId): Promise<SpendView> {
	return invoke<SpendView>('session_spend', { session });
}

/** The spend of one bot across all its conversations, deleted ones included. */
export async function botSpend(bot: BotId): Promise<SpendView> {
	return invoke<SpendView>('bot_spend', { bot });
}

/** The spend of every bot from `sinceMs` on. */
export async function spendSince(sinceMs: number): Promise<SpendView> {
	return invoke<SpendView>('spend_since', { sinceMs });
}

/** The running version, and whether the app installs its own updates. */
export async function appInfo(): Promise<AppInfo> {
	return invoke<AppInfo>('app_info');
}

export async function updateSettings(): Promise<UpdateSettings> {
	return invoke<UpdateSettings>('update_settings');
}

export async function setUpdateSettings(settings: UpdateSettings): Promise<void> {
	return invoke<void>('set_update_settings', { settings });
}

/** The notification switches, and whether this system can show notifications at all. */
export async function notificationSettings(): Promise<NotificationSettingsView> {
	return invoke<NotificationSettingsView>('notification_settings');
}

export async function setNotificationSettings(settings: NotificationSettings): Promise<void> {
	return invoke<void>('set_notification_settings', { settings });
}

/** Replaces every bot's notification faces with this set. */
export async function setFaces(faces: BotFaces[]): Promise<void> {
	return invoke<void>('set_faces', { faces });
}

/** Tells the core which bot is shown, so its notification can close. */
export async function setBotOnScreen(bot: BotId | null): Promise<void> {
	return invoke<void>('set_bot_on_screen', { bot });
}

/** Shows a sample notification. Rejects with the desktop's reason when it refuses. */
export async function testNotification(): Promise<void> {
	return invoke<void>('test_notification');
}

/** Whether Mosspit keeps running without its window and starts at login, and what this system allows. */
export async function runningSettings(): Promise<RunningView> {
	return invoke<RunningView>('running_settings');
}

export async function setKeepRunning(on: boolean): Promise<void> {
	return invoke<void>('set_keep_running', { on });
}

/** Adds or removes the login entry. Resolves with whether it is there afterwards. */
export async function setStartAtLogin(on: boolean): Promise<boolean> {
	return invoke<boolean>('set_start_at_login', { on });
}

/** Ends the app. Unless `anyway`, resolves with the question to ask first when a bot is working. */
export async function quit(anyway: boolean): Promise<string | null> {
	return invoke<string | null>('quit', { anyway });
}

/** The block of details a problem report needs. It never holds messages, files, keys or addresses. */
export async function problemDetails(): Promise<string> {
	return invoke<string>('problem_details');
}

/** Shows the log folder in the file manager. */
export async function openLogFolder(): Promise<void> {
	return invoke<void>('open_log_folder');
}

/** Writes an error the window didn't catch to the log, cleaned and cut by the core. */
export async function reportWindowError(message: string, source: string, line: number, column: number): Promise<void> {
	return invoke<void>('report_window_error', { message, source, line, column });
}

/** What Mosspit finds of Codex at `path`, or where it usually is when `path` is empty. */
export async function codexStatus(path: string): Promise<CodexStatus> {
	return invoke<CodexStatus>('codex_status', { path });
}

/** Starts signing in to ChatGPT through Codex. The core opens the page in the browser. */
export async function codexSignIn(path: string): Promise<void> {
	return invoke<void>('codex_sign_in', { path });
}

export async function codexCancelSignIn(path: string): Promise<void> {
	return invoke<void>('codex_cancel_sign_in', { path });
}

/** Reads a ChatGPT backend's account and usage again, and returns its row. */
export async function codexCheck(backend: BackendId): Promise<BackendView> {
	return invoke<BackendView>('codex_check', { backend });
}

/** The models a ChatGPT backend's subscription offers, the default first. */
export async function codexModels(backend: BackendId): Promise<CodexModel[]> {
	return invoke<CodexModel[]>('codex_models', { backend });
}

/** What Mosspit finds of Claude Code at `path`, or where it usually is when `path` is empty. */
export async function claudeStatus(path: string): Promise<ClaudeStatus> {
	return invoke<ClaudeStatus>('claude_status', { path });
}

/** Reads a Claude Code backend's account again, and returns its row. */
export async function claudeCheck(backend: BackendId): Promise<BackendView> {
	return invoke<BackendView>('claude_check', { backend });
}

/** The models Claude Code offers, its default first. */
export async function claudeModels(backend: BackendId): Promise<ClaudeModel[]> {
	return invoke<ClaudeModel[]>('claude_models', { backend });
}

/**
 * What Mosspit finds of an agent. For a named one `path` is where it is, empty for the usual
 * places. For another agent `agent` is "other" and `path` its whole command line.
 */
export async function acpStatus(agent: string, path: string, label: string): Promise<AcpStatus> {
	return invoke<AcpStatus>('acp_status', { agent, path, label });
}

/** Asks a saved agent again whether it is there and signed in, and returns its row. */
export async function acpCheck(backend: BackendId): Promise<BackendView> {
	return invoke<BackendView>('acp_check', { backend });
}

/** The options a saved agent offers its sessions. Fails with the sign-in sentence when signed out. */
export async function acpOptions(backend: BackendId): Promise<AgentOption[]> {
	return invoke<AgentOption[]>('acp_options', { backend });
}

/** Opens the system's folder picker. Null when the person cancelled. */
export async function chooseFolder(): Promise<string | null> {
	return invoke<string | null>('choose_folder');
}

/** Writes what happened to an update to the log. */
export async function noteUpdate(note: UpdateNote): Promise<void> {
	return invoke<void>('note_update', { note });
}
