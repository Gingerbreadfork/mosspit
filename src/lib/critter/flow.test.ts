import { describe, expect, it } from 'vitest';
import { GESTURE_STEPS, rhythmOf, type Gesture } from './alive';
import type { Mood } from './draw';
import { blinks, body, breath, gesture, glances, HOP, lid, moodMoment, REST, ringPulse, sway, type Frame, type Motion } from './flow';

const MOODS: Mood[] = ['idle', 'thinking', 'working', 'grinding', 'pleased', 'needs', 'done', 'happy', 'error', 'unsure'];
const GESTURES = Object.keys(GESTURE_STEPS) as Gesture[];
const IDS = ['bot-a', 'bot-b', 'Reed', 'x'];

/** Every motion a face can play, named by the layer it plays on. */
function everyMotion(): [string, Motion][] {
	const all: [string, Motion | null][] = [['act', HOP]];
	for (const id of IDS) {
		const r = rhythmOf(id);
		for (const mood of MOODS) {
			all.push(['loop', breath(mood, r)], ['loop', breath(mood)], ['eyes', blinks(mood, r, -10)], ['gaze', glances(mood, r)], ['sway', sway(mood, r)]);
			all.push(['act', moodMoment(mood)]);
			for (const g of GESTURES) for (const [layer, m] of Object.entries(gesture(g, -6, { x: 0.4, y: -0.2 }))) all.push([layer, m]);
		}
		all.push(['ring', ringPulse(r)]);
	}
	return all.filter((e): e is [string, Motion] => e[1] !== null);
}

describe('the smooth motions', () => {
	it('change only transform or opacity, the ring only its opacity', () => {
		for (const [layer, motion] of everyMotion()) {
			for (const frame of motion.frames) {
				const moved = Object.keys(frame).filter((k) => k !== 'offset' && k !== 'easing');
				expect(moved).toEqual([layer === 'ring' ? 'opacity' : 'transform']);
			}
		}
	});

	it('run forward in time and last as long as they say', () => {
		for (const [, motion] of everyMotion()) {
			const offsets = motion.frames.map((f) => f.offset!);
			expect(offsets[0]).toBe(0);
			expect(offsets.at(-1)).toBe(1);
			for (let i = 1; i < offsets.length; i++) expect(offsets[i]).toBeGreaterThanOrEqual(offsets[i - 1]);
			expect(motion.ms).toBeGreaterThan(0);
		}
	});

	it('loop from where they end, so a loop never jumps', () => {
		for (const [, motion] of everyMotion()) {
			if (!motion.loop) continue;
			const value = (f: Frame) => f.transform ?? f.opacity;
			expect(value(motion.frames[0])).toBe(value(motion.frames.at(-1)!));
		}
	});

	it('start and end every moment at rest', () => {
		const rest = (f: Frame) => [REST.act.transform, REST.gaze.transform, REST.top.transform, lid(1, -6)].includes(f.transform!);
		for (const mood of MOODS) {
			const m = moodMoment(mood);
			if (m) expect([m.frames[0], m.frames.at(-1)!].every(rest)).toBe(true);
		}
		for (const g of GESTURES) {
			for (const m of Object.values(gesture(g, -6))) expect([m.frames[0], m.frames.at(-1)!].every(rest)).toBe(true);
		}
	});

	it('keeps the eyes where they look through a gesture that moves them', () => {
		const m = gesture('lookup', 0, { x: 0.4, y: -0.2 }).gaze!;
		expect(m.frames[0].transform).toBe('translate(0.4px, -0.2px)');
		expect(m.frames.at(-1)!.transform).toBe('translate(0.4px, -0.2px)');
	});

	it('blinks across the tilted line of the eyes', () => {
		const m = blinks('working', rhythmOf('Reed'), -10)!;
		expect(m.frames.map((f) => f.transform)).toContain('rotate(-10deg) scale(1, 0.1) rotate(10deg)');
	});

	it('moves only faces in the moods that move', () => {
		const r = rhythmOf('Reed');
		expect(breath('pleased', r)).toBeNull();
		expect(breath('needs')).toBeNull();
		expect(breath('thinking')).not.toBeNull();
		expect(blinks('idle', r, 0)).toBeNull();
		expect(blinks('pleased', r, 0)).toBeNull();
		expect(glances('working', r)).toBeNull();
		expect(glances('needs', r)).not.toBeNull();
	});

	it('gives each bot a rhythm of its own', () => {
		const a = breath('needs', rhythmOf('bot-a'))!;
		const b = breath('needs', rhythmOf('bot-b'))!;
		expect(a.ms).not.toBe(b.ms);
	});

	it('holds a stuck bot slumped between breaths', () => {
		expect(breath('error', rhythmOf('Reed'))!.frames[0].transform).toBe(body({ sx: 1.012, sy: 0.975 }));
	});
});
