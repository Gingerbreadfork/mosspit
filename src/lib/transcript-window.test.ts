import { describe, expect, it } from 'vitest';
import { earlierStart, FIRST_ROWS, MORE_ROWS, pages, sameRows, windowStart } from './transcript-window';

describe('windowStart', () => {
	it('opens a conversation on its last rows', () => {
		expect(windowStart(1000, null)).toBe(1000 - FIRST_ROWS);
		expect(windowStart(FIRST_ROWS - 5, null)).toBe(0);
		expect(windowStart(0, null)).toBe(0);
	});

	it('keeps its start while rows are added at the end', () => {
		const kept = windowStart(1000, null);
		expect(windowStart(1001, kept)).toBe(kept);
		expect(windowStart(1500, kept)).toBe(kept);
	});

	it('keeps earlier rows once they are drawn', () => {
		expect(windowStart(1000, 10)).toBe(10);
	});

	it('moves back when the end is taken back past it', () => {
		expect(windowStart(100, 90)).toBe(100 - FIRST_ROWS);
		expect(windowStart(3, 2)).toBe(0);
	});
});

describe('earlierStart', () => {
	it('adds the next rows above, stopping at the first', () => {
		expect(earlierStart(100)).toBe(100 - MORE_ROWS);
		expect(earlierStart(MORE_ROWS - 1)).toBe(0);
		expect(earlierStart(0)).toBe(0);
	});
});

describe('pages', () => {
	it('splits rows into pages counted back from the end', () => {
		expect(pages(0, 50, 20)).toEqual([
			{ from: 0, to: 10 },
			{ from: 10, to: 30 },
			{ from: 30, to: 50 }
		]);
		expect(pages(10, 50, 20)).toEqual([
			{ from: 10, to: 30 },
			{ from: 30, to: 50 }
		]);
		expect(pages(5, 5)).toEqual([]);
	});

	it('keeps the existing pages when earlier rows are added', () => {
		const before = pages(earlierStart(60), 60);
		const after = pages(earlierStart(earlierStart(60)), 60);
		expect(after.slice(-before.length)).toEqual(before);
	});
});

describe('sameRows', () => {
	it('compares rows by identity', () => {
		const a = { id: 'a' };
		const b = { id: 'b' };
		expect(sameRows([a, b], [a, b])).toBe(true);
		expect(sameRows([a, b], [a, { id: 'b' }])).toBe(false);
		expect(sameRows([a], [a, b])).toBe(false);
	});
});
