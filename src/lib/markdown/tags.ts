// The bots whose tags are drawn in a conversation's text, shared with the Markdown inside it.

import { getContext, setContext } from 'svelte';
import type { Taggable } from '../mentions';

export interface Tags {
	/** The bots a tag can name. */
	bots: () => readonly (Taggable & { role?: string })[];
	/** Shows a tagged bot's conversation. Left out, a tag is only text. */
	open?: (bot: string) => void;
}

const KEY = Symbol('tags');

export function provideTags(tags: Tags) {
	setContext(KEY, tags);
}

export function useTags(): Tags | undefined {
	return getContext<Tags | undefined>(KEY);
}
