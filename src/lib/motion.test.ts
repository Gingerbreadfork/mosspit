import { describe, expect, it } from 'vitest';
import { CHANGE_MS, IDLE_MS, readMotion, restsIn, smoothNow, type Moment } from './motion';

const at = (over: Partial<Moment> = {}): Moment => ({
	now: 100_000,
	hidden: false,
	focused: true,
	reduced: false,
	input: 100_000,
	change: -Infinity,
	...over
});

describe('readMotion', () => {
	it('keeps a known choice and falls back to smooth while you are here', () => {
		expect(readMotion('always')).toBe('always');
		expect(readMotion('steps')).toBe('steps');
		expect(readMotion('here')).toBe('here');
		expect(readMotion(null)).toBe('here');
		expect(readMotion('fast')).toBe('here');
	});
});

describe('smooth while you are here', () => {
	it('moves while the person uses the window', () => {
		expect(smoothNow('here', at())).toBe(true);
		expect(smoothNow('here', at({ input: 100_000 - IDLE_MS + 1 }))).toBe(true);
	});

	it('rests twenty seconds after the last move or key', () => {
		expect(smoothNow('here', at({ input: 100_000 - IDLE_MS }))).toBe(false);
	});

	it('moves for a few seconds after a bot changes state', () => {
		const quiet = { input: 0 };
		expect(smoothNow('here', at({ ...quiet, change: 100_000 - CHANGE_MS + 1 }))).toBe(true);
		expect(smoothNow('here', at({ ...quiet, change: 100_000 - CHANGE_MS }))).toBe(false);
	});

	it('is still when the window is not focused, hidden, or less motion is asked for', () => {
		expect(smoothNow('here', at({ focused: false }))).toBe(false);
		expect(smoothNow('here', at({ hidden: true }))).toBe(false);
		expect(smoothNow('here', at({ reduced: true }))).toBe(false);
		expect(smoothNow('here', at({ focused: false, change: 100_000 }))).toBe(false);
	});

	it('says when the faces will come to rest by themselves', () => {
		expect(restsIn('here', at({ input: 95_000 }))).toBe(IDLE_MS - 5_000);
		expect(restsIn('here', at({ input: 70_000, change: 99_000 }))).toBe(CHANGE_MS - 1_000);
		expect(restsIn('here', at({ input: 0 }))).toBeNull();
	});
});

describe('always smooth', () => {
	it('moves whenever the window is focused, however long since the last input', () => {
		expect(smoothNow('always', at({ input: 0 }))).toBe(true);
		expect(restsIn('always', at({ input: 0 }))).toBeNull();
	});

	it('is still when the window is not focused, hidden, or less motion is asked for', () => {
		expect(smoothNow('always', at({ focused: false }))).toBe(false);
		expect(smoothNow('always', at({ hidden: true }))).toBe(false);
		expect(smoothNow('always', at({ reduced: true }))).toBe(false);
	});
});

describe('in steps', () => {
	it('never moves smoothly, since its own clock moves the faces', () => {
		expect(smoothNow('steps', at())).toBe(false);
		expect(restsIn('steps', at())).toBeNull();
	});
});
