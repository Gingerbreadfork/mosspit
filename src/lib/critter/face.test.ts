import { describe, expect, it } from 'vitest';
import type { Mood } from './draw';
import type { BotView } from '../core/index';
import { facesFor, facesKey, standaloneFace } from './face';

const LOOKS = ['Reed', 'Fern', '~pine~leaf~Reed', '~heather~cap~Heath', '~bluebell~grass~Clover', ''];
const MOODS: Mood[] = ['needs', 'happy', 'error'];

interface Element {
	name: string;
	attrs: Record<string, string>;
}

/** Checks the text is well-formed XML and returns its elements in document order. */
function parseXml(text: string): Element[] {
	const elements: Element[] = [];
	const open: string[] = [];
	const tag = /<(\/?)([A-Za-z][\w:-]*)((?:\s+[\w:-]+="[^"<]*")*)\s*(\/?)>/y;
	let at = 0;
	while (at < text.length) {
		const next = text.indexOf('<', at);
		if (next === -1) {
			if (text.slice(at).trim()) throw new Error('text after the root element');
			break;
		}
		if (/[<>&]/.test(text.slice(at, next).replace(/&(amp|lt|gt|quot|apos);/g, ''))) {
			throw new Error(`stray markup at ${at}`);
		}
		tag.lastIndex = next;
		const m = tag.exec(text);
		if (!m) throw new Error(`not a tag at ${next}: ${text.slice(next, next + 40)}`);
		const [, closing, name, rawAttrs, selfClosing] = m;
		if (closing) {
			if (open.pop() !== name) throw new Error(`</${name}> closes the wrong element`);
		} else {
			const attrs: Record<string, string> = {};
			for (const [, key, value] of rawAttrs.matchAll(/([\w:-]+)="([^"]*)"/g)) {
				if (key in attrs) throw new Error(`${name} repeats ${key}`);
				attrs[key] = value;
			}
			if (elements.length > 0 && open.length === 0) throw new Error('more than one root element');
			elements.push({ name, attrs });
			if (!selfClosing) open.push(name);
		}
		at = tag.lastIndex;
	}
	if (open.length > 0) throw new Error(`unclosed ${open.join(', ')}`);
	return elements;
}

describe('standaloneFace', () => {
	for (const look of LOOKS) {
		for (const mood of MOODS) {
			it(`draws "${look}" ${mood} as a file that stands alone`, () => {
				const svg = standaloneFace(look, mood);
				expect(svg).not.toContain('var(');
				expect(svg).not.toContain('currentColor');

				const elements = parseXml(svg);
				const [root] = elements;
				expect(root.name).toBe('svg');
				expect(root.attrs.xmlns).toBe('http://www.w3.org/2000/svg');
				expect(root.attrs.viewBox).toMatch(/^-?\d+ -?\d+ \d+ \d+$/);

				for (const el of elements) {
					for (const key of ['fill', 'stroke', 'stop-color']) {
						const colour = el.attrs[key];
						if (colour !== undefined) expect(colour).toMatch(/^(#[0-9A-Fa-f]{3,6}|none|url\(#face\))$/);
					}
				}
				// Nothing paints the background.
				expect(elements.some((el) => el.name === 'rect')).toBe(false);
				// The gradient the ball uses is defined in the same file.
				expect(elements.some((el) => el.name === 'radialGradient' && el.attrs.id === 'face')).toBe(true);
			});
		}
	}

	it('leaves out the ring around a bot that needs you', () => {
		const ringRadius = (32 * 1.14).toFixed(2);
		const rings = parseXml(standaloneFace('Reed', 'needs')).filter(
			(el) => el.name === 'circle' && el.attrs.r === ringRadius && !el.attrs.cx
		);
		expect(rings.length).toBe(1);
		expect(rings[0].attrs.stroke).toBe('none');
	});

	it('draws a different face for each mood', () => {
		const faces = new Set(MOODS.map((mood) => standaloneFace('Reed', mood)));
		expect(faces.size).toBe(MOODS.length);
	});

	it('rejects broken markup', () => {
		expect(() => parseXml('<svg><g></svg>')).toThrow();
		expect(() => parseXml('<svg a="1" a="2"/>')).toThrow();
		expect(() => parseXml('<svg/><svg/>')).toThrow();
	});
});

describe('facesFor', () => {
	const bot = (id: string, look: string) => ({ id, look }) as BotView;

	it('draws the three faces of each bot from its look', () => {
		const [faces] = facesFor([bot('bot-1', '~pine~leaf~Reed')]);
		expect(faces.bot).toBe('bot-1');
		expect(faces.needs).toBe(standaloneFace('~pine~leaf~Reed', 'needs'));
		expect(faces.happy).toBe(standaloneFace('~pine~leaf~Reed', 'happy'));
		expect(faces.error).toBe(standaloneFace('~pine~leaf~Reed', 'error'));
	});

	it('changes its key only when a bot or a look changes', () => {
		const before = facesKey([bot('a', 'Reed'), bot('b', 'Fern')]);
		expect(facesKey([bot('a', 'Reed'), bot('b', 'Fern')])).toBe(before);
		expect(facesKey([bot('a', 'Reed')])).not.toBe(before);
		expect(facesKey([bot('a', 'Reed'), bot('b', '~moss~cap~Fern')])).not.toBe(before);
		// Ids and looks that run together still give different keys.
		expect(facesKey([bot('a', 'bc')])).not.toBe(facesKey([bot('ab', 'c')]));
	});
});
