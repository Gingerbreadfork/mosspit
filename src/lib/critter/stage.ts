// Moves the faces smoothly. Endless motions such as breaths and blinks are started once and left
// to the engine; moments such as a gesture or a look are started when they happen. Script never
// writes a style while anything plays, and when the faces stop, every layer eases to rest and
// nothing is left running.

import { lookToward, nextPause, pickBot, pickGesture, rhythmOf, type Gesture, type Rhythm } from './alive';
import { DWELL_MS } from './clock';
import type { Mood } from './draw';
import {
	blinks,
	body,
	breath,
	FOLLOWS,
	gesture,
	glances,
	HOP,
	LOOK_MS,
	moodMoment,
	OUT,
	PERK_MS,
	REST,
	ringPulse,
	SETTLE_MS,
	shift,
	sway,
	SWELL,
	type Frame,
	type Layer,
	type Motion
} from './flow';
import { restsIn, smoothNow, type FaceMotion } from '../motion';

/** The little of an element and an animation the stage uses. */
export interface Target {
	animate(frames: Keyframe[], options: KeyframeAnimationOptions): Animation;
	style?: { transform: string };
}

export interface StageFace {
	/** The bot it shows. Every face of one bot plays that bot's gestures. */
	id?: string;
	/** Alive all the time: breathing, blinking, glancing and following the pointer. */
	lively: boolean;
	mood: Mood;
	/** The layers its drawing has. */
	layers: Partial<Record<Layer, Target>>;
	/** The tilt of the line through the eyes, in degrees. */
	tilt: number;
	/** Its centre on screen. Read only when the pointer arrives or the list moves. */
	centre(): { x: number; y: number };
}

/** What the stage needs from the window, so it can be run without one. */
export interface Env {
	now(): number;
	random(): number;
	hidden(): boolean;
	focused(): boolean;
	reduced(): boolean;
	/** The value a layer shows right now, as computed style gives it. */
	current(target: Target, property: 'transform' | 'opacity'): string;
	later(fn: () => void, ms: number): unknown;
	cancel(timer: unknown): void;
}

interface Held {
	anim: Animation;
	from: number[];
	to: number[];
}

interface Shown {
	face: StageFace;
	rhythm?: Rhythm;
	loops: Map<Layer, Animation>;
	/** Gestures and other moments, which end by themselves. */
	moments: Map<Layer, Animation>;
	/** Where the eyes look toward the pointer, and the lift for a pointer resting on the row. */
	look?: Held;
	perk?: Held;
	/** The eases to rest, which hold their end. */
	rests: Animation[];
}

const PROPERTY = (layer: Layer) => (layer === 'ring' ? 'opacity' : 'transform');

/** The point a held animation has reached, from its own progress. */
function reached(held: Held | undefined, size: number): number[] {
	if (!held) return Array(size).fill(0);
	const k = held.anim.playState === 'finished' ? 1 : (held.anim.effect?.getComputedTiming().progress ?? 0);
	return held.to.map((to, i) => held.from[i] + (to - held.from[i]) * k);
}

const perked = ([k]: number[]) => body({ y: -k, sx: 1 + 0.04 * k, sy: 1 + 0.04 * k });

export class Stage {
	choice: FaceMotion = 'here';
	readonly faces = new Map<StageFace, Shown>();
	private moving = false;
	private input: number;
	private change = -Infinity;
	private restTimer: unknown;
	private gestureTimer: unknown;
	private dwellTimer: unknown;
	private playing: { id: string; name: Gesture } | null = null;
	private pointer: { x: number; y: number } | null = null;
	private centres: Map<StageFace, { x: number; y: number }> | null = null;
	/** The bot whose row the pointer rests on, once it has rested long enough. */
	private rested: string | null = null;
	private hovered: string | null = null;
	/** A sleeping bot waiting to stir until the gesture playing ends. */
	private stirNext: string | null = null;

	constructor(private readonly env: Env) {
		// Opening Mosspit counts as using it.
		this.input = env.now();
	}

	/** Whether the faces move at this moment. */
	get live(): boolean {
		return this.moving;
	}

	add(face: StageFace) {
		const shown: Shown = { face, rhythm: face.lively && face.id ? rhythmOf(face.id) : undefined, loops: new Map(), moments: new Map(), rests: [] };
		this.faces.set(face, shown);
		this.centres = null;
		this.refresh();
		if (!this.moving) return this.rest(shown, true);
		this.startLoops(shown);
		this.moodMoment(shown);
	}

