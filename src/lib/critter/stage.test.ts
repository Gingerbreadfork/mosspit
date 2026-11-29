import { describe, expect, it } from 'vitest';
import { DWELL_MS } from './clock';
import type { Mood } from './draw';
import { SETTLE_MS, type Layer } from './flow';
import { IDLE_MS } from '../motion';
import { Stage, type Env, type StageFace, type Target } from './stage';

/** A stand-in for an animation, played on the fake clock. */
class FakeAnimation {
	cancelled = false;
	readonly start: number;
	private settled = false;
	private resolve!: () => void;
	readonly finished: Promise<void>;
	readonly effect: { getComputedTiming(): { progress: number | null } };

	constructor(
		readonly target: FakeTarget,
		readonly frames: Keyframe[],
		readonly options: KeyframeAnimationOptions,
		private readonly world: World
	) {
		this.start = world.t;
		let reject!: (e: Error) => void;
		this.finished = new Promise((res, rej) => {
			this.resolve = res;
			reject = rej;
		});
		this.finished.catch(() => {});
		this.reject = reject;
		this.effect = { getComputedTiming: () => ({ progress: Math.min(1, (world.t - this.start) / Math.max(1, Number(options.duration))) }) };
	}

	private reject: (e: Error) => void;

	get end(): number {
		return this.options.iterations === Infinity ? Infinity : this.start + (this.options.delay ?? 0) + Number(this.options.duration);
	}

	get playState(): AnimationPlayState {
		if (this.cancelled) return 'idle';
		return this.world.t >= this.end ? 'finished' : 'running';
	}

	/** Whether it still shows anything, as `document.getAnimations()` would list it. */
	get listed(): boolean {
		return !this.cancelled && (this.playState === 'running' || this.options.fill === 'forwards' || this.options.fill === 'both');
	}

	settle() {
		if (!this.settled && !this.cancelled && this.world.t >= this.end) {
			this.settled = true;
			this.resolve();
		}
	}

	cancel() {
		if (this.cancelled) return;
		this.cancelled = true;
		if (!this.settled) this.reject(new Error('cancelled'));
	}

	commitStyles() {
		this.target.style.transform = String((this.frames.at(-1) as { transform?: string }).transform ?? '');
	}
}

class FakeTarget implements Target {
	style = { transform: '' };
	constructor(
		readonly layer: Layer,
		readonly bot: string,
		private readonly world: World
	) {}

	animate(frames: Keyframe[], options: KeyframeAnimationOptions): Animation {
		const anim = new FakeAnimation(this, frames, options, this.world);
		this.world.anims.push(anim);
		return anim as unknown as Animation;
	}
}

class World implements Env {
	t = 0;
	now = () => this.t;
	anims: FakeAnimation[] = [];
	window = { hidden: false, focused: true, reduced: false };
	private timers: { at: number; fn: () => void; id: number }[] = [];
	private ids = 0;
	private seed = 7;

	random = () => ((this.seed = (this.seed * 16807) % 2147483647) - 1) / 2147483646;
	hidden = () => this.window.hidden;
	focused = () => this.window.focused;
	reduced = () => this.window.reduced;
	current = (target: Target) => {
		if (!target) throw new TypeError('no element');
		return this.anims.some((a) => a.target === target && a.listed) ? 'matrix(1, 0, 0, 1, 0.3, 0)' : 'none';
	};
	later = (fn: () => void, ms: number) => {
		const id = ++this.ids;
		this.timers.push({ at: this.t + ms, fn, id });
		return id;
	};
	cancel = (timer: unknown) => {
		this.timers = this.timers.filter((t) => t.id !== timer);
	};

	/** Moves time on, running timers and finishing animations in order. */
	async advance(ms: number, each?: (now: number) => void) {
		const until = this.t + ms;
		for (;;) {
			const due = Math.min(...this.timers.map((t) => t.at), ...this.anims.filter((a) => a.playState === 'running').map((a) => a.end), until);
			const step = Math.min(due, this.t + 100, until);
			this.t = Math.max(this.t, step);
			each?.(this.t);
			for (const t of this.timers.filter((t) => t.at <= this.t)) {
				this.timers = this.timers.filter((x) => x !== t);
				t.fn();
			}
			for (const a of this.anims) a.settle();
			for (let i = 0; i < 5; i++) await Promise.resolve();
			if (this.t >= until) break;
		}
	}

