// Applies the core's thread patches to a conversation already on screen.

import type { Attachment, LastTurn, RequestView, ThreadItem, ThreadPatch, WaitingView } from './index';

export interface ThreadState {
	items: ThreadItem[];
	request: RequestView | null;
	draft: string;
	/** The attachments in the draft, in the order they were added. */
	attachments: Attachment[];
	/** False until `openSession` has returned the full conversation. */
	loaded: boolean;
	/** The number of the last event already in `items`. */
	lastSeq: number;
	/** What can be done with the last turn now. */
	lastTurn: LastTurn;
	/** Your messages that have not reached the conversation yet, oldest first. */
	waiting: WaitingView[];
	/** The revision of `waiting`. An older list is skipped. */
	waitingRev: number;
}

/** A last turn that allows nothing, for a conversation with no messages. */
export const NO_LAST_TURN: LastTurn = { try_again: false, edit: false, tools: 0, start: null };

/**
 * Returns the thread with `patches` applied, leaving the input untouched.
 * A thread that is missing or not loaded comes back as it was, since a later open returns the full state.
 */
export function applyPatches<T extends ThreadState>(
	thread: T | undefined,
	patches: readonly ThreadPatch[]
): T | undefined {
	if (!thread?.loaded) return thread;
	let items = thread.items;
	let request = thread.request;
	let lastTurn = thread.lastTurn;
	let waiting = thread.waiting;
	let waitingRev = thread.waitingRev;
	for (const patch of patches) {
		switch (patch.op) {
			case 'push': {
				// A push for an item already here replaces it, so a patch that raced an open is harmless.
				const i = items.findIndex((item) => item.id === patch.item.id);
				items = i === -1 ? [...items, patch.item] : items.with(i, patch.item);
				break;
			}
			case 'replace': {
				const i = items.findIndex((item) => item.id === patch.item.id);
				if (i !== -1) items = items.with(i, patch.item);
				break;
			}
			case 'append_text':
			case 'append_reasoning': {
				const i = items.findIndex((item) => item.id === patch.id);
				const item = items[i];
				if (item?.kind !== 'message') break;
				const next =
					patch.op === 'append_text'
						? { ...item, text: item.text + patch.delta }
						: { ...item, reasoning: item.reasoning + patch.delta };
				items = items.with(i, next);
				break;
			}
			case 'request':
				request = patch.request;
				break;
			case 'truncate': {
				const i = items.findIndex((item) => item.id === patch.id);
				if (i !== -1) items = items.slice(0, i);
				break;
			}
			case 'last_turn':
				lastTurn = patch.last_turn;
				break;
			case 'waiting':
				if (patch.rev > waitingRev) {
					waiting = patch.waiting;
					waitingRev = patch.rev;
				}
				break;
		}
	}
	return { ...thread, items, request, lastTurn, waiting, waitingRev };
}

/** Returns the thread with a newer list of waiting messages, or as it was when the list is older. */
export function applyWaiting<T extends ThreadState>(
	thread: T | undefined,
	waiting: WaitingView[],
	rev: number
): T | undefined {
	if (!thread?.loaded || rev <= thread.waitingRev) return thread;
	return { ...thread, waiting, waitingRev: rev };
}

/** The draft with messages that were never sent put back ahead of it, a blank line apart. */
export function withReturned(draft: string, returned: string): string {
	if (!returned) return draft;
	return draft.trim() ? `${returned}\n\n${draft}` : returned;
}

/**
 * Returns the thread with messages that were never sent put back in the composer: their text
 * ahead of the draft, and the draft's attachments as the core now lists them.
 */
export function applyReturned<T extends ThreadState>(
	thread: T | undefined,
	text: string,
	attachments: Attachment[]
): T | undefined {
	if (!thread?.loaded) return thread;
	return { ...thread, draft: withReturned(thread.draft, text), attachments };
}

/** Applies one numbered update, or returns the thread as it was when it already includes it. */
export function applyNumbered<T extends ThreadState>(
	thread: T | undefined,
	seq: number,
	patches: readonly ThreadPatch[]
): T | undefined {
	if (!thread?.loaded || seq <= thread.lastSeq) return thread;
	return { ...applyPatches(thread, patches)!, lastSeq: seq };
}
