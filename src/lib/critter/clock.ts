// The one slow clock that moves every face. Each tick works out the faces' poses and writes
// only what changed, cheapest first, within a small budget of writes. Between ticks a face is
// still, except for the few frames in which it eases from one animation into the next.

import { GESTURE_MS, lookToward, nextPause, pickBot, pickGesture, rhythmOf, stepAt, type Gesture, type Rhythm } from './alive';
import type { Mood } from './draw';
import { between, outerOf, partsOf, poseAt, REST, type Part, type Pose } from './pose';

/** A face the clock moves. */
export interface Face {
	/** The bot it shows. Every face of one bot plays that bot's gestures. */
	id?: string;
	/** Alive all the time: breathing, blinking, glancing and following the pointer. */
	lively: boolean;
	size: number;
	mood(): Mood;
	/** Whether its drawing has this part. */
	has(part: Part): boolean;
	/** Its centre on screen. Read only when the pointer arrives or the list moves. */
	centre(): { x: number; y: number };
	write(name: 'transform' | Part, value: string): void;
}

/** A focused window's tick, and a quarter of the rate when the window is not focused. */
export const TICK_MS = 100;
export const QUIET_TICK_MS = 400;

/**
 * Writes allowed per tick on average, in all and inside drawings, with at most two in hand.
 * A face that bobs or grinds is written on every tick of its own, outside this budget. The
 * pointer allows more while it is over the list.
 */
export const BUDGET = { rest: 0.95, quiet: 0.75, pointer: 1.5, parts: 0.35 } as const;
const HELD = 2;

/** Faces given a new breath pose each tick, the longest unchanged first. */
const ROUND = 2;
/** Faces whose eyes turn toward the pointer each tick. */
const LOOKS_PER_TICK = 2;
/** How long the larger budget lasts after the pointer leaves, so the eyes can come back. */
const POINTER_AFTER_MS = 1500;
/** How long the pointer rests on a row before its face answers, so a passing pointer moves nothing. */
export const DWELL_MS = 250;
/** How long a face takes to ease from one animation into the next, and how far apart its frames are. */
export const GLIDE_MS = 130;
export const FRAME_MS = 33;

const RESTING_PARTS = partsOf(REST);
const PARTS = Object.keys(RESTING_PARTS) as Part[];

interface Shown {
	transform: string;
	/** When the transform was last written. */
	movedAt: number;
	/** Whether the transform shows the face standing taller for the pointer. */
	perked: boolean;
	/** Whether the transform holds a step of a gesture. */
	stepping: boolean;
	/** The mood the transform was worked out for. */
	mood?: Mood;
	/** The pose the face is drawn in at this moment. */
	outer: Pose;
	parts: Record<Part, string>;
	rhythm?: Rhythm;
}

interface Write {
	face: Face;
	name: 'transform' | Part;
	value: string;
	/** Lower goes first. */
	order: number;
	/** Written on every tick of its own, outside the budget. */
	free?: boolean;
	/** What it takes from the budget in all and from the parts budget. */
	cost: number;
	/** A blink or glance pays the parts budget for its way back when it starts. */
	partCost?: number;
	/** Waits until the parts budget is full, so blinks and glances come first. */
	spare?: boolean;
	/** For a transform: the pose it draws, and what that pose holds. */
	pose?: Pose;
	perked?: boolean;
	stepping?: boolean;
	mood?: Mood;
	/** The face changes animation with this write, so it eases into it. */
	joins?: boolean;
}

/** A face on its way from one pose to another. */
interface Glide {
	from: Pose;
	to: Pose;
	/** The transform it ends on. */
	value: string;
	at: number;
}

export class Clock {
	readonly faces = new Map<Face, Shown>();
	/** What the clock has written, for checking the budget. */
	readonly counts = { outer: 0, parts: 0, free: 0, eased: 0 };
	private glides = new Map<Face, Glide>();

	/**
	 * With `eases`, a face eases from one animation into the next over a few frames, and
	 * whoever runs the clock must call `frame` while `gliding` is true.
	 */
	constructor(private readonly eases = false) {}

	/** Whether any face is easing into a new pose. */
	get gliding(): boolean {
		return this.glides.size > 0;
	}

	private gesture: { id: string; name: Gesture; at: number } | null = null;
	private nextGesture = 0;
	private total = 1;
	private partTokens = 1;
	private pointer: { x: number; y: number } | null = null;
	private pointerAt = -Infinity;
	private centres: Map<Face, { x: number; y: number }> | null = null;
	private looks = new Map<Face, { x: number; y: number }>();
	/** The bot whose row the pointer is on, since when, and whether it has stirred for it. */
	private hovered: { id: string; at: number; stirred: boolean } | null = null;

	/** The gesture being played, if any. */
	get playing(): { id: string; name: Gesture } | null {
		return this.gesture;
	}

