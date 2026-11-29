import { describe, expect, it } from 'vitest';
import { BlockSplitter, lex } from './blocks';

const SAMPLES: Record<string, string> = {
	'loose ordered list with code': [
		'Here is how:',
		'',
		'1. Install it',
		'',
		'   ```bash',
		'   pnpm install',
		'   ```',
		'',
		'2. Run it',
		'',
		'   Then open the page.',
		'',
		'3. Done',
		'',
		'That is all.'
	].join('\n'),
	'loose bullets': ['- one', '', '- two', '', '  more about two', '', '- three', '', 'After.'].join('\n'),
	'nested list': ['- a', '  - a1', '  - a2', '- b', '  1. b1', '  2. b2', '', 'End'].join('\n'),
	'heading, table and quote': [
		'# Title',
		'',
		'| A | B |',
		'| - | - |',
		'| 1 | 2 |',
		'| 3 | 4 |',
		'',
		'> quoted',
		'> more',
		'',
		'Setext',
		'------',
		'',
		'---',
		'',
		'Last *line* with `code`.'
	].join('\n'),
	'code with blank lines': ['```ts', 'const a = 1;', '', '', 'const b = 2;', '```', '', 'Text', '', '    indented code', '', 'End'].join(
		'\n'
	),
	'numbered steps with a blank line between': ['1. First', '', '2. Second', '', '10. Tenth', '', 'Bye'].join('\n')
};

const shape = (tokens: { type: string; raw: string }[]) =>
	tokens.filter((t) => t.type !== 'space').map((t) => `${t.type}:${t.raw.trim()}`);

describe('streaming gives the same blocks as the whole text', () => {
	for (const [name, text] of Object.entries(SAMPLES)) {
		for (const step of [1, 2, 3, 7]) {
			it(`${name}, ${step} at a time`, () => {
				const splitter = new BlockSplitter();
				let blocks = splitter.update('', true);
				for (let end = step; end < text.length; end += step) blocks = splitter.update(text.slice(0, end), true);
				blocks = splitter.update(text, false);
				expect(shape(blocks.map((b) => b.token))).toEqual(shape(lex(text)));
			});
		}
	}
});
