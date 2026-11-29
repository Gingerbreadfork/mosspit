// The small things a bot does now and then while it sits in the list.

import type { Mood } from './draw';

export type Gesture = 'blink' | 'sway' | 'breathe' | 'wiggle' | 'hop' | 'shiver' | 'stretch' | 'nod' | 'lean' | 'lookup' | 'stir';

/**
 * A change to a face's pose for one step of a gesture. Scales multiply the face's own, the rest
 * add to it, and `lid` replaces how open the eyes are.
 */
export interface Step {
	ms: number;
	x?: number;
	y?: number;
	tilt?: number;
	sx?: number;
	sy?: number;
	lid?: number;
	gx?: number;
	gy?: number;
	top?: number;
}

/** Each gesture as a few held poses, played in order. A face is back at rest after the last. */
export const GESTURE_STEPS: Record<Gesture, readonly Step[]> = {
	blink: [{ ms: 150, lid: 0.1 }],
	sway: [
		{ ms: 300, top: 7 },
		{ ms: 300, top: -5 },
		{ ms: 300, top: 2 }
	],
	breathe: [
		{ ms: 400, sx: 1.018, sy: 1.03 },
		{ ms: 900, sx: 1.035, sy: 1.06 },
		{ ms: 400, sx: 1.018, sy: 1.03 }
	],
	wiggle: [
		{ ms: 180, tilt: -6 },
		{ ms: 180, tilt: 5 },
		{ ms: 180, tilt: -3 }
	],
	hop: [
		{ ms: 100, sx: 1.08, sy: 0.9 },
		{ ms: 160, y: -3, sx: 0.96, sy: 1.05 },
		{ ms: 100, sx: 1.03, sy: 0.97 }
	],
	shiver: [
		{ ms: 100, x: -1 },
		{ ms: 100, x: 1 },
		{ ms: 100, x: -1 },
		{ ms: 100, x: 1 }
	],
	stretch: [
		{ ms: 300, sx: 0.98, sy: 1.035 },
		{ ms: 700, sx: 0.965, sy: 1.07 },
		{ ms: 300, sx: 1.02, sy: 0.985 }
	],
	nod: [
		{ ms: 200, y: 1.2 },
		{ ms: 150 },
		{ ms: 200, y: 0.7 }
	],
	lean: [
		{ ms: 150, tilt: 2.5 },
		{ ms: 1000, tilt: 5 },
		{ ms: 150, tilt: 2.5 }
	],
	lookup: [{ ms: 1200, y: -0.5, gx: 0.2, gy: -1 }],
	stir: [
		{ ms: 400, tilt: -4 },
		{ ms: 400, tilt: 2.5 },
		{ ms: 300, tilt: -1 }
	]
};

/** How long each gesture runs, in ms. */
export const GESTURE_MS = Object.fromEntries(
	Object.entries(GESTURE_STEPS).map(([g, steps]) => [g, steps.reduce((sum, s) => sum + s.ms, 0)])
) as Record<Gesture, number>;

/** The step of a gesture `elapsed` ms after it began, or null once it is over. */
export function stepAt(gesture: Gesture, elapsed: number): Step | null {
	if (elapsed < 0) return null;
	let at = 0;
	for (const step of GESTURE_STEPS[gesture]) {
		at += step.ms;
		if (elapsed < at) return step;
	}
	return null;
}

// A gesture listed twice is twice as likely. A resting bot's eyes are closed, and a busy one
// already moves, so only its parts do. Faces in the list also blink on their own.
const GESTURES: Record<Mood, readonly Gesture[]> = {
	idle: ['breathe', 'stretch', 'sway', 'stir'],
	thinking: ['blink', 'sway', 'lookup'],
	working: ['blink', 'sway', 'lookup'],
	grinding: ['blink', 'sway'],
	pleased: ['sway'],
	needs: ['hop', 'nod', 'lean', 'lookup', 'sway'],
	done: ['wiggle', 'sway', 'nod', 'lean', 'stretch'],
	happy: ['wiggle', 'sway', 'nod', 'lean', 'stretch'],
	error: ['shiver', 'shiver', 'sway', 'lean'],
	unsure: ['blink', 'sway', 'lookup']
};

/** A gesture for a bot in this mood. `random` is a number from 0 up to 1. */
export function pickGesture(mood: Mood, random: number): Gesture {
	const options = GESTURES[mood];
	return options[Math.min(options.length - 1, Math.floor(random * options.length))];
}

/** One of the bots, with a bot that is waiting on the person twice as likely as another. */
export function pickBot<T extends { mood: Mood }>(bots: readonly T[], random: number): T | undefined {
	const weights = bots.map((bot) => (bot.mood === 'needs' ? 2 : 1));
	let at = random * weights.reduce((sum, w) => sum + w, 0);
	for (const [i, bot] of bots.entries()) {
		at -= weights[i];
		if (at < 0) return bot;
	}
	return bots.at(-1);
}

