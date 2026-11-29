import { describe, expect, it } from 'vitest';
import { clickedAway, outside } from './dialog';

const box = { left: 100, right: 500, top: 80, bottom: 400 };

describe('a click away from a dialog', () => {
	it('is a point outside its box on any side', () => {
		expect(outside(box, 50, 200)).toBe(true);
		expect(outside(box, 600, 200)).toBe(true);
		expect(outside(box, 300, 20)).toBe(true);
		expect(outside(box, 300, 500)).toBe(true);
	});

	it('is not a point inside the box or on its edge', () => {
		expect(outside(box, 300, 200)).toBe(false);
		expect(outside(box, 100, 80)).toBe(false);
		expect(outside(box, 500, 400)).toBe(false);
	});

	it('needs both the press and the release to land outside', () => {
		expect(clickedAway(true, true)).toBe(true);
		expect(clickedAway(false, true)).toBe(false);
		expect(clickedAway(true, false)).toBe(false);
		expect(clickedAway(false, false)).toBe(false);
	});
});
