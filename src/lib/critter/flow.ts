// The smooth motions of a face, as keyframes for the Web Animations API. Every motion moves or
// fades one whole layer, so it only ever names `transform` or `opacity`.

import { GESTURE_STEPS, type Gesture, type Rhythm } from './alive';
import type { Mood } from './draw';

/** The layers of a face that move. See Critter.svelte for how they nest. */
export type Layer = 'lift' | 'act' | 'loop' | 'gaze' | 'eyes' | 'sway' | 'top' | 'ring';

export interface Frame {
	offset?: number;
	easing?: string;
	transform?: string;
	opacity?: number;
}

export interface Motion {
	frames: Frame[];
	ms: number;
	/** Plays for ever when true. */
	loop?: boolean;
}

/** The whole face's shift in px, tilt in degrees and stretch, about its foot. */
export interface Body {
	x?: number;
	y?: number;
	tilt?: number;
	sx?: number;
	sy?: number;
}

const n = (v: number) => String(Math.round(v * 1000) / 1000 || 0);

/** Every whole-face transform has the same functions, so any two blend part by part. */
export function body({ x = 0, y = 0, tilt = 0, sx = 1, sy = 1 }: Body): string {
	return `translate(${n(x)}px, ${n(y)}px) rotate(${n(tilt)}deg) scale(${n(sx)}, ${n(sy)})`;
}

export function shift(x: number, y: number): string {
	return `translate(${n(x)}px, ${n(y)}px)`;
}

export function turn(deg: number): string {
	return `rotate(${n(deg)}deg)`;
}

/** Eyes squeezed to `lid` across the line through them, which is tilted with the face. */
export function lid(open: number, tilt: number): string {
	return `rotate(${n(tilt)}deg) scale(1, ${n(open)}) rotate(${n(-tilt)}deg)`;
}

/** The value each layer holds at rest. */
export const REST: Record<Layer, Frame> = {
	lift: { transform: body({}) },
	act: { transform: body({}) },
	loop: { transform: body({}) },
	gaze: { transform: shift(0, 0) },
	eyes: { transform: lid(1, 0) },
	sway: { transform: turn(0) },
	top: { transform: turn(0) },
	ring: { opacity: 1 }
};

/** Slow in and out, for anything that swells and settles. */
export const SWELL = 'cubic-bezier(0.45, 0, 0.55, 1)';
/** Quick away and soft into place, for a look or a lift. */
export const OUT = 'cubic-bezier(0.2, 0.7, 0.3, 1)';
const IN = 'cubic-bezier(0.5, 0, 0.75, 0.4)';

/** How long a face takes to ease to rest when the faces stop. */
export const SETTLE_MS = 700;

/** Moods whose faces have open eyes that blink. */
export const BLINKS = new Set<Mood>(['thinking', 'working', 'grinding', 'needs', 'error', 'unsure']);
/** Moods whose eyes glance around on their own. A bot at work keeps its eyes on the job. */
export const GLANCES = new Set<Mood>(['needs', 'error', 'unsure']);
/** Moods whose eyes turn toward the pointer. A resting bot is asleep. */
export const FOLLOWS = new Set<Mood>(['thinking', 'working', 'grinding', 'needs', 'error', 'unsure', 'done', 'happy']);
/** The angles a top passes through in turn, in degrees. */
const TOP_POSES = [0, 2.5, 1, -1.5, 0.5, 2, -1, 1.5];
const SWAY_REACH = 1.6;

/** Keyframes at times in ms within `ms`, each easing into the next. */
function timed(ms: number, points: [number, Frame, string?][]): Frame[] {
	return points.map(([at, frame, easing]) => ({ ...frame, offset: Math.min(1, Math.max(0, at / ms)), ...(easing ? { easing } : {}) }));
}

/** A thinking bot's float, for a face that only bobs. */
const BOB_MS = 2400;

