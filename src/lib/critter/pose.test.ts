import { describe, expect, it } from 'vitest';
import { GESTURE_MS, rhythmOf } from './alive';
import type { Mood } from './draw';
import { outerOf, partsOf, poseAt, REST } from './pose';

const rhythm = rhythmOf('bot-3');

/** The pose every `every` ms over `ms` ms. */
function over(mood: Mood, ms: number, every = 10, extra: Partial<Parameters<typeof poseAt>[0]> = {}) {
	return Array.from({ length: Math.ceil(ms / every) }, (_, i) => poseAt({ mood, t: i * every, rhythm, ...extra }));
}

/** How many times a value turns from not matching to matching. */
const starts = (values: boolean[]) => values.filter((v, i) => v && !values[i - 1]).length;

describe('poseAt', () => {
	it('keeps a face without a rhythm still, unless it bobs or grinds', () => {
		for (const mood of ['needs', 'done', 'idle', 'error'] as Mood[]) expect(poseAt({ mood, t: 1234 })).toEqual(REST);
	});

	it('bobs a thinking face in a few held steps', () => {
		const ys = new Set(Array.from({ length: 240 }, (_, i) => poseAt({ mood: 'thinking', t: i * 10 }).y));
		expect([...ys].sort((a, b) => a - b)).toEqual([-1.5, -1, -0.5, 0]);
	});

	it('makes a grinding face push', () => {
		const sy = new Set(Array.from({ length: 56 }, (_, i) => poseAt({ mood: 'grinding', t: i * 10 }).sy));
		expect(sy.size).toBe(2);
		expect(Math.min(...sy)).toBeLessThan(1);
	});

	it('breathes in four poses, deeper and slower when resting', () => {
		const awake = over('needs', rhythm.breath * 2);
		expect(new Set(awake.map((p) => p.sy)).size).toBe(4);
		expect(Math.max(...awake.map((p) => p.sy))).toBeCloseTo(1.028, 3);
		const asleep = over('idle', rhythm.breath * 3.2);
		expect(Math.max(...asleep.map((p) => p.sy))).toBeCloseTo(1.045, 3);
		const changes = (ps: { sy: number }[]) => ps.filter((p, i) => i > 0 && p.sy !== ps[i - 1].sy).length;
		expect(changes(over('idle', 40000))).toBeLessThan(changes(over('needs', 40000)));
	});

	it('slumps a stuck face', () => {
		for (const p of over('error', 10000, 50)) expect(p.sy).toBeLessThan(1);
	});

	it('blinks three times a blink cycle, and never with the eyes already closed', () => {
		const shut = over('needs', rhythm.blink).map((p) => p.lid < 1);
		expect(starts(shut)).toBe(rhythm.double ? 4 : 3);
		expect(over('idle', 30000).every((p) => p.lid === 1)).toBe(true);
	});

	it('squeezes the smiling eyes of a finished bot instead', () => {
		const lids = new Set(over('done', rhythm.blink * 1.2, 20).map((p) => p.lid));
		expect([...lids].sort()).toEqual([0.55, 1]);
	});

	it('glances to each side once a cycle while waiting, and never while at work', () => {
		const aside = over('needs', rhythm.glance * 2, 20).map((p) => p.gx !== 0);
		expect(starts(aside)).toBe(2);
		expect(over('thinking', 30000, 50).every((p) => p.gx === 0)).toBe(true);
		expect(over('needs', 30000, 50, { look: { x: 1.1, y: 0 } }).every((p) => p.gx === 1.1)).toBe(true);
	});

	it('holds each pose of the top for a while', () => {
		const tops = over('needs', 30000, 50).map((p) => p.top);
		const changes = tops.filter((t, i) => i > 0 && t !== tops[i - 1]).length;
		expect(changes).toBeGreaterThan(2);
		expect(changes).toBeLessThanOrEqual(Math.ceil(30000 / rhythm.sway) + 1);
	});

	it('breathes the ring of a bot waiting on you, and only that ring', () => {
		expect(new Set(over('needs', rhythm.breath * 2).map((p) => p.ring))).toEqual(new Set([1, 0.75]));
		expect(over('done', 20000, 50).every((p) => p.ring === 1)).toBe(true);
	});

	it('turns the eyes toward the pointer, except a resting bot', () => {
		expect(poseAt({ mood: 'done', t: 0, rhythm, look: { x: 1, y: -0.5 } }).gx).toBe(1);
		expect(poseAt({ mood: 'idle', t: 0, rhythm, look: { x: 1, y: -0.5 } }).gx).toBe(0);
	});

	it('plays a gesture on top of the rest, then lets it go', () => {
		const t = 50000;
		const before = poseAt({ mood: 'needs', t, rhythm });
		const leaning = poseAt({ mood: 'needs', t, rhythm, gesture: { name: 'lean', at: t - 500 } });
		expect(leaning.tilt).toBe(5);
		expect(leaning.sy).toBe(before.sy);
		const after = poseAt({ mood: 'needs', t, rhythm, gesture: { name: 'lean', at: t - GESTURE_MS.lean - 1 } });
		expect(after).toEqual(before);
	});
});

describe('outerOf and partsOf', () => {
	it('write nothing for a face at rest', () => {
		expect(outerOf(REST, 17.6)).toBe('');
		expect(partsOf(REST)).toEqual({ '--lid': '1 1', '--gaze': '0px 0px', '--top': '0deg', '--ring': '1' });
	});

	it('stretch and tilt the face about its foot', () => {
		expect(outerOf({ ...REST, sy: 1.028, tilt: 5 }, 17.6)).toBe('translate(0px, 17.6px) rotate(5deg) scale(1, 1.028) translate(0, -17.6px)');
	});

	it('round away changes too small to see', () => {
		expect(outerOf({ ...REST, y: 0.01, sx: 1.0001 }, 17.6)).toBe('');
	});
});
