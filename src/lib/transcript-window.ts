// Which rows of a long conversation the transcript draws: the newest first, earlier ones as
// the reader nears the top.

/** How many rows a conversation opens with, counted from its end. */
export const FIRST_ROWS = 40;
/** How many earlier rows are added each time the reader nears the top. */
export const MORE_ROWS = 20;

/**
 * The index of the first row drawn. `kept` is where drawing started for this conversation so
 * far, or null before it has been drawn. Rows added at the end never move the start, so
 * nothing above the reader is taken away.
 */
export function windowStart(length: number, kept: number | null): number {
	const opening = Math.max(0, length - FIRST_ROWS);
	return kept === null ? opening : Math.min(kept, opening);
}

/** The start after adding the next earlier rows. */
export function earlierStart(start: number): number {
	return Math.max(0, start - MORE_ROWS);
}

/**
 * The rows from `start` up to `end` in pages of `size`, oldest first. Pages are counted back
 * from `end`, so adding earlier rows adds a page and leaves the others as they were.
 */
export function pages(start: number, end: number, size = MORE_ROWS): { from: number; to: number }[] {
	const out: { from: number; to: number }[] = [];
	for (let to = end; to > start; to -= size) out.unshift({ from: Math.max(start, to - size), to });
	return out;
}

/** Whether two lists hold the same rows, in the same order. */
export function sameRows<T>(a: readonly T[], b: readonly T[]): boolean {
	return a.length === b.length && a.every((row, i) => row === b[i]);
}
