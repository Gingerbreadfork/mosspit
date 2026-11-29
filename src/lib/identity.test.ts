import { describe, expect, it } from 'vitest';
import { COLOURS, formatLook, parseLook, TOPS } from './critter/look';
import {
	EXAMPLES,
	freshLook,
	freshSeeds,
	identityChanged,
	instructionsStatus,
	nameOr,
	newDraftHasWork,
	sentNote,
	tidyRole,
	trialDraftMoved,
	unusedName,
	wordCount,
	type SavedIdentity
} from './identity';

describe('unusedName', () => {
	it('offers the first name nobody uses, ignoring case', () => {
		expect(unusedName([])).toBe('Fern');
		expect(unusedName(['fern', 'Reed '])).toBe('Sedge');
	});

	it('numbers the first name once every name is taken', () => {
		const all = ['Fern', 'Reed', 'Sedge', 'Juniper', 'Alder', 'Clover', 'Wren', 'Bramble', 'Pip', 'Moss', 'Thistle', 'Lichen'];
		expect(unusedName(all)).toBe('Fern 2');
		expect(unusedName([...all, 'Fern 2'])).toBe('Fern 3');
	});
});

describe('nameOr', () => {
	it('uses the typed name, or "the bot" while it is empty', () => {
		expect(nameOr(' Reed ')).toBe('Reed');
		expect(nameOr('  ')).toBe('the bot');
	});
});

describe('wordCount', () => {
	it('counts words separated by any space', () => {
		expect(wordCount('')).toBe(0);
		expect(wordCount('  \n ')).toBe(0);
		expect(wordCount('Review the change.\n\nQuote  the line.')).toBe(6);
	});
});

describe('instructionsStatus', () => {
	it('explains what happens while there are none', () => {
		expect(instructionsStatus(' ')).toEqual({ text: 'Sent with every message, once there are some.', nearLimit: false });
	});

	it('counts the words', () => {
		expect(instructionsStatus('Be brief.').text).toBe('2 words, sent with every message.');
		expect(instructionsStatus('Brief.').text).toBe('1 word, sent with every message.');
	});

	it('mentions cost above 600 words', () => {
		expect(instructionsStatus('word '.repeat(600)).text).toBe('600 words, sent with every message.');
		expect(instructionsStatus('word '.repeat(601)).text).toBe(
			'601 words, sent with every message. Long instructions make every turn cost more.'
		);
	});

	it('warns near the character limit', () => {
		expect(instructionsStatus('x'.repeat(18_000)).nearLimit).toBe(false);
		expect(instructionsStatus('x'.repeat(18_001))).toEqual({ text: '18,001 of 20,000 characters.', nearLimit: true });
	});
});

describe('tidyRole', () => {
	it('makes one trimmed line', () => {
		expect(tidyRole('  Reviews\r\ncode\nchanges ')).toBe('Reviews code changes');
	});
});

describe('identityChanged', () => {
	const saved: SavedIdentity = { name: 'Reed', role: 'Reviews code', instructions: 'Be brief.', look: 'a1', model: 'llama3.2' };

	it('ignores what the core would tidy away', () => {
		expect(identityChanged(saved, { ...saved, name: ' Reed ', role: 'Reviews code ', instructions: '\nBe brief.\n' }, true)).toBe(
			false
		);
	});

	it('notices each field', () => {
		for (const change of [{ name: 'Fern' }, { role: '' }, { instructions: 'Be long.' }, { look: 'b2' }, { model: 'qwen' }]) {
			expect(identityChanged(saved, { ...saved, ...change }, true)).toBe(true);
		}
	});

	it('ignores the model when the backend chooses its own', () => {
		expect(identityChanged(saved, { ...saved, model: 'qwen' }, false)).toBe(false);
	});
});

describe('newDraftHasWork', () => {
	it('counts a role, instructions or a picked look, not the name', () => {
		expect(newDraftHasWork({ role: ' ', instructions: '', lookPicked: false })).toBe(false);
		expect(newDraftHasWork({ role: 'Plans', instructions: '', lookPicked: false })).toBe(true);
		expect(newDraftHasWork({ role: '', instructions: 'Be brief.', lookPicked: false })).toBe(true);
		expect(newDraftHasWork({ role: '', instructions: '', lookPicked: true })).toBe(true);
	});
});

describe('trialDraftMoved', () => {
	it('is false before the first send', () => {
		expect(trialDraftMoved(null, { role: 'x', instructions: '' })).toBe(false);
	});

	it('compares the role and instructions as the core stores them', () => {
		const last = { role: 'Reviews code', instructions: 'Be brief.' };
		expect(trialDraftMoved(last, { role: 'Reviews code ', instructions: 'Be brief.\n' })).toBe(false);
		expect(trialDraftMoved(last, { role: 'Edits writing', instructions: 'Be brief.' })).toBe(true);
		expect(trialDraftMoved(last, { role: 'Reviews code', instructions: '' })).toBe(true);
	});
});

describe('freshSeeds', () => {
	it('makes distinct seeds that avoid the given ones', () => {
		const values = [0.1, 0.1, 0.2, 0.3];
		let i = 0;
		const random = () => values[i++ % values.length];
		const avoid = freshSeeds(1, [], () => 0.1);
		const seeds = freshSeeds(2, avoid, random);
		expect(seeds).toHaveLength(2);
		expect(new Set([...seeds, ...avoid]).size).toBe(3);
		for (const seed of seeds) expect(seed).toMatch(/^[0-9a-z]{8}$/);
	});
});

