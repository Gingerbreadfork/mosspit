import { describe, expect, it } from 'vitest';
import type { AgentOption } from './core/index';
import { chipLabel, chipParts, startingModel, withModel, withOwn } from './model-menu';

const choices = [
	{ value: 'haiku', name: 'Haiku 5.5' },
	{ value: 'opus', name: 'Opus 5.5' }
];

describe('the model menu', () => {
	it('says where the bot runs: the model by name on its backend, or the backend alone', () => {
		expect(chipLabel({ model: 'haiku', backend_label: 'Claude Code' }, 'claude_code', 'Haiku 5.5')).toBe('Haiku 5.5 on Claude Code');
		expect(chipLabel({ model: 'llama3.2', backend_label: 'Ollama' }, 'open_ai')).toBe('llama3.2 on Ollama');
		expect(chipLabel({ model: null, backend_label: 'Home Hermes' }, 'hermes')).toBe('Home Hermes');
		expect(chipLabel({ model: 'hermes-agent', backend_label: 'Home Hermes' }, 'hermes')).toBe('Home Hermes');
		expect(chipLabel({ model: 'default', backend_label: 'Claude Code' }, 'claude_code', 'Default (recommended)')).toBe('Claude Code');
		expect(chipLabel({ model: 'gpt-6-luna', backend_label: '' }, 'codex')).toBe('gpt-6-luna');
	});

	it('splits the chip into the model and the backend it runs on', () => {
		expect(chipParts({ model: 'llama3.2', backend_label: 'Ollama' }, 'open_ai')).toEqual({ lead: 'llama3.2', on: 'Ollama' });
		expect(chipParts({ model: null, backend_label: 'Home Hermes' }, 'hermes')).toEqual({ lead: 'Home Hermes', on: '' });
		expect(chipParts({ model: 'gpt-6-luna', backend_label: '' }, 'codex')).toEqual({ lead: 'gpt-6-luna', on: '' });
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