	/** The face was drawn again, for a new mood or new layers. */
	update(face: StageFace, before: StageFace) {
		const shown = this.faces.get(before);
		if (!shown) return this.add(face);
		this.faces.delete(before);
		this.faces.set(face, shown);
		this.stopAll(shown);
		// A pose held at rest belongs to the drawing it was made for.
		const held = before.layers.loop?.style;
		if (held?.transform) held.transform = '';
		shown.face = face;
		shown.look = undefined;
		shown.perk = undefined;
		this.centres = null;
		const changed = face.mood !== before.mood;
		if (changed && face.lively) this.change = this.env.now();
		this.refresh();
		if (!this.moving) return this.rest(shown, true);
		this.startLoops(shown);
		if (this.rested !== null && this.rested === face.id && face.mood !== 'idle') this.perk(shown, true);
		if (this.pointer) this.follow();
		if (changed) this.moodMoment(shown);
	}

	remove(face: StageFace) {
		const shown = this.faces.get(face);
		if (shown) this.stopAll(shown);
		this.faces.delete(face);
		this.centres = null;
		if (this.faces.size === 0) this.refresh();
	}

	setChoice(choice: FaceMotion) {
		this.choice = choice;
		this.refresh();
	}

	/** The person moved the pointer or pressed a key in the window. */
	noteInput() {
		this.input = this.env.now();
		if (!this.moving) this.refresh();
	}

	/** Starts or stops the faces to suit the choice and the window. */
	refresh() {
		if (this.faces.size === 0 && !this.moving) return;
		const m ={ now: this.env.now(), hidden: this.env.hidden(), focused: this.env.focused(), reduced: this.env.reduced(), input: this.input, change: this.change };
		const should = this.faces.size > 0 && smoothNow(this.choice, m);
		if (should && !this.moving) this.start();
		else if (!should && this.moving) this.stop(m.hidden || m.reduced);
		this.env.cancel(this.restTimer);
		this.restTimer = undefined;
		const wait = this.moving ? restsIn(this.choice, m) : null;
		if (wait !== null) this.restTimer = this.env.later(() => this.refresh(), wait + 50);
	}

	private start() {
		this.moving = true;
		for (const shown of this.faces.values()) this.startLoops(shown);
		if (this.rested !== null) this.restOn(this.rested);
		this.pace();
	}

	/** Every face eases to rest, or goes there at once when it cannot be seen. */
	private stop(instant: boolean) {
		this.moving = false;
		this.env.cancel(this.gestureTimer);
		this.env.cancel(this.dwellTimer);
		this.gestureTimer = this.dwellTimer = undefined;
		this.playing = null;
		this.stirNext = null;
		for (const shown of this.faces.values()) this.rest(shown, instant);
	}

	private rest(shown: Shown, instant: boolean) {
		const layers = (Object.entries(shown.face.layers) as [Layer, Target | undefined][]).filter((e): e is [Layer, Target] => e[1] !== undefined);
		const now = layers.map(([layer, target]) => (instant ? null : this.env.current(target, PROPERTY(layer))));
		this.stopAll(shown);
		shown.look = shown.perk = undefined;
		layers.forEach(([layer, target], i) => {
			const to = this.restOf(shown, layer);
			const from = now[i];
			const key = PROPERTY(layer);
			// A layer already at rest needs nothing, unless its rest is a pose of its own.
			if ((from === null || from === 'none' || from === '1') && to[key] === REST[layer][key]) return;
			const frames = from === null || from === 'none' ? [to, to] : [{ [key]: from }, to];
			const anim = target.animate(frames as Keyframe[], { duration: instant ? 0 : SETTLE_MS, easing: SWELL, fill: 'forwards' });
			shown.rests.push(anim);
			// Once at rest nothing is left in effect; a rest that is a pose of its own stays as a plain style.
			anim.finished.then(
				() => {
					if (to[key] !== REST[layer][key]) anim.commitStyles();
					anim.cancel();
					shown.rests = shown.rests.filter((a) => a !== anim);
				},
				() => {}
			);
		});
	}

	/** The value a layer settles to: rest, or the pose its endless motion starts from. */
	private restOf(shown: Shown, layer: Layer): Frame {
		const first = layer === 'loop' ? breath(shown.face.mood, shown.rhythm)?.frames[0] : undefined;
		return first ? { [PROPERTY(layer)]: first[PROPERTY(layer)] } : REST[layer];
	}

