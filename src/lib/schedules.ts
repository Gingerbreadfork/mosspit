// Rules and words for schedules: when one next runs, where it stands, how a run ended, and
// the checks the schedule dialog makes before it can save.

import { clockText } from './core/fact';
import type { BotView, CatchUp, Repeat, RunView, ScheduleView } from './core/index';
import { attention, needsYou, stateWord, type Attention } from './hermes';

export const NAME_LIMIT = 60;
export const MESSAGE_LIMIT = 20_000;
export const MIN_MINUTES = 5;
export const MAX_MINUTES = 720;
export const MAX_SCHEDULES = 50;

const MINUTE = 60_000;
const DAY_NAMES = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const FULL_DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** Whether the system writes times on a 12-hour clock. */
export function systemHour12(): boolean {
	try {
		return new Intl.DateTimeFormat(undefined, { hour: 'numeric' }).resolvedOptions().hour12 === true;
	} catch {
		return false;
	}
}

/** A local time of day: "09:00" on a 24-hour clock, "9:00 AM" on a 12-hour one. */
export function timeText(ms: number, hour12: boolean): string {
	const date = new Date(ms);
	return clockText(date.getHours(), date.getMinutes(), hour12);
}

export { clockText };

/** Whole local days from `nowMs` to `ms`: 0 today, 1 tomorrow, -1 yesterday. */
function daysAway(ms: number, nowMs: number): number {
	const day = (t: number) => {
		const d = new Date(t);
		return Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
	};
	return Math.round((day(ms) - day(nowMs)) / (24 * 60 * MINUTE));
}

function dateText(ms: number, nowMs: number): string {
	const date = new Date(ms);
	const year = date.getFullYear() === new Date(nowMs).getFullYear() ? '' : ` ${date.getFullYear()}`;
	return `${date.getDate()} ${MONTHS[date.getMonth()]}${year}`;
}

/**
 * When something next happens, short, for the rail: "In 12 min", "Today 16:30",
 * "Tomorrow 09:00", "Mon 09:00", "3 Dec 14:00".
 */
export function nextRunShort(ms: number, nowMs: number, hour12: boolean): string {
	const minutes = Math.ceil((ms - nowMs) / MINUTE);
	if (minutes <= 1) return 'In 1 min';
	if (minutes < 60) return `In ${minutes} min`;
	const days = daysAway(ms, nowMs);
	const time = timeText(ms, hour12);
	if (days === 0) return `Today ${time}`;
	if (days === 1) return `Tomorrow ${time}`;
	if (days > 1 && days < 7) return `${DAY_NAMES[new Date(ms).getDay()]} ${time}`;
	return `${dateText(ms, nowMs)} ${time}`;
}

/**
 * When something happens or happened, to go in a sentence: "today at 09:00",
 * "tomorrow at 09:00", "yesterday at 09:00", "on Monday at 09:00", "on 3 Dec at 14:00".
 */
export function whenWords(ms: number, nowMs: number, hour12: boolean): string {
	const days = daysAway(ms, nowMs);
	const time = timeText(ms, hour12);
	if (days === 0) return `today at ${time}`;
	if (days === 1) return `tomorrow at ${time}`;
	if (days === -1) return `yesterday at ${time}`;
	if (days > 1 && days < 7) return `on ${FULL_DAYS[new Date(ms).getDay()]} at ${time}`;
	return `on ${dateText(ms, nowMs)} at ${time}`;
}

/** When a run ran, for the Runs tab: the time today, else the day and time. */
export function runTime(ms: number, nowMs: number, hour12: boolean): string {
	const days = daysAway(ms, nowMs);
	const time = timeText(ms, hour12);
	if (days === 0) return time;
	if (days === -1) return `Yesterday ${time}`;
	return `${dateText(ms, nowMs)} ${time}`;
}

/** A rule's words for the middle of a line. Day names keep their capital: "Mon and Fri at 09:00". */
export function ruleInLine(text: string): string {
	return !text || /^(Mon|Tue|Wed|Thu|Fri|Sat|Sun)/.test(text) ? text : text[0].toLowerCase() + text.slice(1);
}

/** The line under a schedule's name in the rail: the bot, then the rule. */
export function ruleLine(view: Pick<ScheduleView, 'bot_name' | 'rule_text'>): string {
	const rule = ruleInLine(view.rule_text);
	return view.bot_name ? `${view.bot_name}, ${rule}` : rule;
}

