import { describe, expect, it } from 'vitest';
import { candidates, complete, listed, pieces, spans, tagged, typing } from './mentions';

const BOTS = [
	{ id: 'fern', name: 'Fern' },
	{ id: 'green', name: 'Fern Green' },
	{ id: 'wren', name: 'Wren' },
	{ id: 'fern2', name: 'Fern' },
	{ id: 'zoe', name: 'Zoë' }
];

describe('tagged', () => {
	it.each([
		['have @Fern edit it', ['fern']],
		['@fern and @WREN', ['fern', 'wren']],
		['@Fern, then @Fern again', ['fern']],
		["@Fern's turn", ['fern']],
		['(@Wren)', ['wren']],
		['@Fern Green reviews', ['green']],
		['@Fern Greenish reviews', ['fern']],
		['@Ferns are plants', []],
		['mail a@Fern.example', []],
		['@@Fern', []],
		['ask @Zoë.', ['zoe']],
		['ask @Zoëa', []],
		['é@Fern', []],
		['1@Fern', []],
		['ask:@Fern', ['fern']],
		['@Fern_', ['fern']],
		['@Fern2', []],
		['@Ferné', []],
		['@ZOË', ['zoe']],
		['no tags here', []],
		['@', []]
	])('%s', (text, bots) => {
		expect(tagged(text, BOTS)).toEqual(bots);
	});

	it('gives a shared name to the first bot that has it', () => {
		expect(tagged('@Fern', [BOTS[3], BOTS[0]])).toEqual(['fern2']);
	});

	it('finds nothing among no bots, and skips a bot with no name', () => {
		expect(tagged('@Fern', [])).toEqual([]);
		expect(tagged('@ Fern', [{ id: 'x', name: '' }])).toEqual([]);
	});
});

describe('spans and pieces', () => {
	it('says where each tag is', () => {
		expect(spans('hi @Fern, hi @Wren', BOTS)).toEqual([
			{ start: 3, end: 8, bot: 'fern' },
			{ start: 13, end: 18, bot: 'wren' }
		]);
	});

	it('cuts a text into plain runs and tags', () => {
		expect(pieces('@Fern edit, then @wren.', BOTS)).toEqual([
			{ text: '@Fern', bot: 'fern' },
			{ text: ' edit, then ' },
			{ text: '@wren', bot: 'wren' },
			{ text: '.' }
		]);
		expect(pieces('plain', BOTS)).toEqual([{ text: 'plain' }]);
		expect(pieces('', BOTS)).toEqual([]);
	});
});

describe('typing', () => {
	it('finds the tag being typed before the cursor', () => {
		expect(typing('have @Fe', 8)).toEqual({ start: 5, query: 'Fe' });
		expect(typing('@', 1)).toEqual({ start: 0, query: '' });
		expect(typing('ask @Fern Gr', 12)).toEqual({ start: 4, query: 'Fern Gr' });
	});

	it('looks only at what is before the cursor', () => {
		expect(typing('@Fern edit', 3)).toEqual({ start: 0, query: 'Fe' });
	});

	it('finds none without an "@", after a word, across a line, or after a space', () => {
		expect(typing('hello', 5)).toBeNull();
		expect(typing('a@Fe', 4)).toBeNull();
		expect(typing('@Fern\nplease', 12)).toBeNull();
		expect(typing('@ Fern', 6)).toBeNull();
	});

	it('gives up when the "@" is far behind the cursor', () => {
		const text = `@${'a'.repeat(60)}`;
		expect(typing(text, text.length)).toBeNull();
	});
});

describe('candidates', () => {
	it('offers every bot for an empty query', () => {
		expect(candidates('', BOTS)).toHaveLength(BOTS.length);
	});

	it('puts names that start with the query before names with a later word that does', () => {
		expect(candidates('gr', BOTS).map((b) => b.id)).toEqual(['green']);
		expect(candidates('f', BOTS).map((b) => b.id)).toEqual(['fern', 'green', 'fern2']);
		expect(candidates('W', BOTS).map((b) => b.id)).toEqual(['wren']);
	});

	it('offers none once the text has gone past every name', () => {
		expect(candidates('Fern please', BOTS)).toEqual([]);
		expect(candidates('Wren ', BOTS)).toEqual([]);
	});
});

describe('complete', () => {
	it('writes the tag over what was typed and follows it with a space', () => {
		expect(complete('have @Fe', { start: 5, query: 'Fe' }, 8, 'Fern')).toEqual({ text: 'have @Fern ', caret: 11 });
	});

	it('keeps what comes after the cursor, with no second space or one before punctuation', () => {
		expect(complete('@Fe edit', { start: 0, query: 'Fe' }, 3, 'Fern')).toEqual({ text: '@Fern edit', caret: 5 });
		expect(complete('ask @w.', { start: 4, query: 'w' }, 6, 'Wren')).toEqual({ text: 'ask @Wren.', caret: 9 });
	});
});

describe('listed', () => {
	it('joins names as a sentence would', () => {
		expect(listed([])).toBe('');
		expect(listed(['Fern'])).toBe('Fern');
		expect(listed(['Fern', 'Wren'])).toBe('Fern and Wren');
		expect(listed(['Fern', 'Wren', 'Sage'])).toBe('Fern, Wren and Sage');
	});
});