/**
 * The whole face's endless motion: a breath for a face that is alive all the time, a float for
 * a thinking bot and a push for a grinding one. Null for a face that holds still.
 */
export function breath(mood: Mood, rhythm?: Rhythm): Motion | null {
	if (mood === 'grinding') {
		const ms = rhythm ? 560 + (rhythm.breath % 9) * 10 : 560;
		const pushed = body({ y: 0.4, sx: 1.03, sy: 0.955 });
		return {
			loop: true,
			ms,
			frames: timed(ms, [
				[0, { transform: body({}) }, IN],
				[ms * 0.38, { transform: pushed }, SWELL],
				[ms * 0.52, { transform: pushed }, SWELL],
				[ms, { transform: body({}) }]
			])
		};
	}
	if (mood === 'thinking') {
		const ms = rhythm ? 2200 + Math.round(((rhythm.breath - 3600) / 1600) * 600) : BOB_MS;
		const up = rhythm ? body({ y: -1.6, sx: 1.008, sy: 1.022 }) : body({ y: -1.5 });
		return { loop: true, ms, frames: timed(ms, [[0, { transform: body({}) }, SWELL], [ms * 0.5, { transform: up }, SWELL], [ms, { transform: body({}) }]]) };
	}
	if (!rhythm || mood === 'pleased') return null;
	const slow = mood === 'idle' ? 1.6 : mood === 'error' ? 1.4 : mood === 'done' || mood === 'happy' ? 1.25 : 1;
	const ms = Math.round(rhythm.breath * slow);
	let low: Body = {};
	let high: Body = { sx: 1.012, sy: 1.028 };
	if (mood === 'idle') high = { sx: 1.02, sy: 1.045 };
	if (mood === 'error') {
		// Stuck: slumped low, and its breaths barely lift it.
		low = { sx: 1.012, sy: 0.975 };
		high = { sx: 1.02, sy: 0.995 };
	}
	// In a little quicker than out, then a short rest before the next.
	return {
		loop: true,
		ms,
		frames: timed(ms, [
			[0, { transform: body(low) }, SWELL],
			[ms * 0.42, { transform: body(high) }, SWELL],
			[ms * 0.9, { transform: body(low) }],
			[ms, { transform: body(low) }]
		])
	};
}

/** A blink: shut quickly, a moment closed, and open a little slower. */
const SHUT_MS = 75;
const CLOSED_MS = 35;
const OPEN_MS = 120;
const BLINK_MS = SHUT_MS + CLOSED_MS + OPEN_MS;
/** Where a double blink's second blink starts, after the first. */
const DOUBLE_MS = 330;

function blinkAt(at: number, tilt: number, shut: number, closedMs = CLOSED_MS): [number, Frame, string?][] {
	return [
		[at, { transform: lid(1, tilt) }, IN],
		[at + SHUT_MS, { transform: lid(shut, tilt) }],
		[at + SHUT_MS + closedMs, { transform: lid(shut, tilt) }, OUT],
		[at + SHUT_MS + closedMs + OPEN_MS, { transform: lid(1, tilt) }]
	];
}

/** Three blinks a cycle, unevenly spaced, the last of them double for some bots. */
export function blinks(mood: Mood, rhythm: Rhythm, tilt: number): Motion | null {
	if (mood === 'done' || mood === 'happy') {
		// Smiling eyes squeeze a little now and then, slower than a blink.
		const ms = Math.round(rhythm.blink * 1.2);
		return {
			loop: true,
			ms,
			frames: timed(ms, [
				[0, { transform: lid(1, tilt) }],
				...[0.38, 0.9].flatMap((f) => [
					[f * ms, { transform: lid(1, tilt) }, SWELL] as [number, Frame, string],
					[f * ms + 160, { transform: lid(0.55, tilt) }] as [number, Frame],
					[f * ms + 300, { transform: lid(0.55, tilt) }, SWELL] as [number, Frame, string],
					[f * ms + 520, { transform: lid(1, tilt) }] as [number, Frame]
				]),
				[ms, { transform: lid(1, tilt) }]
			])
		};
	}
	if (!BLINKS.has(mood)) return null;
	const ms = Math.round(rhythm.blink * (mood === 'error' ? 1.3 : 1));
	const points: [number, Frame, string?][] = [[0, { transform: lid(1, tilt) }]];
	for (const f of [0.3, 0.63, 0.95]) points.push(...blinkAt(f * ms, tilt, 0.1));
	if (rhythm.double) points.push(...blinkAt(0.95 * ms + DOUBLE_MS, tilt, 0.1));
	points.push([ms, { transform: lid(1, tilt) }]);
	return { loop: true, ms, frames: timed(ms, points) };
}

