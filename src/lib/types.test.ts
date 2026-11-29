import { describe, expect, it } from 'vitest';
import { moodOf } from './types';

describe('moodOf', () => {
	it('shows a working bot grinding after a tool call failed', () => {
		expect(moodOf({ state: 'tool', strained: true })).toBe('grinding');
		expect(moodOf({ state: 'thinking', strained: true })).toBe('grinding');
	});

	it('keeps the usual face while nothing has gone wrong', () => {
		expect(moodOf({ state: 'tool', strained: false })).toBe('working');
		expect(moodOf({ state: 'thinking', strained: false })).toBe('thinking');
	});

	it('lets a request, an error or the end of the turn take over', () => {
		expect(moodOf({ state: 'waiting', strained: true })).toBe('needs');
		expect(moodOf({ state: 'error', strained: true })).toBe('error');
		expect(moodOf({ state: 'done', strained: true })).toBe('done');
		expect(moodOf({ state: 'idle', strained: true })).toBe('idle');
	});

	it('shows a working bot pleased for a moment after a tool call worked', () => {
		expect(moodOf({ state: 'thinking', strained: false }, true)).toBe('pleased');
		expect(moodOf({ state: 'tool', strained: false }, true)).toBe('pleased');
	});

	it('keeps grinding while the last tool call is the one that failed', () => {
		expect(moodOf({ state: 'tool', strained: true }, true)).toBe('grinding');
	});

	it('is never pleased once the bot has stopped working', () => {
		expect(moodOf({ state: 'done', strained: false }, true)).toBe('done');
		expect(moodOf({ state: 'waiting', strained: false }, true)).toBe('needs');
	});
});
