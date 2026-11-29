import { describe, expect, it } from 'vitest';
import { drawCritter, type Mood } from './draw';
import { COLOUR_NAMES, COLOURS, formatLook, parseLook, TOP_NAMES, TOPS } from './look';

const MOODS: Mood[] = ['idle', 'thinking', 'working', 'grinding', 'pleased', 'needs', 'done', 'happy', 'error', 'unsure'];

describe('parseLook', () => {
	it('reads a look with parts', () => {
		expect(parseLook('~pine~leaf~Reed')).toEqual({ seed: 'Reed', colour: 'pine', top: 'leaf', plain: false });
	});

	it('keeps everything after the third mark as the seed', () => {
		expect(parseLook('~plum~cap~Fern 2 ~ the ~second~').seed).toBe('Fern 2 ~ the ~second~');
		expect(parseLook('~plum~cap~').seed).toBe('');
	});

	it('reads back what formatLook writes, for every colour and top', () => {
		for (const colour of COLOURS) {
			for (const top of TOPS) {
				expect(parseLook(formatLook(colour, top, 'a b~c'))).toEqual({ seed: 'a b~c', colour, top, plain: false });
			}
		}
	});

	it('treats anything else as a plain seed in moss with the top the seed picks', () => {
		for (const seed of ['Reed', '', ' ', '0a1b2c3d', '~pine', '~pine~leaf', 'pine~leaf~Reed', 'pine/leaf/Reed']) {
			const look = parseLook(seed);
			expect(look).toMatchObject({ seed, colour: 'moss', plain: true });
			expect(TOPS).toContain(look.top);
		}
	});

	it('gives a plain seed and its moss look the same top', () => {
		const top = parseLook('Reed').top;
		expect(parseLook(`~moss~${top}~Reed`)).toMatchObject({ colour: 'moss', top, seed: 'Reed' });
		expect(parseLook('~moss~~Reed').top).toBe(top);
	});

	it('falls back to moss for an unknown colour and to the seed for an unknown top', () => {
		expect(parseLook('~teal~leaf~Reed')).toEqual({ seed: 'Reed', colour: 'moss', top: 'leaf', plain: false });
		expect(parseLook('~pine~hat~Reed')).toEqual({ seed: 'Reed', colour: 'pine', top: parseLook('Reed').top, plain: false });
		expect(parseLook('~Pine~LEAF~Reed')).toMatchObject({ colour: 'moss', plain: false });
		expect(parseLook('~~~')).toMatchObject({ seed: '', colour: 'moss', plain: false });
	});

	it('never throws on a damaged value', () => {
		for (const value of [undefined, null, 7, {}, ['~pine~leaf~Reed']]) {
			const look = parseLook(value as unknown as string);
			expect(look).toMatchObject({ seed: '', colour: 'moss', plain: true });
		}
	});
});

describe('drawCritter with a look', () => {
	it('draws every colour with every top in every mood', () => {
		for (const colour of COLOURS) {
			for (const top of TOPS) {
				for (const mood of MOODS) {
					for (const r of [9, 18, 26]) {
						const svg = drawCritter(formatLook(colour, top, 'Reed'), r, mood);
						expect(svg).toMatch(/^(<defs>|<g )/);
						expect(svg).not.toMatch(/NaN|undefined|Infinity/);
					}
				}
			}
		}
	});

	it('gives every colour its own tones and every top its own shape', () => {
		const byColour = new Set(COLOURS.map((colour) => drawCritter(formatLook(colour, 'none', 'Reed'), 18, 'happy')));
		const byTop = new Set(TOPS.map((top) => drawCritter(formatLook('pine', top, 'Reed'), 18, 'happy')));
		expect(byColour.size).toBe(COLOURS.length);
		expect(byTop.size).toBe(TOPS.length);
	});

	it('draws a valid ball for unknown or damaged values', () => {
		for (const look of ['~teal~hat~Reed', '~~~', '~pine~~', '~<svg>~"~<script>']) {
			const svg = drawCritter(look, 18, 'needs');
			expect(svg).toContain('<circle');
			expect(svg).not.toMatch(/NaN|undefined|script|"~/);
		}
		expect(() => drawCritter(undefined as unknown as string, 18, 'idle')).not.toThrow();
	});

	it('keeps the moss green a seed picks when the look names moss', () => {
		const stops = (svg: string) => [...svg.matchAll(/stop-color="(#[0-9A-F]{6})"/g)].map((m) => m[1]);
		for (const seed of ['Reed', 'Fern', 'mossball', '0a1b2c3d']) {
			expect(stops(drawCritter(formatLook('moss', 'none', seed), 18, 'happy'))).toEqual(stops(drawCritter(seed, 18, 'happy')));
		}
	});

	it('changes with the seed alone', () => {
		expect(drawCritter('~sage~none~Reed', 26, 'happy')).not.toBe(drawCritter('~sage~none~Fern', 26, 'happy'));
	});

	it('ignores the accessory option', () => {
		expect(drawCritter('~pine~leaf~Reed', 18, 'happy', { accessory: 'bud' })).toBe(drawCritter('~pine~leaf~Reed', 18, 'happy'));
	});
});

describe('the names of the parts', () => {
	it('are single plain words, one for each colour and top', () => {
		for (const colour of COLOURS) expect(COLOUR_NAMES[colour]).toMatch(/^[A-Z][a-z]+$/);
		for (const top of TOPS) expect(TOP_NAMES[top]).toMatch(/^[A-Z][a-z]+$/);
		expect(new Set(Object.values(COLOUR_NAMES)).size).toBe(COLOURS.length);
		expect(new Set(Object.values(TOP_NAMES)).size).toBe(TOPS.length);
	});
});
