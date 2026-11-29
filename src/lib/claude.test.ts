import { describe, expect, it } from 'vitest';
import { asModels, effortFor, formState, foundLine, rowLine, signedInLine, SIGNED_OUT } from './claude';
import type { ClaudeStatus } from './core/index';

const status = (over: Partial<ClaudeStatus> = {}): ClaudeStatus => ({
	found: true,
	version: '2.1.332',
	signed_in: true,
	plan: 'Claude Max',
	models: [],
	usage: [],
	...over
});

describe('the Claude Code form', () => {
	it('moves from looking to found, signed out or signed in', () => {
		expect(formState(null, false, false)).toBe('checking');
		expect(formState(status(), true, false)).toBe('checking');
		expect(formState(status(), false, true)).toBe('failed');
		expect(formState(status({ found: false }), false, false)).toBe('missing');
		expect(formState(status({ signed_in: false }), false, false)).toBe('signed_out');
		expect(formState(status(), false, false)).toBe('signed_in');
	});

	it('says what it found and the plan', () => {
		expect(`${foundLine(status())} ${signedInLine(status())}`).toBe('Found Claude Code 2.1.332. Signed in, Claude Max.');
		expect(foundLine(status({ version: null }))).toBe('Found Claude Code.');
		expect(signedInLine(status({ plan: null }))).toBe('Signed in.');
	});

	it('tells a signed-out person to sign in with Claude Code itself', () => {
		expect(SIGNED_OUT).toBe("Claude Code isn't signed in. Run `claude` in a terminal and sign in there, then check again.");
	});
});

describe('a Claude Code backend’s row', () => {
	it('shows the plan, and claims none for a person who pays per token', () => {
		expect(rowLine(status())).toBe('Claude Max');
		expect(rowLine(status({ plan: null }))).toBe('Signed in, paying per token.');
		expect(rowLine(status({ found: false }))).toBe("Claude Code isn't on this computer.");
		expect(rowLine(status({ signed_in: false, plan: null }))).toBe('Not signed in to Claude Code.');
		expect(rowLine(status({ signed_in: false, plan: null, version: null }))).toBe('');
		expect(rowLine(null)).toBe('');
	});
});

describe('Claude Code’s models and efforts', () => {
	const models = asModels([
		{ id: 'default', name: 'Default (recommended)', efforts: ['low', 'high'] },
		{ id: 'old', name: 'Old', efforts: [] }
	]);

	it('keep their names and efforts, with Claude Code choosing its own default effort', () => {
		expect(models[0]).toEqual({ id: 'default', name: 'Default (recommended)', efforts: ['low', 'high'], default_effort: null, images: true });
	});

	it('keep a chosen effort the new model has, and otherwise leave it to Claude Code', () => {
		expect(effortFor(models[0], 'high')).toBe('high');
		expect(effortFor(models[1], 'high')).toBe('');
		expect(effortFor(models[0], '')).toBe('');
		expect(effortFor(undefined, 'high')).toBe('high');
	});
});
