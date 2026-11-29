import { describe, expect, it } from 'vitest';
import type { AgentOption } from './core/index';
import { chipLabel, startingModel, withModel, withOwn } from './model-menu';

const choices = [
	{ value: 'haiku', name: 'Haiku 5.5' },
	{ value: 'opus', name: 'Opus 5.5' }
];

describe('the model menu', () => {
	it('shows the model on the chip, or the backend when there is none', () => {
		expect(chipLabel({ model: 'haiku', backend_label: 'Claude Code' })).toBe('haiku');
		expect(chipLabel({ model: null, backend_label: 'Home Hermes' })).toBe('Home Hermes');
	});

	it('keeps the bot’s own model on its own backend and starts elsewhere on the first', () => {
		const own = { backend: 'b1', model: 'opus' };
		expect(startingModel('claude_code', choices, own, 'b1')).toBe('opus');
		expect(startingModel('claude_code', choices, own, 'b2')).toBe('haiku');
		expect(startingModel('open_ai', [], own, 'b2')).toBe('');
		expect(startingModel('acp', choices, own, 'b2')).toBe('');
		expect(startingModel('hermes', choices, own, 'b1')).toBe('');
	});

	it('lists a model the backend no longer offers first', () => {
		expect(withOwn(choices, 'old-model')[0]).toEqual({ value: 'old-model', name: 'old-model' });
		expect(withOwn(choices, 'opus')).toEqual(choices);
		expect(withOwn(choices, '')).toEqual(choices);
	});

	it('sets or clears an agent’s model option and leaves the others', () => {
		const option = { id: 'model', name: 'Model', category: 'model', current: '', choices: [] } as AgentOption;
		expect(withModel(option, 'fast', { mode: 'plan' })).toEqual({ mode: 'plan', model: 'fast' });
		expect(withModel(option, '', { mode: 'plan', model: 'fast' })).toEqual({ mode: 'plan' });
	});
});
