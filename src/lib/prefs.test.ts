import { describe, expect, it } from 'vitest';
import { readShowPrices, readShowReasoning } from './prefs';

describe('readShowPrices', () => {
	it('shows prices unless they were turned off', () => {
		expect(readShowPrices(null)).toBe(true);
		expect(readShowPrices('yes')).toBe(true);
		expect(readShowPrices('something else')).toBe(true);
		expect(readShowPrices('no')).toBe(false);
	});
});

describe('readShowReasoning', () => {
	it('shows reasoning unless it was turned off', () => {
		expect(readShowReasoning(null)).toBe(true);
		expect(readShowReasoning('yes')).toBe(true);
		expect(readShowReasoning('no')).toBe(false);
	});
});