	add(face: Face) {
		this.faces.set(face, { transform: '', movedAt: -Infinity, perked: false, stepping: false, outer: REST, parts: { ...RESTING_PARTS }, rhythm: face.lively && face.id ? rhythmOf(face.id) : undefined });
		this.centres = null;
	}

	remove(face: Face) {
		const shown = this.faces.get(face);
		if (shown) this.settle(face, shown);
		this.faces.delete(face);
		this.glides.delete(face);
		this.looks.delete(face);
		this.centres = null;
	}

	/** Puts every face back at rest, as when motion stops. */
	reset() {
		for (const [face, shown] of this.faces) this.settle(face, shown);
		this.looks.clear();
		this.gesture = null;
	}

	/** The pointer is over the list at this place on screen. */
	point(x: number, y: number, now: number) {
		this.pointer = { x, y };
		this.pointerAt = now;
	}

	leave(now: number) {
		this.pointer = null;
		this.pointerAt = now;
		this.centres = null;
		this.hovered = null;
	}

	/** The pointer is on this bot's row, or on no row. */
	hover(id: string | null, now: number) {
		if (id === (this.hovered?.id ?? null)) return;
		this.hovered = id === null ? null : { id, at: now, stirred: false };
	}

	/** The faces have moved on screen, so they are measured again when next needed. */
	remeasure() {
		this.centres = null;
	}

	tick(now: number, focused: boolean, random: () => number = Math.random) {
		const pointing = this.pointer !== null || now - this.pointerAt < POINTER_AFTER_MS;
		const rate = pointing ? BUDGET.pointer : focused ? BUDGET.rest : BUDGET.quiet;
		this.total = Math.min(HELD, this.total + rate);
		this.partTokens = Math.min(HELD, this.partTokens + BUDGET.parts);

		const lively = [...this.faces.keys()].filter((f) => f.lively);
		this.pace(now, focused, lively, random);
		this.follow(lively);
		const rested = this.rested(now, lively);

		const writes: Write[] = [];
		const breaths: Write[] = [];
		for (const [face, shown] of this.faces) {
			const mood = face.mood();
			const gesturing = this.gesture !== null && this.gesture.id === face.id && now < this.gesture.at + GESTURE_MS[this.gesture.name] + 300;
			const stepping = gesturing && stepAt(this.gesture!.name, now - this.gesture!.at) !== null;
			const perked = face.lively && face.id === rested && mood !== 'idle';
			const pose = poseAt({ mood, t: now, rhythm: shown.rhythm, gesture: gesturing ? this.gesture : null, look: this.looks.get(face) ?? null, perked });

			const transform = outerOf(pose, face.size * 0.4);
			if (transform !== shown.transform) {
				const fast = mood === 'thinking' || mood === 'grinding';
				// Going into or out of a gesture, a lift for the pointer, or a new mood.
				const joins = stepping !== shown.stepping || perked !== shown.perked || (shown.mood !== undefined && mood !== shown.mood);
				const held = { pose, perked, stepping, mood, joins };
				if (fast && !joins) writes.push({ face, name: 'transform', value: transform, order: 0, free: true, cost: 0, ...held });
				else if (gesturing || joins) writes.push({ face, name: 'transform', value: transform, order: 1, cost: 1, ...held });
				else breaths.push({ face, name: 'transform', value: transform, order: 3, cost: 1, ...held });
			} else {
				shown.perked = perked;
				shown.stepping = stepping;
				shown.mood = mood;
			}

			const parts = partsOf(pose);
			for (const part of PARTS) {
				if (parts[part] === shown.parts[part] || !face.has(part)) continue;
				const value = parts[part];
				if (part === '--top') {
					writes.push({ face, name: part, value, order: gesturing ? 1 : 4, cost: 1, spare: !gesturing });
				} else if (value === RESTING_PARTS[part]) {
					writes.push({ face, name: part, value, order: 1, cost: 0 });
				} else {
					const away = shown.parts[part] === RESTING_PARTS[part];
					writes.push({ face, name: part, value, order: gesturing ? 1 : part === '--ring' ? 4 : 2, cost: 1, partCost: away ? 2 : 1, spare: part === '--ring' });
				}
			}
		}

		breaths.sort((a, b) => this.faces.get(a.face)!.movedAt - this.faces.get(b.face)!.movedAt);
		writes.push(...breaths.slice(0, ROUND));
		writes.sort((a, b) => a.order - b.order);
		for (const w of writes) {
			const part = w.name !== 'transform';
			if (!w.free) {
				const parted = part && !pointing;
				const partCost = w.partCost ?? w.cost;
				if (this.total < w.cost || (parted && this.partTokens < (w.spare ? HELD : partCost))) continue;
				this.total -= w.cost;
				if (parted) this.partTokens -= partCost;
			} else if (pointing) {
				// While the pointer is over the list, a bobbing face takes its share of the budget.
				this.total = Math.max(-HELD, this.total - 1);
			}
			if (part) this.apply(w.face, w.name, w.value);
			else this.move(w, now);
			if (w.free) this.counts.free++;
			else if (part) this.counts.parts++;
			else this.counts.outer++;
		}
	}

