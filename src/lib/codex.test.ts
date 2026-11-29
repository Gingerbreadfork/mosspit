import { describe, expect, it } from 'vitest';
import {
	effortFor,
	effortLabel,
	efforts,
	folderLabel,
	formState,
	OWN_FOLDER,
	rowLine,
	signedInLine,
	usageParts,
	usageWords
} from './codex';
import type { CodexModel, CodexStatus } from './core/index';

const status = (over: Partial<CodexStatus> = {}): CodexStatus => ({
	found: true,
	version: '0.167.0',
	signed_in: true,
	plan: 'ChatGPT Plus',
	signing_in: false,
	usage: [],
	...over
});

const window = (label: string, used_percent: number) => ({ label, used_percent, resets_at_ms: null });

describe('usage words', () => {
	it('names each window and how much of it is used', () => {
		expect(usageWords([window('5-hour limit', 12), window('weekly limit', 3)])).toBe(
			'5-hour limit 12% used, weekly limit 3% used'
		);
	});

	it('starts with a capital when the first window is a word', () => {
		expect(usageWords([window('weekly limit', 40)])).toBe('Weekly limit 40% used');
	});

	it('says nothing for windows the server did not send', () => {
		expect(usageWords([])).toBe('');
		expect(usageParts([])).toEqual([]);
	});

	it('marks a window at ninety percent and over', () => {
		const parts = usageParts([window('5-hour limit', 89), window('weekly limit', 90)]);
		expect(parts.map((part) => part.high)).toEqual([false, true]);
	});
});

describe('the form', () => {
	it('follows what Mosspit found', () => {
		expect(formState(null, false, false)).toBe('checking');
		expect(formState(status(), true, false)).toBe('checking');
		expect(formState(status(), false, true)).toBe('failed');
		expect(formState(status({ found: false }), false, false)).toBe('missing');
		expect(formState(status({ signed_in: false }), false, false)).toBe('signed_out');
		expect(formState(status({ signed_in: false, signing_in: true }), false, false)).toBe('signing_in');
		expect(formState(status(), false, false)).toBe('signed_in');
	});

	it('says the plan once signed in', () => {
		expect(signedInLine(status())).toBe('Signed in, ChatGPT Plus.');
		expect(signedInLine(status({ plan: null }))).toBe('Signed in.');
		expect(signedInLine(status({ signed_in: false }))).toBe('Not signed in.');
	});

	it('gives a row its account line', () => {
		expect(rowLine(status())).toBe('ChatGPT Plus');
		expect(rowLine(status({ signed_in: false }))).toBe('Not signed in to ChatGPT.');
		expect(rowLine(status({ found: false }))).toBe("Codex isn't on this computer.");
		expect(rowLine(null)).toBe('');
	});
});

describe('a bot on Codex', () => {
	const model: CodexModel = {
		id: 'gpt-6.2-sol',
		name: 'GPT-6.2-Sol',
		efforts: ['low', 'medium', 'high', 'xhigh'],
		default_effort: 'low',
		images: true
	};

	it('works in its own folder until one is chosen', () => {
		expect(folderLabel('')).toBe(OWN_FOLDER);
		expect(folderLabel('/work/site')).toBe('/work/site');
	});

	it('offers the efforts its model supports and starts on the default', () => {
		expect(efforts(model)).toEqual(['low', 'medium', 'high', 'xhigh']);
		expect(efforts(undefined)).toEqual([]);
		expect(effortFor(model, '')).toBe('low');
		expect(effortFor(model, 'high')).toBe('high');
		expect(effortFor(model, 'ultra')).toBe('low');
	});

	it('names efforts in words', () => {
		expect(effortLabel('xhigh')).toBe('Extra high');
		expect(effortLabel('low')).toBe('Low');
		expect(effortLabel('turbo')).toBe('Turbo');
	});
});
