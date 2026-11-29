import { describe, expect, it } from 'vitest';
import { cheerFor, GESTURE_MS, GESTURE_STEPS, LOOK, lookToward, nextPause, pickBot, pickGesture, RHYTHM, rhythmOf, stepAt, type Gesture } from './alive';
import type { Mood } from './draw';

const MOODS: Mood[] = ['idle', 'thinking', 'working', 'grinding', 'pleased', 'needs', 'done', 'happy', 'error', 'unsure'];

describe('pickGesture', () => {
	it('gives every mood a gesture for any random number', () => {
		for (const mood of MOODS) {
			for (const random of [0, 0.34, 0.67, 0.999999]) {
				expect(GESTURE_MS[pickGesture(mood, random)]).toBeGreaterThan(0);
			}
		}
	});

	it('never makes a resting bot blink, since its eyes are closed', () => {
		for (let i = 0; i < 100; i++) expect(pickGesture('idle', i / 100)).not.toBe('blink');
	});

	it('only moves the parts of a thinking bot, which already bobs', () => {
		for (let i = 0; i < 100; i++) expect(['blink', 'sway', 'lookup']).toContain(pickGesture('thinking', i / 100));
	});

	it('never has a resting bot look up, since its eyes are closed', () => {
		for (let i = 0; i < 100; i++) expect(pickGesture('idle', i / 100)).not.toBe('lookup');
	});

	it('gives each new gesture to the moods it suits', () => {
		const seen = (mood: Mood) => new Set(Array.from({ length: 100 }, (_, i) => pickGesture(mood, i / 100)));
		expect(seen('idle')).toEqual(new Set<Gesture>(['breathe', 'stretch', 'sway', 'stir']));
		expect(seen('needs')).toEqual(new Set<Gesture>(['hop', 'nod', 'lean', 'lookup', 'sway']));
		expect(seen('done')).toEqual(new Set<Gesture>(['wiggle', 'sway', 'nod', 'lean', 'stretch']));
		expect(seen('error')).toEqual(new Set<Gesture>(['shiver', 'sway', 'lean']));
		expect(seen('working')).toEqual(new Set<Gesture>(['blink', 'sway', 'lookup']));
	});

	it('uses every gesture for some mood', () => {
		const used = new Set(MOODS.flatMap((mood) => Array.from({ length: 100 }, (_, i) => pickGesture(mood, i / 100))));
		expect([...used].sort()).toEqual(Object.keys(GESTURE_MS).sort());
	});
});

describe('pickBot', () => {
	const bots = [
		{ id: 'a', mood: 'idle' as Mood },
		{ id: 'b', mood: 'needs' as Mood },
		{ id: 'c', mood: 'idle' as Mood }
	];

	it('picks a bot that waits on the person twice as often', () => {
		const picks = Array.from({ length: 400 }, (_, i) => pickBot(bots, i / 400)!.id);
		expect(picks.filter((id) => id === 'b')).toHaveLength(200);
		expect(picks.filter((id) => id === 'a')).toHaveLength(100);
	});

	it('picks nothing from an empty list', () => {
		expect(pickBot([], 0.5)).toBeUndefined();
	});
});

describe('nextPause', () => {
	it('gives each bot a gesture about once in fifteen seconds', () => {
		expect(nextPause(1, 0.5)).toBe(15000);
		expect(nextPause(5, 0.5)).toBe(3000);
		expect(nextPause(8, 0.5)).toBe(1875);
		expect(nextPause(0, 0.5)).toBe(15000);
	});

	it('never comes faster than its limit, however long the list', () => {
		expect(nextPause(100, 0.5)).toBe(1200);
	});

	it('varies around that by half either way', () => {
		expect(nextPause(5, 0)).toBe(1500);
		expect(nextPause(5, 0.999)).toBeLessThan(4500);
	});
});

describe('stepAt', () => {
	it('plays the steps of a gesture in order and ends after the last', () => {
		const [first, second, third] = GESTURE_STEPS.wiggle;
		expect(stepAt('wiggle', 0)).toBe(first);
		expect(stepAt('wiggle', first.ms)).toBe(second);
		expect(stepAt('wiggle', first.ms + second.ms + 1)).toBe(third);
		expect(stepAt('wiggle', GESTURE_MS.wiggle)).toBeNull();
		expect(stepAt('wiggle', -1)).toBeNull();
	});

	it('holds every step for at least one tick, so none is skipped', () => {
		for (const steps of Object.values(GESTURE_STEPS)) for (const step of steps) expect(step.ms).toBeGreaterThanOrEqual(100);
	});
});

