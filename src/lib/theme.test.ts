import { describe, expect, it } from 'vitest';
import { readChoice, resolveTheme } from './theme';

describe('readChoice', () => {
	it('keeps a known choice and falls back to dark', () => {
		expect(readChoice('light')).toBe('light');
		expect(readChoice('system')).toBe('system');
		expect(readChoice('dark')).toBe('dark');
		expect(readChoice(null)).toBe('dark');
		expect(readChoice('blue')).toBe('dark');
	});
});

describe('resolveTheme', () => {
	it('uses a fixed choice whatever the system says', () => {
		expect(resolveTheme('light', true)).toBe('light');
		expect(resolveTheme('dark', false)).toBe('dark');
	});

	it('follows the system when asked to', () => {
		expect(resolveTheme('system', true)).toBe('dark');
		expect(resolveTheme('system', false)).toBe('light');
	});

	it('is dark when nothing or nonsense is stored', () => {
		expect(resolveTheme(null, false)).toBe('dark');
		expect(resolveTheme('', false)).toBe('dark');
	});
});
