// Draws a bot's moss ball as SVG markup centred on the origin. The same look always grows the
// same ball, so the output can be cached per look, mood and radius. A look is a plain seed or
// "~colour~top~seed", where an unknown colour is moss and an unknown top is the seed's pick.

// This file imports nothing, so the icon script can load it without a bundler.

export type Mood = 'idle' | 'thinking' | 'working' | 'grinding' | 'pleased' | 'needs' | 'done' | 'happy' | 'error' | 'unsure';
export type Accessory = 'sprout' | 'curl' | 'bud' | 'none' | 'leaf' | 'twin';
export type Colour = 'moss' | 'willow' | 'sage' | 'pine' | 'birch' | 'heather' | 'plum' | 'bluebell';
export type Top = Accessory | 'grass' | 'cap';

/** Light, mid and deep tones of one body colour. */
type Tones = [string, string, string];

/** The moss greens. The seed picks one. */
const SHADES: Tones[] = [
	['#A3CC6E', '#6E9E45', '#3D6B30'],
	['#93C26A', '#5E9240', '#2F5E2C'],
	['#A8CF7F', '#77A653', '#45753A'],
	['#8CBF77', '#578C4E', '#2C5A36'],
	['#B1D27A', '#7CA84B', '#4A7332']
];
const TONES: Record<Exclude<Colour, 'moss'>, Tones> = {
	willow: ['#D6E39B', '#B7CC71', '#688E3B'],
	sage: ['#C8D9BB', '#A2B894', '#5E7B5A'],
	pine: ['#72A288', '#568871', '#214F42'],
	birch: ['#EDE8D3', '#DFD6BA', '#9D8D6C'],
	heather: ['#DBB2D4', '#B784B2', '#7C4F7D'],
	plum: ['#B09BD8', '#876FB8', '#50417B'],
	bluebell: ['#CCD2F2', '#A8B1E1', '#6A75B2']
};
/** Which tone shows best on both a dark and a light surface, for stalks and the unsure outline. */
const STALK: Record<Colour, 'mid' | 'deep'> = {
	moss: 'mid',
	willow: 'deep',
	sage: 'deep',
	pine: 'mid',
	birch: 'deep',
	heather: 'mid',
	plum: 'mid',
	bluebell: 'deep'
};
const ACCESSORIES: Accessory[] = ['sprout', 'curl', 'bud', 'none', 'leaf', 'twin'];

/** Every body colour, in the order a chooser shows them. */
export const COLOURS: readonly Colour[] = ['moss', 'willow', 'sage', 'pine', 'birch', 'heather', 'plum', 'bluebell'];
/** Every top, in the order a chooser shows them. */
export const TOPS: readonly Top[] = ['none', 'sprout', 'twin', 'leaf', 'grass', 'curl', 'bud', 'cap'];

const INK = '#1A2620';
const RING = '#C98B2B';
const BUBBLE_FILL = '#EAF7F7';
const BUBBLE_LINE = '#7FB9BD';
const FONT = "'Atkinson Hyperlegible Next', sans-serif";
/** Placeholder for the gradient id; each rendered copy swaps in its own so ids stay unique. */
export const GRADIENT_ID = '__mb_gradient__';

type Attrs = Record<string, string | number>;

function seeded(str: string): () => number {
	let h = 2166136261;
	for (const c of str) {
		h ^= c.charCodeAt(0);
		h = Math.imul(h, 16777619);
	}
	return () => {
		h ^= h << 13;
		h ^= h >>> 17;
		h ^= h << 5;
		return ((h >>> 0) % 100000) / 100000;
	};
}

const num = (v: number) => (Number.isInteger(v) ? String(v) : v.toFixed(2));

function el(tag: string, attrs: Attrs, text?: string): string {
	let out = `<${tag}`;
	for (const [k, v] of Object.entries(attrs)) out += ` ${k}="${typeof v === 'number' ? num(v) : v}"`;
	return text === undefined ? `${out}/>` : `${out}>${text}</${tag}>`;
}

/** The parts of a look. */
export interface Look {
	seed: string;
	colour: Colour;
	top: Top;
	/** True for a plain seed, whose drawing must never change. */
	plain: boolean;
}

const PARTS = /^~([^~]*)~([^~]*)~([\s\S]*)$/;

