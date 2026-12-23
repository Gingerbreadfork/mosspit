import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { RequestView } from './core/index';
import { NO_LAST_TURN } from './core/patches';
import { answerTrial, resetTrial, runsOn, sendTrial, trial, trialThread } from './trial.svelte';

const { trialOpen, answer } = vi.hoisted(() => ({ trialOpen: vi.fn(), answer: vi.fn<() => Promise<void>>() }));
vi.mock('./core/api', () => ({
	trialOpen,
	answer,
	trialSend: async () => {},
	trialClose: async () => {}
}));

const draft = { name: 'Fern', role: '', instructions: '' };

describe('sendTrial', () => {
	beforeEach(() => {
		resetTrial();
		trialOpen.mockReset().mockResolvedValue({
			bot: { conversation: 't-1' },
			thread: { items: [], request: null, last_seq: 0, last_turn: null }
		});
	});

	it('opens the trial on the Hermes bot chosen in the editor', async () => {
		expect(await sendTrial('b1', 'researcher', null, draft, 'Hello')).toBe(true);
		expect(trialOpen).toHaveBeenCalledWith('b1', 'researcher', null);
		expect(trial.on).toBe(runsOn('b1', 'researcher', null));
	});
});

describe('runsOn', () => {
	it('changes with the Hermes bot, so the trial starts over', () => {
		expect(runsOn('b1', 'researcher', null)).not.toBe(runsOn('b1', '', null));
		expect(runsOn('b1', 'researcher', null)).not.toBe(runsOn('b1', 'ops', null));
	});
});

let seq = 0;

/** Sets the request the trial waits on, as an update from the core does. */
function shows(id: string | null) {
	const request: RequestView | null = id
		? { id, kind: 'approval', summary: 'wants to run a command.', command: 'ls', choices: ['once'], at_ms: 0, flagged: false }
		: null;
	trialThread({ type: 'thread', session: 't1', seq: ++seq, patches: [{ op: 'request', request }] });
}

describe('answerTrial', () => {
	beforeEach(() => {
		seq = 0;
		answer.mockReset().mockResolvedValue();
		trial.id = 't1';
		trial.thread = {
			items: [],
			request: null,
			draft: '',
			loaded: true,
			lastSeq: 0,
			lastTurn: NO_LAST_TURN,
			waiting: [],
			waitingRev: 0,
			attachments: []
		};
		shows(null);
	});

	it('answers a request once, and a later one with the same id again', async () => {
		shows('r1');
		await answerTrial({ type: 'allow_once' });
		await answerTrial({ type: 'deny' });
		expect(answer).toHaveBeenCalledTimes(1);
		shows(null);
		shows('r1');
		await answerTrial({ type: 'deny' });
		expect(answer).toHaveBeenCalledTimes(2);
	});

	it('never sends a second answer while the first is on its way', async () => {
		let taken = () => {};
		answer.mockReturnValueOnce(new Promise((resolve) => (taken = resolve)));
		shows('r1');
		const first = answerTrial({ type: 'allow_once' });
		shows(null);
		shows('r1');
		await answerTrial({ type: 'deny' });
		taken();
		await first;
		expect(answer).toHaveBeenCalledTimes(1);
	});
});
