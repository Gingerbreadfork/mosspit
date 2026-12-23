// The app's live state, kept in step with the core.

import { MAX_ATTACHMENTS, roomFor, TOO_MANY } from './attach/intake';
import { prepare } from './attach/prepare';
import { seed } from './attach/urls';
import * as core from './core/api';
import { nextMidnight, startOfDay } from './core/cost';
import { isTimed, setTwelveHour } from './core/fact';
import type {
	AcpStatus,
	AgentOption,
	AgentSettings,
	Answer,
	Attachment,
	AttachmentId,
	BackendKind,
	BackendView,
	Billing,
	BotId,
	BotView,
	ClaudeModel,
	ClaudeStatus,
	CodexModel,
	CodexSettings,
	CodexStatus,
	CommandError,
	ConversationView,
	GroupId,
	GroupView,
	HermesConversationView,
	HermesSectionView,
	IdentityView,
	PendingView,
	PriceView,
	Probe,
	RemoteConversationView,
	Repeat,
	RequestId,
	RequestLogView,
	RunView,
	ScheduleId,
	SchedulePreview,
	ScheduleView,
	SessionId,
	SpendView,
	ThreadItem,
	TurnUsageView,
	ViewUpdate
} from './core/index';
import { applyNumbered, applyReturned, applyWaiting, NO_LAST_TURN, withReturned, type ThreadState } from './core/patches';
import { toError } from './errors';
import { refresh as refreshListing } from './hermes.svelte';
import { runRows, systemHour12 } from './schedules';
import { isTrial, trialRow, trialThread } from './trial.svelte';

export { toError };

const DRAFT_DELAY = 400;
/** How many of a schedule's runs are listed at first, and how many more Show older adds. */
const RUNS_AT_ONCE = 200;

interface Usage {
	session: SessionId | null;
	turns: TurnUsageView[];
	total: SpendView | null;
	/** Why the turns couldn't be loaded. */
	error: string;
}

function emptyUsage(session: SessionId | null): Usage {
	return { session, turns: [], total: null, error: '' };
}

interface RequestLog {
	session: SessionId | null;
	entries: RequestLogView[];
	/** Why the log couldn't be loaded. */
	error: string;
}

function emptyLog(session: SessionId | null): RequestLog {
	return { session, entries: [], error: '' };
}

interface Runs {
	schedule: ScheduleId | null;
	runs: RunView[];
	/** How many runs there have been, which can be more than are listed. */
	count: number;
	/** How many runs to ask for, more after each Show older. */
	limit: number;
	total: SpendView | null;
	loaded: boolean;
	/** Why the runs couldn't be loaded. */
	error: string;
}

function emptyRuns(schedule: ScheduleId | null): Runs {
	return { schedule, runs: [], count: 0, limit: RUNS_AT_ONCE, total: null, loaded: false, error: '' };
}

/** A conversation a Hermes server holds from elsewhere, open in the conversation pane. */
export interface RemoteOpen {
	backend: string;
	handle: string;
	/** The agent's name and look, for the header and its replies. */
	name: string;
	look: string;
	conversation: RemoteConversationView;
	items: ThreadItem[];
	loaded: boolean;
	/** Why it couldn't be read or continued. */
	error: string;
	continuing: boolean;
}

const emptyThread = (): ThreadState => ({
	items: [],
	request: null,
	draft: '',
	attachments: [],
	loaded: false,
	lastSeq: 0,
	lastTurn: NO_LAST_TURN,
	waiting: [],
	waitingRev: 0
});

/**
 * Each conversation's thread, by session. A thread is replaced whole whenever it changes and
 * is never made deeply reactive, so a long conversation costs no more to update than a short one.
 */
export class Threads {
	#all = $state.raw<Record<SessionId, ThreadState>>({});

	get(id: SessionId): ThreadState | undefined {
		return this.#all[id];
	}

	set(id: SessionId, thread: ThreadState) {
		this.#all = { ...this.#all, [id]: thread };
	}