describe('freshLook', () => {
	const pairs = COLOURS.flatMap((colour) => TOPS.map((top) => ({ colour, top })));

	it('gives a first bot a colour and a top that follow its name', () => {
		const look = freshLook([], 'Fern');
		expect(COLOURS).toContain(look.colour);
		expect(TOPS).toContain(look.top);
		expect(freshLook([], ' fern ')).toEqual(look);
		const names = ['Fern', 'Reed', 'Sedge', 'Juniper', 'Alder', 'Clover', 'Wren', 'Bramble'];
		expect(new Set(names.map((name) => JSON.stringify(freshLook([], name)))).size).toBeGreaterThan(4);
	});

	it('takes the colour nobody has', () => {
		const looks = COLOURS.filter((colour) => colour !== 'plum').map((colour) => formatLook(colour, 'leaf', 'x'));
		for (const name of ['Fern', 'Reed', 'Sedge']) expect(freshLook(looks, name).colour).toBe('plum');
	});

	it('then takes a top nobody has', () => {
		const looks = TOPS.filter((top) => top !== 'cap').map((top, i) => formatLook(COLOURS[i], top, 'x'));
		for (const name of ['Fern', 'Reed', 'Sedge']) expect(freshLook(looks, name)).toEqual({ colour: 'bluebell', top: 'cap' });
	});

	it('puts the colour before the top', () => {
		// Pine is the only unused colour and leaf the only unused top among the less used colours.
		const looks = [...COLOURS.filter((colour) => colour !== 'pine').map((colour) => formatLook(colour, 'none', 'x')), '~moss~leaf~y'];
		expect(freshLook(looks, 'Fern').colour).toBe('pine');
		expect(freshLook(looks, 'Fern').top).not.toBe('none');
		expect(freshLook(looks, 'Fern').top).not.toBe('leaf');
	});

	it('avoids a pair that is worn when every colour and top is in use', () => {
		const looks = COLOURS.map((colour, i) => formatLook(colour, TOPS[i], 'x'));
		for (const name of ['Fern', 'Reed', 'Sedge', 'Juniper', 'Alder', 'Clover']) {
			const { colour, top } = freshLook(looks, name);
			expect(looks).not.toContain(formatLook(colour, top, 'x'));
		}
	});

	it('wears every pair once before any pair twice', () => {
		const looks: string[] = [];
		for (let i = 0; i < pairs.length; i++) {
			const { colour, top } = freshLook(looks, `Bot ${i}`);
			looks.push(formatLook(colour, top, `Bot ${i}`));
		}
		expect(new Set(looks.map((look) => `${parseLook(look).colour} ${parseLook(look).top}`)).size).toBe(pairs.length);
		for (const colour of COLOURS) expect(looks.filter((look) => parseLook(look).colour === colour)).toHaveLength(TOPS.length);
	});

	it('keeps eight new bots in eight colours and eight tops', () => {
		const looks: string[] = [];
		for (const name of ['Fern', 'Reed', 'Sedge', 'Juniper', 'Alder', 'Clover', 'Wren', 'Bramble']) {
			const { colour, top } = freshLook(looks, name);
			looks.push(formatLook(colour, top, name));
		}
		expect(new Set(looks.map((look) => parseLook(look).colour)).size).toBe(8);
		expect(new Set(looks.map((look) => parseLook(look).top)).size).toBe(8);
	});

	it('counts a plain seed as moss with the top the seed picks', () => {
		const plain = ['Reed', 'Fern', 'Heath'];
		const worn = plain.map((seed) => parseLook(seed).top);
		const look = freshLook(plain, 'Sedge');
		expect(look.colour).not.toBe('moss');
		expect(worn).not.toContain(look.top);
	});

	it('gives the same answer for the same bots and name, whatever their order', () => {
		const looks = ['~pine~leaf~a', '~plum~cap~b', 'Reed', '~pine~bud~c'];
		expect(freshLook(looks, 'Wren')).toEqual(freshLook([...looks].reverse(), 'Wren'));
	});

	it('ignores looks it cannot read', () => {
		expect(() => freshLook(['~~~', '~teal~hat~', '', undefined as unknown as string], 'Fern')).not.toThrow();
	});
});

describe('sentNote', () => {
	it('says where the text goes', () => {
		expect(sentNote('open_ai', 'Reed', 'x', false)).toBe('This goes first in every request, before the conversation.');
		expect(sentNote('hermes', 'Reed', 'x', false)).toBe('Hermes adds this to its own instructions on every run.');
	});

	it("mentions a schedule's line while the backend's note is sent", () => {
		expect(sentNote('open_ai', 'Reed', 'x', true)).toBe(
			"This goes first in every request, before the conversation. A schedule's run adds a line naming the schedule."
		);
		expect(sentNote('hermes', 'Reed', 'x', true)).toBe(
			"Hermes adds this to its own instructions on every run. A schedule's run adds a line naming the schedule."
		);
	});

	it('says what runs when nothing is sent', () => {
		expect(sentNote('open_ai', '', null, false)).toBe(
			'Nothing yet. The bot runs as the plain model until it has a role or instructions.'
		);
		expect(sentNote('hermes', 'Reed', null, false)).toBe(
			"Nothing yet. Reed runs as Hermes's own agent until it has a role or instructions."
		);
	});
});

describe('EXAMPLES', () => {
	it('fit the limits', () => {
		expect(EXAMPLES.map((e) => e.label)).toEqual(['Code reviewer', 'Pair programmer', 'Writing editor', 'Home planner']);
		for (const e of EXAMPLES) {
			expect(e.role.length).toBeLessThanOrEqual(80);
			expect(e.role).toBe(tidyRole(e.role));
			expect(e.instructions).toBe(e.instructions.trim());
		}
	});
});