	private stopAll(shown: Shown) {
		for (const a of shown.loops.values()) a.cancel();
		for (const a of shown.moments.values()) a.cancel();
		for (const a of shown.rests) a.cancel();
		shown.look?.anim.cancel();
		shown.perk?.anim.cancel();
		shown.loops.clear();
		shown.moments.clear();
		shown.rests = [];
	}

	private play(target: Target, motion: Motion, delay = 0, fill: FillMode = 'none'): Animation {
		return target.animate(motion.frames as Keyframe[], { duration: motion.ms, iterations: motion.loop ? Infinity : 1, delay, fill });
	}

	/** Starts a face's endless motions, each from its rest, a little apart from every other bot's. */
	private startLoops(shown: Shown) {
		for (const a of shown.loops.values()) a.cancel();
		for (const a of shown.rests) a.cancel();
		shown.loops.clear();
		shown.rests = [];
		const { face, rhythm: r } = shown;
		const { mood, layers } = face;
		const loops: [Layer, Motion | null, number][] = [['loop', breath(mood, r), r ? r.breathAt % 1500 : 0]];
		if (r) {
			loops.push(['eyes', blinks(mood, r, face.tilt), r.blinkAt % 4000]);
			if (!shown.look) loops.push(['gaze', glances(mood, r), r.glanceAt % 5000]);
			loops.push(['sway', sway(mood, r), (r.swayAt % 1200) + 300]);
			if (mood === 'needs') loops.push(['ring', ringPulse(r), r.breathAt % 1500]);
		}
		for (const [layer, motion, delay] of loops) {
			const target = layers[layer];
			if (motion && target) shown.loops.set(layer, this.play(target, motion, delay));
		}
	}

	/** Plays a moment on one layer, taking over from any moment already there. */
	private moment(shown: Shown, layer: Layer, motion: Motion) {
		const target = shown.face.layers[layer];
		if (!target) return;
		const running = shown.moments.get(layer);
		let frames = motion.frames;
		if (running && running.playState === 'running') {
			// Starts from wherever the last one had got to, so nothing jumps.
			frames = [{ ...frames[0], transform: this.env.current(target, 'transform') }, ...frames.slice(1)];
			running.cancel();
		}
		const anim = this.play(target, { ...motion, frames });
		shown.moments.set(layer, anim);
	}

	private moodMoment(shown: Shown) {
		const motion = moodMoment(shown.face.mood);
		if (motion) this.moment(shown, 'act', motion);
	}

	/** The chosen bot's face hops. */
	hop(id: string) {
		if (!this.moving) return;
		for (const shown of this.faces.values()) if (shown.face.lively && shown.face.id === id) this.moment(shown, 'act', HOP);
	}

	/** Waits, then plays a gesture on one bot, one bot at a time. */
	private pace() {
		this.env.cancel(this.gestureTimer);
		const ids = this.bots();
		this.gestureTimer = this.env.later(() => this.gestureNow(), nextPause(ids.length, this.env.random()));
	}

	private bots(): { id: string; mood: Mood }[] {
		return [...new Map([...this.faces.keys()].filter((f) => f.lively && f.id).map((f) => [f.id!, { id: f.id!, mood: f.mood }])).values()];
	}

	private gestureNow() {
		this.gestureTimer = undefined;
		if (!this.moving) return;
		const bot = pickBot(this.bots(), this.env.random());
		if (bot) this.perform(bot.id, pickGesture(bot.mood, this.env.random()));
		else this.pace();
	}

	/** Plays a gesture on every face of one bot, and paces the next once it ends. */
	private perform(id: string, name: Gesture) {
		let ms = 0;
		for (const shown of this.faces.values()) {
			if (shown.face.id !== id) continue;
			const played = gesture(name, shown.face.tilt, shown.look ? { x: shown.look.to[0], y: shown.look.to[1] } : undefined);
			for (const [layer, motion] of Object.entries(played) as [Layer, Motion][]) {
				this.moment(shown, layer, motion);
				ms = Math.max(ms, motion.ms);
			}
		}
		this.env.cancel(this.gestureTimer);
		this.playing = { id, name };
		this.gestureTimer = this.env.later(() => {
			this.playing = null;
			this.gestureTimer = undefined;
			if (!this.moving) return;
			const stir = this.stirNext;
			this.stirNext = null;
			if (stir !== null) this.perform(stir, 'stir');
			else this.pace();
		}, ms);
	}