/** The rows of a schedule's runs that may need showing: the newest, and older ones awake. */
export function runRows(view: Pick<ScheduleView, 'row' | 'awake'>): BotView[] {
	return view.row ? [view.row, ...view.awake] : [...view.awake];
}

const PRIORITY = ['waiting', 'error', 'stop_unconfirmed', 'thinking', 'tool', 'done'] as const;

/** The run whose state the schedule's row shows: the one that most needs the person. */
export function shownRun(view: Pick<ScheduleView, 'row' | 'awake'>): BotView | undefined {
	const rows = runRows(view);
	for (const state of PRIORITY) {
		const found = rows.find((r) => r.state === state);
		if (found) return found;
	}
	return view.row ?? undefined;
}

export type RowTone = 'waiting' | 'live' | 'stuck' | 'done' | '';

/**
 * What the right of a schedule's row says: its run's state while that needs showing, else
 * "paused", else when it next runs.
 */
export function rowFact(view: ScheduleView, nowMs: number, hour12: boolean): { text: string; tone: RowTone } {
	const run = shownRun(view);
	if (run) {
		const state = stateWord(run.state);
		if (state) return { text: state.text, tone: state.tone === 'done' ? 'done' : state.tone };
		if (run.state === 'done') return { text: 'done', tone: 'done' };
	}
	if (view.paused) return { text: 'paused', tone: '' };
	if (view.next_due_ms !== null) return { text: nextRunShort(view.next_due_ms, nowMs, hour12), tone: '' };
	if (view.done) return { text: view.last?.kind === 'missed' ? 'missed' : 'ran once', tone: '' };
	return { text: '', tone: '' };
}

/** Whether a schedule's row needs the person, which makes it bold. */
export function scheduleNeedsYou(view: Pick<ScheduleView, 'row' | 'awake'>): boolean {
	return runRows(view).some((r) => needsYou(r.state));
}

/** What a closed Schedules heading says about runs under way or needing the person. */
export function schedulesAttention(views: readonly Pick<ScheduleView, 'row' | 'awake'>[]): Attention[] {
	return attention(views.flatMap(runRows));
}

/** The one quiet line above a schedule's transcript that says where things stand. */
export function standing(view: ScheduleView, nowMs: number, hour12: boolean): string {
	if (view.paused && view.pause_reason !== null) return `Paused after failing ${view.failures} times in a row.`;
	if (view.paused) return 'Paused.';
	const last = view.last_ran_ms;
	if (view.done) {
		if (last !== null) return `Ran once ${whenWords(last, nowMs, hour12)}.`;
		if (view.last?.kind === 'missed') return `Missed ${whenWords(view.last.due_ms, nowMs, hour12)}.`;
		return 'Done.';
	}
	const next = view.next_due_ms === null ? '' : whenWords(view.next_due_ms, nowMs, hour12);
	if (last === null) return next ? `Hasn't run yet. First run ${next}.` : "Hasn't run yet.";
	const ran = `Ran ${whenWords(last, nowMs, hour12)}.`;
	return next ? `${ran} Next run ${next}.` : ran;
}

/** How a run ended, in words: "Done", "Stuck: …", "Skipped: …", "Missed". */
export function endingWords(run: Pick<RunView, 'ending' | 'reason'>): string {
	switch (run.ending) {
		case 'working':
			return 'Working';
		case 'waiting':
			return 'Waiting on you';
		case 'finished':
			return 'Done';
		case 'stuck':
			return run.reason ? `Stuck: ${run.reason}` : 'Stuck';
		case 'stopped':
			return 'Stopped';
		case 'skipped':
			return run.reason ? `Skipped: ${run.reason}` : 'Skipped';
		case 'missed':
			return 'Missed';
	}
}

export type EndingTone = 'waiting' | 'live' | 'stuck' | '';

export function endingTone(run: Pick<RunView, 'ending'>): EndingTone {
	switch (run.ending) {
		case 'working':
			return 'live';
		case 'waiting':
			return 'waiting';
		case 'stuck':
			return 'stuck';
		default:
			return '';
	}
}

