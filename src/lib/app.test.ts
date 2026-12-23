import { beforeEach, describe, expect, it, vi } from 'vitest';
import { answerRequest, start } from './app.svelte';
import * as core from './core/api';
import type { PendingView, Snapshot, ViewUpdate } from './core/index';

vi.mock('./core/api', async (original) => ({
	...(await original<typeof core>()),
	inTauri: true,
	answer: vi.fn(),
	subscribe: vi.fn()
}));

const waiting = (id: string): PendingView => ({
	session: 's1',
	bot: 'b1',
	bot_name: 'Reed',
	request: {
		id,
		kind: 'approval',
		summary: 'wants to run a command.',
		command: 'ls',
		choices: ['once', 'deny'],
		at_ms: 0,
		flagged: false
	}
});

let onUpdate: (update: ViewUpdate) => void;
const pending = (...ids: string[]) => onUpdate({ type: 'pending', requests: ids.map(waiting) });
const sent = () => vi.mocked(core.answer).mock.calls.map(([, id, choice]) => `${id} ${choice.type}`);

describe('answerRequest', () => {
	beforeEach(async () => {
		vi.mocked(core.answer).mockReset().mockResolvedValue();
		vi.mocked(core.subscribe).mockImplementation(async (update) => {
			onUpdate = update;
			const snapshot: Snapshot = { backends: [], bots: [], pending: [], hermes: [], schedules: [], groups: [] };
			return snapshot;
		});
		await start();
		pending();
	});

	it('answers a request once while it still shows as waiting', async () => {
		pending('r1');
		await answerRequest('s1', 'r1', { type: 'allow_once' });
		await answerRequest('s1', 'r1', { type: 'deny' });
		pending('r1', 'r2');
		await answerRequest('s1', 'r1', { type: 'deny' });
		expect(sent()).toEqual(['r1 allow_once']);
	});

	it('answers a later request that comes with the same id', async () => {
		pending('r1');
		await answerRequest('s1', 'r1', { type: 'allow_once' });
		pending();
		pending('r1');
		await answerRequest('s1', 'r1', { type: 'deny' });
		expect(sent()).toEqual(['r1 allow_once', 'r1 deny']);
	});

	it('never sends a second answer while the first is on its way', async () => {
		let taken = () => {};
		vi.mocked(core.answer).mockReturnValueOnce(new Promise((resolve) => (taken = resolve)));
		pending('r1');
		const first = answerRequest('s1', 'r1', { type: 'allow_once' });
		pending();
		await answerRequest('s1', 'r1', { type: 'deny' });
		taken();
		await first;
		expect(sent()).toEqual(['r1 allow_once']);
	});

	it('lets a request be answered again when the core refused the answer', async () => {
		vi.mocked(core.answer).mockRejectedValueOnce({ code: 'dropped', message: 'The connection dropped.' });
		pending('r1');
		await expect(answerRequest('s1', 'r1', { type: 'allow_once' })).rejects.toMatchObject({ code: 'dropped' });
		await answerRequest('s1', 'r1', { type: 'allow_once' });
		expect(sent()).toHaveLength(2);
	});
});