/** The eyes dart to one side, hold, come back, and later do the same to the other side. */
export function glances(mood: Mood, rhythm: Rhythm): Motion | null {
	if (!GLANCES.has(mood)) return null;
	const ms = Math.round(rhythm.glance * (mood === 'needs' ? 2 : mood === 'error' ? 1.5 : 1));
	const side = rhythm.glanceLeft ? -1 : 1;
	const rest = { transform: shift(0, 0) };
	const look = (at: number, hold: number, x: number, y: number): [number, Frame, string?][] => [
		[at, rest, OUT],
		[at + 130, { transform: shift(x, y) }],
		[at + hold, { transform: shift(x, y) }, SWELL],
		[at + hold + 260, rest]
	];
	return {
		loop: true,
		ms,
		frames: timed(ms, [[0, rest], ...look(0.25 * ms, 1400, side * 0.9, -0.2), ...look(0.75 * ms, 1100, -side * 0.8, 0.1), [ms, rest]])
	};
}

/** The top drifts through its angles, one after another, like a stalk in a soft breeze. */
export function sway(mood: Mood, rhythm: Rhythm): Motion {
	const hold = Math.round(rhythm.sway * (mood === 'idle' ? 1.4 : 1));
	const ms = hold * TOP_POSES.length;
	// A slow drift shows less than a step does, so it goes a little further.
	const angles = TOP_POSES.map((_, i) => TOP_POSES[(i + rhythm.swayFrom) % TOP_POSES.length] * SWAY_REACH);
	// Starting from upright, so it can begin from rest.
	angles[0] = 0;
	return {
		loop: true,
		ms,
		frames: [...angles, 0].map((a, i) => ({ offset: i / TOP_POSES.length, transform: turn(a), easing: SWELL }))
	};
}

/** The waiting ring breathes over two breaths: strong for one, softer for the next. */
export function ringPulse(rhythm: Rhythm): Motion {
	const ms = rhythm.breath * 2;
	return {
		loop: true,
		ms,
		frames: [
			{ offset: 0, opacity: 1, easing: SWELL },
			{ offset: 0.5, opacity: 0.72, easing: SWELL },
			{ offset: 1, opacity: 1 }
		]
	};
}

/** What a gesture does to each layer it moves, ready to play. */
export type Played = Partial<Record<'act' | 'eyes' | 'gaze' | 'top', Motion>>;

/** How long a gesture's last pose takes to ease back to rest. */
const RETURN_MS = 260;

/**
 * A gesture as smooth motion: each of its poses is reached part way into its step and held to
 * the step's end, then the face eases back to rest. `gaze` is where the eyes rest meanwhile.
 */
