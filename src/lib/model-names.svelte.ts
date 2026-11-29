// The names people know models by, for the backends that give them.

import { loadCodexModels } from './app.svelte';
import type { BackendView } from './core/index';

const learned = $state<Record<string, Record<string, string>>>({});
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

/** Asks a ChatGPT backend for its model names once, since its view does not carry them. */
export function askNames(backend: BackendView | undefined) {
	if (backend?.kind !== 'codex' || asked.has(backend.id)) return;
	asked.add(backend.id);
	loadCodexModels(backend.id)
		.then((models) => learnNames(backend.id, models.map((m) => ({ value: m.id, name: m.name }))))
		.catch(() => asked.delete(backend.id));
}
