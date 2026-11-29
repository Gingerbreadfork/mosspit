// Rules and words for the Hermes sections of the rail.

import { clockTime } from './core/fact';
import type { BotView, ErrorCode, HermesConversationView, RemoteConversationView, RunState } from './core/index';

/** How many conversations an agent shows before "Show all". */
export const SHOWN_AT_FIRST = 6;

const SOURCE_NAMES: Record<string, string> = {
	cli: 'Command line',
	local: 'Command line',
	oneshot: 'Command line',
	desktop: 'Desktop',
	telegram: 'Telegram',
	discord: 'Discord',
	slack: 'Slack',
	dashboard: 'Dashboard',
	hermes_browser: 'Browser',
	api_server: 'Mosspit'
};

/** Where a conversation came from, in plain words. An unknown source is shown as written, with a capital. */
export function sourceName(source: string): string {
	const known = SOURCE_NAMES[source.toLowerCase()];
	if (known) return known;
	const words = source.replace(/[_-]+/g, ' ').trim();
	return words ? words[0].toUpperCase() + words.slice(1) : 'Elsewhere';
}

const SOURCE_PHRASES: Record<string, string> = {
	cli: 'the command line',
	local: 'the command line',
	oneshot: 'the command line',
	desktop: 'Hermes Desktop',
	dashboard: 'the dashboard',
	hermes_browser: 'the browser'
};

/** Where a conversation came from, as said inside a sentence: "from the command line". */
export function fromSource(source: string): string {
	return `from ${SOURCE_PHRASES[source.toLowerCase()] ?? sourceName(source)}`;
}

/** The key one agent's list is kept under: its server and handle, empty for the default agent. */
export function agentKey(backend: string, handle: string): string {
	return `${backend}/${handle}`;
}

export type AttentionTone = 'waiting' | 'live' | 'stuck' | 'done';

export interface Attention {
	text: string;
	tone: AttentionTone;
}

const ATTENTION: { word: string; tone: AttentionTone; states: readonly RunState[] }[] = [
	{ word: 'waiting', tone: 'waiting', states: ['waiting'] },
	{ word: 'working', tone: 'live', states: ['thinking', 'tool'] },
	{ word: 'stuck', tone: 'stuck', states: ['error', 'stop_unconfirmed'] },
	{ word: 'done', tone: 'done', states: ['done'] }
];

/**
 * What a closed section's header says about the conversations in it that need the person or
 * are under way, such as "1 waiting". A done conversation counts until it is opened.
 */
export function attention(rows: readonly Pick<BotView, 'state'>[]): Attention[] {
	return ATTENTION.map(({ word, tone, states }) => ({
		n: rows.filter((r) => states.includes(r.state)).length,
		word,
		tone
	}))
		.filter((a) => a.n > 0)
		.map(({ n, word, tone }) => ({ text: `${n} ${word}`, tone }));
}

/** One row of an agent's list: one of Mosspit's own conversations, or one held elsewhere. */
export type SectionRow =
	| { kind: 'own'; id: string; title: string; activeMs: number; view: HermesConversationView }
	| { kind: 'remote'; id: string; title: string; activeMs: number; view: RemoteConversationView };

/** Mosspit's own conversations and those held elsewhere together, the most recently active first. */
export function sectionRows(
	own: readonly HermesConversationView[],
	remote: readonly RemoteConversationView[]
): SectionRow[] {
	const rows: SectionRow[] = [
		...own.map((view): SectionRow => ({
			kind: 'own',
			id: view.row.id,
			title: view.row.title,
			activeMs: view.updated_at_ms,
			view
		})),
		...remote.map((view): SectionRow => ({
			kind: 'remote',
			id: view.id,
			title: view.title,
			activeMs: view.last_active_ms,
			view
		}))
	];
	return rows.sort((a, b) => b.activeMs - a.activeMs || a.id.localeCompare(b.id));
}

/** The rows whose title holds the words typed in the rail's search box. */
export function filterRows(rows: readonly SectionRow[], query: string): SectionRow[] {
	const q = query.trim().toLowerCase();
	if (!q) return [...rows];
	return rows.filter((row) => (row.title || 'New conversation').toLowerCase().includes(q));
}

/** The rows shown before "Show all", and how many more there are. */
export function firstRows(rows: readonly SectionRow[], showAll: boolean): { shown: SectionRow[]; hidden: number } {
	if (showAll || rows.length <= SHOWN_AT_FIRST) return { shown: [...rows], hidden: 0 };
	return { shown: rows.slice(0, SHOWN_AT_FIRST), hidden: rows.length - SHOWN_AT_FIRST };
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DAY = 24 * 60 * 60 * 1000;

/** When a conversation was last active: the time today, then "Yesterday", days ago within a week, then the date. */
export function whenActive(ms: number, nowMs: number): string {
	const day = (t: number) => {
		const d = new Date(t);
		d.setHours(0, 0, 0, 0);
		return d.getTime();
	};
	const days = Math.round((day(nowMs) - day(ms)) / DAY);
	if (days <= 0) return clockTime(ms);
	if (days === 1) return 'Yesterday';
	if (days < 7) return `${days} days ago`;
	const date = new Date(ms);
	const year = date.getFullYear() === new Date(nowMs).getFullYear() ? '' : ` ${date.getFullYear()}`;
	return `${date.getDate()} ${MONTHS[date.getMonth()]}${year}`;
}

/** The line under one of Mosspit's own conversations. */
export function ownLine(continuedFrom: string): string {
	return continuedFrom ? 'Continued in Mosspit' : 'Mosspit';
}

/** The words shown in place of the time while a conversation is under way or needs the person. */
export function stateWord(state: RunState): Attention | null {
	switch (state) {
		case 'thinking':
			return { text: 'thinking', tone: 'live' };
		case 'tool':
			return { text: 'running a tool', tone: 'live' };
		case 'waiting':
			return { text: 'waiting on you', tone: 'waiting' };
		case 'error':
		case 'stop_unconfirmed':
			return { text: 'stuck', tone: 'stuck' };
		default:
			return null;
	}
}

/** Whether a conversation's row needs the person: waiting, stuck, or done and unread. Its title is then bold. */
export function needsYou(state: RunState): boolean {
	return state === 'waiting' || state === 'error' || state === 'stop_unconfirmed' || state === 'done';
}

/** The key the add form sends: what was typed, or null for the server's own. */
export function keyToSend(typed: string): string | null {
	const key = typed.trim();
	return key ? key : null;
}

/**
 * Where the cursor goes when the server refuses the form: the key field when the bot needs a
 * key or refused the one entered, else the handle field. A form with its handle fixed only has
 * the key field.
 */
export function fieldAfterRefusal(code: ErrorCode, handleFixed: boolean): 'key' | 'handle' {
	return code === 'unauthorized' || handleFixed ? 'key' : 'handle';
}