/** Reads a look. Anything not written with parts is a plain seed, so no value throws. */
export function parseLook(look: string): Look {
	const text = typeof look === 'string' ? look : '';
	const parts = PARTS.exec(text);
	const seed = parts ? parts[3] : text;
	const rnd = seeded(seed);
	rnd();
	const grown = ACCESSORIES[Math.floor(rnd() * ACCESSORIES.length)];
	if (!parts) return { seed, colour: 'moss', top: grown, plain: true };
	return {
		seed,
		colour: COLOURS.find((c) => c === parts[1]) ?? 'moss',
		top: TOPS.find((t) => t === parts[2]) ?? grown,
		plain: false
	};
}

/** Writes a look with parts. */
export function formatLook(colour: Colour, top: Top, seed: string): string {
	return `~${colour}~${top}~${seed}`;
}

export interface CritterOptions {
	/** Replaces the accessory a plain seed picks. A look with parts ignores it. */
	accessory?: Accessory;
	/** Colour of the ring around a bot that needs you; darker on light surfaces. */
	ring?: string;
	/**
	 * Names the eyes, the top, the body, the face and the ring with classes, so each can be moved
	 * on its own. Each eye also sits in an `mb-gaze` group that moves where it looks.
	 */
	parts?: boolean;
}

/** One drawn element of the face or of what floats over it, marked when it belongs to a piece of its own. */
interface Bit {
	svg: string;
	eye?: boolean;
	ring?: boolean;
}

/** A ball's drawing before it is put together, as one drawing or as pieces. */
interface Grown {
	gradient: string;
	tilt: number;
	sx: number;
	sy: number;
	unsure: boolean;
	body: string[];
	top: string[];
	face: Bit[];
	over: Bit[];
	/** Where each eye's middle is, before the face is tilted. */
	eyes: [number, number][];
}

export function drawCritter(name: string, r: number, mood: Mood, opts: CritterOptions = {}): string {
	const g = grow(name, r, mood, opts);
	const named = (name: string) => (opts.parts ? ` class="${name}"` : '');
	const eye = (svg: string) => (opts.parts ? `<g class="mb-gaze"><g class="mb-eye">${svg}</g></g>` : svg);
	const body = g.top.length > 0 && opts.parts ? [...g.body, '<g class="mb-top">', ...g.top, '</g>'] : [...g.body, ...g.top];
	const faced = `<g transform="rotate(${g.tilt})" opacity="${g.unsure ? 0.7 : 1}">${g.face.map((b) => (b.eye ? eye(b.svg) : b.svg)).join('')}</g>`;
	return (
		g.gradient +
		`<g${named('mb-body')} transform="rotate(${g.tilt}) scale(${g.sx} ${g.sy})">${body.join('')}</g>` +
		// The face's class sits on a group of its own, so moving it never replaces the tilt.
		(opts.parts ? `<g class="mb-face">${faced}</g>` : faced) +
		g.over.map((b) => b.svg).join('')
	);
}

/** A ball drawn as the pieces that move on their own, each to be shown as an SVG of its own. */
export interface Layers {
	/** Everything that never moves by itself. */
	body: string;
	eyes: string | null;
	top: string | null;
	/** The ring a waiting bot wears. */
	ring: string | null;
	/** The middle of the eyes and the tilt of the line through them, for blinking about it. */
	eyeLine: { x: number; y: number; tilt: number } | null;
	/** Where the top grows from, for swaying about it. */
	topRoot: { x: number; y: number } | null;
}

/**
 * Draws a ball as stacked pieces. Laid over one another in the order body, eyes, top, ring,
 * they hold the same elements as the single drawing.
 */
export function drawLayers(name: string, r: number, mood: Mood, opts: Omit<CritterOptions, 'parts'> = {}): Layers {
	const g = grow(name, r, mood, opts);
	const turned = `transform="rotate(${g.tilt})" opacity="${g.unsure ? 0.7 : 1}"`;
	const shaped = `transform="rotate(${g.tilt}) scale(${g.sx} ${g.sy})"`;
	const eyes = g.face.filter((b) => b.eye);
	const ring = g.over.find((b) => b.ring);
	const a = (g.tilt * Math.PI) / 180;
	const turn = (x: number, y: number) => ({ x: x * Math.cos(a) - y * Math.sin(a), y: x * Math.sin(a) + y * Math.cos(a) });
	const mid = g.eyes.length > 0 ? g.eyes.reduce(([sx, sy], [x, y]) => [sx + x / g.eyes.length, sy + y / g.eyes.length], [0, 0]) : null;
	return {
		body:
			g.gradient +
			`<g ${shaped}>${g.body.join('')}</g>` +
			`<g ${turned}>${g.face
				.filter((b) => !b.eye)
				.map((b) => b.svg)
				.join('')}</g>` +
			g.over
				.filter((b) => !b.ring)
				.map((b) => b.svg)
				.join(''),
		eyes: eyes.length > 0 ? `<g ${turned}>${eyes.map((b) => b.svg).join('')}</g>` : null,
		top: g.top.length > 0 ? `<g ${shaped}>${g.top.join('')}</g>` : null,
		ring: ring ? ring.svg : null,
		eyeLine: mid ? { ...turn(mid[0], mid[1]), tilt: g.tilt } : null,
		topRoot: g.top.length > 0 ? turn(0, -r * 0.95 * g.sy) : null
	};
}

