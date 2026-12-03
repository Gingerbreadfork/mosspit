import { describe, expect, it } from 'vitest';
import type { Attachment, RequestView, ThreadItem, WaitingView } from './index';
import {
	applyNumbered,
	applyPatches,
	applyReturned,
	applyWaiting,
	NO_LAST_TURN,
	withReturned,
	type ThreadState
} from './patches';

const you: ThreadItem = { kind: 'message', id: 'm1', author: 'you', from: null, at_ms: 1, text: 'Hello', reasoning: '', attachments: [] };
const bot: ThreadItem = { kind: 'message', id: 'm2', author: 'bot', from: null, at_ms: 2, text: '', reasoning: '', attachments: [] };
const note: ThreadItem = { kind: 'note', id: 'n1', at_ms: 3, tone: 'quiet', text: 'Stopped.' };
const request: RequestView = {
	id: 'r1',
	kind: 'approval',
	summary: 'wants to run a command',
	command: 'ls',
	choices: ['once', 'deny'],
	at_ms: 4,
	flagged: false
};

function thread(items: ThreadItem[] = [you, bot]): ThreadState {
	return {
		items,
		request: null,
		draft: 'half a thought',
		attachments: [],
		loaded: true,
		lastSeq: 0,
		lastTurn: NO_LAST_TURN,
		waiting: [],
		waitingRev: 0
	};
}

describe('applyPatches', () => {
	it('pushes an item to the end', () => {
		const next = applyPatches(thread(), [{ op: 'push', item: note }]);
		expect(next?.items.map((i) => i.id)).toEqual(['m1', 'm2', 'n1']);
	});

	it('treats a push for an item already present as a replace', () => {
		const changed = { ...you, text: 'Hello again' };
		const next = applyPatches(thread(), [{ op: 'push', item: changed }]);
		expect(next?.items).toEqual([changed, bot]);
	});

	it('replaces the item with the same id', () => {
		const changed = { ...bot, text: 'Done.' };
		const next = applyPatches(thread(), [{ op: 'replace', item: changed }]);
		expect(next?.items).toEqual([you, changed]);
	});

	it('appends text and reasoning to a message', () => {
		const next = applyPatches(thread(), [
			{ op: 'append_reasoning', id: 'm2', delta: 'Look ' },
			{ op: 'append_reasoning', id: 'm2', delta: 'first.' },
			{ op: 'append_text', id: 'm2', delta: 'Found ' },
			{ op: 'append_text', id: 'm2', delta: 'it.' }
		]);
		expect(next?.items[1]).toMatchObject({ text: 'Found it.', reasoning: 'Look first.' });
	});

	it('sets and clears the request', () => {
		const set = applyPatches(thread(), [{ op: 'request', request }]);
		expect(set?.request).toEqual(request);
		const cleared = applyPatches(set, [{ op: 'request', request: null }]);
		expect(cleared?.request).toBeNull();
	});

	it('ignores patches for ids it does not have', () => {
		const start = thread();
		const next = applyPatches(start, [
			{ op: 'replace', item: { ...note, id: 'missing' } },
			{ op: 'append_text', id: 'missing', delta: 'x' },
			{ op: 'append_reasoning', id: 'missing', delta: 'x' }
		]);
		expect(next?.items).toEqual(start.items);
	});

	it('does not append text to an item that is not a message', () => {
		const next = applyPatches(thread([note]), [{ op: 'append_text', id: 'n1', delta: 'x' }]);
		expect(next?.items).toEqual([note]);
	});

	it('leaves a thread that is not loaded alone', () => {
		const pending = { ...thread([]), loaded: false };
		expect(applyPatches(pending, [{ op: 'push', item: note }])).toBe(pending);
		expect(applyPatches(undefined, [{ op: 'push', item: note }])).toBeUndefined();
	});

	it('drops the item with the given id and everything after it', () => {
		const next = applyPatches(thread([you, bot, note]), [{ op: 'truncate', id: 'm2' }]);
		expect(next?.items).toEqual([you]);
		const all = applyPatches(thread([you, bot, note]), [{ op: 'truncate', id: 'm1' }]);
		expect(all?.items).toEqual([]);
	});

	it('ignores a truncate at an id it does not have', () => {
		const start = thread([you, bot]);
		expect(applyPatches(start, [{ op: 'truncate', id: 'missing' }])?.items).toEqual([you, bot]);
	});

	it('takes back a turn and pushes the message sent in its place', () => {
		const again: ThreadItem = { ...you, id: 'm5', text: 'Hello, better' };
		const next = applyPatches(thread([you, bot, note]), [{ op: 'truncate', id: 'm1' }, { op: 'push', item: again }]);
		expect(next?.items).toEqual([again]);
	});

	it('records what the last turn allows', () => {
		const lastTurn = { try_again: true, edit: false, tools: 2, start: 1 };
		const next = applyPatches(thread(), [{ op: 'last_turn', last_turn: lastTurn }]);
		expect(next?.lastTurn).toEqual(lastTurn);
		expect(next?.items).toEqual([you, bot]);
	});

	it('keeps the draft and does not change its input', () => {
		const start = thread();
		const next = applyPatches(start, [{ op: 'append_text', id: 'm2', delta: 'Hi' }]);
		expect(next?.draft).toBe('half a thought');
		expect(start.items[1]).toMatchObject({ text: '' });
	});
});

