import { describe, expect, it } from 'vitest';
import {
	busyNote,
	busyReason,
	deleteBotQuestion,
	isBusy,
	isEmptyConversation,
	newConversation,
	row,
	stateWords
} from './conversations';
import type { RunState } from './core/index';

const at = (y: number, mo: number, d: number, h: number, mi: number) => new Date(y, mo, d, h, mi).getTime();

describe('isBusy', () => {
	it('is true only while a turn runs', () => {
		const busy: RunState[] = ['thinking', 'tool', 'waiting', 'stop_unconfirmed'];
		const resting: RunState[] = ['idle', 'done', 'error'];
		for (const s of busy) expect(isBusy(s)).toBe(true);
		for (const s of resting) expect(isBusy(s)).toBe(false);
	});
});

describe('busyReason', () => {
	it('uses the core sentence for working and waiting', () => {
		expect(busyReason('Reed', 'thinking')).toBe('Reed is still working on this conversation.');
		expect(busyReason('Reed', 'tool')).toBe('Reed is still working on this conversation.');
		expect(busyReason('Reed', 'stop_unconfirmed')).toBe('Reed is still working on this conversation.');
		expect(busyReason('Fern', 'waiting')).toBe('Fern is waiting on you in this conversation.');
	});

	it('is null at rest', () => {
		expect(busyReason('Reed', 'done')).toBeNull();
		expect(busyReason('Reed', 'error')).toBeNull();
	});
});

describe('busyNote', () => {
	it('explains why other conversations cannot be opened', () => {
		expect(busyNote('Sedge', 'thinking')).toBe(
			'Sedge is working on the open conversation. Others can be opened when it is done.'
		);
		expect(busyNote('Fern', 'waiting')).toBe(
			'Fern is waiting on you in the open conversation. Others can be opened when it is done.'
		);
		expect(busyNote('Wren', 'idle')).toBeNull();
	});
});

describe('newConversation', () => {
	it('is enabled when at rest and the open conversation has something in it', () => {
		expect(newConversation('Reed', 'done', false)).toEqual({ enabled: true, reason: null });
	});

	it('is disabled without a reason while the open conversation is empty', () => {
		expect(newConversation('Reed', 'idle', true)).toEqual({ enabled: false, reason: null });
	});

	it('gives the busy reason first', () => {
		expect(newConversation('Fern', 'waiting', false)).toEqual({
			enabled: false,
			reason: 'Fern is waiting on you in this conversation.'
		});
		expect(newConversation('Sedge', 'thinking', true).reason).toBe('Sedge is still working on this conversation.');
	});
});

describe('isEmptyConversation', () => {
	it('needs both no title and no items', () => {
		expect(isEmptyConversation('', 0)).toBe(true);
		expect(isEmptyConversation('Fix the test', 0)).toBe(false);
		expect(isEmptyConversation('', 2)).toBe(false);
	});
});

describe('stateWords', () => {
	it('names the states that are not resting', () => {
		expect(stateWords('thinking')).toEqual({ text: 'working', tone: 'live' });
		expect(stateWords('tool')).toEqual({ text: 'working', tone: 'live' });
		expect(stateWords('waiting')).toEqual({ text: 'waiting on you', tone: 'waiting' });
		expect(stateWords('error')).toEqual({ text: 'stuck', tone: 'stuck' });
		expect(stateWords('stop_unconfirmed')).toEqual({ text: 'stuck', tone: 'stuck' });
		expect(stateWords('idle')).toBeNull();
		expect(stateWords('done')).toBeNull();
	});
});

describe('row', () => {
	const now = at(2026, 10, 28, 15, 0);

	it('shows the time alone today and the date on other days', () => {
		expect(row({ title: 'Fix it', updated_at_ms: at(2026, 10, 28, 9, 5), state: 'done' }, now).time).toBe('09:05');
		expect(row({ title: 'Fix it', updated_at_ms: at(2026, 10, 25, 17, 40), state: 'idle' }, now).time).toBe(
			'25 Nov 17:40'
		);
	});

	it('reads "New conversation" when it has no title', () => {
		const r = row({ title: '', updated_at_ms: now, state: 'idle' }, now);
		expect(r.title).toBe('New conversation');
		expect(r.untitled).toBe(true);
		expect(row({ title: 'Review #212', updated_at_ms: now, state: 'idle' }, now).untitled).toBe(false);
	});

	it('can be deleted only at rest', () => {
		expect(row({ title: 'a', updated_at_ms: now, state: 'error' }, now)).toMatchObject({
			deletable: true,
			state: { text: 'stuck' }
		});
		expect(row({ title: 'a', updated_at_ms: now, state: 'waiting' }, now).deletable).toBe(false);
		expect(row({ title: 'a', updated_at_ms: now, state: 'done' }, now)).toMatchObject({ deletable: true, state: null });
	});
});

describe('deleteBotQuestion', () => {
	it('counts the conversations', () => {
		expect(deleteBotQuestion('Reed', 1)).toBe('Delete Reed and its conversation?');
		expect(deleteBotQuestion('Reed', 4)).toBe('Delete Reed and its 4 conversations?');
	});
});