/** The note on a run that ran late, with when it was due: "Ran late, due 09:00". */
export function lateWords(run: Pick<RunView, 'late' | 'due_ms' | 'at_ms' | 'ending'>, hour12: boolean): string | null {
	if (!run.late || run.ending === 'missed' || run.ending === 'skipped') return null;
	const days = daysAway(run.due_ms, run.at_ms);
	const time = timeText(run.due_ms, hour12);
	if (days === 0) return `Ran late, due ${time}`;
	if (days === -1) return `Ran late, due yesterday ${time}`;
	return `Ran late, due ${dateText(run.due_ms, run.at_ms)} ${time}`;
}

/** Says that a list of runs leaves the older ones out. */
export function newestLine(listed: number, count: number): string {
	return `Only the newest ${listed.toLocaleString('en-US')} of ${count.toLocaleString('en-US')} runs are listed.`;
}

/** The question Delete schedule asks once. */
export function deleteQuestion(name: string, runs: number): string {
	if (runs === 0) return `Delete ${name}?`;
	return `Delete ${name} and its ${runs === 1 ? 'run' : `${runs} runs`}?`;
}

// The dialog

export type RepeatChoice = 'daily' | 'weekdays' | 'days' | 'hours' | 'minutes' | 'once';

export const REPEAT_CHOICES: { value: RepeatChoice; label: string }[] = [
	{ value: 'daily', label: 'Every day' },
	{ value: 'weekdays', label: 'Weekdays' },
	{ value: 'days', label: 'On chosen days' },
	{ value: 'hours', label: 'Every few hours' },
	{ value: 'minutes', label: 'Every few minutes' },
	{ value: 'once', label: 'Once' }
];

/** Monday first, numbered as the core numbers them: Monday 1 to Sunday 7. */
export const WEEK: { day: number; short: string; name: string }[] = [
	{ day: 1, short: 'Mon', name: 'Monday' },
	{ day: 2, short: 'Tue', name: 'Tuesday' },
	{ day: 3, short: 'Wed', name: 'Wednesday' },
	{ day: 4, short: 'Thu', name: 'Thursday' },
	{ day: 5, short: 'Fri', name: 'Friday' },
	{ day: 6, short: 'Sat', name: 'Saturday' },
	{ day: 7, short: 'Sun', name: 'Sunday' }
];

/** The dialog's fields as typed. Times are "HH:MM" and the date "YYYY-MM-DD", as the inputs give them. */
export interface ScheduleDraft {
	bot: string;
	name: string;
	message: string;
	choice: RepeatChoice;
	time: string;
	days: number[];
	everyHours: number;
	minutePast: number;
	everyMinutes: number;
	date: string;
	catchUp: CatchUp;
}

/** A fresh draft for a bot, at the next whole hour, which is also the date a Once starts on. */
export function blankDraft(bot: string, nowMs: number): ScheduleDraft {
	const next = new Date(nowMs);
	next.setHours(next.getHours() + 1, 0, 0, 0);
	return {
		bot,
		name: '',
		message: '',
		choice: 'weekdays',
		time: '09:00',
		days: [1, 3, 5],
		everyHours: 2,
		minutePast: 0,
		everyMinutes: 30,
		date: isoDate(next),
		catchUp: 'run_late'
	};
}

/** A schedule's fields as the dialog shows them, for editing. */
export function draftOf(view: ScheduleView, nowMs: number): ScheduleDraft {
	const draft: ScheduleDraft = { ...blankDraft(view.bot, nowMs), name: view.name, message: view.message, catchUp: view.catch_up };
	const r = view.repeat;
	draft.choice = r.kind;
	switch (r.kind) {
		case 'daily':
		case 'weekdays':
			draft.time = clockText(r.at.hour, r.at.minute, false);
			break;
		case 'days':
			draft.time = clockText(r.at.hour, r.at.minute, false);
			draft.days = [...r.days];
			break;
		case 'hours':
			draft.everyHours = r.every;
			draft.minutePast = r.minute;
			break;
		case 'minutes':
			draft.everyMinutes = r.every;
			break;
		case 'once':
			draft.time = clockText(r.at.hour, r.at.minute, false);
			draft.date = `${r.on.year}-${String(r.on.month).padStart(2, '0')}-${String(r.on.day).padStart(2, '0')}`;
			break;
	}
	return draft;
}