describe('rhythmOf', () => {
	const ids = Array.from({ length: 200 }, (_, i) => `bot-${i}`);

	it('is always the same for one id', () => {
		for (const id of ['a', 'bot-7', '0a1b2c3d', '']) expect(rhythmOf(id)).toEqual(rhythmOf(id));
	});

	it('differs between ids, even ids a letter apart', () => {
		expect(rhythmOf('bot-1')).not.toEqual(rhythmOf('bot-2'));
		const breaths = new Set(ids.map((id) => rhythmOf(id).breath));
		expect(breaths.size).toBeGreaterThan(150);
	});

	it('stays inside its ranges, with each offset inside its own cycle', () => {
		for (const id of ids) {
			const r = rhythmOf(id);
			for (const part of ['breath', 'blink', 'sway', 'glance'] as const) {
				expect(r[part]).toBeGreaterThanOrEqual(RHYTHM[part][0]);
				expect(r[part]).toBeLessThanOrEqual(RHYTHM[part][1]);
			}
			expect(r.breathAt).toBeLessThanOrEqual(r.breath);
			expect(r.blinkAt).toBeLessThanOrEqual(r.blink);
			expect(r.swayAt).toBeLessThanOrEqual(r.sway);
			expect(r.glanceAt).toBeLessThanOrEqual(r.glance);
			expect(r.swayFrom).toBeGreaterThanOrEqual(0);
			expect(r.swayFrom).toBeLessThan(8);
		}
	});

	it('spreads its starts and choices across the list', () => {
		const rhythms = ids.map(rhythmOf);
		const doubles = rhythms.filter((r) => r.double).length;
		const lefts = rhythms.filter((r) => r.glanceLeft).length;
		expect(doubles).toBeGreaterThan(50);
		expect(doubles).toBeLessThan(150);
		expect(lefts).toBeGreaterThan(60);
		expect(lefts).toBeLessThan(140);
		const early = rhythms.filter((r) => r.breathAt < r.breath / 2).length;
		expect(early).toBeGreaterThan(60);
		expect(early).toBeLessThan(140);
	});
});

describe('lookToward', () => {
	it('looks in the direction of the pointer', () => {
		expect(lookToward(100, 0)).toEqual({ x: LOOK.x, y: 0 });
		const upLeft = lookToward(-60, -60);
		expect(upLeft.x).toBeLessThan(0);
		expect(upLeft.y).toBeLessThan(0);
		expect(lookToward(0, 100)).toEqual({ x: 0, y: LOOK.y });
	});

	it('looks half as hard at a pointer far off', () => {
		expect(lookToward(400, 0).x).toBeCloseTo(LOOK.x / 2, 1);
	});

	it('rounds the direction, so small moves of the pointer leave the eyes still', () => {
		expect(lookToward(100, 10)).toEqual(lookToward(100, -10));
		expect(lookToward(100, 30)).toEqual(lookToward(100, 0));
		expect(lookToward(100, 60)).not.toEqual(lookToward(100, 0));
		const directions = new Set<string>();
		for (let a = 0; a < 360; a += 3) {
			const look = lookToward(Math.cos((a * Math.PI) / 180) * 100, Math.sin((a * Math.PI) / 180) * 100);
			directions.add(`${look.x},${look.y}`);
		}
		expect(directions.size).toBe(8);
	});

	it('never moves the eyes further than its limits', () => {
		for (let a = 0; a < 360; a += 7) {
			for (const d of [1, 10, 30, 60, 200, 1000]) {
				const look = lookToward(Math.cos((a * Math.PI) / 180) * d, Math.sin((a * Math.PI) / 180) * d);
				expect(Math.abs(look.x)).toBeLessThanOrEqual(LOOK.x);
				expect(Math.abs(look.y)).toBeLessThanOrEqual(LOOK.y);
			}
		}
	});

	it('looks straight out at a pointer on the face', () => {
		expect(lookToward(0, 0)).toEqual({ x: 0, y: 0 });
		expect(lookToward(10, 5)).toEqual({ x: 0, y: 0 });
	});
});

describe('pickGesture for a grinding bot', () => {
	it('only moves its parts, since the whole face is already pushing', () => {
		for (let i = 0; i < 100; i++) expect(['blink', 'sway']).toContain(pickGesture('grinding', i / 100));
	});
});

describe('cheerFor', () => {
	const at = (state: string, worked: number, strained = false) => ({ state, worked, strained });

	it('is a win when a tool call works while the bot is still at work', () => {
		expect(cheerFor(at('tool', 0), at('thinking', 1))).toBe('win');
		expect(cheerFor(at('tool', 2), at('tool', 3))).toBe('win');
	});

	it('is relief when the tool call before it had failed', () => {
		expect(cheerFor(at('tool', 1, true), at('thinking', 2))).toBe('relief');
	});

	it('is nothing when no new tool call worked', () => {
		expect(cheerFor(at('tool', 1), at('thinking', 1))).toBeNull();
		expect(cheerFor(at('tool', 1), at('tool', 1, true))).toBeNull();
	});

	it('is nothing once the turn is over, or for a bot seen for the first time', () => {
		expect(cheerFor(at('tool', 1), at('done', 0))).toBeNull();
		expect(cheerFor(at('tool', 0), at('waiting', 1))).toBeNull();
		expect(cheerFor(undefined, at('tool', 3))).toBeNull();
	});
});

