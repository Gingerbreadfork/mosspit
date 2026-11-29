// Where each part of a face is at one moment. Faces move in held poses, so each value is
// rounded to a few steps and a face only needs drawing again when a step changes.

import { stepAt, type Gesture, type Rhythm } from './alive';
import type { Mood } from './draw';

export interface Pose {
	/** The whole face's shift in px, tilt in degrees about its foot, and stretch. */
	x: number;
	y: number;
	tilt: number;
	sx: number;
	sy: number;
	/** How open the eyes are, from shut to 1. */
	lid: number;
	/** How far the eyes look aside, in px. */
	gx: number;
	gy: number;
	/** The top's tilt about its root, in degrees. */
	top: number;
	/** The waiting ring's strength, from 0 to 1. */
	ring: number;
}

export const REST: Pose = { x: 0, y: 0, tilt: 0, sx: 1, sy: 1, lid: 1, gx: 0, gy: 0, top: 0, ring: 1 };

/** Moods whose faces have open eyes that blink. */
const BLINKS = new Set<Mood>(['thinking', 'working', 'grinding', 'needs', 'error', 'unsure']);
/** Moods whose eyes glance around on their own. A bot at work keeps its eyes on the job. */
const GLANCES = new Set<Mood>(['needs', 'error', 'unsure']);
/** Moods whose eyes turn toward the pointer. A resting bot is asleep. */
const FOLLOWS = new Set<Mood>(['thinking', 'working', 'grinding', 'needs', 'error', 'unsure', 'done', 'happy']);
/** How much taller a face stands while the pointer rests on its row. */
const PERK = 1.04;
/** The poses a top holds in turn, in degrees. */
const TOP_POSES = [0, 2.5, 1, -1.5, 0.5, 2, -1, 1.5];

/**
 * How long a blink may keep the eyes shut, in ms: one or two ticks. A double blink opens for
 * the gap between.
 */
export const BLINK_MS = 200;
const DOUBLE_GAP_MS = 400;

export interface PoseInput {
	mood: Mood;
	/** The time in ms. Only differences matter. */
	t: number;
	/** Present for a face that is alive all the time. */
	rhythm?: Rhythm;
	gesture?: { name: Gesture; at: number } | null;
	/** Where the eyes look toward the pointer, or null to look around by themselves. */
	look?: { x: number; y: number } | null;
	/** The pointer rests on this bot's row, so it stands a little taller. */
	perked?: boolean;
}

const phase = (t: number, at: number, period: number) => ((((t + at) % period) + period) % period) / period;
/** A slow swell from 0 to 1 and back over one period. */
const swell = (p: number) => (1 - Math.cos(p * Math.PI * 2)) / 2;
const steps = (v: number, n: number) => Math.round(v * n) / n;

/** A face's pose at time `t`. */
export function poseAt({ mood, t, rhythm, gesture, look, perked }: PoseInput): Pose {
	const p = { ...REST };

	// A thinking bot bobs and a grinding one pushes, on any face that shows them.
	if (mood === 'thinking') p.y = -steps(swell(phase(t, 0, 2400)), 3) * 1.5;
	if (mood === 'grinding') {
		const push = steps(swell(phase(t, 0, 560)), 1);
		p.sx = 1 + push * 0.03;
		p.sy = 1 - push * 0.04;
		p.y = push * 0.4;
	}

	if (rhythm) {
		breathe(p, rhythm, mood, t);
		if (BLINKS.has(mood)) p.lid = blinkAt(rhythm, mood === 'error' ? 1.3 : 1, t);
		if (mood === 'done' || mood === 'happy') p.lid = squeezeAt(rhythm, t);
		if (GLANCES.has(mood) && !look) glance(p, rhythm, mood === 'needs' ? 2 : mood === 'error' ? 1.5 : 1, t);
		const hold = rhythm.sway * (mood === 'idle' ? 1.4 : 1);
		p.top = TOP_POSES[(Math.floor((t + rhythm.swayAt) / hold) + rhythm.swayFrom) % TOP_POSES.length];
		// The ring breathes over two breaths: strong for one, softer for the next.
		if (mood === 'needs') p.ring = phase(t, rhythm.breathAt, rhythm.breath * 2) < 0.5 ? 1 : 0.75;
	}

	if (look && FOLLOWS.has(mood)) {
		p.gx = look.x;
		p.gy = look.y;
	}

	const step = gesture ? stepAt(gesture.name, t - gesture.at) : null;
	if (step) {
		p.x += step.x ?? 0;
		p.y += step.y ?? 0;
		p.tilt += step.tilt ?? 0;
		p.sx *= step.sx ?? 1;
		p.sy *= step.sy ?? 1;
		if (step.lid !== undefined) p.lid = Math.min(p.lid, step.lid);
		p.gx += step.gx ?? 0;
		p.gy += step.gy ?? 0;
		p.top += step.top ?? 0;
	}

	if (perked) {
		p.y -= 1;
		p.sx *= PERK;
		p.sy *= PERK;
	}
	return p;
}

