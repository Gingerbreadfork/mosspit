import { describe, expect, it } from 'vitest';
import type { RequestView } from './core/index';
import { answerForKey, choiceLabel, extraChoices, moveForKey, offersAlways, type KeyPress } from './request-keys';

const approval = (choices: string[]): RequestView => ({
	id: 'r1',
	kind: 'approval',
	summary: 'wants to run a command.',
	command: 'ls',
	choices,
	at_ms: 0
});
const question: RequestView = { ...approval(['Friday', 'Monday']), kind: 'question', command: null };

const press = (key: string, extra: Partial<KeyPress> = {}): KeyPress => ({
	key,
	shiftKey: false,
	ctrlKey: false,
	altKey: false,
	metaKey: false,
	repeat: false,
	...extra
});

describe('answerForKey', () => {
	const full = approval(['once', 'session', 'always', 'deny']);

	it('answers an approval with Y, Shift+Y and N', () => {
		expect(answerForKey(press('y'), full)).toEqual({ type: 'allow_once' });
		expect(answerForKey(press('Y', { shiftKey: true }), full)).toEqual({ type: 'allow_always' });
		expect(answerForKey(press('n'), full)).toEqual({ type: 'deny' });
	});

	it('offers Shift+Y only when always is a choice', () => {
		expect(answerForKey(press('Y', { shiftKey: true }), approval(['once', 'deny']))).toBeNull();
	});

	it('never answers with Enter, Esc, a held key, a modifier or on a question', () => {
		expect(answerForKey(press('Enter'), full)).toBeNull();
		expect(answerForKey(press('Escape'), full)).toBeNull();
		expect(answerForKey(press('y', { repeat: true }), full)).toBeNull();
		expect(answerForKey(press('y', { ctrlKey: true }), full)).toBeNull();
		expect(answerForKey(press('N', { shiftKey: true }), full)).toBeNull();
		expect(answerForKey(press('y'), question)).toBeNull();
	});
});

describe('choices', () => {
	it('lists the extra approval choices and names them', () => {
		const full = approval(['once', 'session', 'always', 'deny']);
		expect(offersAlways(full)).toBe(true);
		expect(extraChoices(full)).toEqual(['session']);
		expect(extraChoices(question)).toEqual([]);
		expect(choiceLabel('session')).toBe('Allow for this session');
		expect(choiceLabel('later')).toBe('Later');
	});
});

describe('moveForKey', () => {
	it('moves with the arrows and J and K, and stops at the ends', () => {
		expect(moveForKey(press('ArrowDown'), 0, 3)).toBe(1);
		expect(moveForKey(press('j'), 2, 3)).toBe(2);
		expect(moveForKey(press('ArrowUp'), 1, 3)).toBe(0);
		expect(moveForKey(press('k'), 0, 3)).toBe(0);
		expect(moveForKey(press('x'), 0, 3)).toBeNull();
		expect(moveForKey(press('ArrowDown'), 0, 0)).toBeNull();
	});
});