function grow(name: string, r: number, mood: Mood, opts: CritterOptions): Grown {
	const look = parseLook(name);
	const rnd = seeded(look.seed);
	const shade = SHADES[Math.floor(rnd() * SHADES.length)];
	const tones = look.colour === 'moss' ? shade : TONES[look.colour];
	const [light, mid, deep] = tones;
	// The tone for lines that must show on a dark and on a light surface.
	const stalk = look.plain || STALK[look.colour] === 'mid' ? mid : deep;
	const asked = look.plain ? opts.accessory : undefined;
	const accessory = asked ?? ACCESSORIES[Math.floor(rnd() * ACCESSORIES.length)];
	const eyeStyle = rnd();
	// A look with parts also grows its own coat and sets its top its own way.
	const trait = look.plain ? null : seeded(`~${look.seed}`);
	const coat = trait ? 0.7 + trait() * 0.5 : 1;
	const swirl = trait ? (trait() - 0.5) * 1.2 : 0;
	const id = GRADIENT_ID;
	// Below r 14 the face is simplified so the mood still reads at list size.
	const small = r < 14;
	const unsure = mood === 'unsure';

	const body: string[] = [];
	const top: string[] = [];
	const face: Bit[] = [];
	const over: Bit[] = [];
	const eyes: [number, number][] = [];
	const put = (list: Bit[], svg: string) => list.push({ svg });

	// A grinding bot braces: a little wider and lower, leaning into the work.
	const sy = mood === 'idle' ? 0.93 : mood === 'grinding' ? 0.97 : mood === 'needs' || mood === 'done' || mood === 'pleased' ? 1.03 : 1;
	const sx = mood === 'idle' ? 1.06 : mood === 'grinding' ? 1.03 : 1;
	const tilt = mood === 'working' ? -10 : mood === 'grinding' ? -6 : mood === 'thinking' ? 6 : 0;

	if (unsure) {
		body.push(el('circle', { r, fill: '#E7EFEA', 'fill-opacity': 0.55, stroke: stalk, 'stroke-width': Math.max(1.5, r / 20), 'stroke-dasharray': `${num(r / 5)} ${num(r / 7)}` }));
	} else {
		body.push(el('circle', { r: r * 0.97, fill: `url(#${id})` }));
		const n = Math.round(r * 7 + 40);
		for (let i = 0; i < n; i++) {
			const a = (i / n) * Math.PI * 2 + rnd() * 0.08;
			const d0 = r * (0.84 + rnd() * 0.1);
			const len = r * (0.07 + rnd() * 0.09) * coat;
			const ang = a + (rnd() - 0.5) * 0.7 + swirl;
			const x = Math.cos(a) * d0;
			const y = Math.sin(a) * d0;
			const col = y < -r * 0.2 && x < r * 0.2 ? (rnd() < 0.6 ? light : mid) : rnd() < 0.55 ? mid : deep;
			body.push(el('line', { x1: x, y1: y, x2: x + Math.cos(ang) * len, y2: y + Math.sin(ang) * len, stroke: col, 'stroke-width': Math.max(0.8, r * 0.035), 'stroke-linecap': 'round' }));
		}
		// Inner texture stays faint and away from the face.
		const texture = small ? 0 : r * 2.2;
		for (let i = 0; i < texture; i++) {
			const a = rnd() * Math.PI * 2;
			const d = Math.sqrt(rnd()) * r * 0.78;
			const x = Math.cos(a) * d;
			const y = Math.sin(a) * d;
			if (Math.abs(y - r * 0.15) < r * 0.32 && Math.abs(x) < r * 0.6) continue;
			const ang = Math.atan2(y, x) + (rnd() - 0.5);
			const len = r * (0.05 + rnd() * 0.06);
			body.push(el('line', { x1: x, y1: y, x2: x + Math.cos(ang) * len, y2: y + Math.sin(ang) * len, stroke: rnd() < 0.5 ? light : deep, 'stroke-opacity': 0.45, 'stroke-width': Math.max(0.6, r * 0.025), 'stroke-linecap': 'round' }));
		}
		if (!small) {
			body.push(el('ellipse', { cx: -r * 0.36, cy: -r * 0.44, rx: r * 0.26, ry: r * 0.13, transform: `rotate(-32 ${num(-r * 0.36)} ${num(-r * 0.44)})`, fill: '#fff', 'fill-opacity': 0.28 }));
		}
		if (r >= 8) {
			top.push(...(trait ? topParts(look.top, r, tones, stalk, small, trait) : accessoryParts(accessory, r, light, mid, deep)));
		}
	}

	// The face sits low, which reads as young and friendly.
	const fy = r * 0.16;
	const ex = small ? r * 0.36 : r * (0.3 + eyeStyle * 0.06);
	const es = small ? r * 0.2 : r * (0.125 + eyeStyle * 0.025);
	const m = r * 0.1;
	const my = fy + r * 0.2;
	const arcWidth = small ? 1.5 : Math.max(1.2, r * 0.055);
	const mouthWidth = small ? 1.5 : Math.max(1.1, r * 0.045);
	const browWidth = small ? 1.3 : Math.max(1, r * 0.04);

	const blush = (o: number) => {
		for (const s of [-1, 1]) put(face, el('ellipse', { cx: s * (ex + r * 0.17), cy: fy + r * 0.17, rx: r * 0.13, ry: r * 0.075, fill: '#F3A28F', 'fill-opacity': o }));
	};
	const openEye = (cx: number, cy: number, k = 1, look: [number, number] = [0, 0]) => {
		let svg = el('ellipse', { cx, cy, rx: es * 0.9 * k, ry: es * 1.08 * k, fill: INK });
		svg += el('circle', { cx: cx - es * 0.3 + look[0], cy: cy - es * 0.4 + look[1], r: es * 0.36 * k, fill: '#fff' });
		if (k > 1) svg += el('circle', { cx: cx + es * 0.35, cy: cy + es * 0.35, r: es * 0.16 * k, fill: '#fff' });
		face.push({ svg, eye: true });
		eyes.push([cx, cy]);
	};
	const arcOf = (cx: number, cy: number, w: number, up: boolean) =>
		el('path', { d: `M${num(cx - w)} ${num(cy)} Q${num(cx)} ${num(cy + (up ? -w * 1.2 : w * 1.1))} ${num(cx + w)} ${num(cy)}`, fill: 'none', stroke: INK, 'stroke-width': arcWidth, 'stroke-linecap': 'round' });
	const arc = (cx: number, cy: number, w: number, up: boolean) => put(face, arcOf(cx, cy, w, up));
	// Smiling closed eyes still squeeze now and then and turn toward the pointer.
	const smilingEye = (cx: number, cy: number, w: number) => {
		face.push({ svg: arcOf(cx, cy, w, true), eye: true });
		// The arc's middle, which sits above the line it starts from.
		eyes.push([cx, cy - w * 0.3]);
	};
	const mouth = (d: string, fill = 'none') => {
		put(face, el('path', { d, fill, stroke: INK, 'stroke-width': mouthWidth, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }));
	};
	const bubbles = (list: [number, number, number][]) => {
		for (const [cx, cy, br] of list) put(over, el('circle', { cx, cy, r: Math.max(1.1, br), fill: BUBBLE_FILL, stroke: BUBBLE_LINE, 'stroke-width': Math.max(1, r * 0.03) }));
	};
	const glyph = (x: number, y: number, size: number, fill: string, text: string) => {
		put(over, el('text', { x, y, 'text-anchor': 'middle', 'font-family': FONT, 'font-weight': 700, 'font-size': size, fill }, text));
	};

	switch (mood) {
		case 'idle':
			arc(-ex, fy + r * 0.02, es, false);
			arc(ex, fy + r * 0.02, es, false);
			mouth(`M${num(-m * 0.7)} ${num(my)} Q0 ${num(my + m * 0.8)} ${num(m * 0.7)} ${num(my)}`);
			blush(0.45);
			if (r >= 30) {
				glyph(r * 0.8, -r * 0.75, r * 0.32, '#56665D', 'z');
				glyph(r * 1.02, -r * 1.02, r * 0.22, '#56665D', 'z');
			}
			break;
		case 'thinking':
			openEye(-ex, fy, 1, [es * 0.25, -es * 0.25]);
			openEye(ex, fy, 1, [es * 0.25, -es * 0.25]);
			put(face, el('ellipse', { cx: r * 0.05, cy: my + m * 0.3, rx: m * 0.45, ry: m * 0.55, fill: INK }));
			blush(0.4);
			bubbles([[r * 0.55, -r * 1.05, r * 0.11], [r * 0.78, -r * 1.35, r * 0.08], [r * 0.6, -r * 1.6, r * 0.055]]);
			break;
		case 'working':
			openEye(-ex, fy, 0.95, [-es * 0.3, es * 0.2]);
			openEye(ex, fy, 0.95, [-es * 0.3, es * 0.2]);
			mouth(`M${num(-m * 0.7)} ${num(my + m * 0.05)} Q0 ${num(my + m * 0.9)} ${num(m * 0.7)} ${num(my + m * 0.05)}`);
			put(face, el('ellipse', { cx: m * 0.2, cy: my + m * 0.55, rx: m * 0.28, ry: m * 0.22, fill: '#E58A86' }));
			blush(0.45);
			if (r >= 8) {
				for (const k of [0, 1]) put(over, el('path', { d: `M${num(-r * 1.18)} ${num(-r * 0.15 + k * r * 0.3)} q${num(-r * 0.12)} ${num(r * 0.1)} 0 ${num(r * 0.2)}`, fill: 'none', stroke: BUBBLE_LINE, 'stroke-width': Math.max(1.2, r * 0.04), 'stroke-linecap': 'round' }));
			}
			break;
		case 'grinding':
			// Something went wrong and it is pushing on: brows down, eyes narrowed, teeth set.
			openEye(-ex, fy + r * 0.02, 0.82, [-es * 0.2, es * 0.25]);
			openEye(ex, fy + r * 0.02, 0.82, [-es * 0.2, es * 0.25]);
			for (const s of [-1, 1]) {
				put(face, el('path', { d: `M${num(s * ex - es * 1.15)} ${num(fy - es * 0.9 + s * es * 0.5)} L${num(s * ex + es * 1.15)} ${num(fy - es * 0.9 - s * es * 0.5)}`, stroke: INK, 'stroke-width': browWidth * 1.25, 'stroke-linecap': 'round' }));
			}
			if (small) {
				mouth(`M${num(-m * 0.8)} ${num(my + m * 0.45)} L${num(m * 0.8)} ${num(my + m * 0.45)}`);
			} else {
				mouth(`M${num(-m * 0.95)} ${num(my + m * 0.05)} H${num(m * 0.95)} V${num(my + m * 0.85)} H${num(-m * 0.95)} Z`, '#fff');
				for (const x of [-m * 0.32, m * 0.32]) {
					put(face, el('path', { d: `M${num(x)} ${num(my + m * 0.05)} V${num(my + m * 0.85)}`, stroke: INK, 'stroke-width': mouthWidth * 0.7 }));
				}
			}
			blush(0.6);
			if (r >= 8) {
				put(over, el('path', { d: `M${num(r * 0.72)} ${num(-r * 0.42)} q${num(r * 0.12)} ${num(r * 0.2)} 0 ${num(r * 0.26)} q${num(-r * 0.12)} ${num(-r * 0.06)} 0 ${num(-r * 0.26)}z`, fill: '#BFE3F0', stroke: '#6FA9BF', 'stroke-width': Math.max(1, r * 0.025) }));
				for (const s of [-1, 1]) {
					for (const k of [0, 1]) put(over, el('path', { d: `M${num(s * r * 1.18)} ${num(r * 0.05 + k * r * 0.28)} q${num(s * r * 0.12)} ${num(r * 0.1)} 0 ${num(r * 0.2)}`, fill: 'none', stroke: BUBBLE_LINE, 'stroke-width': Math.max(1.2, r * 0.04), 'stroke-linecap': 'round' }));
				}
			}
			break;
		case 'pleased':
			// A step just worked: eyes shut in a smile, and a sparkle or two.
			arc(-ex, fy + es * 0.4, es, true);
			arc(ex, fy + es * 0.4, es, true);
			mouth(`M${num(-m * 0.85)} ${num(my - m * 0.15)} Q0 ${num(my + m * 1.15)} ${num(m * 0.85)} ${num(my - m * 0.15)} Z`, '#7A3B32');
			blush(0.6);
			if (r >= 8) {
				for (const [cx, cy, s] of [[r * 0.98, -r * 0.82, r * 0.2], [r * 1.24, -r * 0.42, r * 0.11], [-r * 1.08, -r * 0.6, r * 0.13]] as const) {
					put(over, el('path', { d: `M${num(cx)} ${num(cy - s)} Q${num(cx)} ${num(cy)} ${num(cx + s)} ${num(cy)} Q${num(cx)} ${num(cy)} ${num(cx)} ${num(cy + s)} Q${num(cx)} ${num(cy)} ${num(cx - s)} ${num(cy)} Q${num(cx)} ${num(cy)} ${num(cx)} ${num(cy - s)}Z`, fill: '#F2C864', stroke: '#C98B2B', 'stroke-width': Math.max(0.6, r * 0.018), 'stroke-linejoin': 'round' }));
				}
			}
			break;
		case 'needs':
			openEye(-ex, fy - r * 0.02, 1.22);
			openEye(ex, fy - r * 0.02, 1.22);
			mouth(`M${num(-m * 0.95)} ${num(my - m * 0.1)} Q0 ${num(my + m * 1.5)} ${num(m * 0.95)} ${num(my - m * 0.1)} Z`, '#7A3B32');
			blush(0.65);
			over.push({ ring: true, svg: el('circle', { ...(opts.parts ? { class: 'mb-ring' } : {}), r: r * 1.14, fill: 'none', stroke: opts.ring ?? RING, 'stroke-width': Math.max(2, r * 0.07) }) });
			if (r >= 24) {
				put(over, el('circle', { cx: r * 0.86, cy: -r * 0.9, r: r * 0.2, fill: '#F4E2BE', stroke: RING, 'stroke-width': Math.max(1.2, r * 0.035) }));
				glyph(r * 0.86, -r * 0.82, r * 0.26, '#5B3D0B', '!');
			}
			break;
		case 'done':
		case 'happy':
			smilingEye(-ex, fy + es * 0.4, es);
			smilingEye(ex, fy + es * 0.4, es);
			mouth(`M${num(-m * 0.9)} ${num(my - m * 0.2)} Q0 ${num(my + m * 1.3)} ${num(m * 0.9)} ${num(my - m * 0.2)} Z`, '#7A3B32');
			blush(mood === 'done' ? 0.7 : 0.55);
			if (mood === 'done' && r >= 8) {
				bubbles([[-r * 0.9, -r * 0.85, r * 0.09], [-r * 1.12, -r * 0.45, r * 0.06], [r * 0.95, -r * 0.8, r * 0.1], [r * 1.15, -r * 0.35, r * 0.06], [0, -r * 1.25, r * 0.07]]);
			}
			break;
		case 'error':
			openEye(-ex, fy + r * 0.02, 0.9, [0, es * 0.3]);
			openEye(ex, fy + r * 0.02, 0.9, [0, es * 0.3]);
			for (const s of [-1, 1]) {
				put(face, el('path', { d: `M${num(s * ex - es * 1.1)} ${num(fy - es * 1.1 - s * es * 0.45)} L${num(s * ex + es * 1.1)} ${num(fy - es * 1.1 + s * es * 0.45)}`, stroke: INK, 'stroke-width': browWidth, 'stroke-linecap': 'round' }));
			}
			mouth(`M${num(-m * 0.7)} ${num(my + m * 0.6)} Q0 ${num(my - m * 0.2)} ${num(m * 0.7)} ${num(my + m * 0.6)}`);
			blush(0.35);
			if (r >= 8) {
				put(over, el('path', { d: `M${num(r * 0.72)} ${num(-r * 0.42)} q${num(r * 0.12)} ${num(r * 0.2)} 0 ${num(r * 0.26)} q${num(-r * 0.12)} ${num(-r * 0.06)} 0 ${num(-r * 0.26)}z`, fill: '#BFE3F0', stroke: '#6FA9BF', 'stroke-width': Math.max(1, r * 0.025) }));
				put(over, el('path', { d: `M${num(r * 0.5)} ${num(-r * 0.92)} l${num(r * 0.3)} ${num(r * 0.06)} l${num(-r * 0.1)} ${num(r * 0.24)}z`, fill: '#A6452F' }));
			}
			break;
		case 'unsure':
			openEye(-ex, fy, 0.85);
			arc(ex, fy, es * 0.9, false);
			mouth(`M${num(-m * 0.6)} ${num(my + m * 0.3)} Q${num(-m * 0.2)} ${num(my)} 0 ${num(my + m * 0.3)} Q${num(m * 0.2)} ${num(my + m * 0.6)} ${num(m * 0.6)} ${num(my + m * 0.3)}`);
			if (r >= 24) glyph(r * 0.85, -r * 0.7, r * 0.42, '#56665D', '?');
			break;
	}

	const gradient = unsure
		? ''
		: `<defs><radialGradient id="${id}" cx="38%" cy="32%" r="75%">${el('stop', { offset: '0%', 'stop-color': light })}${el('stop', { offset: '55%', 'stop-color': mid })}${el('stop', { offset: '100%', 'stop-color': deep })}</radialGradient></defs>`;

	return { gradient, tilt, sx, sy, unsure, body, top, face, over, eyes };
}

