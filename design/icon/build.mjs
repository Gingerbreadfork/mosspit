// Builds every Mosspit app icon from the character drawing the app uses.
// Run with: node design/icon/build.mjs
// Needs pnpm and a Node that runs TypeScript files directly.

import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deflateSync, inflateSync } from 'node:zlib';
import { drawCritter, GRADIENT_ID } from '../../src/lib/critter/draw.ts';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../..');
const ICONS = join(ROOT, 'src-tauri/icons');

// The icon is always this one ball.
const NAME = 'mossball';
const MOOD = 'happy';
const ACCESSORY = 'sprout';

// The plate behind the ball where a platform asks for one.
const PLATE = '#F5F6F5';
const PLATE_EDGE = '#D8DDDA';

const num = (v) => String(Math.round(v * 1000) / 1000);

function elements(markup) {
	return [...markup.matchAll(/<(\w+)((?: [\w-]+="[^"]*")*)\/>/g)].map(([, tag, attrs]) => ({
		tag,
		...Object.fromEntries([...attrs.matchAll(/ ([\w-]+)="([^"]*)"/g)].map(([, k, v]) => [k, v]))
	}));
}

function markup(list) {
	return list
		.map(({ tag, ...attrs }) => `<${tag}${Object.entries(attrs).map(([k, v]) => ` ${k}="${v}"`).join('')}/>`)
		.join('');
}

/** Draws the character at radius r and sorts its shapes into named layers. */
function layers(r) {
	const svg = drawCritter(NAME, r, MOOD, { accessory: ACCESSORY });
	const m = svg.match(/^<defs>(.+)<\/defs><g transform="[^"]*">(.+?)<\/g><g transform="[^"]*" opacity="1">(.+?)<\/g>(.*)$/s);
	if (!m) throw new Error('drawCritter output has a shape this script does not know');
	const out = { r, gradient: m[1], disc: null, tufts: [], texture: [], sheen: [], sprout: [], face: elements(m[3]) };
	for (const el of elements(m[2])) {
		if (el.tag === 'circle' && !out.disc) out.disc = el;
		else if (el.tag === 'line') (el['stroke-opacity'] ? out.texture : out.tufts).push(el);
		else if (el.tag === 'ellipse' && el.fill === '#fff') out.sheen.push(el);
		else out.sprout.push(el);
	}
	if (!out.disc || !out.tufts.length || !out.face.length) throw new Error('drawCritter output is missing the body or the face');
	return out;
}

/**
 * Returns the ball as SVG markup centred on the origin with body radius 1.
 * Every shape comes from the character code. The options only thin, weigh and place them.
 * With `flat` set, the ball is one colour with the face cut out, for tinted icons.
 */
function ball(v, id, flat) {
	const L = layers(v.draw);
	const r = L.r;

	const t = { every: 1, width: 1, length: 1, ...v.tufts };
	const tufts = L.tufts
		.filter((_, i) => i % t.every === 0)
		.map((el) => {
			const [x1, y1, x2, y2] = [el.x1, el.y1, el.x2, el.y2].map(Number);
			return { ...el, x2: num(x1 + (x2 - x1) * t.length), y2: num(y1 + (y2 - y1) * t.length), 'stroke-width': num(Number(el['stroke-width']) * t.width) };
		});
	const disc = { ...L.disc, r: num(r * (v.disc ?? 0.97)), fill: L.disc.fill.replace(GRADIENT_ID, id) };
	const texture = v.texture === false || flat ? [] : L.texture;
	const sheen = v.sheen === false || flat ? [] : L.sheen;

	const s = { scale: 1, weight: 1, drop: 0, shift: 0, ...v.sprout };
	const sprout = L.sprout.map((el) => ({ ...el, 'stroke-width': num((el['stroke-width'] * s.weight) / s.scale) }));
	const root = -r * 0.93;
	const rooted = (inner) => `<g transform="translate(${num(r * s.shift)} ${num(root + r * s.drop)}) scale(${num(s.scale)}) translate(0 ${num(-root)})">${inner}</g>`;

	// The face keeps its shapes. Only its size, spacing and ink weight change with the size class.
	const f = { scale: 1, stretch: 1, lift: 0, ink: 1, blush: 1, mouthFlat: 1, mouthDrop: 0, ...v.face };
	const anchor = r * 0.22;
	const fx = (x) => x * f.scale;
	const fy = (y) => anchor - r * f.lift + (y - anchor) * f.scale * f.stretch;
	const face = L.face
		.filter((el) => !flat || el.tag !== 'ellipse')
		.map((el) => {
			if (el.tag === 'ellipse') {
				return { ...el, cx: num(fx(Number(el.cx))), cy: num(fy(Number(el.cy))), rx: num(el.rx * f.scale), ry: num(el.ry * f.scale), 'fill-opacity': num(el['fill-opacity'] * f.blush) };
			}
			const mouth = el.fill !== 'none';
			const top = fy(Number(el.d.match(/-?\d*\.?\d+/g)[1]));
			const my = (y) => (mouth ? top + (fy(y) - top) * f.mouthFlat + r * f.mouthDrop : fy(y));
			let i = 0;
			const d = el.d.replace(/-?\d*\.?\d+/g, (n) => num(i++ % 2 ? my(Number(n)) : fx(Number(n))));
			const inked = { ...el, d, 'stroke-width': num(el['stroke-width'] * (mouth ? (f.mouthInk ?? f.ink) : f.ink)) };
			return mouth && f.mouth === 'ink' ? { ...inked, fill: el.stroke } : inked;
		});

	const clip = t.clip ? `<clipPath id="${id}-edge"><circle r="${num(r * t.clip)}"/></clipPath>` : '';
	const fuzz = t.clip ? `<g clip-path="url(#${id}-edge)">${markup(tufts)}</g>` : markup(tufts);
	const open = `<g transform="scale(${num(1 / r)})">`;

	if (flat) {
		const black = (list) => markup(list.map((el) => ({ ...el, ...(el.stroke && { stroke: '#000' }), ...(el.fill && el.fill !== 'none' && { fill: '#000' }) })));
		const box = `x="${num(-r * 2)}" y="${num(-r * 2)}" width="${num(r * 4)}" height="${num(r * 4)}"`;
		const mask = `<mask id="${id}-face" maskUnits="userSpaceOnUse" ${box}><rect ${box} fill="#fff"/>${black(face)}</mask>`;
		return `<defs>${clip}${mask}</defs>${open}<g mask="url(#${id}-face)">${rooted(black(sprout))}${black([disc])}${t.clip ? '' : black(tufts)}</g></g>`;
	}

	return (
		`<defs>${L.gradient.replace(GRADIENT_ID, id)}${clip}</defs>` +
		open +
		(s.under ? rooted(markup(sprout)) : '') +
		markup([disc]) +
		fuzz +
		markup(texture) +
		markup(sheen) +
		(s.under ? '' : rooted(markup(sprout))) +
		markup(face) +
		`</g>`
	);
}

/**
 * One drawing per size class, keyed by the canvas it is tuned for.
 * cx, cy and R place the ball in px of that canvas, `draw` is the radius the character grows at, and offsets are in ball radii.
 * 16 and 24 are a clean disc with a pixel-fitted face, 32 to 64 have fewer and bolder tufts, 128 is full detail.
 */
const VARIANTS = {
	16: {
		cx: 8, cy: 10, R: 6, draw: 16, disc: 1, tufts: { clip: 1 }, texture: false, sheen: false,
		sprout: { scale: 1.7, weight: 3.8, shift: -0.083, drop: 0.13, under: true },
		face: { scale: 1.16, stretch: 1.6, lift: 0.137, ink: 2.4, mouth: 'ink', mouthInk: 1.45, mouthFlat: 0.48, mouthDrop: 0.078 }
	},
	24: {
		cx: 12, cy: 14, R: 9, draw: 16, disc: 1, tufts: { clip: 1 }, texture: false, sheen: false,
		sprout: { scale: 1.45, weight: 2.6, drop: 0.08, under: true },
		face: { scale: 1.238, stretch: 1.5, lift: 0.075, ink: 2, mouth: 'ink', mouthInk: 1.3, mouthFlat: 0.7, mouthDrop: 0.05 }
	},
	32: {
		cx: 16, cy: 18.6, R: 12, draw: 16, tufts: { every: 2, width: 1.6 }, texture: false, sheen: false,
		sprout: { scale: 1.35, weight: 2, drop: 0.06 },
		face: { scale: 1.2, stretch: 1.3, lift: 0.05, ink: 1.7, mouthInk: 1.3, mouthDrop: 0.03 }
	},
	48: {
		cx: 24, cy: 27.6, R: 18.5, draw: 20, tufts: { every: 2, width: 1.5 }, texture: false,
		sprout: { scale: 1.25, weight: 1.6, drop: 0.04 },
		face: { scale: 1.15, stretch: 1.15, lift: 0.03, ink: 1.45, mouthInk: 1.3, mouthDrop: 0.015 }
	},
	64: {
		cx: 32, cy: 36.4, R: 24.8, draw: 32, tufts: { every: 2, width: 1.35 }, texture: false,
		sprout: { scale: 1.15, weight: 1.4, drop: 0.02 },
		face: { scale: 1.1, stretch: 1.1, lift: 0.02, ink: 1.3, mouthInk: 1.2 }
	},
	128: { cx: 64, cy: 70.8, R: 49.4, draw: 72 }
};

// The 16 px macOS slot leaves the ball ten pixels, so its face is fitted again.
const PLATE_16 = {
	cx: 8, cy: 9, R: 5, draw: 16, disc: 1, tufts: { clip: 1 }, texture: false, sheen: false,
	sprout: { scale: 1.35, weight: 3.4, shift: -0.1, drop: 0.12, under: true },
	face: { scale: 1.39, stretch: 1.61, lift: 0.12, ink: 2.67, blush: 0.8, mouth: 'ink', mouthInk: 1.75, mouthFlat: 0.48, mouthDrop: 0.092 }
};

/** The size class whose drawing suits a ball of radius R px. */
function classFor(R) {
	const key = R < 7.5 ? 16 : R < 10.5 ? 24 : R < 15.5 ? 32 : R < 21.5 ? 48 : R < 37 ? 64 : 128;
	return VARIANTS[key];
}

const place = (v, cx, cy, R, flat) => `<g transform="translate(${num(cx)} ${num(cy)}) scale(${num(R)})">${ball(v, 'moss', flat)}</g>`;

const svg = (size, body, view = size) =>
	`<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${view} ${view}">${body}</svg>\n`;

/** The free-form icon: the ball alone on a transparent canvas. */
function freeform(size) {
	const key = size <= 20 ? 16 : size <= 28 ? 24 : size <= 40 ? 32 : size <= 56 ? 48 : size <= 96 ? 64 : 128;
	const v = VARIANTS[key];
	return svg(size, place(v, v.cx, v.cy, v.R), key);
}

/** A rounded square with continuous corners, as macOS draws its icon plates. */
function squircle(x, y, side, radius) {
	const k = [1.528665, 1.088493, 0.868407, 0.631494, 0.074911, 0.372824, 0.16906].map((c) => c * radius);
	// One corner at (px, py). `a` runs back along the edge that arrives and `b` along the edge that leaves.
	const corner = (px, py, dx, dy, upright) => {
		const p = (a, b) => (upright ? `${num(px + dx * b)} ${num(py + dy * a)}` : `${num(px + dx * a)} ${num(py + dy * b)}`);
		return `L${p(k[0], 0)}C${p(k[1], 0)} ${p(k[2], 0)} ${p(k[3], k[4])}C${p(k[5], k[6])} ${p(k[6], k[5])} ${p(k[4], k[3])}C${p(0, k[2])} ${p(0, k[1])} ${p(0, k[0])}`;
	};
	const right = x + side;
	const bottom = y + side;
	return `M${num(x + k[0])} ${num(y)}${corner(right, y, -1, 1, false)}${corner(right, bottom, -1, -1, true)}${corner(x, bottom, 1, -1, false)}${corner(x, y, 1, 1, true)}Z`;
}

/** The ball on the macOS plate. The plate snaps to whole pixels on small canvases. */
function plated(size) {
	const snap = size <= 64 ? Math.round : (n) => n;
	const margin = Math.max(1, snap((size * 100) / 1024));
	const side = size - margin * 2;
	const line = Math.max(1, (size * 3) / 1024);
	const plate =
		`<path d="${squircle(margin, margin, side, side * 0.225)}" fill="${PLATE}"/>` +
		`<path d="${squircle(margin + line / 2, margin + line / 2, side - line, (side - line) * 0.225)}" fill="none" stroke="${PLATE_EDGE}" stroke-width="${num(line)}"/>`;
	if (size === 16) return svg(size, plate + place(PLATE_16, PLATE_16.cx, PLATE_16.cy, PLATE_16.R));
	const R = side * (size <= 32 ? 0.33 : 0.3);
	const cy = margin + side * (size <= 32 ? 0.56 : 0.545);
	return svg(size, plate + place(classFor(R), size / 2, cy, R));
}

/** The ball on a full square of the plate colour, with room for the iOS corner mask. */
function square(size) {
	const R = size * 0.29;
	return svg(size, `<rect width="${size}" height="${size}" fill="${PLATE}"/>` + place(classFor(R), size / 2, size * 0.54, R));
}

// Android layers are 108 dp and only the middle 66 dp circle is always shown.
const ANDROID = { cx: 54, cy: 57.2, R: 23.5 };

/** The adaptive foreground at `px` across, drawn with the class that suits the ball at that size. */
function androidForeground(px) {
	return svg(108, place(classFor((ANDROID.R * px) / 108), ANDROID.cx, ANDROID.cy, ANDROID.R));
}

/** The single-colour layer Android tints for themed icons. Only its alpha is used. */
function androidMonochrome() {
	const v = { ...VARIANTS[64], disc: 1, tufts: { clip: 1 }, face: { ...VARIANTS[64].face, ink: 1.9, mouth: 'ink' }, sprout: { ...VARIANTS[64].sprout, weight: 1.8 } };
	return svg(108, place(v, ANDROID.cx, ANDROID.cy, ANDROID.R, true));
}

/** The icon for Android versions without adaptive icons: the same layout on a fixed plate. */
function androidLegacy(size, round) {
	const inset = size * (round ? 0.04 : 0.0833);
	const side = size - inset * 2;
	const k = side / 72;
	const plate = round
		? `<circle cx="${num(size / 2)}" cy="${num(size / 2)}" r="${num(side / 2)}" fill="${PLATE}"/>`
		: `<rect x="${num(inset)}" y="${num(inset)}" width="${num(side)}" height="${num(side)}" rx="${num(side * 0.18)}" fill="${PLATE}"/>`;
	const R = ANDROID.R * k;
	return svg(size, plate + place(classFor(R), size / 2, size / 2 + (ANDROID.cy - 54) * k, R));
}

function write(path, data) {
	mkdirSync(dirname(path), { recursive: true });
	writeFileSync(path, data);
}

const tauriIcon = (...args) => execFileSync('pnpm', ['exec', 'tauri', 'icon', ...args], { cwd: ROOT, stdio: ['ignore', 'ignore', 'pipe'] });

/**
 * Rasterises SVG text to a square PNG. `tauri icon` draws it several times too large
 * and the result is averaged down, which gives smoother edges than drawing it at size.
 */
function render(text, size) {
	const over = Math.max(2, Math.min(8, Math.floor(2048 / size)));
	const dir = mkdtempSync(join(tmpdir(), 'mosspit-icon-'));
	try {
		writeFileSync(join(dir, 'in.svg'), text);
		tauriIcon(join(dir, 'in.svg'), '--png', String(size * over), '-o', dir);
		return encode(size, shrink(pixels(readFileSync(join(dir, `${size * over}x${size * over}.png`))).rgba, size, over));
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
}

/** Averages each `over` by `over` block into one pixel, weighting colour by alpha. */
function shrink(big, size, over) {
	const out = Buffer.alloc(size * size * 4);
	const wide = size * over;
	for (let y = 0; y < size; y++) {
		for (let x = 0; x < size; x++) {
			let [r, g, b, a] = [0, 0, 0, 0];
			for (let j = 0; j < over; j++) {
				let at = ((y * over + j) * wide + x * over) * 4;
				for (let i = 0; i < over; i++, at += 4) {
					const alpha = big[at + 3];
					r += big[at] * alpha;
					g += big[at + 1] * alpha;
					b += big[at + 2] * alpha;
					a += alpha;
				}
			}
			const alpha = Math.round(a / (over * over));
			if (alpha === 0) continue;
			out.set([Math.round(r / a), Math.round(g / a), Math.round(b / a), alpha], (y * size + x) * 4);
		}
	}
	return out;
}

const CRC = Uint32Array.from({ length: 256 }, (_, n) => {
	for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
	return n >>> 0;
});

function crc(data) {
	let c = 0xffffffff;
	for (const byte of data) c = CRC[(c ^ byte) & 255] ^ (c >>> 8);
	return (c ^ 0xffffffff) >>> 0;
}

/** Encodes raw RGBA pixels as an 8-bit PNG. */
function encode(size, rgba) {
	const stride = size * 4;
	const raw = Buffer.alloc((stride + 1) * size);
	const tries = [0, 1, 2, 3, 4].map(() => Buffer.alloc(stride));
	for (let y = 0; y < size; y++) {
		const cost = [0, 0, 0, 0, 0];
		for (let x = 0; x < stride; x++) {
			const here = rgba[y * stride + x];
			const left = x >= 4 ? rgba[y * stride + x - 4] : 0;
			const up = y ? rgba[(y - 1) * stride + x] : 0;
			const corner = x >= 4 && y ? rgba[(y - 1) * stride + x - 4] : 0;
			[0, left, up, (left + up) >> 1, paeth(left, up, corner)].forEach((predict, filter) => {
				const value = (here - predict) & 255;
				tries[filter][x] = value;
				cost[filter] += value < 128 ? value : 256 - value;
			});
		}
		const best = cost.indexOf(Math.min(...cost));
		raw[y * (stride + 1)] = best;
		tries[best].copy(raw, y * (stride + 1) + 1);
	}
	const chunk = (type, data) => {
		const body = Buffer.concat([Buffer.from(type, 'latin1'), data]);
		const out = Buffer.alloc(body.length + 8);
		out.writeUInt32BE(data.length, 0);
		body.copy(out, 4);
		out.writeUInt32BE(crc(body), body.length + 4);
		return out;
	};
	const head = Buffer.alloc(13);
	head.writeUInt32BE(size, 0);
	head.writeUInt32BE(size, 4);
	head.set([8, 6, 0, 0, 0], 8);
	return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

function paeth(a, b, c) {
	const p = a + b - c;
	const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
	return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

/** Decodes an 8-bit RGBA PNG to raw pixels. */
function pixels(png) {
	const idat = [];
	let width = 0;
	let height = 0;
	for (let at = 8; at < png.length; ) {
		const length = png.readUInt32BE(at);
		const type = png.toString('latin1', at + 4, at + 8);
		const body = png.subarray(at + 8, at + 8 + length);
		if (type === 'IHDR') {
			width = body.readUInt32BE(0);
			height = body.readUInt32BE(4);
			if (body[8] !== 8 || body[9] !== 6 || body[12] !== 0) throw new Error('expected an 8-bit RGBA PNG');
		}
		if (type === 'IDAT') idat.push(body);
		at += length + 12;
	}
	const raw = inflateSync(Buffer.concat(idat));
	const stride = width * 4;
	const rgba = Buffer.alloc(stride * height);
	for (let y = 0; y < height; y++) {
		const filter = raw[y * (stride + 1)];
		for (let x = 0; x < stride; x++) {
			const left = x >= 4 ? rgba[y * stride + x - 4] : 0;
			const up = y ? rgba[(y - 1) * stride + x] : 0;
			const corner = x >= 4 && y ? rgba[(y - 1) * stride + x - 4] : 0;
			const predict = [0, left, up, (left + up) >> 1, paeth(left, up, corner)][filter];
			rgba[y * stride + x] = (raw[y * (stride + 1) + 1 + x] + predict) & 255;
		}
	}
	return { width, height, rgba };
}

/** Builds a Windows .ico: plain bitmaps for the small sizes and a PNG for 256. */
function ico(images) {
	const entries = images.map((png) => {
		const { width, height, rgba } = pixels(png);
		if (width >= 256) return { width, data: png };
		const maskRow = Math.ceil(width / 32) * 4;
		const data = Buffer.alloc(40 + width * height * 4 + maskRow * height);
		data.writeUInt32LE(40, 0);
		data.writeInt32LE(width, 4);
		data.writeInt32LE(height * 2, 8);
		data.writeUInt16LE(1, 12);
		data.writeUInt16LE(32, 14);
		data.writeUInt32LE(width * height * 4 + maskRow * height, 20);
		for (let y = 0; y < height; y++) {
			const row = height - 1 - y;
			for (let x = 0; x < width; x++) {
				const from = (y * width + x) * 4;
				const to = 40 + (row * width + x) * 4;
				data[to] = rgba[from + 2];
				data[to + 1] = rgba[from + 1];
				data[to + 2] = rgba[from];
				data[to + 3] = rgba[from + 3];
				if (rgba[from + 3] === 0) data[40 + width * height * 4 + row * maskRow + (x >> 3)] |= 0x80 >> (x & 7);
			}
		}
		return { width, data };
	});
	const head = Buffer.alloc(6 + entries.length * 16);
	head.writeUInt16LE(1, 2);
	head.writeUInt16LE(entries.length, 4);
	let offset = head.length;
	entries.forEach(({ width, data }, i) => {
		const at = 6 + i * 16;
		head[at] = width & 255;
		head[at + 1] = width & 255;
		head.writeUInt16LE(1, at + 4);
		head.writeUInt16LE(32, at + 6);
		head.writeUInt32LE(data.length, at + 8);
		head.writeUInt32LE(offset, at + 12);
		offset += data.length;
	});
	return Buffer.concat([head, ...entries.map((e) => e.data)]);
}

/** Run-length packs one colour channel the way the small .icns entries store it. */
function pack(channel) {
	const out = [];
	for (let i = 0; i < channel.length; ) {
		let run = 1;
		while (i + run < channel.length && run < 130 && channel[i + run] === channel[i]) run++;
		if (run >= 3) {
			out.push(run + 125, channel[i]);
			i += run;
			continue;
		}
		const start = i;
		while (i < channel.length && i - start < 128 && !(i + 2 < channel.length && channel[i] === channel[i + 1] && channel[i] === channel[i + 2])) i++;
		out.push(i - start - 1, ...channel.subarray(start, i));
	}
	return Buffer.from(out);
}

/** Builds a macOS .icns from PNGs keyed by pixel size. */
function icns(bySize) {
	const chunk = (type, data) => {
		const head = Buffer.alloc(8);
		head.write(type, 0, 'latin1');
		head.writeUInt32BE(data.length + 8, 4);
		return Buffer.concat([head, data]);
	};
	const small = (size, colour, mask) => {
		const { rgba } = pixels(bySize[size]);
		const plane = (c) => Buffer.from(Uint8Array.from({ length: size * size }, (_, i) => rgba[i * 4 + c]));
		return [chunk(colour, Buffer.concat([pack(plane(0)), pack(plane(1)), pack(plane(2))])), chunk(mask, plane(3))];
	};
	const chunks = [
		...small(16, 'is32', 's8mk'),
		...small(32, 'il32', 'l8mk'),
		chunk('ic11', bySize[32]),
		chunk('ic12', bySize[64]),
		chunk('ic07', bySize[128]),
		chunk('ic13', bySize[256]),
		chunk('ic08', bySize[256]),
		chunk('ic14', bySize[512]),
		chunk('ic09', bySize[512]),
		chunk('ic10', bySize[1024])
	];
	const body = Buffer.concat(chunks);
	const head = Buffer.alloc(8);
	head.write('icns', 0, 'latin1');
	head.writeUInt32BE(body.length + 8, 4);
	return Buffer.concat([head, body]);
}

function main() {
	// Sources, kept beside this script.
	for (const size of [16, 24, 32, 48, 64]) write(join(HERE, `mosspit-${size}.svg`), freeform(size));
	write(join(HERE, 'mosspit.svg'), freeform(128));
	write(join(HERE, 'mosspit-plate.svg'), plated(1024));
	write(join(HERE, 'android-foreground.svg'), androidForeground(432));
	write(join(HERE, 'android-monochrome.svg'), androidMonochrome());

	// `tauri icon` lays out the whole set and writes the Android resource files.
	// Every bitmap is then drawn again below with smoother edges and the drawing for its size.
	tauriIcon(join(HERE, 'tauri-icon.json'), '-o', ICONS);

	const desktop = {};
	for (const size of [16, 24, 32, 48, 64, 128, 256, 512]) desktop[size] = render(freeform(size), size);
	for (const size of [16, 24, 32, 48, 64, 128, 256]) write(join(ICONS, `${size}x${size}.png`), desktop[size]);
	write(join(ICONS, '128x128@2x.png'), desktop[256]);
	write(join(ICONS, 'icon.png'), desktop[512]);
	copyFileSync(join(HERE, 'mosspit.svg'), join(ICONS, 'mosspit.svg'));

	write(join(ICONS, 'icon.ico'), ico([16, 24, 32, 48, 64, 256].map((size) => desktop[size])));

	write(join(ICONS, 'StoreLogo.png'), render(freeform(50), 50));
	for (const size of [30, 44, 71, 89, 107, 142, 150, 284, 310]) write(join(ICONS, `Square${size}x${size}Logo.png`), render(freeform(size), size));

	const mac = Object.fromEntries([16, 32, 64, 128, 256, 512, 1024].map((size) => [size, render(plated(size), size)]));
	write(join(ICONS, 'icon.icns'), icns(mac));

	// `tauri icon` writes mobile icons into the generated projects once those exist.
	const generated = (path, fallback) => (existsSync(join(ROOT, 'src-tauri/gen', path)) ? join(ROOT, 'src-tauri/gen', path) : join(ICONS, fallback));

	const android = generated('android/app/src/main/res', 'android');
	for (const [density, scale] of [['mdpi', 1], ['hdpi', 1.5], ['xhdpi', 2], ['xxhdpi', 3], ['xxxhdpi', 4]]) {
		const dir = join(android, `mipmap-${density}`);
		write(join(dir, 'ic_launcher_foreground.png'), render(androidForeground(108 * scale), 108 * scale));
		write(join(dir, 'ic_launcher_monochrome.png'), render(androidMonochrome(), 108 * scale));
		write(join(dir, 'ic_launcher.png'), render(androidLegacy(48 * scale, false), 48 * scale));
		write(join(dir, 'ic_launcher_round.png'), render(androidLegacy(48 * scale, true), 48 * scale));
	}

	const ios = generated('apple/Assets.xcassets/AppIcon.appiconset', 'ios');
	for (const [points, scales] of [[20, [1, 2, 3]], [29, [1, 2, 3]], [40, [1, 2, 3]], [60, [2, 3]], [76, [1, 2]], [83.5, [2]], [512, [2]]]) {
		for (const scale of scales) {
			const png = render(square(points * scale), points * scale);
			const name = points === 512 ? 'AppIcon-512' : `AppIcon-${points}x${points}`;
			write(join(ios, `${name}@${scale}x.png`), png);
			if (points <= 40 && scale === 2) write(join(ios, `${name}@2x-1.png`), png);
		}
	}

	// The 16 px drawing at twice its size, so a browser tab can halve it cleanly.
	write(join(ROOT, 'static/favicon.png'), render(freeform(16), 32));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();

export { androidForeground, androidLegacy, androidMonochrome, freeform, plated, square };
