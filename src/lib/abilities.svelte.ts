// What each agent can use, read from its server once per session and again on Refresh.

import * as core from './core/api';
import type { Abilities } from './abilities';
import { toError } from './errors';
import { agentKey } from './hermes';

const kept = $state<Record<string, Abilities>>({});
const tickets = new Map<string, number>();
let count = 0;

/** Reads an agent's lists. Overlapping reads keep only the newest answer. */
export async function readAbilities(backend: string, handle: string) {
	const key = agentKey(backend, handle);
	const ticket = ++count;
	tickets.set(key, ticket);
	const entry = (kept[key] ??= { view: null, reading: true, error: '' });
	entry.reading = true;
	try {
		const view = await core.agentAbilities(backend, handle);
		if (tickets.get(key) !== ticket) return;
		Object.assign(kept[key], { view, reading: false, error: '' });
	} catch (error) {
		if (tickets.get(key) !== ticket) return;
		Object.assign(kept[key], { reading: false, error: toError(error).message });
	}
}

/** Reads an agent's lists when they are first wanted in this session. */
export function wantAbilities(backend: string, handle: string) {
	if (!kept[agentKey(backend, handle)]) void readAbilities(backend, handle);
}

export function abilitiesOf(backend: string, handle: string): Abilities | undefined {
	return kept[agentKey(backend, handle)];
}