function isoDate(date: Date): string {
	return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
}

function parseTime(text: string): { hour: number; minute: number } | null {
	const m = /^(\d{1,2}):(\d{2})$/.exec(text.trim());
	if (!m) return null;
	const hour = Number(m[1]);
	const minute = Number(m[2]);
	return hour <= 23 && minute <= 59 ? { hour, minute } : null;
}

function parseDate(text: string): { year: number; month: number; day: number } | null {
	const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text.trim());
	if (!m) return null;
	const [year, month, day] = [Number(m[1]), Number(m[2]), Number(m[3])];
	const check = new Date(year, month - 1, day);
	if (check.getFullYear() !== year || check.getMonth() !== month - 1 || check.getDate() !== day) return null;
	return { year, month, day };
}

const isWhole = (n: number, min: number, max: number) => Number.isInteger(n) && n >= min && n <= max;

/** The rule a draft stands for, or why it can't be one yet. */
export function repeatOf(draft: ScheduleDraft): { repeat: Repeat } | { reason: string } {
	const at = parseTime(draft.time);
	switch (draft.choice) {
		case 'daily':
		case 'weekdays':
			return at ? { repeat: { kind: draft.choice, at } } : { reason: 'Choose a time.' };
		case 'days': {
			if (draft.days.length === 0) return { reason: 'Choose at least one day.' };
			if (!at) return { reason: 'Choose a time.' };
			return { repeat: { kind: 'days', days: [...draft.days].sort((a, b) => a - b), at } };
		}
		case 'hours':
			if (!isWhole(draft.everyHours, 1, 24)) return { reason: 'Choose every 1 to 24 hours.' };
			if (!isWhole(draft.minutePast, 0, 59)) return { reason: 'Choose 0 to 59 minutes past the hour.' };
			return { repeat: { kind: 'hours', every: draft.everyHours, minute: draft.minutePast } };
		case 'minutes':
			if (!Number.isInteger(draft.everyMinutes)) return { reason: 'Choose how many minutes.' };
			if (draft.everyMinutes < MIN_MINUTES) return { reason: `The shortest is ${MIN_MINUTES} minutes.` };
			if (draft.everyMinutes > MAX_MINUTES) return { reason: `The longest is ${MAX_MINUTES} minutes. For longer, use every few hours.` };
			return { repeat: { kind: 'minutes', every: draft.everyMinutes } };
		case 'once': {
			const on = parseDate(draft.date);
			if (!on) return { reason: 'Choose a date.' };
			if (!at) return { reason: 'Choose a time.' };
			return { repeat: { kind: 'once', on, at } };
		}
	}
}

/**
 * Why the dialog can't save yet, or null when it can. `nextDue` is when the rule would first
 * run, from the core, and null when it never would.
 */
export function whyNot(draft: ScheduleDraft, nextDue: number | null | undefined): string | null {
	if (!draft.bot) return 'Choose a bot.';
	const name = draft.name.trim();
	if (!name) return 'Give it a name.';
	if ([...name].length > NAME_LIMIT) return `A name can be at most ${NAME_LIMIT} characters.`;
	if (!draft.message.trim()) return 'Write the message to send.';
	if ([...draft.message.trim()].length > MESSAGE_LIMIT) return 'A message can be at most 20,000 characters.';
	const rule = repeatOf(draft);
	if ('reason' in rule) return rule.reason;
	if (nextDue === null) return "Choose a time that hasn't passed yet.";
	return null;
}

/** The line under the rule that says when it would first run: "Next run tomorrow at 09:00." */
export function nextRunLine(nextDue: number | null | undefined, nowMs: number, hour12: boolean): string {
	if (nextDue === undefined) return '';
	if (nextDue === null) return 'That time has passed.';
	return `Next run ${whenWords(nextDue, nowMs, hour12)}.`;
}

const OPEN_KEY = 'mosspit.schedules-open';

/** Whether the Schedules section was left open. */
export function storedSchedulesOpen(): boolean {
	try {
		return localStorage.getItem(OPEN_KEY) === 'true';
	} catch {
		return false;
	}
}

export function storeSchedulesOpen(open: boolean) {
	try {
		localStorage.setItem(OPEN_KEY, String(open));
	} catch {
		// Without storage the section simply opens closed next time.
	}
}