describe('applyNumbered', () => {
	it('applies updates in order and records the last number', () => {
		const one = applyNumbered(thread(), 1, [{ op: 'append_text', id: 'm2', delta: 'Hel' }]);
		const two = applyNumbered(one, 2, [{ op: 'append_text', id: 'm2', delta: 'lo' }]);
		expect(two?.items[1]).toMatchObject({ text: 'Hello' });
		expect(two?.lastSeq).toBe(2);
	});

	it('drops an update whose number is not above the last one applied', () => {
		const one = applyNumbered(thread(), 3, [{ op: 'push', item: note }]);
		expect(applyNumbered(one, 3, [{ op: 'push', item: { ...note, id: 'n2' } }])).toBe(one);
		expect(applyNumbered(one, 2, [{ op: 'push', item: { ...note, id: 'n3' } }])).toBe(one);
		expect(one?.items.map((i) => i.id)).toEqual(['m1', 'm2', 'n1']);
	});

	it('leaves a thread that is not loaded alone', () => {
		const pending = { ...thread([]), loaded: false };
		expect(applyNumbered(pending, 1, [{ op: 'push', item: note }])).toBe(pending);
	});
});

describe('waiting messages', () => {
	const held: WaitingView = { id: '7', text: 'Also this', attachments: [], at_ms: 5, state: 'held', from: null };
	const sent: WaitingView = { id: '8', text: 'And that', attachments: [], at_ms: 6, state: 'sent', from: null };

	it('takes a newer list and skips an older one', () => {
		const next = applyWaiting(thread(), [held, sent], 2);
		expect(next?.waiting).toEqual([held, sent]);
		expect(applyWaiting(next, [held], 1)?.waiting).toEqual([held, sent]);
		expect(applyWaiting(next, [held], 2)?.waiting).toEqual([held, sent]);
	});

	it('lands a message and drops it from the list in one update', () => {
		const waiting = applyWaiting(thread(), [held], 1)!;
		const landed: ThreadItem = { kind: 'message', id: '9', author: 'you', from: null, at_ms: 7, text: 'Also this', reasoning: '', attachments: [] };
		const next = applyNumbered(waiting, 9, [
			{ op: 'push', item: landed },
			{ op: 'waiting', waiting: [], rev: 2 }
		]);
		expect(next?.items.at(-1)).toEqual(landed);
		expect(next?.waiting).toEqual([]);
		expect(next?.waitingRev).toBe(2);
	});

	it('leaves a thread that is not loaded alone', () => {
		const unloaded = { ...thread(), loaded: false };
		expect(applyWaiting(unloaded, [held], 5)).toBe(unloaded);
	});

	it('puts returned messages ahead of the draft', () => {
		expect(withReturned('half a thought', 'One\n\nTwo')).toBe('One\n\nTwo\n\nhalf a thought');
		expect(withReturned('  ', 'One')).toBe('One');
		expect(withReturned('half a thought', '')).toBe('half a thought');
	});
});

describe('attachments', () => {
	const shot: Attachment = {
		id: 'a1',
		kind: 'image',
		name: 'shot.png',
		media_type: 'image/png',
		size: 2048,
		width: 800,
		height: 600
	};
	const log: Attachment = { ...shot, id: 'a2', kind: 'text', name: 'build.log', media_type: 'text/plain', width: null, height: null };

	it("keeps a message's attachments through pushes and replaces", () => {
		const sentWith: ThreadItem = { ...you, id: '9', text: '', attachments: [shot, log] };
		const pushed = applyPatches(thread(), [{ op: 'push', item: sentWith }]);
		expect(pushed?.items.at(-1)).toEqual(sentWith);
		const replaced = applyPatches(pushed, [{ op: 'replace', item: { ...sentWith, attachments: [log] } }]);
		expect(replaced?.items.at(-1)).toMatchObject({ attachments: [log] });
	});

	it('shows a waiting message with its attachments', () => {
		const waiting: WaitingView = { id: '7', text: '', attachments: [shot], at_ms: 5, state: 'held', from: null };
		expect(applyWaiting(thread(), [waiting], 1)?.waiting[0].attachments).toEqual([shot]);
	});

	it("puts returned messages back with the draft's attachments as the core lists them", () => {
		const start = { ...thread(), attachments: [log] };
		const next = applyReturned(start, 'Look', [shot, log]);
		expect(next?.draft).toBe('Look\n\nhalf a thought');
		expect(next?.attachments).toEqual([shot, log]);
		expect(start.attachments).toEqual([log]);
		const onlyFiles = applyReturned(start, '', [shot, log]);
		expect(onlyFiles?.draft).toBe('half a thought');
	});

	it('leaves a thread that is not loaded alone when messages return', () => {
		const unloaded = { ...thread(), loaded: false };
		expect(applyReturned(unloaded, 'Look', [shot])).toBe(unloaded);
	});
});
