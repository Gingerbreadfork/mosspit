import { describe, expect, it } from 'vitest';
import { Clock, QUIET_TICK_MS, TICK_MS, type Face } from './clock';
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