function accessoryParts(kind: Accessory, r: number, light: string, mid: string, deep: string): string[] {
	const out: string[] = [];
	const top = -r * 0.95;
	const w = Math.max(1, r * 0.04);
	const stem = (x: number, h: number, bend: number) =>
		out.push(el('path', { d: `M${num(x)} ${num(top + r * 0.04)} q${num(bend)} ${num(-h * 0.5)} ${num(bend * 0.4)} ${num(-h)}`, fill: 'none', stroke: deep, 'stroke-width': w * 1.3, 'stroke-linecap': 'round' }));
	const leaf = (x: number, y: number, rot: number, s: number, fill = light) =>
		out.push(el('ellipse', { cx: x, cy: y, rx: r * 0.15 * s, ry: r * 0.075 * s, transform: `rotate(${rot} ${num(x)} ${num(y)})`, fill, stroke: deep, 'stroke-width': w * 0.6 }));

	switch (kind) {
		case 'sprout':
			stem(0, r * 0.3, r * 0.04);
			leaf(-r * 0.12, top - r * 0.28, -25, 1);
			leaf(r * 0.14, top - r * 0.3, 25, 1.05);
			break;
		case 'twin':
			stem(-r * 0.12, r * 0.26, -r * 0.05);
			stem(r * 0.12, r * 0.32, r * 0.06);
			leaf(-r * 0.26, top - r * 0.24, -30, 0.85);
			leaf(r * 0.28, top - r * 0.3, 30, 0.9, mid);
			break;
		case 'curl':
			out.push(el('path', { d: `M0 ${num(top + r * 0.03)} c${num(r * 0.02)} ${num(-r * 0.22)} ${num(r * 0.26)} ${num(-r * 0.26)} ${num(r * 0.24)} ${num(-r * 0.08)} c${num(-r * 0.02)} ${num(r * 0.1)} ${num(-r * 0.14)} ${num(r * 0.06)} ${num(-r * 0.1)} ${num(-r * 0.02)}`, fill: 'none', stroke: deep, 'stroke-width': w * 1.4, 'stroke-linecap': 'round' }));
			break;
		case 'bud':
			stem(r * 0.05, r * 0.28, r * 0.05);
			out.push(el('circle', { cx: r * 0.07, cy: top - r * 0.3, r: r * 0.1, fill: '#F2B7A8', stroke: '#B9705F', 'stroke-width': w * 0.7 }));
			out.push(el('circle', { cx: r * 0.07, cy: top - r * 0.3, r: r * 0.04, fill: '#F7D98E' }));
			break;
		case 'leaf':
			stem(-r * 0.04, r * 0.22, -r * 0.03);
			leaf(r * 0.06, top - r * 0.28, -55, 1.3, mid);
			break;
		case 'none':
			break;
	}
	return out;
}

