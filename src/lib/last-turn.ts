// Words and lookups for the last turn's actions: copy, try again and edit message.

import type { ThreadItem } from './core/index';

type Message = Extract<ThreadItem, { kind: 'message' }>;

/**
 * The person's message that started the last turn, whose number is `start`. Messages that
 * joined the turn while the bot worked come after it. Without a number it is the last one.
 */
export function lastMessage(items: readonly ThreadItem[], start: number | null = null): Message | undefined {
	const yours = (item: ThreadItem): item is Message => item.kind === 'message' && item.author === 'you';
	if (start !== null) {
		const id = String(start);
		const found = items.find((item): item is Message => yours(item) && item.id === id);
		if (found) return found;
	}
	return items.findLast(yours);
}

/** The bot's last message with text in the last turn: what Copy and Ctrl+Shift+C copy. */
export function lastReply(items: readonly ThreadItem[]): Message | undefined {
	for (let i = items.length - 1; i >= 0; i--) {
		const item = items[i];
		if (item.kind !== 'message') continue;
		if (item.author === 'you') return undefined;
		if (item.text.trim()) return item;
	}
	return undefined;
}

function toolCount(tools: number): string {
	return tools === 1 ? '1 tool' : `${tools} tools`;
}

/** The line shown before trying again a reply whose tools did something. */
export function tryAgainWarning(name: string, tools: number): string {
	const did = tools === 1 ? 'it' : 'they';
	return `${name} ran ${toolCount(tools)} in this reply. Trying again won't undo what ${did} did.`;
}

/** The bar above the composer while the last message is being edited. */
export function editingNote(name: string, tools: number): string {
	const lead = `Editing your last message. Sending replaces it and ${name}'s reply.`;
	return tools > 0 ? `${lead} What its tools did stays done.` : lead;
}

/** Writes text to the clipboard. False when the clipboard refused it. */
export async function copyText(text: string): Promise<boolean> {
	try {
		await navigator.clipboard.writeText(text);
		return true;
	} catch {
		return false;
	}
}