export function gesture(name: Gesture, tilt: number, gaze = { x: 0, y: 0 }): Played {
	const steps = GESTURE_STEPS[name];
	const ms = steps.reduce((sum, s) => sum + s.ms, 0) + RETURN_MS;
	const at: number[] = [];
	let t = 0;
	for (const s of steps) {
		at.push(t);
		t += s.ms;
	}
	const build = (moves: (s: (typeof steps)[number]) => boolean, frame: (s: Partial<(typeof steps)[number]>) => Frame): Motion | undefined => {
		if (!steps.some(moves)) return undefined;
		const points: [number, Frame, string?][] = [[0, frame({}), SWELL]];
		steps.forEach((s, i) => {
			const arrive = Math.min(s.ms * 0.6, 220);
			points.push([at[i] + arrive, frame(s), SWELL]);
			if (s.ms - arrive > 40) points.push([at[i] + s.ms, frame(s), SWELL]);
		});
		points.push([ms, frame({})]);
		return { ms, frames: timed(ms, points) };
	};
	const played: Played = {};
	const act = build(
		(s) => s.x !== undefined || s.y !== undefined || s.tilt !== undefined || s.sx !== undefined || s.sy !== undefined,
		(s) => ({ transform: body(s) })
	);
	const eyes = build(
		(s) => s.lid !== undefined,
		(s) => ({ transform: lid(s.lid ?? 1, tilt) })
	);
	const look = build(
		(s) => s.gx !== undefined || s.gy !== undefined,
		(s) => ({ transform: shift(gaze.x + (s.gx ?? 0), gaze.y + (s.gy ?? 0)) })
	);
	const top = build(
		(s) => s.top !== undefined,
		(s) => ({ transform: turn(s.top ?? 0) })
	);
	if (act) played.act = act;
	if (eyes) played.eyes = eyes;
	if (look) played.gaze = look;
	if (top) played.top = top;
	return played;
}

/** The short motion a change into this mood sets off once, on the whole face. */
export function moodMoment(mood: Mood): Motion | null {
	const rest = { transform: body({}) };
	if (mood === 'pleased') {
		// A small jump for a step that worked: crouch, spring up, land soft.
		const ms = 680;
		return {
			ms,
			frames: timed(ms, [
				[0, rest, SWELL],
				[120, { transform: body({ sx: 1.07, sy: 0.92 }) }, OUT],
				[320, { transform: body({ y: -4, sx: 0.96, sy: 1.06 }) }, IN],
				[500, { transform: body({ sx: 1.04, sy: 0.965 }) }, SWELL],
				[ms, rest]
			])
		};
	}
	if (mood === 'grinding') {
		// A jolt of frustration as a tool call fails.
		const ms = 520;
		return {
			ms,
			frames: timed(ms, [
				[0, rest, OUT],
				[90, { transform: body({ tilt: -7 }) }, SWELL],
				[210, { transform: body({ tilt: 6 }) }, SWELL],
				[330, { transform: body({ tilt: -3.5 }) }, SWELL],
				[ms, rest]
			])
		};
	}
	if (mood === 'needs' || mood === 'done') {
		// Sits down a touch and rises to meet the person.
		const ms = mood === 'needs' ? 640 : 540;
		return {
			ms,
			frames: timed(ms, [
				[0, rest, SWELL],
				[ms * 0.25, { transform: body({ y: 1.5, sx: 1.03, sy: 0.97 }) }, OUT],
				[ms * 0.6, { transform: body({ y: -2, sx: 0.99, sy: 1.02 }) }, SWELL],
				[ms, rest]
			])
		};
	}
	return null;
}

/** The hop when a bot is chosen: a squash, a small jump and a soft landing. */
export const HOP: Motion = {
	ms: 480,
	frames: timed(480, [
		[0, { transform: body({}) }, OUT],
		[100, { transform: body({ sx: 1.1, sy: 0.88 }) }, OUT],
		[240, { transform: body({ y: -5, sx: 0.95, sy: 1.07 }) }, IN],
		[370, { transform: body({ sx: 1.04, sy: 0.96 }) }, SWELL],
		[480, { transform: body({}) }]
	])
};

/** How much taller a face stands while the pointer rests on its row. */
export const PERKED = body({ y: -1, sx: 1.04, sy: 1.04 });
export const PERK_MS = 260;
/** How long the eyes take to turn to a new place. */
export const LOOK_MS = 240;