/** The tops a look with parts can wear, drawn bolder than the accessories so they read at list size. */
function topParts(kind: Top, r: number, [light, mid, deep]: Tones, stalk: string, small: boolean, trait: () => number): string[] {
	const flip = trait() < 0.5 ? -1 : 1;
	const lean = (trait() - 0.5) * 12;
	const grown = 1.18 + trait() * 0.12;
	// A small ball wears its top larger so the shape still reads.
	const u = r * (small ? 1.4 : grown);
	if (kind === 'none') return [];

	const out: string[] = [];
	const base = -r * 0.95;
	const line = Math.max(1.6, u * 0.07);
	const edge = Math.max(0.7, u * 0.026);
	const X = (x: number) => x * u;
	const Y = (y: number) => base - y * u;
	const at = (x: number, y: number) => `${num(X(x))} ${num(Y(y))}`;
	const stem = (x: number, h: number, bend: number) =>
		out.push(el('path', { d: `M${at(x, -0.06)} Q${at(x + bend, h * 0.5)} ${at(x + bend * 0.4, h)}`, fill: 'none', stroke: stalk, 'stroke-width': line, 'stroke-linecap': 'round' }));
	const leaf = (x: number, y: number, rot: number, rx: number, fill = light) =>
		out.push(el('ellipse', { cx: X(x), cy: Y(y), rx: rx * u, ry: rx * u * 0.52, transform: `rotate(${rot} ${at(x, y)})`, fill, stroke: deep, 'stroke-width': edge }));
	const shape = (d: string, fill: string) => out.push(el('path', { d, fill, stroke: deep, 'stroke-width': edge, 'stroke-linejoin': 'round' }));

	// No top rises more than 0.56 u above the ball, so it stays clear of the row above in a list.
	switch (kind) {
		case 'sprout':
			stem(0, 0.3, 0.04);
			leaf(-0.17, 0.31, -22, 0.2);
			leaf(0.19, 0.34, 22, 0.21);
			break;
		case 'twin':
			stem(-0.13, 0.19, -0.08);
			stem(0.13, 0.24, 0.08);
			leaf(-0.25, 0.3, 55, 0.17);
			leaf(0.27, 0.36, -55, 0.18, mid);
			break;
		case 'leaf':
			stem(-0.06, 0.12, -0.02);
			shape(`M${at(-0.07, 0.08)} Q${at(-0.24, 0.4)} ${at(0.22, 0.56)} Q${at(0.31, 0.18)} ${at(-0.07, 0.08)}Z`, light);
			if (!small) out.push(el('path', { d: `M${at(-0.04, 0.13)} Q${at(0.02, 0.33)} ${at(0.15, 0.46)}`, fill: 'none', stroke: deep, 'stroke-width': edge, 'stroke-linecap': 'round' }));
			break;
		case 'grass':
			for (const [x, tx, ty, w, fill] of [[-0.1, -0.33, 0.3, 0.055, mid], [0.11, 0.27, 0.42, 0.055, mid], [0, 0.06, 0.56, 0.06, light]] as const) {
				shape(`M${at(x - w, -0.05)} Q${at(x - w, ty * 0.6)} ${at(tx, ty)} Q${at(x + w * 1.4, ty * 0.5)} ${at(x + w, -0.05)}Z`, fill);
			}
			break;
		case 'curl': {
			// A fiddlehead: the stalk rises and winds in on itself.
			const turns = small ? 1 : 1.35;
			let d = `M${at(-0.05, -0.06)} Q${at(-0.1, 0.2)} ${at(0.02, 0.41)}`;
			const steps = 14;
			for (let i = 1; i <= steps; i++) {
				const t = i / steps;
				const a = Math.PI * 0.75 - t * turns * Math.PI * 2;
				const rad = 0.19 * (1 - t * 0.72);
				d += ` L${at(0.155 + Math.cos(a) * rad, 0.275 + Math.sin(a) * rad)}`;
			}
			out.push(el('path', { d, fill: 'none', stroke: deep, 'stroke-width': Math.max(2.2, u * 0.1), 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }));
			out.push(el('path', { d, fill: 'none', stroke: light, 'stroke-width': Math.max(0.9, u * 0.045), 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }));
			break;
		}
		case 'bud':
			stem(0.03, 0.3, 0.05);
			out.push(el('circle', { cx: X(0.055), cy: Y(0.39), r: u * 0.15, fill: '#F2B7A8', stroke: '#B9705F', 'stroke-width': edge }));
			if (!small) out.push(el('circle', { cx: X(0.055), cy: Y(0.39), r: u * 0.06, fill: '#F7D98E' }));
			break;
		case 'cap':
			shape(`M${at(-0.065, -0.06)} L${at(-0.05, 0.24)} L${at(0.05, 0.24)} L${at(0.065, -0.06)}Z`, light);
			shape(`M${at(-0.3, 0.2)} Q${at(-0.29, 0.55)} ${at(0, 0.55)} Q${at(0.29, 0.55)} ${at(0.3, 0.2)} Q${at(0, 0.27)} ${at(-0.3, 0.2)}Z`, mid);
			if (!small) {
				out.push(el('circle', { cx: X(-0.11), cy: Y(0.4), r: u * 0.045, fill: light }));
				out.push(el('circle', { cx: X(0.1), cy: Y(0.44), r: u * 0.032, fill: light }));
			}
			break;
	}
	return [`<g transform="rotate(${num(lean)} 0 ${num(base)}) scale(${flip} 1)">${out.join('')}</g>`];
}
