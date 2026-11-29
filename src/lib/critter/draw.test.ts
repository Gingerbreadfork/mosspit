import { describe, expect, it } from 'vitest';
import { drawCritter, type Accessory, type Mood } from './draw';

// The moods the pinned digests were taken over. A mood added later is checked on its own below.
const MOODS: Mood[] = ['idle', 'thinking', 'working', 'needs', 'done', 'happy', 'error', 'unsure'];
const RADII = [6, 9, 13, 14, 18, 26, 72];
const ACCESSORIES: Accessory[] = ['sprout', 'curl', 'bud', 'none', 'leaf', 'twin'];

async function digest(text: string): Promise<string> {
	const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
	return [...new Uint8Array(bytes)]
		.map((b) => b.toString(16).padStart(2, '0'))
		.join('')
		.slice(0, 32);
}

/** Every mood at every radius for one seed, as one text. */
function everyDrawing(seed: string): string {
	let all = '';
	for (const r of RADII) for (const mood of MOODS) all += drawCritter(seed, r, mood) + '\n';
	return all;
}

// A plain seed must keep drawing the same ball. Each digest covers every mood at every radius.
const PINNED: Record<string, string> = {
	mossball: '16ba6443e4a2f8b7dd647aaab93c9c5b',
	Reed: '171cf1b7fab3137967fedd94b40ec1ed',
	Fern: 'a0ddad94370cb0964e5a041cdf43b6d4',
	Heath: '132f2933a60c3336ee39598ecf1e2cf9',
	Sedge: '0a9aefa3ce988ac39e6b1d1f45f3115a',
	Alder: '53ddb16d803ddc776faf3e203594fb70',
	Clover: '1f98b7ddd24ddfb122f35bbfdb153d09',
	Wren: 'f17316621a5a4c7e441f93a951f9a3ba',
	'Fern 2': 'b37da10fbe04155299f037af4bf63aca',
	' ': '3d37f5d1af390b3991faf2f9aae7adc3',
	'': 'eb08bbfe29750b82b0454328b05315d0',
	'0a1b2c3d': '5974be215b739ce0e845e93c127fbafd',
	zz9k0q1x: '6d97c3aaf895f9679b4994b5f46f5f6c',
	'moss-7': 'b1e41035c1fb0831d8324ae4f66497fd',
	'Ünïcode 苔': '7aaac906fe79a27260bdbce555293b16',
	'~pine': '071acd021e358e081465af6b7bc25484',
	'pine/leaf/Reed': 'edb1c405a05b2a506b8bd01ef8f7f7e3'
};

describe('drawCritter with a plain seed', () => {
	for (const [seed, pinned] of Object.entries(PINNED)) {
		it(`draws "${seed}" as it always has`, async () => {
			expect(await digest(everyDrawing(seed))).toBe(pinned);
		});
	}

	it('draws the app icon ball as it always has', async () => {
		let all = '';
		for (const r of [16, 20, 32, 72]) all += drawCritter('mossball', r, 'happy', { accessory: 'sprout' }) + '\n';
		expect(await digest(all)).toBe('501e85b34da4d1157a3aed41fdd36e54');
	});

	it('keeps the accessory and ring options', async () => {
		let all = '';
		for (const accessory of ACCESSORIES) all += drawCritter('Reed', 18, 'needs', { accessory, ring: '#9a6a1a' }) + '\n';
		expect(await digest(all)).toBe('f033934890310d61f170c6f76f2138d8');
	});
});

describe('the grinding face', () => {
	it('draws at every radius, with brows, and differs from the working face', () => {
		for (const r of RADII) {
			const grinding = drawCritter('Reed', r, 'grinding');
			expect(grinding).toContain('<g transform="rotate(-6)');
			expect(grinding).not.toBe(drawCritter('Reed', r, 'working'));
		}
	});

	it('names its eyes, top, body and face only when asked', () => {
		const named = drawCritter('~pine~twin~Sedge', 18, 'grinding', { parts: true });
		for (const part of ['mb-eye', 'mb-gaze', 'mb-top', 'mb-body', 'mb-face']) expect(named).toContain(`class="${part}"`);
		expect(drawCritter('~pine~twin~Sedge', 18, 'grinding')).not.toContain('class=');
	});

	it('names the waiting ring and the smiling eyes only when asked', () => {
		expect(drawCritter('Reed', 18, 'needs', { parts: true })).toContain('class="mb-ring"');
		expect(drawCritter('Reed', 18, 'needs')).not.toContain('class=');
		expect(drawCritter('Reed', 18, 'done', { parts: true })).toContain('class="mb-eye"');
		expect(drawCritter('Reed', 18, 'idle', { parts: true })).not.toContain('class="mb-eye"');
	});

	it('keeps the face tilted on a group of its own when its parts are named', () => {
		expect(drawCritter('Reed', 18, 'working', { parts: true })).toContain('<g class="mb-face"><g transform="rotate(-10)"');
	});
});

describe('the pleased face', () => {
	it('draws at every radius and differs from the happy face it borrows from', () => {
		for (const r of RADII) {
			const pleased = drawCritter('Reed', r, 'pleased');
			expect(pleased).toContain('<g transform="rotate(0)');
			expect(pleased).not.toBe(drawCritter('Reed', r, 'happy'));
		}
	});

	it('sparkles from the size where there is room', () => {
		expect(drawCritter('Reed', 18, 'pleased')).toContain('#F2C864');
		expect(drawCritter('Reed', 6, 'pleased')).not.toContain('#F2C864');
	});
});

