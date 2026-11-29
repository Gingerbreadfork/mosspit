import { describe, expect, it } from 'vitest';
import type { AgentOption, CodexModel } from './core/index';
import { effortControl, effortName, saysDefault } from './effort';

const sol: CodexModel = { id: 'gpt-6.2-sol', name: 'GPT-6.2-Sol', efforts: ['low', 'medium', 'high'], default_effort: 'medium', images: true };
const plain: CodexModel = { id: 'gpt-6-mini', name: 'GPT-6-Mini', efforts: [], default_effort: null, images: true };
const claude: CodexModel[] = [
	{ id: 'default', name: 'Default (recommended)', efforts: ['low', 'high', 'max'], default_effort: null, images: true },
	{ id: 'claude-haiku-4-5', name: 'Haiku 4.5', efforts: [], default_effort: null, images: true }
];
const thinking: AgentOption = {
	id: 'effort',
	name: 'Effort',
	category: 'thought_level',
	current: 'default',
	choices: [
		{ value: 'low', name: 'Low' },
		{ value: 'high', name: 'High' },
		{ value: 'default', name: 'Default' }
	]
};

const bot = (model: string | null, effort = '', options: Record<string, string> = {}) => ({
	model,
	effort,
	agent: { folder: '', options }
});

describe('the thinking effort control', () => {
	it('shows a ChatGPT model’s default by name, and the level chosen over it', () => {
		const shown = effortControl('codex', bot('gpt-6.2-sol'), { models: [sol] });
		expect(shown?.label).toBe('Medium');
		expect(shown?.current).toBe('medium');
		expect(shown?.choices.map((c) => [c.name, c.isDefault])).toEqual([
			['Low', false],
			['Medium', true],
			['High', false]
		]);
		expect(effortControl('codex', bot('gpt-6.2-sol', 'high'), { models: [sol] })?.label).toBe('High');
	});

	it('says Default where the default’s level is unknown, first among the levels', () => {
		const server = effortControl('open_ai', bot('qwen3'), {});
		expect(server?.label).toBe('Default');
		expect(server?.choices.map((c) => c.name)).toEqual(['Default', 'Low', 'Medium', 'High', 'Extra high']);
		expect(effortControl('open_ai', bot('qwen3', 'xhigh'), {})?.label).toBe('Extra high');

		const code = effortControl('claude_code', bot(null), { models: claude });
		expect(code?.label).toBe('Default');
		expect(code?.choices.map((c) => c.value)).toEqual(['', 'low', 'high', 'max']);
		expect(effortControl('claude_code', bot('default', 'max'), { models: claude })?.label).toBe('Maximum');
	});

	it('shows an agent’s own words for its levels, its default when the bot chose none', () => {
		expect(effortControl('acp', bot(null), { options: [thinking] })?.label).toBe('Default');
		const chosen = effortControl('acp', bot(null, '', { effort: 'high' }), { options: [thinking] });
		expect(chosen?.label).toBe('High');
		expect(chosen?.current).toBe('high');
		expect(chosen?.choices.find((c) => c.value === 'default')?.isDefault).toBe(true);
	});

	it('is absent where there is nothing to choose', () => {
		expect(effortControl('hermes', bot(null), {})).toBeNull();
		expect(effortControl('acp', bot(null), { options: [{ ...thinking, category: 'mode' }] })).toBeNull();
		expect(effortControl('codex', bot('gpt-6-mini'), { models: [plain] })).toBeNull();
		expect(effortControl('claude_code', bot('claude-haiku-4-5'), { models: claude })).toBeNull();
		expect(effortControl('codex', bot('gpt-6.2-sol'), {})).toBeNull();
		expect(effortControl(undefined, bot(null), {})).toBeNull();
	});

	it('shows a choice being saved in place of the bot’s own', () => {
		expect(effortControl('open_ai', bot('qwen3', 'low'), {}, 'high')?.label).toBe('High');
		expect(effortControl('acp', bot(null, '', { effort: 'low' }), { options: [thinking] }, 'high')?.label).toBe('High');
	});

	it('names the default only where its name doesn’t already say so', () => {
		expect(saysDefault({ value: 'medium', name: 'Medium', isDefault: true })).toBe(true);
		expect(saysDefault({ value: '', name: 'Default', isDefault: true })).toBe(false);
		expect(saysDefault({ value: 'high', name: 'High', isDefault: false })).toBe(false);
		const shown = effortControl('codex', bot('gpt-6.2-sol', 'high'), { models: [sol] });
		expect(shown && effortName(shown)).toBe('Thinking effort, High. Change it');
	});
});
