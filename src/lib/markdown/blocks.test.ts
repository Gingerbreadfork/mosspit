import { describe, expect, it } from 'vitest';
import { BlockSplitter, decodeEntities, isFenceStart, lex, stripLeadingBlankLines, visibleCode } from './blocks';

const SAMPLE = [
	'# Title',
	'',
	'Some *text* here.',
	'',
	'- one',
	'- two',
	'  - nested',
	'',
	'```ts',
	'const a = 1;',
	'```',
	'',
	'| a | b |',
	'|---|---|',
	'| 1 | 2 |',
	'',
	'> quote',
	'',
	'Last line.'
].join('\n');

describe('BlockSplitter', () => {
	it('gives the same blocks as lexing the whole text at once', () => {
		const whole = lex(SAMPLE).filter((t) => t.type !== 'space');
		const splitter = new BlockSplitter();
		let blocks = splitter.update('', true);
		for (let i = 1; i <= SAMPLE.length; i++) blocks = splitter.update(SAMPLE.slice(0, i), true);
		expect(blocks.map((b) => b.token.raw.trim())).toEqual(whole.map((t) => t.raw.trim()));
	});

	it('keeps finished blocks as the same objects while the text grows', () => {
		const splitter = new BlockSplitter();
		const first = splitter.update('Para one.\n\nPara two\n', true);
		expect(first.map((b) => b.open)).toEqual([false, true]);
		const second = splitter.update('Para one.\n\nPara two grows\n\nThree', true);
		expect(second[0]).toBe(first[0]);
		expect(second[1].id).toBe(first[1].id);
		expect(second[1].token.raw.trim()).toBe('Para two grows');
		expect(second[2].open).toBe(true);
	});

	it('waits for a whole line before closing the block before it', () => {
		const splitter = new BlockSplitter();
		const split = splitter.update('1. First\n\n2', true);
		expect(split.map((b) => b.token.type)).toEqual(['list', 'paragraph']);
		const joined = splitter.update('1. First\n\n2. Second', true);
		expect(joined.map((b) => b.token.type)).toEqual(['list']);
		expect(joined[0].id).toBe(split[0].id);
	});

	it('keeps a list open while a blank line may still continue it', () => {
		const splitter = new BlockSplitter();
		expect(splitter.update('- a\n\n', true)).toHaveLength(1);
		const blocks = splitter.update('- a\n\n- b', true);
		expect(blocks).toHaveLength(1);
		expect(blocks[0].token.type).toBe('list');
	});

	it('marks no block open when not streaming', () => {
		const blocks = new BlockSplitter().update('a\n\nb', false);
		expect(blocks.map((b) => b.open)).toEqual([false, false]);
	});

	it('starts over when the text is replaced rather than appended', () => {
		const splitter = new BlockSplitter();
		splitter.update('First.\n\nSecond.\n\nThird', true);
		const blocks = splitter.update('Other.\n\nText', true);
		expect(blocks.map((b) => b.token.raw.trim())).toEqual(['Other.', 'Text']);
	});

	it('treats CRLF like LF', () => {
		const blocks = new BlockSplitter().update('a\r\n\r\nb', false);
		expect(blocks.map((b) => b.token.raw.trim())).toEqual(['a', 'b']);
	});
});

describe('unfinished fences', () => {
	it('lexes an open fence as a code block', () => {
		const [block] = new BlockSplitter().update('```rust\nfn main() {\n', true);
		expect(block.token.type).toBe('code');
		expect(block.open).toBe(true);
	});

	it('hides the start of the closing fence while streaming', () => {
		for (const tail of ['`', '``']) {
			const [block] = new BlockSplitter().update('```js\nlet a = 1\n' + tail, true);
			expect(visibleCode(block.token as { raw: string; text: string }, true)).toBe('let a = 1\n');
		}
	});

	it('keeps backticks inside a tilde fence', () => {
		const [block] = new BlockSplitter().update('~~~\nx\n``', true);
		expect(visibleCode(block.token as { raw: string; text: string }, true)).toBe('x\n``');
	});

	it('leaves finished code alone', () => {
		const [block] = new BlockSplitter().update('```\na\n``', false);
		expect(visibleCode(block.token as { raw: string; text: string }, false)).toBe('a\n``');
	});

	it('recognises a fence that has only just started', () => {
		expect(isFenceStart('`')).toBe(true);
		expect(isFenceStart('``')).toBe(true);
		expect(isFenceStart('`code`')).toBe(false);
	});
});

describe('stripLeadingBlankLines', () => {
	it('drops blank lines but keeps the indentation of the first real line', () => {
		expect(stripLeadingBlankLines('\n  \n\t\n    code')).toBe('    code');
		expect(stripLeadingBlankLines('text\n\n')).toBe('text\n\n');
	});
});

describe('decodeEntities', () => {
	it('decodes common and numeric entities', () => {
		expect(decodeEntities('&lt;b&gt; &amp; &#39; &#x41;')).toBe("<b> & ' A");
	});

	it('leaves unknown names and replaces invalid code points', () => {
		expect(decodeEntities('&bogus; &#0; &#xD800;')).toBe('&bogus; � �');
	});
});
