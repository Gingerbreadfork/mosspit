import { afterEach, describe, expect, it } from 'vitest';
import { isUnencrypted } from './address';
import { clockText, clockTime, elapsed, fact, requestFact, setTwelveHour, shorten } from './fact';
import type { BotView } from './index';

type Row = Pick<BotView, 'state' | 'state_since_ms' | 'detail' | 'stopping'>;

const since = new Date(2026, 10, 28, 9, 5, 0).getTime();
const row = (over: Partial<Row>): Row => ({ state: 'idle', state_since_ms: since, detail: null, stopping: false, ...over });

describe('fact', () => {
	it('shows what a waiting bot needs', () => {
		expect(fact(row({ state: 'waiting', detail: 'approve git push' }), since)).toEqual({ text: 'approve git push', tone: 'waiting' });
		expect(fact(row({ state: 'waiting' }), since)).toEqual({ text: 'needs you', tone: 'waiting' });
	});

	it('counts up while thinking or running a tool', () => {
		expect(fact(row({ state: 'thinking' }), since + 31_000)).toEqual({ text: 'thinking', time: '0:31', tone: '' });
		expect(fact(row({ state: 'tool' }), since + 242_900)).toEqual({ text: 'running a tool', time: '4:02', tone: '' });
	});

	it('says stopping while a stop is pending on an active turn', () => {
		for (const state of ['thinking', 'tool', 'waiting'] as const) {
			expect(fact(row({ state, stopping: true }), since)).toEqual({ text: 'stopping', tone: '' });
		}
		expect(fact(row({ state: 'done', stopping: true }), since).time).toBe('09:05');
	});

	it('shows the error or a plain word when stuck', () => {
		expect(fact(row({ state: 'error', detail: 'Backend returned 429' }), since)).toEqual({ text: 'Backend returned 429', tone: 'stuck' });
		expect(fact(row({ state: 'error' }), since)).toEqual({ text: 'stuck', tone: 'stuck' });
		expect(fact(row({ state: 'stop_unconfirmed' }), since)).toEqual({ text: 'stop not confirmed', tone: 'stuck' });
	});

	it('shows when a bot finished, and nothing for a resting one', () => {
		expect(fact(row({ state: 'done' }), since + 3_600_000)).toEqual({ text: 'done', time: '09:05', tone: '' });
		expect(fact(row({ state: 'idle' }), since)).toEqual({ text: '', tone: '' });
	});

	it('cuts long details to one short line', () => {
		const long = 'The backend refused the request\nbecause the rate limit was reached for this key';
		const text = fact(row({ state: 'error', detail: long }), since).text;
		expect(text.length).toBeLessThanOrEqual(40);
		expect(text.endsWith('…')).toBe(true);
		expect(text).not.toContain('\n');
	});
});

describe('requestFact', () => {
	it('is the command an approval is about, on one line', () => {
		const approval = { kind: 'approval' as const, summary: 'wants to run a command in its folder.' };
		expect(requestFact({ ...approval, command: 'pnpm build' })).toEqual({ text: 'pnpm build', code: true });
		expect(requestFact({ ...approval, command: '\nset -e\nrm -rf dist\n' })).toEqual({ text: 'set -e …', code: true });
	});

	it('is the question asked, without the word that leads into it', () => {
		const question = { kind: 'question' as const, command: null };
		expect(requestFact({ ...question, summary: 'asks: Friday or Monday?' })).toEqual({ text: 'Friday or Monday?', code: false });
	});

	it('cuts a long command so the name keeps its room', () => {
		const command = 'python3 scripts/scale.py soups --from 4 --to 10 --write';
		const text = requestFact({ kind: 'approval', summary: '', command })?.text ?? '';
		expect(text.length).toBeLessThanOrEqual(40);
		expect(text.startsWith('python3 scripts/scale.py')).toBe(true);
	});

	it('is nothing without a command or a question, so the detail stands', () => {
		expect(requestFact(undefined)).toBeNull();
		expect(requestFact({ kind: 'approval', summary: 'wants to run a command.', command: null })).toBeNull();
		expect(requestFact({ kind: 'question', summary: 'has a question.', command: null })).toBeNull();
	});
});

describe('formatting helpers', () => {
	it('formats elapsed time and never goes negative', () => {
		expect(elapsed(0, 59_999)).toBe('0:59');
		expect(elapsed(0, 3_725_000)).toBe('62:05');
		expect(elapsed(10_000, 0)).toBe('0:00');
	});

	it('uses a 24-hour clock', () => {
		expect(clockTime(new Date(2026, 0, 1, 17, 3).getTime())).toBe('17:03');
		expect(clockTime(new Date(2026, 0, 1, 0, 0).getTime())).toBe('00:00');
	});

	it('leaves short text alone', () => {
		expect(shorten('  approve   push ')).toBe('approve push');
	});
});

describe('isUnencrypted', () => {
	it('flags plain HTTP to another machine only', () => {
		expect(isUnencrypted('http://192.168.1.20:8642')).toBe(true);
		expect(isUnencrypted('https://example.com/v1')).toBe(false);
		expect(isUnencrypted('http://localhost:11434/v1')).toBe(false);
		expect(isUnencrypted('http://127.0.0.1:8642')).toBe(false);
		expect(isUnencrypted('http://[::1]:8642')).toBe(false);
		expect(isUnencrypted('not an address')).toBe(false);
	});
});

describe('the clock times are written on', () => {
	const at = (hour: number, minute: number) => new Date(2026, 10, 28, hour, minute).getTime();

	afterEach(() => setTwelveHour(false));

	it('is the 24-hour clock until the app says otherwise', () => {
		expect(clockTime(at(16, 5))).toBe('16:05');
		expect(clockTime(at(0, 0))).toBe('00:00');
	});

	it('follows the system onto a 12-hour clock everywhere a time is written', () => {
		setTwelveHour(true);
		expect(clockTime(at(16, 5))).toBe('4:05 PM');
		expect(clockTime(at(0, 0))).toBe('12:00 AM');
		expect(clockTime(at(12, 30))).toBe('12:30 PM');
		expect(fact({ state: 'done', state_since_ms: at(9, 7), detail: null, stopping: false }, at(9, 8)).time).toBe('9:07 AM');
	});

	it('can be asked for either clock outright', () => {
		expect(clockText(9, 0, false)).toBe('09:00');
		expect(clockText(9, 0, true)).toBe('9:00 AM');
	});
});
