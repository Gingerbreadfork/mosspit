import { describe, expect, it } from 'vitest';
import { Clock, DWELL_MS, FRAME_MS, GLIDE_MS, QUIET_TICK_MS, TICK_MS, type Face } from './clock';
import type { Mood } from './draw';
import type { Part } from './pose';

interface Logged {
	at: number;
	face: number;
	part: boolean;
}

function setUp(moods: Mood[], lively = true) {
	const clock = new Clock();
	const log: Logged[] = [];
	let now = 0;
	const faces: Face[] = moods.map((mood, i) => ({
		id: `bot-${i}`,
		lively,
		size: 44,
		mood: () => mood,
		has: (part: Part) => (part === '--ring' ? mood === 'needs' : mood !== 'idle' || part === '--top'),
		centre: () => ({ x: 38, y: 100 + i * 60 }),
		write: (name: string) => log.push({ at: now, face: i, part: name !== 'transform' })
	}));
	for (const face of faces) clock.add(face);
	// Seeded so a run is the same every time.
	let seed = 7;
	const random = () => ((seed = (seed * 16807) % 2147483647) - 1) / 2147483646;
	const run = (from: number, ms: number, opts: { focused?: boolean; pointer?: (t: number) => { x: number; y: number } } = {}) => {
		const focused = opts.focused ?? true;
		const step = focused ? TICK_MS : QUIET_TICK_MS;
		for (now = from; now < from + ms; now += step) {
			if (opts.pointer) {
				const p = opts.pointer(now);
				clock.point(p.x, p.y, now);
			}
			clock.tick(now, focused, random);
		}
	};
	/** The most writes a second over any five seconds from `from`, counting everything or only some. */
	const peak = (from: number, to: number, which: (l: Logged) => boolean = () => true) => {
		let most = 0;
		for (let start = from; start + 5000 <= to; start += TICK_MS) {
			most = Math.max(most, log.filter((l) => l.at >= start && l.at < start + 5000 && which(l)).length / 5);
		}
		return most;
	};
	return { clock, faces, log, run, peak };
}

const RESTING: Mood[] = ['needs', 'needs', 'needs', 'needs', 'done', 'done', 'idle', 'idle'];

describe('the face clock', () => {
	it('keeps eight bots at rest within twelve writes a second, four of them inside a drawing', () => {
		const { run, peak, log } = setUp(RESTING);
		run(0, 60000);
		expect(peak(5000, 60000)).toBeLessThanOrEqual(12);
		expect(peak(5000, 60000, (l) => l.part)).toBeLessThanOrEqual(4);
		expect(log.length).toBeGreaterThan(200);
	});

	it('never leaves the list still for long, nor any face', () => {
		const { run, log } = setUp(RESTING);
		run(0, 30000);
		const times = log.filter((l) => l.at > 2000).map((l) => l.at);
		for (let i = 1; i < times.length; i++) expect(times[i] - times[i - 1]).toBeLessThanOrEqual(800);
		for (let face = 0; face < RESTING.length; face++) {
			const own = log.filter((l) => l.face === face && l.at > 2000).map((l) => l.at);
			for (let i = 1; i < own.length; i++) expect(own[i] - own[i - 1]).toBeLessThanOrEqual(2500);
		}
	});

	it('bobs a working bot on every tick of its own, only around the drawing', () => {
		const { run, log, peak } = setUp(['thinking'], false);
		run(0, 10000);
		expect(log.every((l) => !l.part)).toBe(true);
		expect(peak(0, 10000)).toBeLessThanOrEqual(10);
		expect(log.length).toBeGreaterThan(20);
	});

	it('adds a working bot to the list within ten more writes a second', () => {
		const resting = setUp(RESTING);
		resting.run(0, 30000);
		const busy = setUp([...RESTING.slice(0, 7), 'thinking']);
		busy.run(0, 30000);
		const bob = busy.log.filter((l) => l.face === 7 && !l.part);
		expect(busy.peak(5000, 30000, (l) => l.face === 7)).toBeLessThanOrEqual(10);
		expect(busy.peak(5000, 30000, (l) => l.face !== 7)).toBeLessThanOrEqual(12);
		expect(bob.length).toBeGreaterThan(30);
	});

	it('keeps a moving pointer within twenty writes a second', () => {
		const { run, peak, log } = setUp(RESTING);
		run(0, 3000);
		const from = log.length;
		run(3000, 8000, { pointer: (t) => ({ x: 150, y: 60 + ((t - 3000) / 8000) * 520 }) });
		expect(peak(3000, 11000)).toBeLessThanOrEqual(20);
		expect(log.slice(from).filter((l) => l.part).length).toBeGreaterThan(10);
	});

	it('keeps a moving pointer within twenty writes a second with a bot at work', () => {
		const { run, peak } = setUp([...RESTING.slice(0, 7), 'thinking']);
		run(0, 3000);
		run(3000, 8000, { pointer: (t) => ({ x: 150, y: 60 + ((t - 3000) / 8000) * 520 }) });
		expect(peak(3000, 11000)).toBeLessThanOrEqual(20);
	});

	it('slows to a quarter while the window is not focused', () => {
		const focused = setUp(RESTING);
		focused.run(0, 60000);
		const quiet = setUp(RESTING);
		quiet.run(0, 60000, { focused: false });
		expect(quiet.log.length).toBeLessThanOrEqual(focused.log.length / 4 + 5);
		expect(quiet.log.length).toBeGreaterThan(0);
	});

	it('plays one gesture at a time, each bot about once in fifteen seconds', () => {
		const { clock, run } = setUp(RESTING);
		let starts = 0;
		let last: unknown = null;
		for (let t = 0; t < 150000; t += TICK_MS) {
			run(t, TICK_MS);
			if (clock.playing && clock.playing !== last) starts++;
			last = clock.playing;
		}
		const expected = (150000 / 15000) * RESTING.length;
		expect(starts).toBeGreaterThan(expected * 0.6);
		expect(starts).toBeLessThan(expected * 1.4);
	});

	it('puts a face back at rest when it lets it go', () => {
		const { clock, faces, run } = setUp(['needs']);
		const written: Record<string, string> = {};
		faces[0].write = (name, value) => (written[name] = value);
		run(0, 20000);
		clock.remove(faces[0]);
		expect(written.transform ?? '').toBe('');
		for (const [name, value] of Object.entries(written)) if (name !== 'transform') expect(['1 1', '0px 0px', '0deg', '1']).toContain(value);
	});
});