	/** Replaces some of a thread's fields, starting from an empty thread when there is none. */
	change(id: SessionId, fields: Partial<ThreadState>) {
		this.set(id, { ...(this.#all[id] ?? emptyThread()), ...fields });
	}

	delete(id: SessionId) {
		if (!(id in this.#all)) return;
		const rest = { ...this.#all };
		delete rest[id];
		this.#all = rest;
	}
}

export const app = $state({
	bots: [] as BotView[],
	/** Every group of bots, in the person's order. */
	groups: [] as GroupView[],
	/** Every Hermes server's section, with Mosspit's own conversations in each. */
	hermes: [] as HermesSectionView[],
	/** The conversation from elsewhere on screen, when one is. */
	remote: null as RemoteOpen | null,
	/** Every schedule, the oldest first. */
	schedules: [] as ScheduleView[],
	/** The schedule on screen. Its run shown is `selectedId`, which is null before any run. */
	scheduleId: null as ScheduleId | null,
	/** The row of an older run opened from the Runs tab, which the schedule's view doesn't carry. */
	olderRun: null as BotView | null,
	/** The runs of the schedule on screen, newest first. */
	runs: emptyRuns(null),
	/** Whether times are written on a 12-hour clock, as the system does. */
	hour12: false,
	backends: [] as BackendView[],
	threads: new Threads(),
	prices: [] as PriceView[],
	/** Spend since local midnight. */
	spend: null as SpendView | null,
	/** The turns of the selected bot's current conversation, newest first, and their total. */
	usage: emptyUsage(null),
	/** The selected bot's spend across all its conversations. */
	botSpend: { bot: null as BotId | null, spend: null as SpendView | null },
	/** Every request waiting on you, across all bots, oldest first. */
	pending: [] as PendingView[],
	/** The requests of the selected bot's current conversation, newest first. */
	requestLog: emptyLog(null),
	selectedId: null as BotId | null,
	/** A rejected command, shown above the composer until the next keystroke. */
	lastError: '',
	/** Files still being read for each conversation's composer, in the order they came. */
	reading: {} as Record<SessionId, Reading[]>,
	/** Counts saved edits, so views of a bot's identity know to reload. */
	edits: 0,
	/** False until a snapshot has arrived. */
	ready: false,
	/** The time live counters draw from. Ticks only while a bot is working. */
	now: Date.now()
});

/** A file being read, shown as a chip until it is attached or refused. */
export interface Reading {
	key: string;
	name: string;
}

/** Where files go: the draft, or the message being edited, which keeps its own list. */
export interface AttachTarget {
	to: core.AttachTo;
	list: () => readonly Attachment[];
	add: (attachment: Attachment) => void;
}

const draftTimers = new Map<SessionId, ReturnType<typeof setTimeout>>();
/** Each conversation's files are read one after another, so they attach in the order given. */
const intake = new Map<SessionId, Promise<void>>();
let readingKey = 0;
type ThreadUpdate = Extract<ViewUpdate, { type: 'thread' | 'waiting' }>;
/** Updates that arrived while a thread was being opened, kept until its reply lands. */
const held = new Map<SessionId, ThreadUpdate[]>();
/** Requests whose answer is on its way to the core. */
const answering = new Set<string>();
/** Requests the core took an answer for, until they no longer wait. */
const answered = new Set<string>();
let ticker: ReturnType<typeof setInterval> | undefined;
let tickEvery = 0;
let midnight: ReturnType<typeof setTimeout> | undefined;


/** The rows of Mosspit's own Hermes section conversations, which are treated as bots' rows. */
export function sectionRows(): BotView[] {
	return app.hermes.flatMap((s) => s.agents.flatMap((a) => a.conversations.map((c) => c.row)));
}

/** The rows of schedules' runs: each newest run, older runs awake, and an older run opened. */
export function scheduleRows(): BotView[] {
	const rows = app.schedules.flatMap(runRows);
	const older = app.olderRun;
	return older && !rows.some((r) => r.id === older.id) ? [...rows, older] : rows;
}

/** Every row that can be selected: the bots, the Hermes section conversations, then runs. */
export function allRows(): BotView[] {
	return [...app.bots, ...sectionRows(), ...scheduleRows()];
}

/** The schedule a run's row belongs to. */
export function scheduleOf(id: string): ScheduleView | undefined {
	const found = app.schedules.find((s) => runRows(s).some((r) => r.id === id));
	if (found) return found;
	return app.olderRun?.id === id ? app.schedules.find((s) => s.id === app.scheduleId) : undefined;
}

export function selectedSchedule(): ScheduleView | undefined {
	return app.scheduleId ? app.schedules.find((s) => s.id === app.scheduleId) : undefined;
}

/** The section conversation a row stands for, with its server and agent. */
export function sectionOf(id: string): { section: HermesSectionView; handle: string; view: HermesConversationView } | undefined {
	for (const section of app.hermes) {
		for (const agent of section.agents) {
			const view = agent.conversations.find((c) => c.row.id === id);
			if (view) return { section, handle: agent.handle, view };
		}
	}
	return undefined;
}

export function selectedBot(): BotView | undefined {
	return allRows().find((b) => b.id === app.selectedId);
}

/** The conversation the selected bot is on. */
function selectedConversation(): SessionId | undefined {
	return selectedBot()?.conversation;
}

/** The first bot waiting on you, else the first bot. */
function firstBot(): BotView | undefined {
	return allRows().find((b) => b.state === 'waiting') ?? app.bots[0];
}

/** Ticks every second while a bot works, and every half minute while schedules say when they next run. */
function syncTicker() {
	app.now = Date.now();
	const every = allRows().some((b) => isTimed(b.state)) ? 1000 : app.schedules.length > 0 ? 30_000 : 0;
	if (every === tickEvery) return;
	clearInterval(ticker);
	ticker = every ? setInterval(() => (app.now = Date.now()), every) : undefined;
	tickEvery = every;
}

function setBots(bots: BotView[]) {
	const shown = selectedConversation();
	app.bots = bots;
	syncTicker();
	const selected = selectedBot();
	if (app.selectedId && !selected) {
		const next = firstBot();
		if (next) select(next.id);
		else app.selectedId = null;
	} else if (selected && shown && selected.conversation !== shown) {
		select(selected.id);
	}
}

function setSchedules(schedules: ScheduleView[]) {
	const before = selectedSchedule();
	app.schedules = schedules;
	syncTicker();
	const id = app.scheduleId;
	if (!id) return;
	const view = selectedSchedule();
	if (!view) {
		app.scheduleId = null;
		app.olderRun = null;
		const next = firstBot();
		if (next) select(next.id);
		else app.selectedId = null;
		return;
	}
	// Whoever was looking at the newest run, or at none, follows a run that has just started.
	const wasNewest = app.selectedId === null || before?.row?.id === app.selectedId;
	if (view.row && view.row.id !== app.selectedId && wasNewest) select(view.row.id);
	else refreshRuns(id);
}

function setHermes(sections: HermesSectionView[]) {
	app.hermes = sections;
	syncTicker();
	if (app.selectedId && !selectedBot()) {
		const next = firstBot();
		if (next) select(next.id);
		else app.selectedId = null;
	}
}

/** Puts a section conversation the core returned into its section, ahead of the update that will follow. */
function keepSectionConversation(backend: string, handle: string, view: HermesConversationView) {
	const agent = app.hermes.find((s) => s.backend === backend)?.agents.find((a) => a.handle === handle);
	if (agent && !agent.conversations.some((c) => c.row.id === view.row.id)) agent.conversations.unshift(view);
}

function onUpdate(update: ViewUpdate) {
	switch (update.type) {
		case 'bots':
			setBots(update.bots);
			break;
		case 'hermes':
			setHermes(update.sections);
			break;
		case 'schedules':
			setSchedules(update.schedules);
			break;
		case 'groups':
			app.groups = update.groups;
			break;
		case 'backends':
			app.backends = update.backends;
			break;
		case 'trial':
			trialRow(update.bot);
			break;
		case 'thread': {
			if (isTrial(update.session)) {
				trialThread(update);
				break;
			}
			held.get(update.session)?.push(update);
			applyUpdate(update);
			break;
		}
		case 'waiting':
			held.get(update.session)?.push(update);
			applyUpdate(update);
			break;
		case 'returned': {
			// The stored draft already has them. This keeps anything typed since it was saved.
			const next = applyReturned(app.threads.get(update.session), update.text, update.attachments);
			if (next?.loaded) {
				app.threads.set(update.session, next);
				saveDraft(update.session, next.draft);
			}
			break;
		}
		case 'pending':
			app.pending = update.requests;
			forgetAnswered();
			{
				const shown = selectedConversation();
				if (shown) refreshRequestLog(shown);
			}
			break;
		case 'moment':
			// Moments are for the shell's notifications.
			break;
		case 'usage_changed':
			refreshSpend();
			if (update.session === selectedConversation()) {
				refreshUsage(update.session);
				if (!sectionOf(app.selectedId!) && !app.scheduleId) refreshBotSpend(app.selectedId!);
			}
			if (app.scheduleId) refreshRuns(app.scheduleId);
			break;
	}
}

/** Reloads today's spend, and again at the next local midnight. */
async function refreshSpend() {
	const now = Date.now();
	clearTimeout(midnight);
	midnight = setTimeout(refreshSpend, nextMidnight(now) - now + 1000);
	try {
		app.spend = await core.spendSince(startOfDay(now));
	} catch {
		app.spend = null;
	}
}

/** Reloads a conversation's turns and total, if it is still the one shown. */
async function refreshUsage(id: SessionId) {
	try {
		const [turns, total] = await Promise.all([core.usage(id), core.sessionSpend(id)]);
		if (selectedConversation() === id) app.usage = { session: id, turns, total, error: '' };
	} catch (error) {
		if (selectedConversation() === id) app.usage = { ...emptyUsage(id), error: toError(error).message };
	}
}

/** Reloads a bot's spend across its conversations, if it is still the one shown. */
async function refreshBotSpend(bot: BotId) {
	try {
		const spend = await core.botSpend(bot);
		if (app.selectedId === bot) app.botSpend = { bot, spend };
	} catch {
		if (app.selectedId === bot) app.botSpend = { bot, spend: null };
	}
}

/** Reloads a schedule's runs, if it is still the one shown. The older run open keeps its row fresh. */
async function refreshRuns(id: ScheduleId) {
	const limit = app.runs.limit;
	// A list asked for before more runs were wanted would be too short.
	const wanted = () => app.scheduleId === id && app.runs.limit === limit;
	try {
		const { runs, count, total } = await core.scheduleRuns(id, limit);
		if (!wanted()) return;
		app.runs = { schedule: id, runs, count, limit, total, loaded: true, error: '' };
		const older = app.olderRun;
		const fresh = older ? runs.find((r) => r.row?.id === older.id)?.row : undefined;
		if (fresh) app.olderRun = fresh;
	} catch (error) {
		if (wanted()) app.runs = { ...emptyRuns(id), limit, error: toError(error).message };
	}
}

/** Lists more of the shown schedule's runs, going further back. */
export async function showOlderRuns() {
	if (!app.scheduleId) return;
	app.runs.limit += RUNS_AT_ONCE;
	await refreshRuns(app.scheduleId);
}

/** Reloads a conversation's requests, if it is still the one shown. */
async function refreshRequestLog(id: SessionId) {
	try {
		const entries = await core.requestLog(id);
		if (selectedConversation() === id) app.requestLog = { session: id, entries, error: '' };
	} catch (error) {
		if (selectedConversation() === id) app.requestLog = { ...emptyLog(id), error: toError(error).message };
	}
}

async function refreshPrices() {
	try {
		app.prices = await core.prices();
	} catch {
		app.prices = [];
	}
}

/** Applies a thread update unless the thread already includes it. */
function applyUpdate(update: ThreadUpdate) {
	const thread = app.threads.get(update.session);
	const next =
		update.type === 'thread'
			? applyNumbered(thread, update.seq, update.patches)
			: applyWaiting(thread, update.waiting, update.rev);
	if (next && next !== thread) app.threads.set(update.session, next);
}

/** Loads the demo core in a plain browser, then follows the core's updates. */
export async function start() {
	if (!core.inTauri) {
		const { installDemo } = await import('./core/demo');
		installDemo();
	}
	try {
		const snapshot = await core.subscribe(onUpdate);
		app.backends = snapshot.backends;
		app.pending = snapshot.pending;
		app.hermes = snapshot.hermes;
		app.schedules = snapshot.schedules;
		app.groups = snapshot.groups;
		// One clock for every time on screen: the one the system uses.
		app.hour12 = systemHour12();
		setTwelveHour(app.hour12);
		core.setHour12(app.hour12).catch(() => {});
		setBots(snapshot.bots);
		const first = firstBot();
		if (first) select(first.id);
		refreshSpend();
		refreshPrices();
	} catch (error) {
		app.lastError = toError(error).message;
	} finally {
		app.ready = true;
	}
}

/** Shows a bot. Always opens its current conversation, which marks its result as read. */
export async function select(bot: BotId) {
	const id = allRows().find((b) => b.id === bot)?.conversation;
	if (!id) return;
	if (app.usage.session !== id) app.usage = emptyUsage(id);
	if (app.requestLog.session !== id) app.requestLog = emptyLog(id);
	if (app.botSpend.bot !== bot) app.botSpend = { bot, spend: null };
	const schedule = scheduleOf(bot);
	if (schedule?.id !== app.scheduleId) {
		app.runs = emptyRuns(schedule?.id ?? null);
		app.olderRun = null;
	}
	app.scheduleId = schedule?.id ?? null;
	app.selectedId = bot;
	app.remote = null;
	app.lastError = '';
	refreshUsage(id);
	if (schedule) refreshRuns(schedule.id);
	else if (!sectionOf(bot)) refreshBotSpend(bot);
	refreshRequestLog(id);
	// The reply and the update stream travel separately, so updates are held until the reply lands.
	if (!held.has(id)) held.set(id, []);
	try {
		const view = await core.openSession(id);
		const local = app.threads.get(id);
		// Text typed here wins over the stored draft, which may be older.
		const keepDraft = local && (local.loaded || draftTimers.has(id));
		app.threads.set(id, {
			items: view.items,
			request: view.request,
			draft: keepDraft ? local.draft : view.draft,
			attachments: view.draft_attachments,
			loaded: true,
			lastSeq: view.last_seq,
			lastTurn: view.last_turn,
			waiting: view.waiting,
			waitingRev: view.waiting_rev
		});
		for (const update of held.get(id) ?? []) applyUpdate(update);
	} catch (error) {
		if (selectedConversation() === id) app.lastError = toError(error).message;
	} finally {
		held.delete(id);
	}
}

function thread(id: SessionId): ThreadState {
	return app.threads.get(id) ?? emptyThread();
}

/** Updates the draft at once and saves it once typing pauses. */
export function setDraft(text: string) {
	const id = selectedConversation();
	if (!id) return;
	app.lastError = '';
	saveDraft(id, text);
}

function saveDraft(id: SessionId, text: string) {
	app.threads.change(id, { draft: text });
	clearTimeout(draftTimers.get(id));
	draftTimers.set(
		id,
		setTimeout(() => {
			draftTimers.delete(id);
			core.setDraft(id, text).catch((error) => {
				if (selectedConversation() === id) app.lastError = toError(error).message;
			});
		}, DRAFT_DELAY)
	);
}

/** Sends the draft's text and attachments, once any files still being read are attached. */
export async function send(text: string) {
	const id = selectedConversation();
	if (!id) return;
	app.lastError = '';
	await intake.get(id);
	const t = thread(id);
	if (!text.trim() && t.attachments.length === 0) return;
	const before = t.draft;
	const attached = t.attachments;
	// The core clears the stored draft when it accepts a message.
	clearTimeout(draftTimers.get(id));
	draftTimers.delete(id);
	app.threads.change(id, { draft: '', attachments: [] });
	try {
		await core.send(id, text);
	} catch (error) {
		unsend(id, before, attached);
		if (selectedConversation() === id) app.lastError = toError(error).message;
	}
}

/** Puts a message the core refused back in the composer, ahead of anything typed or attached since. */
function unsend(id: SessionId, text: string, attached: readonly Attachment[]) {
	const current = app.threads.get(id);
	if (!current) return;
	// The core still has the message's files in the draft, so each is shown again, once.
	const since = current.attachments.filter((a) => !attached.some((b) => b.id === a.id));
	app.threads.change(id, { attachments: [...attached, ...since] });
	saveDraft(id, withReturned(current.draft, text.trim()));
}

/** Where files go when nothing is being edited: the selected conversation's draft. */
export function draftTarget(): AttachTarget | undefined {
	const id = selectedConversation();
	if (!id) return undefined;
	return {
		to: 'draft',
		list: () => app.threads.get(id)?.attachments ?? [],
		add: (attachment) => {
			const t = app.threads.get(id);
			if (t && !t.attachments.some((a) => a.id === attachment.id)) {
				app.threads.set(id, { ...t, attachments: [...t.attachments, attachment] });
			}
		}
	};
}

/**
 * The files the person copied in a file manager, read by the shell and wrapped as files. One
 * that can't be read says why on the error line and is left out.
 */
export async function copiedAsFiles(): Promise<File[]> {
	const listed = await core.copiedFiles();
	const files: File[] = [];
	for (const { id, name } of listed) {
		try {
			files.push(new File([await core.copiedFileBytes(id)], name));
		} catch (error) {
			app.lastError = toError(error).message;
		}
	}
	return files;
}

/**
 * Reads files and attaches them to the selected conversation, one after another. Each shows as
 * a reading chip at once; one that can't be attached says why on the error line.
 */
export function attachFiles(files: readonly File[], target: AttachTarget): Promise<void> {
	const id = selectedConversation();
	if (!id || files.length === 0) return Promise.resolve();
	app.lastError = '';
	const reading = app.reading[id] ?? [];
	const room = MAX_ATTACHMENTS - target.list().length - reading.length;
	if (room <= 0) {
		app.lastError = TOO_MANY;
		return Promise.resolve();
	}
	const taken = files.slice(0, room).map((file) => ({ file, key: `r${++readingKey}` }));
	app.reading[id] = [...reading, ...taken.map(({ file, key }) => ({ key, name: file.name }))];
	const run = async () => {
		for (const { file, key } of taken) await attachOne(id, file, key, target);
		if (files.length > room) refuse(id, TOO_MANY);
	};
	const next = (intake.get(id) ?? Promise.resolve()).then(run);
	intake.set(id, next);
	next.finally(() => {
		if (intake.get(id) === next) intake.delete(id);
	});
	return next;
}

async function attachOne(id: SessionId, file: File, key: string, target: AttachTarget) {
	try {
		const outcome = await prepare(file);
		if (!outcome.ok) return refuse(id, outcome.reason);
		const prepared = outcome.file;
		const room = roomFor(target.list(), prepared.kind, prepared.bytes.length);
		if (room) return refuse(id, room);
		const attachment = await core.attach(id, prepared, target.to);
		if (attachment.kind === 'image') seed(attachment, prepared.bytes);
		target.add(attachment);
	} catch (error) {
		refuse(id, toError(error).message);
	} finally {
		app.reading[id] = (app.reading[id] ?? []).filter((r) => r.key !== key);
	}
}

/** Resolves once the selected conversation's files have all been read and attached. */
export function filesRead(): Promise<void> {
	const id = selectedConversation();
	return (id && intake.get(id)) || Promise.resolve();
}

function refuse(id: SessionId, reason: string) {
	if (selectedConversation() === id) app.lastError = reason;
}

/** Takes an attachment out of the selected conversation's draft. */
export async function removeAttachment(attachmentId: AttachmentId) {
	const id = selectedConversation();
	if (!id) return;
	const before = thread(id).attachments;
	app.threads.change(id, { attachments: before.filter((a) => a.id !== attachmentId) });
	app.lastError = '';
	try {
		await core.removeAttachment(id, attachmentId);
	} catch (error) {
		const current = app.threads.get(id);
		if (current && !current.attachments.some((a) => a.id === attachmentId)) {
			app.threads.change(id, { attachments: before });
		}
		if (selectedConversation() === id) app.lastError = toError(error).message;
	}
}

/** Deletes an attachment added while editing that the edit has dropped. */
export function discardAttachment(session: SessionId, attachmentId: AttachmentId) {
	// The core drops any it still has at the next start.
	core.removeAttachment(session, attachmentId).catch(() => {});
}

/** Removes a message held for the next turn, showing any refusal above the composer. */
export async function removeWaiting(id: string) {
	const session = selectedConversation();
	if (!session) return;
	try {
		await core.removeWaiting(session, id);
	} catch (error) {
		if (selectedConversation() === session) app.lastError = toError(error).message;
	}
}

/**
 * Takes back the last turn and sends its message again, or `text` in its place.
 * Returns false when the core refused, with its reason above the composer.
 */
export async function redo(text: string | null, attachments: AttachmentId[] | null = null): Promise<boolean> {
	const id = selectedConversation();
	if (!id) return false;
	app.lastError = '';
	await intake.get(id);
	try {
		await core.redo(id, text, attachments);
		return true;
	} catch (error) {
		if (selectedConversation() === id) app.lastError = toError(error).message;
		return false;
	}
}

export function canStop(bot: BotView | undefined): boolean {
	return !!bot && ['thinking', 'tool', 'waiting', 'stop_unconfirmed'].includes(bot.state);
}

export async function stop() {
	const bot = selectedBot();
	if (!bot || !canStop(bot)) return;
	try {
		await core.stop(bot.conversation);
	} catch (error) {
		app.lastError = toError(error).message;
	}
}

/** Answers the selected bot's waiting request, showing any error above the composer. */
export async function answer(choice: Answer) {
	const id = selectedConversation();
	const request = id ? app.threads.get(id)?.request : null;
	if (!id || !request) return;
	try {
		await answerRequest(id, request.id, choice);
	} catch (error) {
		if (selectedConversation() === id) app.lastError = (error as CommandError).message;
	}
}

/** Answers a request in any conversation. A second answer to the same request is ignored. Throws a `CommandError`. */
export async function answerRequest(session: SessionId, request: RequestId, choice: Answer) {
	const key = `${session}/${request}`;
	if (answering.has(key) || answered.has(key)) return;
	answering.add(key);
	try {
		await core.answer(session, request, choice);
		answered.add(key);
		forgetAnswered();
	} catch (error) {
		throw toError(error);
	} finally {
		answering.delete(key);
	}
}

/** Forgets the answered requests that no longer wait, so one that comes with the same id can be answered. */
function forgetAnswered() {
	const waiting = new Set(app.pending.map((p) => `${p.session}/${p.request.id}`));
	for (const key of answered) if (!waiting.has(key)) answered.delete(key);
}

// The calls below throw a `CommandError` so the dialogs can show its message.

async function call<T>(run: () => Promise<T>): Promise<T> {
	try {
		return await run();
	} catch (error) {
		throw toError(error);
	}
}

export function testBackend(kind: BackendKind, address: string, key: string | null): Promise<Probe> {
	return call(() => core.testBackend(kind, address, key));
}

export async function addBackend(
	kind: BackendKind,
	label: string,
	address: string,
	key: string | null,
	agent: string | null = null
) {
	const view = await call(() => core.addBackend(kind, label, address, key, agent));
	if (!app.backends.some((b) => b.id === view.id)) app.backends.push(view);
	return view;
}

export async function updateBackend(id: string, label: string, address: string, key: string | null, forgetKey: boolean) {
	const view = await call(() => core.updateBackend(id, label, address, key, forgetKey));
	app.backends = app.backends.map((b) => (b.id === view.id ? view : b));
	return view;
}

export async function removeBackend(id: string) {
	await call(() => core.removeBackend(id));
	app.backends = app.backends.filter((b) => b.id !== id);
}

export async function setBackendNote(id: string, on: boolean, note: string) {
	const view = await call(() => core.setBackendNote(id, on, note));
	app.backends = app.backends.map((b) => (b.id === view.id ? view : b));
	return view;
}

export function loadModels(backend: string): Promise<string[]> {
	return call(() => core.models(backend));
}

export async function newBot(
	backend: string,
	handle: string,
	name: string,
	model: string | null,
	identity: core.Identity,
	codex: CodexSettings | null = null,
	agent: AgentSettings | null = null,
	group: GroupId | null = null
) {
	const bot = await call(() => core.newBot(backend, handle, name, model, 'desk', identity, codex, agent, group));
	if (!app.bots.some((b) => b.id === bot.id)) setBots([...app.bots, bot]);
	await select(bot.id);
	return bot;
}

export async function editBot(
	id: BotId,
	backend: string,
	handle: string,
	name: string,
	model: string | null,
	identity: core.Identity,
	codex: CodexSettings | null = null,
	agent: AgentSettings | null = null
) {
	const bot = await call(() => core.editBot(id, backend, handle, name, model, identity, codex, agent));
	setBots(app.bots.map((b) => (b.id === bot.id ? bot : b)));
	app.edits += 1;
	return bot;
}

/** Makes a group at the end of the list. Throws a `CommandError` that says why it can't. */
export async function newGroup(name: string) {
	const group = await call(() => core.newGroup(name));
	if (!app.groups.some((g) => g.id === group.id)) app.groups = [...app.groups, group];
	return group;
}

export async function renameGroup(id: GroupId, name: string) {
	const group = await call(() => core.renameGroup(id, name));
	app.groups = app.groups.map((g) => (g.id === group.id ? group : g));
	return group;
}

/** Deletes a group. Its bots stay, in no group. */
export async function deleteGroup(id: GroupId) {
	await call(() => core.deleteGroup(id));
	setBots(app.bots.map((b) => (b.group === id ? { ...b, group: null } : b)));
	app.groups = app.groups.filter((g) => g.id !== id);
}

export async function orderGroups(ids: GroupId[]) {
	app.groups = await call(() => core.orderGroups(ids));
}

/** Puts a bot in a group, or in none. */
export async function setBotGroup(id: BotId, group: GroupId | null) {
	const bot = await call(() => core.setBotGroup(id, group));
	setBots(app.bots.map((b) => (b.id === bot.id ? bot : b)));
	return bot;
}

/** Moves a bot to another backend or model. Throws a `CommandError` that says why it can't. */
export async function moveBot(
	id: BotId,
	backend: string,
	model: string | null,
	options: Record<string, string> | null = null
) {
	const bot = await call(() => core.moveBot(id, backend, model, null, options));
	setBots(app.bots.map((b) => (b.id === bot.id ? bot : b)));
	app.edits += 1;
	return bot;
}

/** Sets a bot's thinking effort. Throws a `CommandError` that says why it can't. */
export async function chooseEffort(id: BotId, effort: string) {
	const bot = await call(() => core.setEffort(id, effort));
	setBots(app.bots.map((b) => (b.id === bot.id ? bot : b)));
	return bot;
}

/** Sets a bot's thinking effort from the message box, where a refusal shows above it. */
export async function setEffort(id: BotId, effort: string) {
	app.lastError = '';
	try {
		await chooseEffort(id, effort);
	} catch (error) {
		app.lastError = toError(error).message;
	}
}

export function loadCodexModels(backend: string): Promise<CodexModel[]> {
	return call(() => core.codexModels(backend));
}

export function codexStatus(path: string): Promise<CodexStatus> {
	return call(() => core.codexStatus(path));
}

export function codexSignIn(path: string): Promise<void> {
	return call(() => core.codexSignIn(path));
}

export function codexCancelSignIn(path: string): Promise<void> {
	return call(() => core.codexCancelSignIn(path));
}

/** Reads a ChatGPT backend's account and usage again. */
export async function codexCheck(id: string) {
	const view = await call(() => core.codexCheck(id));
	app.backends = app.backends.map((b) => (b.id === view.id ? view : b));
	return view;
}

export function loadClaudeModels(backend: string): Promise<ClaudeModel[]> {
	return call(() => core.claudeModels(backend));
}

export function claudeStatus(path: string): Promise<ClaudeStatus> {
	return call(() => core.claudeStatus(path));
}

/** Reads a Claude Code backend's account again. */
export async function claudeCheck(id: string) {
	const view = await call(() => core.claudeCheck(id));
	app.backends = app.backends.map((b) => (b.id === view.id ? view : b));
	return view;
}

export function acpStatus(agent: string, path: string, label: string): Promise<AcpStatus> {
	return call(() => core.acpStatus(agent, path, label));
}

/** Asks a saved agent again whether it is there and signed in. */
export async function acpCheck(id: string) {
	const view = await call(() => core.acpCheck(id));
	app.backends = app.backends.map((b) => (b.id === view.id ? view : b));
	return view;
}

export function loadAgentOptions(backend: string): Promise<AgentOption[]> {
	return call(() => core.acpOptions(backend));
}

export function chooseFolder(): Promise<string | null> {
	return call(() => core.chooseFolder());
}

export function getIdentity(id: BotId): Promise<IdentityView> {
	return call(() => core.identity(id));
}

export function composeIdentity(
	name: string,
	role: string,
	instructions: string,
	backend: string | null
): Promise<string | null> {
	return call(() => core.composeIdentity(name, role, instructions, backend));
}

export async function deleteBot(id: BotId) {
	const conversation = app.bots.find((b) => b.id === id)?.conversation;
	await call(() => core.deleteBot(id));
	if (conversation) forget(conversation);
	setBots(app.bots.filter((b) => b.id !== id));
}

/** Drops a deleted conversation's local thread and any draft still waiting to be saved. */
function forget(session: SessionId) {
	clearTimeout(draftTimers.get(session));
	draftTimers.delete(session);
	app.threads.delete(session);
}

/** Puts a bot the core returned into the list, which opens its conversation if that changed. */
function replaceBot(view: BotView) {
	setBots(app.bots.map((b) => (b.id === view.id ? view : b)));
}

/** Starts a fresh conversation for the selected bot and opens it. */
export async function newConversation() {
	const bot = selectedBot();
	if (!bot) return;
	replaceBot(await call(() => core.newConversation(bot.id)));
}

/** The selected bot's conversations, the most recently active first. */
export function listConversations(bot: BotId): Promise<ConversationView[]> {
	return call(() => core.conversations(bot));
}

/** Opens one of the selected bot's conversations. */
export async function openConversation(session: SessionId) {
	const bot = selectedBot();
	if (!bot || bot.conversation === session) return;
	replaceBot(await call(() => core.openConversation(bot.id, session)));
}

export async function deleteConversation(session: SessionId) {
	const view = await call(() => core.deleteConversation(session));
	forget(session);
	replaceBot(view);
}

export async function setPrice(
	model: string,
	inputUsd: string,
	outputUsd: string,
	cachedInputUsd: string | null,
	billing: Billing
) {
	await call(() => core.setPrice(model, inputUsd, outputUsd, cachedInputUsd, billing));
	await refreshPrices();
}

export async function deletePrice(model: string) {
	await call(() => core.deletePrice(model));
	app.prices = app.prices.filter((p) => p.model !== model);
}

// Hermes sections

/** Shows a conversation a Hermes server holds from elsewhere, read from the server. */
export async function openRemote(backend: string, handle: string, conversation: RemoteConversationView, agent: { name: string; look: string }) {
	app.selectedId = null;
	app.scheduleId = null;
	app.lastError = '';
	const open: RemoteOpen = { backend, handle, ...agent, conversation, items: [], loaded: false, error: '', continuing: false };
	app.remote = open;
	const isShown = () => app.remote?.conversation.id === conversation.id && app.remote.backend === backend;
	try {
		const items = await core.hermesRead(backend, handle, conversation.id);
		if (isShown() && app.remote) Object.assign(app.remote, { items, loaded: true });
	} catch (error) {
		if (isShown() && app.remote) app.remote.error = toError(error).message;
	}
}

/** Continues the conversation from elsewhere on screen as a copy, and opens the copy. Returns false when refused. */
export async function continueRemote(): Promise<boolean> {
	const open = app.remote;
	if (!open || open.continuing) return false;
	open.continuing = true;
	open.error = '';
	try {
		const view = await core.hermesContinue(open.backend, open.handle, open.conversation.id);
		keepSectionConversation(open.backend, open.handle, view);
		refreshListing(open.backend, open.handle);
		await select(view.row.id);
		return true;
	} catch (error) {
		if (app.remote === open) open.error = toError(error).message;
		return false;
	} finally {
		open.continuing = false;
	}
}

/** Starts a plain conversation with a Hermes agent and opens it. Throws a `CommandError`. */
export async function newHermesConversation(backend: string, handle: string) {
	const view = await call(() => core.hermesNew(backend, handle));
	keepSectionConversation(backend, handle, view);
	await select(view.row.id);
}

/** Removes one of Mosspit's own section conversations. Throws a `CommandError`. */
export async function removeHermesConversation(id: string) {
	await call(() => core.hermesRemove(id));
	forget(id);
	setHermes(
		app.hermes.map((s) => ({
			...s,
			agents: s.agents.map((a) => ({ ...a, conversations: a.conversations.filter((c) => c.row.id !== id) }))
		}))
	);
}

export function addHermesBot(backend: string, handle: string, key: string | null): Promise<void> {
	return call(() => core.hermesAddBot(backend, handle, key));
}

export function removeHermesBot(backend: string, handle: string): Promise<void> {
	return call(() => core.hermesRemoveBot(backend, handle));
}

// Schedules

/** Shows a schedule: its newest run's conversation, or its empty state before any run. */
export function selectSchedule(id: ScheduleId) {
	const view = app.schedules.find((s) => s.id === id);
	if (!view) return;
	if (view.row) {
		app.olderRun = null;
		select(view.row.id);
		return;
	}
	if (app.scheduleId !== id) app.runs = emptyRuns(id);
	app.scheduleId = id;
	app.olderRun = null;
	app.selectedId = null;
	app.remote = null;
	app.lastError = '';
	refreshRuns(id);
}

/** Opens one of the shown schedule's runs from the Runs tab. A skipped or missed one has no conversation. */
export function openRun(run: RunView) {
	const row = run.row;
	if (!row) return;
	const view = selectedSchedule();
	if (view && !runRows(view).some((r) => r.id === row.id)) app.olderRun = row;
	select(row.id);
}

function keepSchedule(view: ScheduleView) {
	const at = app.schedules.findIndex((s) => s.id === view.id);
	if (at === -1) app.schedules = [...app.schedules, view];
	else app.schedules[at] = view;
}

/** Makes a schedule and shows it. Throws a `CommandError`. */
export async function newSchedule(fields: core.ScheduleFields) {
	const view = await call(() => core.newSchedule(fields));
	keepSchedule(view);
	selectSchedule(view.id);
	return view;
}

/** Changes a schedule. Throws a `CommandError`. */
export async function editSchedule(id: ScheduleId, fields: core.ScheduleFields) {
	keepSchedule(await call(() => core.editSchedule(id, fields)));
}

/** Deletes a schedule and its runs. Throws a `CommandError`. */
export async function deleteSchedule(id: ScheduleId) {
	await call(() => core.deleteSchedule(id));
	setSchedules(app.schedules.filter((s) => s.id !== id));
}

/** Pauses or resumes the schedule on screen, showing any refusal above the composer. */
export async function setPaused(id: ScheduleId, paused: boolean) {
	app.lastError = '';
	try {
		keepSchedule(await (paused ? core.pauseSchedule(id) : core.resumeSchedule(id)));
	} catch (error) {
		if (app.scheduleId === id) app.lastError = toError(error).message;
	}
}

/** Starts a run of the schedule on screen at once, showing any refusal above the composer. */
export async function runNow(id: ScheduleId) {
	app.lastError = '';
	try {
		await core.runScheduleNow(id);
	} catch (error) {
		if (app.scheduleId === id) app.lastError = toError(error).message;
	}
}

/** When a rule would first run if saved now. Throws a `CommandError` saying what to change. */
export function schedulePreview(repeat: Repeat): Promise<SchedulePreview> {
	return call(() => core.schedulePreview(repeat));
}
