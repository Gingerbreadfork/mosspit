import { describe, expect, it } from 'vitest';
import type { BotView, HermesConversationView, RemoteConversationView, RunState } from './core/index';
import {
	attention,
	fieldAfterRefusal,
	filterRows,
	firstRows,
	fromSource,
	keyToSend,
	needsYou,
	ownLine,
	sectionRows,
	sourceName,
	stateWord,
	whenActive
} from './hermes';

const at = (y: number, mo: number, d: number, h: number, mi: number) => new Date(y, mo, d, h, mi).getTime();

function own(id: string, title: string, updated: number, state: RunState = 'idle', continuedFrom = ''): HermesConversationView {
	const row = { id, conversation: id, title, state, state_since_ms: updated } as BotView;
	return { row, remote_id: null, continued_from: continuedFrom, created_at_ms: updated, updated_at_ms: updated };
}

function remote(id: string, title: string, lastActive: number, source = 'cli'): RemoteConversationView {
	return { id, source, title, message_count: 4, started_at_ms: lastActive - 1000, last_active_ms: lastActive };
}

describe('sourceName', () => {
	it('names the sources Hermes uses in plain words', () => {
		expect(sourceName('cli')).toBe('Command line');
		expect(sourceName('local')).toBe('Command line');
		expect(sourceName('oneshot')).toBe('Command line');
		expect(sourceName('desktop')).toBe('Desktop');
		expect(sourceName('telegram')).toBe('Telegram');
		expect(sourceName('discord')).toBe('Discord');
		expect(sourceName('slack')).toBe('Slack');
		expect(sourceName('dashboard')).toBe('Dashboard');
		expect(sourceName('hermes_browser')).toBe('Browser');
		expect(sourceName('api_server')).toBe('Mosspit');
	});

	it('shows anything else as the server wrote it, with a capital', () => {
		expect(sourceName('cron')).toBe('Cron');
		expect(sourceName('whatsapp')).toBe('Whatsapp');
		expect(sourceName('home_assistant')).toBe('Home assistant');
		expect(sourceName('')).toBe('Elsewhere');
	});
});

describe('fromSource', () => {
	it('names a source as a sentence would', () => {
		expect(fromSource('cli')).toBe('from the command line');
		expect(fromSource('oneshot')).toBe('from the command line');
		expect(fromSource('desktop')).toBe('from Hermes Desktop');
		expect(fromSource('telegram')).toBe('from Telegram');
		expect(fromSource('dashboard')).toBe('from the dashboard');
		expect(fromSource('hermes_browser')).toBe('from the browser');
		expect(fromSource('api_server')).toBe('from Mosspit');
		expect(fromSource('home_assistant')).toBe('from Home assistant');
	});
});

describe('attention', () => {
	it('says nothing when every conversation rests', () => {
		expect(attention([{ state: 'idle' }, { state: 'idle' }])).toEqual([]);
	});

	it('counts what needs the person or is under way, each in its own tone', () => {
		const rows: { state: RunState }[] = [
			{ state: 'waiting' },
			{ state: 'thinking' },
			{ state: 'tool' },
			{ state: 'error' },
			{ state: 'stop_unconfirmed' },
			{ state: 'done' },
			{ state: 'idle' }
		];
		expect(attention(rows)).toEqual([
			{ text: '1 waiting', tone: 'waiting' },
			{ text: '2 working', tone: 'live' },
			{ text: '2 stuck', tone: 'stuck' },
			{ text: '1 done', tone: 'done' }
		]);
	});
});

describe('sectionRows', () => {
	it('puts Mosspit’s own and those from elsewhere together, newest first', () => {
		const rows = sectionRows(
			[own('h1', 'Prune images', 300), own('h2', '', 100)],
			[remote('cli-1', 'Refactor the upload worker', 400), remote('tg-1', 'Groceries', 200, 'telegram')]
		);
		expect(rows.map((r) => [r.kind, r.id])).toEqual([
			['remote', 'cli-1'],
			['own', 'h1'],
			['remote', 'tg-1'],
			['own', 'h2']
		]);
	});
});