	/** The gesture playing, if any. */
	get gesturing(): { id: string; name: Gesture } | null {
		return this.playing;
	}

	/** The pointer is on this bot's row, or on no row. A pointer that only passes moves nothing. */
	hover(id: string | null) {
		if (id === this.hovered) return;
		this.hovered = id;
		this.env.cancel(this.dwellTimer);
		this.dwellTimer = undefined;
		if (this.rested !== null) {
			const was = this.rested;
			this.rested = null;
			for (const shown of this.faces.values()) if (shown.face.id === was && shown.perk) this.perk(shown, false);
		}
		if (id === null) return;
		this.dwellTimer = this.env.later(() => {
			this.dwellTimer = undefined;
			this.rested = id;
			if (this.moving) this.restOn(id, true);
		}, DWELL_MS);
	}

	/** The pointer has rested on this bot's row: it stands a little taller, or stirs if asleep. */
	private restOn(id: string, arriving = false) {
		const faces = [...this.faces.values()].filter((s) => s.face.lively && s.face.id === id);
		if (faces.length === 0) return;
		if (faces[0].face.mood === 'idle') {
			if (!arriving) return;
			if (this.playing) this.stirNext = id;
			else this.perform(id, 'stir');
			return;
		}
		for (const shown of faces) this.perk(shown, true);
	}

	private perk(shown: Shown, up: boolean) {
		const target = shown.face.layers.lift;
		if (!target) return;
		const from = reached(shown.perk, 1);
		const to = [up ? 1 : 0];
		shown.perk?.anim.cancel();
		const anim = target.animate([{ transform: perked(from) }, { transform: perked(to) }], { duration: PERK_MS, easing: OUT, fill: up ? 'forwards' : 'none' });
		shown.perk = up ? { anim, from, to } : undefined;
		if (!up) shown.moments.set('lift', anim);
	}

	/** The pointer is over the list at this place on screen. */
	point(x: number, y: number) {
		this.pointer = { x, y };
		if (this.moving) this.follow();
	}

	/** Turns the eyes that follow toward the pointer, each only when where it looks changes. */
	private follow() {
		const pointer = this.pointer;
		if (!pointer) return;
		const lively = [...this.faces.values()].filter((s) => s.face.lively && s.face.layers.gaze && FOLLOWS.has(s.face.mood));
		this.centres ??= new Map(lively.map((s) => [s.face, s.face.centre()]));
		for (const shown of lively) {
			const c = this.centres.get(shown.face) ?? shown.face.centre();
			const look = lookToward(pointer.x - c.x, pointer.y - c.y);
			const was = shown.look?.to;
			if (was && was[0] === look.x && was[1] === look.y) continue;
			this.lookTo(shown, [look.x, look.y]);
		}
	}

	private lookTo(shown: Shown, to: number[]) {
		const target = shown.face.layers.gaze!;
		let from = reached(shown.look, 2);
		const glance = shown.loops.get('gaze');
		if (glance) {
			// Takes over from a glance wherever the eyes are.
			const m = /matrix\(([^)]*)\)/.exec(this.env.current(target, 'transform'));
			const parts = m ? m[1].split(',').map(Number) : [];
			from = parts.length === 6 ? [parts[4], parts[5]] : [0, 0];
			glance.cancel();
			shown.loops.delete('gaze');
		}
		shown.look?.anim.cancel();
		const anim = target.animate([{ transform: shift(from[0], from[1]) }, { transform: shift(to[0], to[1]) }], { duration: LOOK_MS, easing: OUT, fill: 'forwards' });
		shown.look = { anim, from, to };
	}

	leave() {
		this.pointer = null;
		this.centres = null;
		this.hover(null);
		for (const shown of this.faces.values()) {
			if (!shown.look) continue;
			this.lookTo(shown, [0, 0]);
			const back = shown.look.anim;
			back.finished.then(
				() => {
					if (shown.look?.anim !== back || !this.moving) return;
					back.cancel();
					shown.look = undefined;
					const motion = shown.rhythm && glances(shown.face.mood, shown.rhythm);
					const target = shown.face.layers.gaze;
					if (motion && target) shown.loops.set('gaze', this.play(target, motion, 400));
				},
				() => {}
			);
		}
	}

	/** The faces have moved on screen, so they are measured again when next needed. */
	remeasure() {
		this.centres = null;
	}
}
