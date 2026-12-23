import { beforeEach, describe, expect, it, vi } from 'vitest';
import { resetTrial, runsOn, sendTrial, trial } from './trial.svelte';

const trialOpen = vi.hoisted(() => vi.fn());
vi.mock('./core/api', () => ({
	trialOpen,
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