describe('filterRows', () => {
	const rows = sectionRows([own('h1', 'Prune docker images', 3), own('h2', '', 1)], [remote('c1', 'Why is the cron job failing', 2)]);

	it('narrows by title and ignores case and spaces around the words', () => {
		expect(filterRows(rows, '  CRON ').map((r) => r.id)).toEqual(['c1']);
		expect(filterRows(rows, 'docker').map((r) => r.id)).toEqual(['h1']);
	});

	it('matches an untitled conversation by the words it shows', () => {
		expect(filterRows(rows, 'new conv').map((r) => r.id)).toEqual(['h2']);
	});

	it('keeps every row when nothing is typed', () => {
		expect(filterRows(rows, '')).toHaveLength(3);
	});
});

describe('firstRows', () => {
	const rows = sectionRows([], Array.from({ length: 10 }, (_, i) => remote(`r${i}`, `Chat ${i}`, 100 - i)));

	it('shows six at first and counts the rest', () => {
		const { shown, hidden } = firstRows(rows, false);
		expect(shown.map((r) => r.id)).toEqual(['r0', 'r1', 'r2', 'r3', 'r4', 'r5']);
		expect(hidden).toBe(4);
	});

	it('shows them all when asked, or when there are six or fewer', () => {
		expect(firstRows(rows, true)).toEqual({ shown: rows, hidden: 0 });
		expect(firstRows(rows.slice(0, 6), false).hidden).toBe(0);
	});
});

describe('whenActive', () => {
	const now = at(2026, 10, 28, 15, 0);

	it('gives the time today, then yesterday, then days ago, then the date', () => {
		expect(whenActive(at(2026, 10, 28, 9, 5), now)).toBe('09:05');
		expect(whenActive(at(2026, 10, 27, 23, 0), now)).toBe('Yesterday');
		expect(whenActive(at(2026, 10, 26, 8, 0), now)).toBe('2 days ago');
		expect(whenActive(at(2026, 10, 20, 8, 0), now)).toBe('20 Nov');
		expect(whenActive(at(2025, 11, 31, 8, 0), now)).toBe('31 Dec 2025');
	});
});

describe('ownLine and stateWord', () => {
	it('says where one of Mosspit’s own came from', () => {
		expect(ownLine('')).toBe('Mosspit');
		expect(ownLine('desktop')).toBe('Continued in Mosspit');
		expect(ownLine('oneshot')).toBe('Continued in Mosspit');
	});

	it('names the states that replace the time', () => {
		expect(stateWord('waiting')).toEqual({ text: 'waiting on you', tone: 'waiting' });
		expect(stateWord('thinking')).toEqual({ text: 'thinking', tone: 'live' });
		expect(stateWord('tool')).toEqual({ text: 'running a tool', tone: 'live' });
		expect(stateWord('error')).toEqual({ text: 'stuck', tone: 'stuck' });
		expect(stateWord('done')).toBeNull();
		expect(stateWord('idle')).toBeNull();
	});
});

describe('needsYou', () => {
	it('is true for a row the person should look at', () => {
		for (const s of ['waiting', 'error', 'stop_unconfirmed', 'done'] as RunState[]) expect(needsYou(s)).toBe(true);
		for (const s of ['idle', 'thinking', 'tool'] as RunState[]) expect(needsYou(s)).toBe(false);
	});
});

describe('the add form', () => {
	it('sends the typed key, or none so the server’s own is used', () => {
		expect(keyToSend('  rk-123 ')).toBe('rk-123');
		expect(keyToSend('   ')).toBeNull();
		expect(keyToSend('')).toBeNull();
	});

	it('puts the cursor on the key when the key was the trouble', () => {
		expect(fieldAfterRefusal('unauthorized', false)).toBe('key');
		expect(fieldAfterRefusal('invalid', false)).toBe('handle');
		expect(fieldAfterRefusal('unreachable', false)).toBe('handle');
		expect(fieldAfterRefusal('invalid', true)).toBe('key');
	});
});