	get running() {
		return this.anims.filter((a) => a.playState === 'running');
	}

	get listed() {
		return this.anims.filter((a) => a.listed);
	}
}

const LAYERS: Layer[] = ['lift', 'act', 'loop', 'gaze', 'eyes', 'sway', 'top', 'ring'];

function faceOf(world: World, id: string, mood: Mood, lively = true, y = 0): StageFace {
	const has = (layer: Layer) =>
		layer === 'lift' ? lively : layer === 'ring' ? mood === 'needs' : layer === 'eyes' || layer === 'gaze' ? !['idle', 'pleased'].includes(mood) : true;
	return {
		id,
		lively,
		mood,
		tilt: 0,
		// Like a face on screen, a layer its drawing lacks is named and left undefined.
		layers: Object.fromEntries(LAYERS.map((l) => [l, has(l) ? new FakeTarget(l, id, world) : undefined])),
		centre: () => ({ x: 30, y: 40 + y * 60 })
	};
}

function setUp(moods: Mood[], choice: 'here' | 'always' | 'steps' = 'here') {
	const world = new World();
	const stage = new Stage(world);
	stage.choice = choice;
	const faces = moods.map((mood, i) => faceOf(world, `bot-${i}`, mood, true, i));
	for (const face of faces) stage.add(face);
	return { world, stage, faces };
}

const MOODS: Mood[] = ['needs', 'needs', 'thinking', 'grinding', 'error', 'done', 'idle', 'unsure'];

describe('smooth while you are here', () => {
	it('moves while the person is here, and leaves nothing running once they step away', async () => {
		const { world, stage } = setUp(MOODS);
		expect(stage.live).toBe(true);
		expect(world.running.length).toBeGreaterThan(20);
		await world.advance(IDLE_MS + SETTLE_MS + 200);
		expect(stage.live).toBe(false);
		expect(world.running).toEqual([]);
		// Nothing is left even filling at its end.
		expect(world.listed).toEqual([]);
	});

	it('eases every face to rest when it stops', async () => {
		const { world } = setUp(MOODS);
		await world.advance(IDLE_MS + 60);
		const easing = world.running;
		expect(easing.length).toBeGreaterThan(0);
		for (const a of easing) expect(a.options.duration).toBe(SETTLE_MS);
	});

	it('keeps a stuck bot slumped at rest as a plain style', async () => {
		const { world, faces } = setUp(['error']);
		await world.advance(IDLE_MS + SETTLE_MS + 200);
		expect((faces[0].layers.loop as FakeTarget).style.transform).toContain('scale(1.012, 0.975)');
	});

	it('wakes on a move of the pointer and on a change of state', async () => {
		const { world, stage, faces } = setUp(MOODS);
		await world.advance(IDLE_MS + SETTLE_MS + 200);
		stage.noteInput();
		expect(stage.live).toBe(true);
		expect(world.running.length).toBeGreaterThan(20);
		await world.advance(IDLE_MS + SETTLE_MS + 200);
		expect(world.running).toEqual([]);
		const next = faceOf(world, 'bot-0', 'done');
		stage.update(next, faces[0]);
		expect(stage.live).toBe(true);
		await world.advance(6000 + SETTLE_MS);
		expect(world.running).toEqual([]);
	});

	it('is still in a window that is not focused, at once in one that is hidden', async () => {
		const { world, stage } = setUp(MOODS);
		world.window.focused = false;
		stage.refresh();
		expect(stage.live).toBe(false);
		await world.advance(SETTLE_MS + 100);
		expect(world.listed).toEqual([]);
		world.window.focused = true;
		stage.noteInput();
		expect(stage.live).toBe(true);
		world.window.hidden = true;
		stage.refresh();
		await world.advance(1);
		expect(world.running).toEqual([]);
	});
});

describe('always smooth', () => {
	it('keeps moving while the window is focused, and stops when it is not', async () => {
		const { world, stage } = setUp(MOODS, 'always');
		await world.advance(IDLE_MS * 3);
		expect(stage.live).toBe(true);
		expect(world.running.length).toBeGreaterThan(20);
		world.window.focused = false;
		stage.refresh();
		await world.advance(SETTLE_MS + 100);
		expect(world.listed).toEqual([]);
	});
});