	/** Starts a gesture now and then, one bot at a time. */
	private pace(now: number, focused: boolean, lively: Face[], random: () => number) {
		const ids = [...new Map(lively.filter((f) => f.id).map((f) => [f.id!, { id: f.id!, mood: f.mood() }])).values()];
		if (this.gesture && now >= this.gesture.at + GESTURE_MS[this.gesture.name]) {
			this.gesture = null;
			this.nextGesture = now + nextPause(ids.length, random());
		}
		if (this.nextGesture === 0) this.nextGesture = now + nextPause(ids.length, random());
		if (this.gesture || !focused || now < this.nextGesture) return;
		const bot = pickBot(ids, random());
		if (bot) this.gesture = { id: bot.id, name: pickGesture(bot.mood, random()), at: now };
	}

	/**
	 * The bot whose row the pointer has rested on, if any. A sleeping one stirs once for it,
	 * after any gesture already playing, and the stir plays to its end wherever the pointer
	 * goes next.
	 */
	private rested(now: number, lively: Face[]): string | null {
		const hovered = this.hovered;
		if (!hovered || now - hovered.at < DWELL_MS) return null;
		if (!hovered.stirred) {
			const asleep = lively.find((f) => f.id === hovered.id)?.mood() === 'idle';
			if (asleep && this.gesture === null) this.gesture = { id: hovered.id, name: 'stir', at: now };
			hovered.stirred = !asleep || this.gesture?.name === 'stir';
		}
		return hovered.id;
	}

	/** Turns a few faces' eyes toward the pointer, nearest first. */
	private follow(lively: Face[]) {
		if (!this.pointer) {
			this.looks.clear();
			return;
		}
		this.centres ??= new Map(lively.map((f) => [f, f.centre()]));
		const pointer = this.pointer;
		const due = lively
			.map((face) => {
				const c = this.centres!.get(face) ?? face.centre();
				const look = lookToward(pointer.x - c.x, pointer.y - c.y);
				const shown = this.looks.get(face);
				return { face, look, distance: Math.hypot(pointer.x - c.x, pointer.y - c.y), changed: !shown || shown.x !== look.x || shown.y !== look.y };
			})
			.filter((d) => d.changed)
			.sort((a, b) => a.distance - b.distance);
		for (const d of due.slice(0, LOOKS_PER_TICK)) this.looks.set(d.face, d.look);
	}

	/** Draws a face in its new pose: at once, or eased over the next frames when it changes animation. */
	private move(w: Write, now: number) {
		const shown = this.faces.get(w.face)!;
		const to = w.pose ?? REST;
		const running = this.glides.get(w.face);
		if (this.eases && w.joins) {
			// A change that comes part-way through another carries on from where the face is.
			this.glides.set(w.face, { from: shown.outer, to, value: w.value, at: now });
		} else if (running) {
			running.to = to;
			running.value = w.value;
		} else {
			w.face.write('transform', w.value);
			shown.outer = to;
		}
		shown.transform = w.value;
		shown.movedAt = now;
		shown.perked = w.perked ?? false;
		shown.stepping = w.stepping ?? false;
		shown.mood = w.mood;
	}

	/** Draws the next frame of every face that is easing. Returns whether any still is. */
	frame(now: number): boolean {
		for (const [face, glide] of this.glides) {
			const shown = this.faces.get(face)!;
			const k = Math.min(1, Math.max(0, (now - glide.at) / GLIDE_MS));
			if (k >= 1) {
				shown.outer = glide.to;
				face.write('transform', glide.value);
				this.glides.delete(face);
			} else {
				// Fast at first and slowing into place.
				shown.outer = between(glide.from, glide.to, 1 - (1 - k) ** 3);
				face.write('transform', outerOf(shown.outer, face.size * 0.4));
			}
			this.counts.eased++;
		}
		return this.glides.size > 0;
	}

	private apply(face: Face, name: 'transform' | Part, value: string) {
		const shown = this.faces.get(face)!;
		if (name === 'transform') shown.transform = value;
		else shown.parts[name] = value;
		face.write(name, value);
	}

	private settle(face: Face, shown: Shown) {
		const easing = this.glides.delete(face);
		shown.perked = false;
		shown.stepping = false;
		shown.mood = undefined;
		shown.outer = REST;
		if (shown.transform !== '' || easing) this.apply(face, 'transform', '');
		for (const part of PARTS) if (shown.parts[part] !== RESTING_PARTS[part]) this.apply(face, part, RESTING_PARTS[part]);
	}
}