/** A short list whose faces remember how tall and how tilted the clock last drew them. */
function list(moods: Mood[], eases = false) {
	const clock = new Clock(eases);
	const drawn = moods.map(() => ({ scale: 1, tilt: 0, tallest: 1, scales: [] as number[], tilts: [] as number[] }));
	const played: string[] = [];
	const faces: Face[] = moods.map((mood, i) => ({
		id: `bot-${i}`,
		lively: true,
		size: 44,
		mood: () => mood,
		has: (part: Part) => part === '--top',
		centre: () => ({ x: 38, y: 100 + i * 60 }),
		write: (name: string, value: string) => {
			if (name !== 'transform') return;
			drawn[i].scale = Number(/scale\(([\d.]+)/.exec(value)?.[1] ?? 1);
			drawn[i].tilt = Number(/rotate\((-?[\d.]+)deg/.exec(value)?.[1] ?? 0);
			drawn[i].tallest = Math.max(drawn[i].tallest, drawn[i].scale);
			drawn[i].scales.push(drawn[i].scale);
			drawn[i].tilts.push(drawn[i].tilt);
		}
	}));
	for (const face of faces) clock.add(face);
	// No gesture starts by itself in the few seconds a test runs. Frames are drawn between
	// ticks for as long as a face is easing, as the app draws them.
	const run = (from: number, ms: number) => {
		for (let now = from; now < from + ms; now += TICK_MS) {
			clock.tick(now, true, () => 0.999);
			const name = clock.playing?.name ?? '';
			if (played.at(-1) !== name) played.push(name);
			for (let at = now + FRAME_MS; at < now + TICK_MS && clock.gliding; at += FRAME_MS) clock.frame(at);
		}
	};
	return { clock, drawn, played, run };
}

/** A face breathing by itself never grows this much. */
const TALLER = 1.03;

describe('the pointer on a row of the list', () => {
	it('moves nothing when it only passes over', () => {
		const { clock, drawn, run } = list(['needs', 'done', 'idle']);
		for (const [i, at] of [0, 100, 200].entries()) {
			clock.hover(`bot-${i}`, at);
			run(at, 100);
		}
		clock.hover(null, 300);
		run(300, 1500);
		expect(drawn.map((d) => d.tallest < TALLER)).toEqual([true, true, true]);
		expect(clock.playing).toBeNull();
	});

	it('lifts the face it rests on and puts it back when it leaves', () => {
		const { clock, drawn, run } = list(['needs', 'done']);
		clock.hover('bot-0', 0);
		run(0, DWELL_MS + 300);
		expect(drawn[0].scale).toBeGreaterThan(TALLER);
		expect(drawn[1].tallest).toBeLessThan(TALLER);
		clock.hover(null, 600);
		run(600, 300);
		expect(drawn[0].scale).toBeLessThan(TALLER);
	});

	it('stirs a sleeping bot once, to the end, wherever the pointer goes next', () => {
		const { clock, drawn, played, run } = list(['idle', 'needs']);
		clock.hover('bot-0', 0);
		run(0, DWELL_MS + 200);
		expect(clock.playing).toEqual(expect.objectContaining({ id: 'bot-0', name: 'stir' }));
		expect(drawn[0].tilt).not.toBe(0);
		expect(drawn[0].tallest).toBeLessThan(TALLER);
		clock.hover('bot-1', 500);
		run(500, 300);
		expect(clock.playing?.name).toBe('stir');
		run(800, 1500);
		expect(clock.playing).toBeNull();
		expect(drawn[0].tilt).toBe(0);
		expect(played.filter((name) => name === 'stir')).toHaveLength(1);
	});

	it('waits for a gesture that is playing before a sleeping bot stirs', () => {
		const clock = new Clock();
		const faces: Face[] = (['idle', 'needs'] as Mood[]).map((mood, i) => ({
			id: `bot-${i}`,
			lively: true,
			size: 44,
			mood: () => mood,
			has: () => false,
			centre: () => ({ x: 38, y: 100 + i * 60 }),
			write: () => {}
		}));
		for (const face of faces) clock.add(face);
		// One gesture starts by itself, then none for a long while. The pointer arrives during it.
		let random = 0;
		const names: string[] = [];
		for (let now = 0; now < 9000; now += TICK_MS) {
			clock.tick(now, true, () => random);
			if (clock.playing && random === 0) {
				random = 0.999;
				clock.hover('bot-0', now);
			}
			const name = clock.playing ? `${clock.playing.id}:${clock.playing.name}` : '';
			if (names.at(-1) !== name) names.push(name);
		}
		const first = names.find((name) => name !== '');
		expect(first).toBeDefined();
		expect(first).not.toContain('stir');
		expect(names.filter((name) => name === 'bot-0:stir')).toHaveLength(1);
	});

	it('does not stir a sleeping bot again while the pointer stays on it', () => {
		const { clock, played, run } = list(['idle']);
		clock.hover('bot-0', 0);
		run(0, 5000);
		expect(played.filter((name) => name === 'stir')).toHaveLength(1);
	});
});

describe('a face changing from one animation to the next', () => {
	it('eases up when the pointer rests on its row, and eases back down', () => {
		const { clock, drawn, run } = list(['needs'], true);
		clock.hover('bot-0', 0);
		run(0, DWELL_MS + 400);
		const up = drawn[0].scales.filter((scale, i, all) => i === 0 || scale !== all[i - 1]);
		expect(up.length).toBeGreaterThanOrEqual(3);
		expect(up).toEqual([...up].sort((a, b) => a - b));
		expect(drawn[0].scale).toBeGreaterThan(TALLER);
		expect(clock.gliding).toBe(false);

		drawn[0].scales.length = 0;
		clock.hover(null, 700);
		run(700, 400);
		const between = drawn[0].scales.filter((scale) => scale > 1.015 && scale < TALLER);
		expect(between.length).toBeGreaterThanOrEqual(1);
		expect(drawn[0].scale).toBeLessThan(1.015);
		expect(clock.gliding).toBe(false);
	});

	it('eases into a gesture and out of it, and holds the poses in between', () => {
		const { clock, drawn, run } = list(['idle'], true);
		clock.hover('bot-0', 0);
		run(0, DWELL_MS + 2200);
		expect(clock.playing).toBeNull();
		// The stir holds a tilt of -4, then 2.5, then -1. Only the way in and the way out are eased.
		const tilts = drawn[0].tilts.filter((tilt, i, all) => i === 0 || tilt !== all[i - 1]);
		const held = [-4, 2.5, -1];
		const eased = tilts.filter((tilt) => tilt !== 0 && !held.includes(tilt));
		expect(tilts).toEqual(expect.arrayContaining(held));
		expect(eased.every((tilt) => tilt < 0 && tilt > -4)).toBe(true);
		expect(eased.length).toBeGreaterThanOrEqual(2);
		expect(tilts.at(-1)).toBe(0);
		expect(clock.counts.eased).toBeLessThanOrEqual(2 * Math.ceil(GLIDE_MS / FRAME_MS) + 2);
	});

	it('draws no frames between ticks while a face only breathes', () => {
		const { clock, run } = list(['needs', 'done', 'idle'], true);
		run(0, 5000);
		expect(clock.counts.eased).toBe(0);
		expect(clock.counts.outer).toBeGreaterThan(0);
	});

	it('leaves a face at rest, not part-way, when it lets it go mid-ease', () => {
		const clock = new Clock(true);
		const written: string[] = [];
		const face: Face = { id: 'bot-0', lively: true, size: 44, mood: () => 'needs', has: () => false, centre: () => ({ x: 0, y: 0 }), write: (_, value) => written.push(value) };
		clock.add(face);
		clock.hover('bot-0', 0);
		for (let now = 0; now <= DWELL_MS + 100; now += TICK_MS) clock.tick(now, true, () => 0.999);
		expect(clock.gliding).toBe(true);
		clock.frame(DWELL_MS + 100 + FRAME_MS);
		clock.remove(face);
		expect(written.at(-1)).toBe('');
		expect(clock.gliding).toBe(false);
	});
});
