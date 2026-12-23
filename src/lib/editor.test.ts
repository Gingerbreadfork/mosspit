import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { BackendKind, BackendView, BotView } from './core/index';

const core = vi.hoisted(() => ({
	identity: vi.fn(async () => ({ name: 'Reed', role: '', instructions: '', look: 'Reed', model: null, sent: null })),
	models: vi.fn(async () => ['llama3.2', 'qwen2.5-coder'])
}));
vi.mock('./core/api', async (original) => ({ ...(await original<object>()), ...core }));

import { app } from './app.svelte';
import { BotDraft } from './editor.svelte';

const backend = (id: string, kind: BackendKind) => ({ id, kind, label: id }) as BackendView;
const bot = (fields: Partial<BotView>) =>
	({ id: 'reed', name: 'Reed', look: 'Reed', model: null, group: null, codex: null, agent: null, effort: '', handle: '', ...fields }) as BotView;
const onHermes = bot({ backend: 'devbox', handle: 'researcher' });
const onServer = bot({ backend: 'ollama', model: 'qwen2.5-coder', effort: 'high' });

/** The editor open on a copy of `of`, with its models read. */
async function copyOf(of: BotView): Promise<BotDraft> {
	const draft = new BotDraft(of);
	await settled(draft);
	draft.duplicate();
	await settled(draft);
	return draft;
}

const settled = (draft: BotDraft) => vi.waitFor(() => expect(draft.ready && !draft.loadingModels).toBe(true));

async function moveTo(draft: BotDraft, backend: string) {
	draft.backendId = backend;
	draft.backendChanged();
	await settled(draft);
}

describe('duplicating a bot', () => {
	beforeEach(() => {
		app.bots = [onHermes];
		app.backends = [backend('devbox', 'hermes'), backend('laptop', 'hermes'), backend('ollama', 'open_ai'), backend('studio', 'open_ai')];
	});

	it('keeps the Hermes bot it runs on', async () => {
		const copy = await copyOf(onHermes);
		expect(copy.mode).toBe('new');
		expect(copy.handle).toBe('researcher');
	});

	it('keeps the model and thinking effort on a server', async () => {
		const copy = await copyOf(onServer);
		expect([copy.model, copy.effort]).toEqual(['qwen2.5-coder', 'high']);
	});

	it('starts afresh when the copy goes to another backend', async () => {
		const copy = await copyOf(onHermes);
		await moveTo(copy, 'laptop');
		expect(copy.handle).toBe('');

		const other = await copyOf(onServer);
		await moveTo(other, 'studio');
		expect([other.model, other.effort]).toEqual(['llama3.2', '']);
		// A model of the same name there is not the one the effort was chosen for.
		other.model = 'qwen2.5-coder';
		other.modelChanged();
		expect(other.effort).toBe('');
	});
});

describe('moving a bot being edited', () => {
	beforeEach(() => {
		app.backends = [backend('devbox', 'hermes'), backend('laptop', 'hermes'), backend('ollama', 'open_ai'), backend('studio', 'open_ai')];
	});

	it('clears its Hermes bot and effort, and brings them back with its own backend', async () => {
		const reed = new BotDraft(onHermes);
		await settled(reed);
		await moveTo(reed, 'laptop');
		expect(reed.handle).toBe('');
		await moveTo(reed, 'devbox');
		expect(reed.handle).toBe('researcher');

		const wren = new BotDraft(onServer);
		await settled(wren);
		await moveTo(wren, 'studio');
		expect(wren.effort).toBe('');
		await moveTo(wren, 'ollama');
		expect([wren.model, wren.effort]).toEqual(['qwen2.5-coder', 'high']);
	});
});