/** A breath is four poses, held in turn on the way in and out. */
function breathe(p: Pose, r: Rhythm, mood: Mood, t: number) {
	if (mood === 'grinding' || mood === 'pleased') return;
	const slow = mood === 'idle' ? 1.6 : mood === 'error' ? 1.4 : mood === 'done' || mood === 'happy' ? 1.25 : 1;
	const level = steps(swell(phase(t, r.breathAt, r.breath * slow)), 3);
	if (mood === 'idle') {
		p.sx = 1 + level * 0.02;
		p.sy = 1 + level * 0.045;
	} else if (mood === 'error') {
		// Stuck: slumped low, and its breaths barely lift it.
		p.sx = 1.012 + level * 0.008;
		p.sy = 0.975 + level * 0.02;
	} else {
		p.sx = 1 + level * 0.012;
		p.sy = 1 + level * 0.028;
	}
}

/** Three blinks a cycle, unevenly spaced, the last of them double for some bots. */
function blinkAt(r: Rhythm, slow: number, t: number): number {
	const cycle = r.blink * slow;
	const at = phase(t, r.blinkAt, cycle) * cycle;
	for (const [i, f] of [0.3, 0.63, 0.96].entries()) {
		const from = f * cycle;
		if (at >= from && at < from + BLINK_MS) return 0.1;
		const second = from + DOUBLE_GAP_MS;
		if (r.double && i === 2 && at >= second && at < second + BLINK_MS) return 0.1;
	}
	return 1;
}

/** Smiling eyes squeeze a little now and then, slower than a blink. */
function squeezeAt(r: Rhythm, t: number): number {
	const cycle = r.blink * 1.2;
	const at = phase(t, r.blinkAt, cycle) * cycle;
	return [0.38, 0.9].some((f) => at >= f * cycle && at < f * cycle + 350) ? 0.55 : 1;
}

/** The eyes jump to one side, hold, jump back, and later do the same to the other side. */
function glance(p: Pose, r: Rhythm, slow: number, t: number) {
	const cycle = r.glance * slow;
	const at = phase(t, r.glanceAt, cycle) * cycle;
	const side = r.glanceLeft ? -1 : 1;
	if (at >= 0.25 * cycle && at < 0.25 * cycle + 1400) {
		p.gx = side * 0.9;
		p.gy = -0.2;
	} else if (at >= 0.75 * cycle && at < 0.75 * cycle + 1100) {
		p.gx = -side * 0.8;
		p.gy = 0.1;
	}
}

const n = (v: number, places: number) => String(Math.round(v * 10 ** places) / 10 ** places || 0);

/**
 * The transform for the element around the drawing: the pose's shift, tilt and stretch, all
 * about the foot, which sits `foot` px below the centre. Empty at rest.
 */
export function outerOf(p: Pose, foot: number): string {
	const x = n(p.x, 1);
	const y = n(p.y, 1);
	const tilt = n(p.tilt, 1);
	const sx = n(p.sx, 3);
	const sy = n(p.sy, 3);
	if (x === '0' && y === '0' && tilt === '0' && sx === '1' && sy === '1') return '';
	const f = n(foot, 1);
	return `translate(${x}px, ${n(p.y + foot, 1)}px) rotate(${tilt}deg) scale(${sx}, ${sy}) translate(0, -${f}px)`;
}

/** The pose part of the way from `a` to `b`, for the element around the drawing. */
export function between(a: Pose, b: Pose, k: number): Pose {
	const mix = (from: number, to: number) => from + (to - from) * k;
	return { ...b, x: mix(a.x, b.x), y: mix(a.y, b.y), tilt: mix(a.tilt, b.tilt), sx: mix(a.sx, b.sx), sy: mix(a.sy, b.sy) };
}

/** The custom properties the parts inside the drawing read, keyed by name. */
export function partsOf(p: Pose): { '--lid': string; '--gaze': string; '--top': string; '--ring': string } {
	return {
		'--lid': `1 ${n(p.lid, 2)}`,
		'--gaze': `${n(p.gx, 1)}px ${n(p.gy, 1)}px`,
		'--top': `${n(p.top, 1)}deg`,
		'--ring': n(p.ring, 2)
	};
}

export type Part = keyof ReturnType<typeof partsOf>;
