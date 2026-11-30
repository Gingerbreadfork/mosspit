// Finds the bots tagged in text with "@Name". The core applies the same rule to what bots write.

export interface Taggable {
	id: string;
	name: string;
}

/** One tag in a text: where it is and whose it is. */
export interface Span {
	start: number;
	end: number;
	bot: string;
}

/** A run of text, tagged with a bot's id when it is a tag. */
export interface Piece {
	text: string;
	bot?: string;
}

/** The tag being typed: where its "@" is and what follows it up to the cursor. */
export interface Typing {
	start: number;
	query: string;
}

/** How far back from the cursor a tag being typed may start. */
const QUERY_LENGTH = 40;

// Letters and digits as the core counts them.
const ENDS_IN_WORD = /[\p{Alphabetic}\p{N}@]$/u;
const STARTS_WITH_WORD = /^[\p{Alphabetic}\p{N}]/u;

/** Whether an "@" at `at` can start a tag: it opens the text or follows something that isn't a word. */
function opens(text: string, at: number): boolean {
	return at === 0 || !ENDS_IN_WORD.test(text.slice(Math.max(0, at - 2), at));
}

/**
 * Every tag in `text`. A tag is "@" and a bot's whole name, in any case, with no letter or digit
 * right after it. The longest name wins, and of two bots with one name the first.
 */
export function spans(text: string, bots: readonly Taggable[]): Span[] {
	const found: Span[] = [];
	const names = bots.filter((b) => b.name !== '').map((b) => ({ id: b.id, size: b.name.length, name: b.name.toLowerCase() }));
	let at = text.indexOf('@');
	while (at !== -1) {
		let best: { id: string; end: number } | null = null;
		if (opens(text, at)) {
			for (const { id, size, name } of names) {
				const end = at + 1 + size;
				if (text.slice(at + 1, end).toLowerCase() !== name || STARTS_WITH_WORD.test(text.slice(end, end + 2))) continue;
				if (!best || end > best.end) best = { id, end };
			}
		}
		if (best) found.push({ start: at, end: best.end, bot: best.id });
		at = text.indexOf('@', best ? best.end : at + 1);
	}
	return found;
}

/** The bots tagged in `text`, in the order they first appear, each once. */
export function tagged(text: string, bots: readonly Taggable[]): string[] {
	return [...new Set(spans(text, bots).map((s) => s.bot))];
}

/** `text` cut into plain runs and tags, in order. */
export function pieces(text: string, bots: readonly Taggable[]): Piece[] {
	const out: Piece[] = [];
	let at = 0;
	for (const span of spans(text, bots)) {
		if (span.start > at) out.push({ text: text.slice(at, span.start) });
		out.push({ text: text.slice(span.start, span.end), bot: span.bot });
		at = span.end;
	}
	if (at < text.length) out.push({ text: text.slice(at) });
	return out;
}

/** The tag being typed just before the cursor, or null when there is none. */
export function typing(text: string, caret: number): Typing | null {
	const from = Math.max(0, caret - QUERY_LENGTH);
	for (let at = caret - 1; at >= from; at--) {
		const ch = text[at];
		if (ch === '\n') return null;
		if (ch !== '@') continue;
		if (!opens(text, at)) return null;
		const query = text.slice(at + 1, caret);
		return query.startsWith(' ') ? null : { start: at, query };
	}
	return null;
}

/**
 * The bots a typed query could mean: those whose name starts with it, then those with a later
 * word that does. An empty query offers every bot.
 */
export function candidates<T extends Taggable>(query: string, bots: readonly T[]): T[] {
	const q = query.toLowerCase();
	if (!q) return [...bots];
	const starts: T[] = [];
	const words: T[] = [];
	for (const bot of bots) {
		const name = bot.name.toLowerCase();
		if (name.startsWith(q)) starts.push(bot);
		else if (name.split(/\s+/).some((word) => word.startsWith(q))) words.push(bot);
	}
	return [...starts, ...words];
}

/** Puts a bot's tag in place of the one being typed. Returns the new text and where the cursor goes. */
export function complete(text: string, at: Typing, caret: number, name: string): { text: string; caret: number } {
	const after = text.slice(caret);
	// A space follows the tag unless something that ends a word is already there.
	const gap = /^[\s.,;:!?)]/.test(after) ? '' : ' ';
	const tag = `@${name}${gap}`;
	return { text: text.slice(0, at.start) + tag + after, caret: at.start + tag.length };
}

/** "Fern", "Fern and Wren", "Fern, Wren and Sage". */
export function listed(names: readonly string[]): string {
	if (names.length <= 1) return names[0] ?? '';
	return `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
}
