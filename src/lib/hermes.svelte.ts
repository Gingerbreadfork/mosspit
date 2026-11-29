// The Hermes sections' own state: which are open, and each agent's list of conversations from
// elsewhere, fetched from its server.

import { toError } from './errors';
import * as core from './core/api';
import type { RemoteConversationView } from './core/index';
import { agentKey } from './hermes';

const OPEN_KEY = 'mosspit.hermes-open';

export interface Listing {
	loading: boolean;
	/** Null until the server first answers. */
	items: RemoteConversationView[] | null;
	/** Why the last fetch failed. */
	error: string;
	/** True when the last fetch failed because the server couldn't be reached. */
	unreachable: boolean;
}

function storedOpen(): Record<string, boolean> {
	try {
		const parsed = JSON.parse(localStorage.getItem(OPEN_KEY) ?? '{}');
		return typeof parsed === 'object' && parsed !== null ? parsed : {};
	} catch {
		return {};
	}
}

export const sections = $state({
	/** Open sections by server. A section is closed until opened. */
	open: storedOpen() as Record<string, boolean>,
	lists: {} as Record<string, Listing>,
	/** Agents whose whole list is shown. */
	showAll: {} as Record<string, boolean>
});

/** Fetches one agent's conversations from elsewhere. Overlapping fetches keep only the newest answer. */
const fetches = new Map<string, number>();
let fetchCount = 0;

export async function refresh(backend: string, handle: string) {
	const key = agentKey(backend, handle);
	const ticket = ++fetchCount;
	fetches.set(key, ticket);
	const list = (sections.lists[key] ??= { loading: true, items: null, error: '', unreachable: false });
	list.loading = true;
	try {
		const items = await core.hermesList(backend, handle);
		if (fetches.get(key) !== ticket) return;
		Object.assign(sections.lists[key], { items, error: '', unreachable: false, loading: false });
	} catch (error) {
		if (fetches.get(key) !== ticket) return;
		const { code, message } = toError(error);
		Object.assign(sections.lists[key], { error: message, unreachable: code === 'unreachable', loading: false });
	}
}

export function listing(backend: string, handle: string): Listing | undefined {
	return sections.lists[agentKey(backend, handle)];
}

export function setOpen(backend: string, open: boolean) {
	sections.open[backend] = open;
	try {
		localStorage.setItem(OPEN_KEY, JSON.stringify(sections.open));
	} catch {
		// Without storage the section simply opens closed next time.
	}
}
