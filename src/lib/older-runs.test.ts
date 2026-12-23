import { beforeEach, describe, expect, it, vi } from 'vitest';
import { app, selectSchedule, showOlderRuns } from './app.svelte';
import type { RunView, ScheduleRunsView, ScheduleView } from './core/index';

const scheduleRuns = vi.hoisted(() => vi.fn());
vi.mock('./core/api', () => ({ scheduleRuns, isCommandError: () => true }));

const COUNT = 450;

/** What the core answers when asked for `limit` runs of a schedule that has had 450. */
function answer(limit: number): ScheduleRunsView {
	const runs = Array.from({ length: Math.min(limit, COUNT) }, (_, i) => ({ id: COUNT - i, row: null }) as RunView);
	return { runs, count: COUNT, total: { known: 0 } as ScheduleRunsView['total'] };
}

/** Holds the next answer back until it is let through. */
function held(): () => void {
	let open = () => {};
	const gate = new Promise<void>((resolve) => (open = resolve));
	scheduleRuns.mockImplementationOnce(async (_, limit: number) => {
		await gate;
		return answer(limit);
	});
	return open;
}

const listed = () => app.runs.runs.length;
const asked = () => scheduleRuns.mock.calls.map(([id, limit]) => [id, limit]);
const settle = () => new Promise((resolve) => setTimeout(resolve));

describe('showOlderRuns', () => {
	beforeEach(async () => {
		scheduleRuns.mockReset().mockImplementation(async (_, limit: number) => answer(limit));
		app.schedules = ['s1', 's2'].map((id) => ({ id, row: null }) as ScheduleView);
		app.scheduleId = null;
		selectSchedule('s1');
		await settle();
		scheduleRuns.mockClear();
	});

	it('lists 200 more each time until all are listed', async () => {
		expect(listed()).toBe(200);
		await showOlderRuns();
		expect(listed()).toBe(400);
		await showOlderRuns();
		expect(listed()).toBe(COUNT);
		expect(app.runs.count).toBe(COUNT);
		expect(asked()).toEqual([['s1', 400], ['s1', 600]]);
	});

	it('keeps as many listed when the runs are read again', async () => {
		await showOlderRuns();
		selectSchedule('s1');
		await settle();
		expect(asked().at(-1)).toEqual(['s1', 400]);
		expect(listed()).toBe(400);
	});

	it('starts again at 200 on another schedule', async () => {
		await showOlderRuns();
		selectSchedule('s2');
		await settle();
		expect(asked().at(-1)).toEqual(['s2', 200]);
		expect(listed()).toBe(200);
	});

	it('is not undone by a shorter list that was asked for before', async () => {
		const letThrough = held();
		selectSchedule('s1');
		await showOlderRuns();
		expect(listed()).toBe(400);
		letThrough();
		await settle();
		expect(listed()).toBe(400);
	});

	it('is not undone by reading the runs again before the older ones arrive', async () => {
		const letThrough = held();
		const older = showOlderRuns();
		selectSchedule('s1');
		await settle();
		expect(listed()).toBe(400);
		letThrough();
		await older;
		expect(listed()).toBe(400);
	});

	it('still asks for as many after the runs could not be read', async () => {
		scheduleRuns.mockRejectedValueOnce({ code: 'storage', message: 'No answer.' });
		await showOlderRuns();
		expect(app.runs.error).toBe('No answer.');
		selectSchedule('s1');
		await settle();
		expect(listed()).toBe(400);
	});
});