/**
 * How long to wait, in ms, after one gesture ends before the next starts anywhere in a list of
 * `count` bots. Only one bot gestures at a time, and each about once in fifteen seconds.
 */
export function nextPause(count: number, random: number): number {
	const each = 15000 / Math.max(1, count);
	return Math.round(Math.min(15000, Math.max(1200, each)) * (0.5 + random));
}

/**
 * How one bot breathes, blinks, sways its top and glances, in ms. The offsets say how far into
 * each cycle the bot is at any moment, so the list never moves in step.
 */
export interface Rhythm {
	breath: number;
	breathAt: number;
	/** A blink cycle holds three blinks. */
	blink: number;
	blinkAt: number;
	/** Whether the last of the three is a double blink. */
	double: boolean;
	/** How long the top holds each of its poses. */
	sway: number;
	swayAt: number;
	/** Where in the list of top poses this bot starts. */
	swayFrom: number;
	/** A glance cycle holds a glance to each side. */
	glance: number;
	glanceAt: number;
	/** Which side the first glance of each cycle goes to. */
	glanceLeft: boolean;
}

/** The ranges each part of a rhythm falls in, in ms. */
export const RHYTHM = {
	breath: [3600, 5200],
	blink: [15000, 22000],
	sway: [3500, 6000],
	glance: [16000, 26000]
} as const;

function hashed(text: string): () => number {
	let h = 2166136261;
	for (const c of text) {
		h ^= c.charCodeAt(0);
		h = Math.imul(h, 16777619);
	}
	return () => {
		h ^= h << 13;
		h ^= h >>> 17;
		h ^= h << 5;
		return ((h >>> 0) % 100000) / 100000;
	};
}

/** The rhythm of the bot with this id. The same id always moves the same way. */
export function rhythmOf(id: string): Rhythm {
	const next = hashed(`rhythm:${id}`);
	// Mix the hash a few times so ids that differ by one letter do not start alike.
	for (let i = 0; i < 4; i++) next();
	const within = ([low, high]: readonly [number, number]) => Math.round(low + next() * (high - low));
	const breath = within(RHYTHM.breath);
	const blink = within(RHYTHM.blink);
	const sway = within(RHYTHM.sway);
	const glance = within(RHYTHM.glance);
	return {
		breath,
		breathAt: Math.round(next() * breath),
		blink,
		blinkAt: Math.round(next() * blink),
		double: next() < 0.45,
		sway,
		swayAt: Math.round(next() * sway),
		swayFrom: Math.floor(next() * 8),
		glance,
		glanceAt: Math.round(next() * glance),
		glanceLeft: next() < 0.5
	};
}

/** How far the eyes may move toward the pointer, in px, and over what distances. */
export const LOOK = {
	x: 1.1,
	y: 0.7,
	/** Within this distance the look is at its strongest, and beyond it at half. */
	near: 160,
	/** A pointer this close is on the face itself, so the eyes look straight out. */
	onFace: 20
} as const;

/**
 * Where a face's eyes move, in px, for a pointer `dx` and `dy` px from the face's centre. The
 * direction is rounded to one of eight and the strength to one of two, so the eyes only move
 * when the pointer has moved enough to notice.
 */
export function lookToward(dx: number, dy: number): { x: number; y: number } {
	const distance = Math.hypot(dx, dy);
	if (distance < LOOK.onFace) return { x: 0, y: 0 };
	const angle = Math.round(Math.atan2(dy, dx) / (Math.PI / 4)) * (Math.PI / 4);
	const strength = distance <= LOOK.near ? 1 : 0.5;
	const round = (v: number) => Math.round(v * 10) / 10 || 0;
	return { x: round(Math.cos(angle) * strength * LOOK.x), y: round(Math.sin(angle) * strength * LOOK.y) };
}

/** A bot's pleasure at a step that worked: a small win, or relief when it follows a failure. */
export type Cheer = 'win' | 'relief';

/** How long the pleased face stays, in ms. Relief lingers. */
export const CHEER_MS: Record<Cheer, number> = { win: 1300, relief: 2200 };

/** A bot does not cheer for small wins more often than this, in ms. Relief is never held back. */
export const CHEER_REST_MS = 3500;

interface Progress {
	state: string;
	worked: number;
	strained: boolean;
}

/**
 * What a change in a bot's row calls for. A tool call that worked while the bot is still at work
 * is a win, and relief when the one before it had failed.
 */
export function cheerFor(before: Progress | undefined, after: Progress): Cheer | null {
	const working = after.state === 'thinking' || after.state === 'tool';
	if (!before || !working || after.worked <= before.worked) return null;
	return before.strained ? 'relief' : 'win';
}