describe('less motion and the stepped choice', () => {
	it('never animates anything when less motion is asked for', async () => {
		const world = new World();
		world.window.reduced = true;
		const stage = new Stage(world);
		for (const [i, mood] of MOODS.entries()) stage.add(faceOf(world, `bot-${i}`, mood, true, i));
		stage.noteInput();
		stage.point(30, 40);
		stage.hover('bot-0');
		await world.advance(5000);
		expect(world.running).toEqual([]);
		expect(world.anims.every((a) => a.options.duration === 0)).toBe(true);
	});

	it('leaves the faces to the stepped clock', async () => {
		const { world, stage } = setUp(MOODS, 'steps');
		stage.noteInput();
		await world.advance(5000);
		expect(stage.live).toBe(false);
		expect(world.running).toEqual([]);
	});

	it('stops and starts when the choice changes', () => {
		const { world, stage } = setUp(MOODS, 'steps');
		stage.setChoice('always');
		expect(world.running.length).toBeGreaterThan(20);
		stage.setChoice('steps');
		expect(stage.live).toBe(false);
	});
});

describe('what the stage moves', () => {
	it('animates only transform and opacity, of whole layers, the ring only fading', async () => {
		const { world, stage } = setUp(MOODS, 'always');
		await world.advance(60_000, (now) => {
			if (now % 700 < 100) stage.point(30 + (now % 300), 40 + (now % 500));
			if (now % 5000 < 100) stage.hover(`bot-${Math.floor(now / 5000) % MOODS.length}`);
		});
		stage.leave();
		stage.hop('bot-1');
		await world.advance(2000);
		expect(world.anims.length).toBeGreaterThan(100);
		for (const a of world.anims) {
			expect(a.target).toBeInstanceOf(FakeTarget);
			for (const frame of a.frames) {
				const moved = Object.keys(frame).filter((k) => k !== 'offset' && k !== 'easing');
				expect(moved).toEqual([a.target.layer === 'ring' ? 'opacity' : 'transform']);
			}
		}
	});

	it('plays gestures one bot at a time, each with an end', async () => {
		const { world, stage } = setUp(MOODS, 'always');
		const seen: { id: string; at: number }[] = [];
		await world.advance(120_000, (now) => {
			const g = stage.gesturing;
			if (g && seen.at(-1)?.id !== g.id) seen.push({ id: g.id, at: now });
		});
		expect(new Set(seen.map((s) => s.id)).size).toBeGreaterThan(3);
		const gestures = world.anims.filter((a) => a.target.layer === 'act' && a.start > 0);
		for (const a of gestures) {
			expect(a.options.iterations).toBe(1);
			const overlapping = gestures.filter((b) => b.target.bot !== a.target.bot && b.start < a.end && a.start < b.end);
			expect(overlapping).toEqual([]);
		}
	});

	it('lifts a face only once the pointer rests on its row', async () => {
		const { world, stage } = setUp(MOODS, 'always');
		const lifts = () => world.anims.filter((a) => a.target.layer === 'lift').length;
		stage.hover('bot-0');
		await world.advance(DWELL_MS - 100);
		stage.hover('bot-1');
		await world.advance(DWELL_MS - 100);
		stage.hover(null);
		await world.advance(1000);
		expect(lifts()).toBe(0);
		stage.hover('bot-2');
		await world.advance(DWELL_MS + 10);
		expect(lifts()).toBe(1);
		stage.hover(null);
		await world.advance(10);
		expect(lifts()).toBe(2);
	});

	it('stirs a sleeping bot once, and the stir plays to its end', async () => {
		const { world, stage } = setUp(MOODS, 'always');
		stage.hover('bot-6');
		await world.advance(DWELL_MS + 10);
		expect(stage.gesturing).toEqual({ id: 'bot-6', name: 'stir' });
		stage.hover(null);
		await world.advance(300);
		expect(stage.gesturing?.name).toBe('stir');
		const stir = world.anims.filter((a) => a.target.bot === 'bot-6' && a.target.layer === 'act').at(-1)!;
		expect(stir.cancelled).toBe(false);
	});

	it('turns the eyes toward the pointer only when where they look changes', () => {
		const { world, stage } = setUp(MOODS, 'always');
		const looks = () => world.anims.filter((a) => a.target.layer === 'gaze' && a.options.iterations !== Infinity).length;
		stage.point(200, 40);
		const first = looks();
		expect(first).toBeGreaterThan(0);
		stage.point(201, 41);
		expect(looks()).toBe(first);
	});
});
