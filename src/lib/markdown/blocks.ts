import { Lexer, type MarkedToken, type Token } from 'marked';

export interface Block {
	/** Stable across appends, so a keyed each keeps the block's DOM. */
	id: number;
	token: MarkedToken;
	/** The last block of a reply that is still streaming. */
	open: boolean;
}

const OPTIONS = { gfm: true, breaks: true };

export function lex(src: string): MarkedToken[] {
	return Lexer.lex(src, OPTIONS) as Token[] as MarkedToken[];
}

/** Drops blank lines at the start, keeping the first line's indentation. */
export function stripLeadingBlankLines(text: string): string {
	return text.replace(/^(?:[ \t]*\r?\n)+/, '');
}

/**
 * Splits a growing text into finished blocks and the blocks still being written.
 * Finished blocks are lexed once and kept; each update lexes only the text after them.
 */
export class BlockSplitter {
	#done = '';
	#finished: Block[] = [];
	#nextId = 0;

	update(input: string, streaming: boolean): Block[] {
		const text = input.includes('\r') ? input.replace(/\r\n?/g, '\n') : input;
		if (!text.startsWith(this.#done)) {
			this.#done = '';
			this.#finished = [];
		}

		const tail = text.slice(this.#done.length);
		const tokens = lex(tail);
		const starts: number[] = [];
		let offset = 0;
		for (const token of tokens) {
			starts.push(offset);
			offset += token.raw.length;
		}

		const isBlock = (i: number) => tokens[i].type !== 'space';
		let last = tokens.length - 1;
		while (last >= 0 && !isBlock(last)) last--;
		if (last < 0) return this.#finished.slice();

		// Until the last block's first line is whole it may still turn out to continue
		// the block before it, as "2" does when it becomes "2." after a numbered item.
		let settled = last;
		if (!tail.slice(starts[last]).includes('\n')) {
			settled--;
			while (settled >= 0 && !isBlock(settled)) settled--;
			settled = Math.max(settled, 0);
		}

		for (let i = 0; i < settled; i++) {
			if (isBlock(i)) this.#finished.push({ id: this.#nextId++, token: tokens[i], open: false });
		}
		if (settled > 0) this.#done = text.slice(0, this.#done.length + starts[settled]);

		const blocks = this.#finished.slice();
		let id = this.#nextId;
		for (let i = settled; i <= last; i++) {
			if (isBlock(i)) blocks.push({ id: id++, token: tokens[i], open: streaming && i === last });
		}
		return blocks;
	}
}

/**
 * The code shown for a fenced block that may still be streaming.
 * Drops a trailing line that is only the start of the closing fence.
 */
export function visibleCode(token: { raw: string; text: string }, open: boolean): string {
	if (!open) return token.text;
	const fence = /^ {0,3}(`{3,}|~{3,})/.exec(token.raw)?.[1];
	if (!fence) return token.text;
	const lines = token.text.split('\n');
	const partial = new RegExp(`^ {0,3}\\${fence[0]}+$`);
	if (!partial.test(lines.at(-1) ?? '')) return token.text;
	lines[lines.length - 1] = '';
	return lines.join('\n');
}

/** True for an open paragraph that so far is only the start of a code fence. */
export function isFenceStart(text: string): boolean {
	return /^ {0,3}(`{1,3}|~{1,3})$/.test(text);
}

const NAMED: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0' };

/** Decodes the common HTML entities in Markdown text. The result is only ever shown as text. */
export function decodeEntities(text: string): string {
	if (!text.includes('&')) return text;
	return text.replace(/&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]+);/gi, (match, body: string) => {
		if (body[0] !== '#') return NAMED[body.toLowerCase()] ?? match;
		const code = body[1] === 'x' || body[1] === 'X' ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
		if (code === 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) return '�';
		return String.fromCodePoint(code);
	});
}
