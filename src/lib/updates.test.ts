import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { BackendView, BotView, HermesSectionView, RunState, ScheduleView } from './core/index';

const updater = vi.hoisted(() => ({ checkForUpdate: vi.fn(), relaunch: vi.fn(async () => {}) }));
vi.mock('./core/updates', async (original) => ({ ...(await original<object>()), ...updater }));
vi.mock('./core/api', async (original) => ({ ...(await original<object>()), noteUpdate: async () => {} }));

import { app } from './app.svelte';
import { busyCount } from './update-rules';
import { atRisk, checkNow, requestUpdate, updateAnyway, updates, updateWhenIdle } from './updates.svelte';

const row = (id: string, state: RunState, backend = 'chat') => ({ id, state, backend }) as BotView;
const backend = (id: string, replay: string) => ({ id, capabilities: { replay } }) as BackendView;

const schedule = (newest: BotView | null, awake: BotView[] = []) => ({ id: 'sch', row: newest, awake }) as ScheduleView;
const section = (conversation: BotView) =>
	({ backend: conversation.backend, agents: [{ handle: '', conversations: [{ row: conversation }] }] }) as unknown as HermesSectionView;

/** The ids of the busy rows an update waits for while the one bot in the list rests. */
function waitsFor(schedules: ScheduleView[], hermes: HermesSectionView[] = []): string[] {
	Object.assign(app, {
		bots: [row('reed', 'idle')],
		schedules,
		hermes,
		backends: [backend('chat', 'none'), backend('hermes', 'by_sequence')]
	});
	return atRisk()
		.filter((r) => busyCount([r]) > 0)
		.map((r) => r.id);
}

describe('what holds an update back', () => {
	it("counts a schedule's newest run and older runs still going", () => {
		expect(waitsFor([schedule(row('run2', 'thinking'))])).toEqual(['run2']);
		expect(waitsFor([schedule(row('run2', 'done'), [row('run1', 'waiting')])])).toEqual(['run1']);
	});

	it('counts a Hermes section conversation whose server cannot pick a turn back up', () => {
		expect(waitsFor([], [section(row('h1', 'tool'))])).toEqual(['h1']);
	});

	it('lets the update go once nothing would be lost', () => {
		expect(waitsFor([])).toEqual([]);
		expect(waitsFor([schedule(null), schedule(row('run2', 'done'))])).toEqual([]);
		expect(waitsFor([schedule(row('run2', 'thinking', 'hermes'))], [section(row('h1', 'waiting', 'hermes'))])).toEqual([]);
	});
});

describe('a run that starts while the package installs', () => {
	let installed: () => void;
	const install = vi.fn(() => new Promise<void>((resolve) => (installed = resolve)));
	const turn = (state: RunState) => (app.schedules = [schedule(row('run1', state))]);
	const reached = (kind: string) => vi.waitFor(() => expect(updates.state.kind).toBe(kind));

	beforeEach(async () => {
		vi.clearAllMocks();
		waitsFor([]);
		updater.checkForUpdate.mockResolvedValue({ version: '0.2.0', notes: '', download: async () => {}, install, close: async () => {} });
		updates.state = { kind: 'idle' };
		await checkNow();
	});

	it('holds the restart back until it ends, with nothing installed or checked again', async () => {
		requestUpdate();
		await reached('installing');
		turn('thinking');
		installed();
		await reached('installed');
		await checkNow();
		updateWhenIdle();
		expect(updates.state.kind).toBe('installed');
		expect(updater.relaunch).not.toHaveBeenCalled();

		turn('done');
		updateWhenIdle();
		expect(updater.relaunch).toHaveBeenCalledTimes(1);
		expect(install).toHaveBeenCalledTimes(1);
		expect(updater.checkForUpdate).toHaveBeenCalledTimes(1);
	});

	it('can still be cut short by the person', async () => {
		requestUpdate();
		await reached('installing');
		turn('thinking');
		installed();
		await reached('installed');
		expect(requestUpdate()).toBe(false);
		expect(updates.confirming).toBe(true);
		updateAnyway();
		expect(updater.relaunch).toHaveBeenCalledTimes(1);
		expect(install).toHaveBeenCalledTimes(1);
	});

	it('does not hold back an update the person chose to make anyway', async () => {
		turn('thinking');
		expect(requestUpdate()).toBe(false);
		updateAnyway();
		await reached('installing');
		installed();
		await vi.waitFor(() => expect(updater.relaunch).toHaveBeenCalledTimes(1));
	});

	it('restarts at once when no run started', async () => {
		requestUpdate();
		await reached('installing');
		installed();
		await vi.waitFor(() => expect(updater.relaunch).toHaveBeenCalledTimes(1));
	});
});
