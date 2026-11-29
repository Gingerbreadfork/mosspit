// The names people know models by, and what the app has heard of each backend's models and
// agent options, for the controls in the message box.

import { loadAgentOptions, loadClaudeModels, loadCodexModels } from './app.svelte';
import { asModels } from './claude';
import type { AgentOption, BackendView, CodexModel } from './core/index';

const learned = $state<Record<string, Record<string, string>>>({});
const models = $state<Record<string, CodexModel[]>>({});
const options = $state<Record<string, AgentOption[]>>({});
const asked = new Set<string>();

/** Keeps the names a backend's model list gave, so the chip can use them. */
export function learnNames(backend: string, choices: readonly { value: string; name: string }[]) {
	learned[backend] = { ...learned[backend], ...Object.fromEntries(choices.map((c) => [c.value, c.name])) };
}

/** The name a model is known by on a backend, or undefined when the app has not heard it. */
export function modelName(backend: BackendView | undefined, model: string | null): string | undefined {
	if (!backend || !model) return undefined;
	return learned[backend.id]?.[model] ?? backend.claude?.models.find((m) => m.id === model)?.name;
}

/** Keeps a ChatGPT or Claude Code backend's models, with their names and efforts. */
export function learnModels(backend: string, list: readonly CodexModel[]) {
	models[backend] = [...list];
	learnNames(backend, list.map((m) => ({ value: m.id, name: m.name })));
}

/** Keeps the options an agent offers. */
export function learnOptions(backend: string, list: readonly AgentOption[]) {
	options[backend] = [...list];
}

/** A ChatGPT or Claude Code backend's models, or undefined until the app has heard them. */
export function modelsOf(backend: BackendView | undefined): CodexModel[] | undefined {
	if (!backend) return undefined;
	const claude = backend.claude?.models ?? [];
	return models[backend.id] ?? (claude.length > 0 ? asModels(claude) : undefined);
}

/** An agent's options, or undefined until the app has heard them. */
export function optionsOf(backend: BackendView | undefined): AgentOption[] | undefined {
	return backend ? options[backend.id] : undefined;
}

/**
 * Asks a backend once for what its view doesn't carry: a ChatGPT backend's models, Claude
 * Code's when it hasn't said them yet, and an agent's options. A failed ask is tried again later.
 */
export function askNames(backend: BackendView | undefined) {
	if (!backend || asked.has(backend.id)) return;
	const id = backend.id;
	let ask: Promise<void> | null = null;
	if (backend.kind === 'codex') ask = loadCodexModels(id).then((list) => learnModels(id, list));
	else if (backend.kind === 'claude_code' && !backend.claude?.models.length)
		ask = loadClaudeModels(id).then((list) => learnModels(id, asModels(list)));
	else if (backend.kind === 'acp') ask = loadAgentOptions(id).then((list) => learnOptions(id, list));
	if (!ask) return;
	asked.add(id);
	ask.catch(() => asked.delete(id));
}
