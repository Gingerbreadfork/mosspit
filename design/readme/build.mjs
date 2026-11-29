// Draws the README's figures from the character code the app uses.
// Run with: node design/readme/build.mjs
// Needs a Node that runs TypeScript files directly, and Python 3 with fontTools and brotli.

import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// The critter modules import each other without a file extension, as the app's bundler allows.
registerHooks({
	resolve(spec, context, next) {
		try {
			return next(spec, context);
		} catch (error) {
			if (spec.startsWith('.') && !/\.\w+$/.test(spec)) return next(`${spec}.ts`, context);
			throw error;
		}
	}
});

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../..');
const OUT = join(ROOT, 'docs/readme');

const { drawCritter, GRADIENT_ID } = await import(join(ROOT, 'src/lib/critter/draw.ts'));
const { poseAt } = await import(join(ROOT, 'src/lib/critter/pose.ts'));
const { rhythmOf, GESTURE_STEPS } = await import(join(ROOT, 'src/lib/critter/alive.ts'));

// ---------------------------------------------------------------------------------------------
// Colours, from src/lib/styles/tokens.css.

const THEMES = {
	dark: {
		name: 'dark',
		ink: '#e4e8e6',
		quiet: '#a9b2ae',
		faint: '#8c9692',
		rule: '#2c3234',
		panel: '#1d2223',
		surface: '#16191a',
		moss: '#86b86f',
		onMoss: '#10200c',
		waiting: '#e2aa4e',
		waitingFill: '#241f15',
		waitingRule: '#3d3526',
		working: '#62b4c0',
		stuck: '#e57e66',
		ring: '#c98b2b',
		control: '#646e6b',
		controlDock: '#7d6e50',
		hint: 0.6
	},
	light: {
		name: 'light',
		ink: '#1a1f1d',
		quiet: '#5c6762',
		faint: '#66706b',
		rule: '#d3d9d6',
		panel: '#ffffff',
		surface: '#f5f6f5',
		moss: '#356b2f',
		onMoss: '#ffffff',
		waiting: '#8f5c0e',
		waitingFill: '#ffffff',
		waitingRule: '#d3d9d6',
		working: '#1f7480',
		stuck: '#ae3d28',
		ring: '#9a6a1a',
		control: '#7f8985',
		controlDock: '#8f5c0e',
		hint: 0.8
	}
};

// ---------------------------------------------------------------------------------------------
// Fonts. Widths come from the font files, so text is laid out as it will draw.

const FONT_DIR = {
	next: join(ROOT, 'node_modules/@fontsource/atkinson-hyperlegible-next/files'),
	mono: join(ROOT, 'node_modules/@fontsource/atkinson-hyperlegible-mono/files')
};
const FACES = {
	r: { file: join(FONT_DIR.next, 'atkinson-hyperlegible-next-latin-400-normal.woff2'), family: 'Atkinson Hyperlegible Next', weight: 400 },
	s: { file: join(FONT_DIR.next, 'atkinson-hyperlegible-next-latin-600-normal.woff2'), family: 'Atkinson Hyperlegible Next', weight: 600 },
	b: { file: join(FONT_DIR.next, 'atkinson-hyperlegible-next-latin-700-normal.woff2'), family: 'Atkinson Hyperlegible Next', weight: 700 },
	m: { file: join(FONT_DIR.mono, 'atkinson-hyperlegible-mono-latin-400-normal.woff2'), family: 'Atkinson Hyperlegible Mono', weight: 400 }
};
const FALLBACK = { r: 'system-ui, sans-serif', s: 'system-ui, sans-serif', b: 'system-ui, sans-serif', m: 'ui-monospace, monospace' };

function python(request) {
	const out = execFileSync('python3', [join(HERE, 'fonts.py')], { input: JSON.stringify(request), maxBuffer: 64 * 1024 * 1024 });
	return JSON.parse(out.toString('utf8'));
}

const METRICS = python({ metrics: Object.values(FACES).map((f) => f.file) }).metrics;

/** The width of a line of text in px. */
function measure(text, face, size) {
	const m = METRICS[FACES[face].file];
	let units = 0;
	for (const c of text) units += m.advances[c] ?? m.advances[' '];
	return (units / m.upm) * size;
}

const num = (v) => String(Math.round(v * 100) / 100);
const escape = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

// ---------------------------------------------------------------------------------------------
// A figure collects its markup, its styles and the characters each face needs.

class Figure {
	/** `prefix` starts every class and animation name the figure makes. */
	constructor(width, height, title, prefix = 'b') {
		this.prefix = prefix;
		this.tracks = 0;
		this.width = width;
		this.height = height;
		this.title = title;
		this.body = [];
		this.css = [];
		this.motion = [];
		this.used = { r: new Set(), s: new Set(), b: new Set(), m: new Set() };
		this.faces = 0;
	}

	add(markup) {
		this.body.push(markup);
	}

	/** A line of text. `face` is r, s or b for the sans weights and m for mono. */
	text(x, y, text, { face = 'r', size = 15, fill, anchor, cls, opacity } = {}) {
		for (const c of text) this.used[face].add(c);
		const attrs = [`x="${num(x)}"`, `y="${num(y)}"`, `class="${['f' + face, cls].filter(Boolean).join(' ')}"`, `font-size="${num(size)}"`];
		if (fill) attrs.push(`fill="${fill}"`);
		if (anchor) attrs.push(`text-anchor="${anchor}"`);
		if (opacity !== undefined) attrs.push(`opacity="${opacity}"`);
		if (/^\s|\s$|\s\s/.test(text)) attrs.push('xml:space="preserve"');
		return `<text ${attrs.join(' ')}>${escape(text)}</text>`;
	}

	/** Several runs of text on one line, each in its own face and colour. */
	runs(x, y, parts, { size = 15, cls } = {}) {
		let at = x;
		const out = [];
		for (const p of parts) {
			const face = p.face ?? 'r';
			if (p.text) out.push(this.text(at, y, p.text, { face, size, fill: p.fill, cls: p.cls }));
			at += measure(p.text ?? '', face, size) + (p.gap ?? 0);
		}
		return { markup: `<g${cls ? ` class="${cls}"` : ''}>${out.join('')}</g>`, end: at };
	}

	render(subsets) {
		const fontFaces = Object.entries(this.used)
			.filter(([, set]) => set.size > 0)
			.map(([key]) => `@font-face{font-family:'${FACES[key].family}';font-weight:${FACES[key].weight};src:url(data:font/woff2;base64,${subsets[key]}) format('woff2')}`);
		const classes = Object.keys(this.used).map((key) => `.f${key}{font-family:'${FACES[key].family}',${FALLBACK[key]};font-weight:${FACES[key].weight}}`);
		const style = [
			...fontFaces,
			...classes,
			'text{white-space:pre}',
			'.mb-eye,.mb-top{transform-box:fill-box}',
			'.mb-eye{transform-origin:50% 55%}',
			'.mb-top{transform-origin:50% 100%}',
			...this.css,
			`@media (prefers-reduced-motion:no-preference){${this.motion.join('')}}`
		].join('');
		return (
			`<svg xmlns="http://www.w3.org/2000/svg" width="${this.width}" height="${this.height}" viewBox="0 0 ${this.width} ${this.height}" role="img">` +
			`<title>${escape(this.title)}</title><style>${style}</style>${this.body.join('')}</svg>\n`
		);
	}
}

// ---------------------------------------------------------------------------------------------
// A face, drawn by the app's code and moved by the app's own pose numbers.

/** The face size the pose numbers are written for: a 44 px face in the bot list. */
const LIST_RADIUS = Math.round(44 * 0.4);
const SAMPLE_MS = 50;

/** The held values of one part over one period, as [percent, value] pairs. */
function held(period, valueAt) {
	const frames = [];
	let last;
	for (let t = 0; t < period; t += SAMPLE_MS) {
		const v = valueAt(t);
		if (v !== last) {
			frames.push([(t / period) * 100, v]);
			last = v;
		}
	}
	return frames;
}

function keyframes(name, frames) {
	const stops = frames.map(([at, v]) => `${num(at)}%{${v}}`);
	return `@keyframes ${name}{${stops.join('')}100%{${frames.at(-1)[1]}}}`;
}

/** Animates `selector` through held poses, or leaves it still when it never changes. */
function animate(fig, name, selector, period, valueAt) {
	const frames = held(period, valueAt);
	if (frames.length < 2) return;
	fig.motion.push(keyframes(name, frames));
	fig.motion.push(`${selector}{animation:${name} ${Math.round(period)}ms step-end infinite}`);
}

const short = (v) => {
	const s = (Math.round(Number(v) * 10) / 10).toString();
	return s.replace(/^(-?)0\./, '$1.');
};

/**
 * Writes the strands of a drawing as a few paths, one per colour and weight, so a crowd of
 * faces stays small. Each run of strands keeps its place among the other shapes.
 */
function compact(svg) {
	return svg.replace(/(?:<line [^>]*\/>)+/g, (run) => {
		const groups = new Map();
		for (const [, attrs] of run.matchAll(/<line ([^>]*)\/>/g)) {
			const a = Object.fromEntries([...attrs.matchAll(/([\w-]+)="([^"]*)"/g)].map(([, k, v]) => [k, v]));
			const style = `stroke="${a.stroke}" stroke-width="${short(a['stroke-width'])}"${a['stroke-opacity'] ? ` stroke-opacity="${a['stroke-opacity']}"` : ''}`;
			const x1 = short(a.x1);
			const y1 = short(a.y1);
			const dx = short(Number(a.x2) - Number(a.x1));
			const dy = short(Number(a.y2) - Number(a.y1));
			const d = `M${x1} ${y1}l${dx}${dy.startsWith('-') ? '' : ' '}${dy}`.replace(/ -/g, '-');
			groups.set(style, (groups.get(style) ?? '') + d);
		}
		return [...groups].map(([style, d]) => `<path d="${d}" fill="none" stroke-linecap="round" ${style}/>`).join('');
	});
}

const BLINKS = new Set(['thinking', 'working', 'grinding', 'needs', 'error', 'unsure']);
const GLANCES = new Set(['needs', 'error', 'unsure']);

/**
 * One bot at (x, foot), standing on its foot. `id` picks its rhythm, so no two bots move in step.
 * Returns markup; the motion goes into the figure.
 */
function face(fig, { id, look, mood, r, x, foot, theme }) {
	const n = ++fig.faces;
	const key = `${fig.prefix}${n}`;
	const rhythm = rhythmOf(id);
	const px = r / LIST_RADIUS;
	const pose = (t) => poseAt({ mood, t, rhythm });
	let svg = compact(drawCritter(look, r, mood, { parts: true, ring: theme.ring }).replaceAll(GRADIENT_ID, `${key}g`));
	// The drawing's own marks, such as a sleeper's z, are bold text.
	for (const [, text] of svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)) for (const c of text) fig.used.b.add(c);
	// Those marks are a dark grey meant for the app's own surface, so on a dark page they take the faint ink.
	if (theme.name === 'dark') svg = svg.replace(/(<text [^>]*fill=")#56665D"/g, `$1${theme.faint}"`);

	// Each motion runs over its own period, worked out the way pose.ts works it out.
	const slow = mood === 'idle' ? 1.6 : mood === 'error' ? 1.4 : mood === 'done' || mood === 'happy' ? 1.25 : 1;
	if (mood !== 'grinding' && mood !== 'pleased') {
		animate(fig, `${key}-breath`, `.${key} .br`, rhythm.breath * slow, (t) => {
			const p = pose(t);
			return `transform:scale(${num(p.sx)},${num(p.sy)})`;
		});
	}
	if (mood === 'thinking') {
		animate(fig, `${key}-bob`, `.${key} .bob`, 2400, (t) => `transform:translateY(${num(pose(t).y * px)}px)`);
	}
	if (BLINKS.has(mood)) {
		animate(fig, `${key}-lid`, `.${key} .mb-eye`, rhythm.blink * (mood === 'error' ? 1.3 : 1), (t) => `transform:scale(1,${num(pose(t).lid)})`);
	}
	if (mood === 'done' || mood === 'happy') {
		animate(fig, `${key}-lid`, `.${key} .mb-eye`, rhythm.blink * 1.2, (t) => `transform:scale(1,${num(pose(t).lid)})`);
	}
	if (GLANCES.has(mood)) {
		const g = rhythm.glance * (mood === 'needs' ? 2 : mood === 'error' ? 1.5 : 1);
		animate(fig, `${key}-gaze`, `.${key} .mb-gaze`, g, (t) => {
			const p = pose(t);
			return `transform:translate(${num(p.gx * px)}px,${num(p.gy * px)}px)`;
		});
	}
	const hold = rhythm.sway * (mood === 'idle' ? 1.4 : 1);
	animate(fig, `${key}-top`, `.${key} .mb-top`, hold * 8, (t) => `transform:rotate(${num(pose(t).top)}deg)`);
	if (mood === 'needs') {
		animate(fig, `${key}-ring`, `.${key} .mb-ring`, rhythm.breath * 2, (t) => `opacity:${num(pose(t).ring)}`);
	}

	return `<g class="${key}" transform="translate(${num(x)} ${num(foot)})"><g class="gest"><g class="bob"><g class="br"><g transform="translate(0 ${num(-r)})">${svg}</g></g></g></g></g>`;
}

/** Plays one of the app's gestures on a face once per loop, starting `at` ms into it. */
function gesture(fig, selector, name, { at, loop, r }) {
	const px = r / LIST_RADIUS;
	const frames = [[0, 'transform:none']];
	let t = at;
	for (const step of GESTURE_STEPS[name]) {
		const parts = [];
		if (step.x || step.y) parts.push(`translate(${num((step.x ?? 0) * px)}px,${num((step.y ?? 0) * px)}px)`);
		if (step.tilt) parts.push(`rotate(${step.tilt}deg)`);
		if (step.sx || step.sy) parts.push(`scale(${step.sx ?? 1},${step.sy ?? 1})`);
		frames.push([(t / loop) * 100, `transform:${parts.join(' ') || 'none'}`]);
		t += step.ms;
	}
	frames.push([(t / loop) * 100, 'transform:none']);
	const id = `${selector.replace(/\W/g, '')}-${name}`;
	fig.motion.push(keyframes(id, frames));
	fig.motion.push(`${selector} .gest{animation:${id} ${loop}ms step-end infinite}`);
}

// ---------------------------------------------------------------------------------------------
// The opening figure: the name, and six bots each in one state.

const NAME_SIZE = 66;
const NAME = python({ outlines: [{ font: FACES.b.file, text: 'Mosspit', size: NAME_SIZE }] }).outlines[0];

// Each bot wears a different colour and top, and stands a little apart from the rhythm of a grid.
const CROWD = [
	{ id: 'reed', look: '~willow~grass~Reed', mood: 'needs', word: 'waiting on you', tone: 'waiting', r: 38, nudge: 0 },
	{ id: 'sedge', look: '~pine~twin~Sedge', mood: 'thinking', word: 'thinking', tone: 'working', r: 35, nudge: -4 },
	{ id: 'bryony', look: '~plum~cap~Bryony', mood: 'working', word: 'running a tool', tone: 'working', r: 37, nudge: 2 },
	{ id: 'alder', look: '~birch~leaf~Alder', mood: 'error', word: 'stuck', tone: 'stuck', r: 34, nudge: -2 },
	{ id: 'clover', look: '~bluebell~sprout~Clover', mood: 'done', word: 'done', tone: 'moss', r: 36, nudge: 3 },
	{ id: 'wren', look: '~sage~none~Wren', mood: 'idle', word: 'resting', tone: 'quiet', r: 37, nudge: 0 }
];

function hero(theme) {
	const W = 960;
	const H = 212;
	const ground = 150;
	const fig = new Figure(W, H, 'Mosspit, and six of its bots: one waiting on you, one thinking, one running a tool, one stuck, one done and one resting.');
	fig.add(`<path d="${NAME.d}" transform="translate(2 ${ground})" fill="${theme.ink}"/>`);
	fig.add(`<path d="M${num(NAME.width + 22)} ${ground + 0.5}H${W}" stroke="${theme.rule}"/>`);
	const first = NAME.width + 78;
	const last = W - 52;
	CROWD.forEach((bot, i) => {
		const x = first + ((last - first) / (CROWD.length - 1)) * i + bot.nudge;
		fig.add(face(fig, { ...bot, x, foot: ground, theme }));
		fig.add(fig.text(x, ground + 31, bot.word, { size: 16, fill: theme[bot.tone], anchor: 'middle' }));
	});
	// The one moment: now and then the bot waiting on you hops to be noticed.
	gesture(fig, '.b1', 'hop', { at: 5600, loop: 9600, r: CROWD[0].r });
	return fig;
}

// ---------------------------------------------------------------------------------------------
// Pieces of the interface, drawn at the desk density's sizes and scaled by K.

const K = 1.2;
const TEXT = 17;
const SMALL = 16;
const CODE = 16;
const ROW = 30 * K;
const RADIUS = 6 * K;
const PAD = 12 * K;

/** Where to put a baseline so text of this size sits centred on `cy`. */
const baseline = (cy, size) => cy + size * 0.34;

function rect(x, y, w, h, { fill = 'none', stroke, radius = RADIUS, attrs = '' } = {}) {
	return `<rect x="${num(x + 0.5)}" y="${num(y + 0.5)}" width="${num(w - 1)}" height="${num(h - 1)}" rx="${num(radius)}" fill="${fill}"${stroke ? ` stroke="${stroke}"` : ''}${attrs}/>`;
}

/** The tick the app shows for a call that succeeded, drawn so it needs no symbol font. */
function tick(cx, cy, colour, s = 13) {
	const p = (x, y) => `${num(cx + x * s)} ${num(cy + y * s)}`;
	return `<path d="M${p(-0.42, 0.02)}L${p(-0.12, 0.32)}L${p(0.44, -0.34)}" fill="none" stroke="${colour}" stroke-width="${num(s * 0.15)}" stroke-linecap="round" stroke-linejoin="round"/>`;
}

const hidden = (markup, cls) => `<g class="${cls}" opacity="0">${markup}</g>`;
const shown = (markup, cls) => `<g class="${cls}">${markup}</g>`;

/**
 * Fades `selector` in for each of `spans`, given in ms of a loop `loop` ms long, and out
 * between them. A span may run past either end of the loop to stay shown across the seam.
 */
function spans(fig, selector, loop, list, { fade: asked = 220, out: askedOut, from = 0, to = 1, prop = 'opacity' } = {}) {
	// A switch still takes a moment, so its two keyframes never share an offset.
	const fade = Math.max(asked, 40);
	const fadeOut = Math.max(askedOut ?? asked, 40);
	const on = (t) => list.some(([a, b]) => t >= a && t < b);
	const points = [[0, on(0) ? to : from]];
	for (const [a, b] of list) {
		if (a > 0) points.push([a, from], [a + fade, to]);
		if (b < loop) points.push([b, to], [b + fadeOut, from]);
	}
	points.push([loop, on(loop - 1) ? to : from]);
	points.sort((p, q) => p[0] - q[0]);
	const name = `${fig.prefix}${++fig.tracks}`;
	const stops = points.map(([t, v]) => `${Math.round((t / loop) * 1e5) / 1e3}%{${prop}:${v}}`).join('');
	fig.motion.push(`@keyframes ${name}{${stops}}`);
	fig.motion.push(`${selector}{animation:${name} ${loop}ms linear infinite}`);
}

/** Moves `selector` through `points`, each a time in ms and a value for `prop`, in a straight line between them. */
function track(fig, selector, loop, prop, points) {
	const name = `${fig.prefix}${++fig.tracks}`;
	const stops = points.map(([t, v]) => `${Math.round((t / loop) * 1e5) / 1e3}%{${prop}:${v}}`).join('');
	fig.motion.push(`@keyframes ${name}{${stops}}`);
	fig.motion.push(`${selector}{animation:${name} ${loop}ms linear infinite}`);
}

/** The pieces of a figure that come and go, each with its class and when it shows. */
function plays(fig, loop, list) {
	for (const [cls, when, options] of list) spans(fig, `.${cls}`, loop, when, options);
}

/** A bot standing beside the interface, one face per state, with the state's word under it. */
function character(fig, theme, { id, look, x, foot, r, states }) {
	return states
		.map((s) => {
			const markup =
				face(fig, { id, look, mood: s.mood, r, x, foot, theme }) +
				fig.text(x, foot + 31, s.word, { size: SMALL, fill: theme[s.tone], anchor: 'middle' });
			return s.still ? shown(markup, s.cls) : hidden(markup, s.cls);
		})
		.join('');
}

const REED = { id: 'reed', look: '~willow~grass~Reed' };
const STAGE = 186;

/** A tool call row as ToolCalls.svelte lays it out. */
function toolRow(fig, theme, x, y, w, { command, result, time, mark }) {
	const cy = y + ROW / 2;
	const markX = x + PAD + 14 * K + 10 * K + 7 * K;
	const cmdX = markX + 7 * K + 10 * K;
	const numRight = x + w - PAD;
	// The result column starts where the app's would, or just after a long command.
	const resultX = Math.max(numRight - 58 * K - 10 * K - 140 * K, cmdX + measure(command, 'm', CODE) + 10 * K);
	const out = [rect(x, y, w, ROW, { fill: theme.panel, stroke: theme.rule })];
	out.push(fig.text(cmdX, baseline(cy, CODE), command, { face: 'm', size: CODE, fill: theme.ink }));
	if (mark === 'ok') out.push(tick(markX, cy, theme.moss));
	if (mark === 'running') out.push(`<circle cx="${num(markX)}" cy="${num(cy)}" r="4" fill="${theme.working}"/>`);
	if (result) out.push(fig.text(resultX, baseline(cy, SMALL), result, { size: SMALL, fill: mark === 'ok' ? theme.moss : theme.working }));
	if (time) out.push(fig.text(numRight, baseline(cy, SMALL), time, { size: SMALL, fill: theme.quiet, anchor: 'end' }));
	return { markup: out.join(''), markX, cmdX, resultX, numRight, cy };
}

/** The parts of one row that change, swapped in over the row. */
function overRow(fig, theme, row, { mark, result, time }) {
	const out = [];
	if (mark === 'ok') out.push(tick(row.markX, row.cy, theme.moss));
	if (mark === 'running') out.push(`<circle cx="${num(row.markX)}" cy="${num(row.cy)}" r="4" fill="${theme.working}"/>`);
	if (result) out.push(fig.text(row.resultX, baseline(row.cy, SMALL), result, { size: SMALL, fill: mark === 'ok' ? theme.moss : theme.working }));
	if (time) out.push(fig.text(row.numRight, baseline(row.cy, SMALL), time, { size: SMALL, fill: theme.quiet, anchor: 'end' }));
	return out.join('');
}

/** A message in a conversation: who, then its lines, set off by a rule when it is yours. */
function message(fig, theme, x, y, { who, lines, yours, note }) {
	const out = [];
	const inset = yours ? 12 * K : 0;
	const height = 22 + lines.length * 24 + (note ? 22 : 0);
	const ruled = (from, to) => `<path d="M${num(x + 1)} ${num(from)}V${num(to)}" stroke="${theme.rule}" stroke-width="2"/>`;
	const bodyHeight = 22 + lines.length * 24;
	if (yours) out.push(ruled(y, y + bodyHeight));
	const body = [fig.text(x + inset, y + 15, who, { face: 'b', size: SMALL, fill: theme.ink })];
	lines.forEach((line, i) => body.push(fig.text(x + inset, y + 40 + i * 24, line, { size: TEXT, fill: theme.ink })));
	out.push(`<g class="body">${body.join('')}</g>`);
	if (note) out.push(`<g class="note">${yours ? ruled(y + bodyHeight, y + height) : ''}${fig.text(x + inset, y + 40 + lines.length * 24 + 2, note, { size: SMALL, fill: theme.faint })}</g>`);
	return { markup: out.join(''), height };
}

// ---------------------------------------------------------------------------------------------
// It asks before it acts: a request card, allowed once, gives way to the call it asked for.

function asks(theme) {
	const W = 960;
	const H = 298;
	const L = 11000;
	const fig = new Figure(W, H, 'Reed explains its fix, then asks to push fix/reconnect to origin, showing the command. Allow once is pressed, the push runs and finishes with a tick, and Reed goes from waiting on you to running a tool to done.', 'a');
	const back = L - 260;
	const pressed = 3050;
	const allowed = 3550;
	const ran = 6900;
	const replied = 7500;
	const reset = L - 330;

	fig.add(
		character(fig, theme, {
			...REED,
			x: 76,
			foot: 196,
			r: 40,
			states: [
				{ cls: 'w', mood: 'needs', word: 'waiting on you', tone: 'waiting', still: true },
				{ cls: 'r', mood: 'working', word: 'running a tool', tone: 'working' },
				{ cls: 'd', mood: 'done', word: 'done', tone: 'moss' }
			]
		})
	);

	const px = 196;
	const py = 10;
	fig.add(rect(px, py, W - px, H - py - 12, { fill: theme.panel, stroke: theme.rule, radius: 8 * K }));
	const x = px + 20;
	const w = W - px - 40;

	// The conversation, laid out from its own top and scrolled as the app's is.
	const items = [];
	const ask = message(fig, theme, x, 0, { who: 'You', yours: true, lines: ['Fix the flaky reconnect test in gateway-client.', "Don't change the public API."] });
	items.push(ask.markup);
	const sayY = ask.height + 16;
	const say = message(fig, theme, x, sayY, {
		who: 'Reed',
		lines: ['The test fails when the socket closes during the replay window.', 'I held replay until the resume ack arrives.']
	});
	items.push(say.markup);

	// The card, as RequestCard.svelte draws it.
	const y = sayY + say.height + 16;
	const top = 32 * K;
	const cmdY = y + 10 * K + top + 8 * K;
	const cmdH = 21 * K + 10 * K;
	const btnY = cmdY + cmdH + 10 * K;
	const btnH = 26 * K;
	const cardH = btnY + btnH + 10 * K - y;
	const card = [rect(x, y, w, cardH, { fill: theme.waitingFill, stroke: theme.waiting, radius: 8 * K })];
	const faceR = Math.round(top * 0.4);
	card.push(face(fig, { ...REED, mood: 'needs', r: faceR, x: x + PAD + top / 2, foot: y + 10 * K + top / 2 + faceR, theme }));
	const said = fig.runs(x + PAD + top + 10 * K, baseline(y + 10 * K + top / 2, TEXT), [
		{ text: 'Reed', face: 'b', fill: theme.ink, gap: measure(' ', 'r', TEXT) + 2 },
		{ text: 'wants to push fix/reconnect to origin.', fill: theme.ink }
	], { size: TEXT });
	card.push(said.markup);
	card.push(rect(x + PAD, cmdY, w - PAD * 2, cmdH, { stroke: theme.waitingRule }));
	card.push(fig.text(x + PAD + 10 * K, baseline(cmdY + cmdH / 2, CODE), 'git push -u origin fix/reconnect', { face: 'm', size: CODE, fill: theme.ink }));

	let bx = x + PAD;
	const buttons = [
		['Allow once', 'Y', true],
		['Always allow', 'Shift+Y', false],
		['Deny', 'N', false]
	];
	let press = '';
	for (const [label, key, primary] of buttons) {
		const bw = 10 * K + measure(label, 's', TEXT) + 8 * K + measure(key, 'r', SMALL) + 10 * K;
		const ink = primary ? theme.onMoss : theme.ink;
		card.push(rect(bx, btnY, bw, btnH, primary ? { fill: theme.moss, stroke: theme.moss } : { stroke: theme.controlDock }));
		const cy = btnY + btnH / 2;
		card.push(fig.text(bx + 10 * K, baseline(cy, TEXT), label, { face: 's', size: TEXT, fill: ink }));
		card.push(fig.text(bx + 10 * K + measure(label, 's', TEXT) + 8 * K, baseline(cy, SMALL), key, { size: SMALL, fill: ink, opacity: theme.hint }));
		if (primary) press = rect(bx, btnY, bw, btnH, { fill: theme.onMoss, radius: RADIUS });
		bx += bw + 6 * K;
	}
	card.push(hidden(press, 'p'));
	items.push(shown(card.join(''), 'c'));

	// What follows once it is allowed, in the card's place.
	const allowedY = y + 18;
	const after = [fig.text(x, allowedY, 'You allowed it once.', { size: SMALL, fill: theme.moss })];
	const row = toolRow(fig, theme, x, allowedY + 16, w, { command: 'terminal: git push -u origin fix/reconnect' });
	after.push(row.markup);
	items.push(hidden(after.join(''), 'f'));
	items.push(hidden(overRow(fig, theme, row, { mark: 'running' }), 'g'));
	['0:00', '0:01', '0:02'].forEach((time, i) => items.push(hidden(overRow(fig, theme, row, { time }), `t${i}`)));
	items.push(hidden(overRow(fig, theme, row, { mark: 'ok', time: '2.6 s' }), 'k'));
	const replyY = allowedY + 16 + ROW + 22;
	const reply = message(fig, theme, x, replyY, { who: 'Reed', lines: ['Pushed. fix/reconnect is on origin.'] });
	items.push(hidden(reply.markup, 'y'));

	// The view holds Reed's explanation and the card. Once the card goes, the list settles down
	// to show the message before it, and moves up again for the reply.
	const view = { top: py + 18, height: cardH + say.height + 16 };
	const asking = view.top + view.height - (y + cardH);
	const running = view.top - 2;
	const answered = view.top + view.height - 2 - (replyY + reply.height);
	fig.add(`<clipPath id="av"><rect x="${px}" y="${view.top - 2}" width="${W - px}" height="${num(view.height + 12)}"/></clipPath>`);
	fig.add(`<g clip-path="url(#av)"><g class="v"><g class="sc" transform="translate(0 ${num(asking)})">${items.join('')}</g></g></g>`);
	const glide = 320;
	track(fig, '.sc', L, 'transform', [
		[0, asking],
		[allowed + 150, asking],
		[allowed + 150 + glide, running],
		[replied, running],
		[replied + glide, answered],
		[reset, answered],
		[reset + 1, asking],
		[L, asking]
	].map(([t, v]) => [t, `translateY(${num(v)}px)`]));

	plays(fig, L, [
		['w', [[0, 3700], [back, L + 1]], { fade: 0 }],
		['r', [[3700, ran]], { fade: 0 }],
		['d', [[ran, back]], { fade: 0 }],
		['c', [[0, allowed], [reset, L + 1]], { fade: 200 }],
		['p', [[pressed, allowed]], { fade: 80, to: 0.22 }],
		['f', [[allowed + 300, reset]], { out: 0 }],
		['g', [[allowed + 300, ran]], { fade: 0 }],
		['t0', [[allowed + 300, 4800]], { fade: 0 }],
		['t1', [[4800, 5800]], { fade: 0 }],
		['t2', [[5800, ran]], { fade: 0 }],
		['k', [[ran, reset]], { fade: 0 }],
		['y', [[replied, reset]], { out: 0 }],
		['v', [[0, reset - 220], [reset + 30, L + 1]], { fade: 220 }]
	]);
	return fig;
}

// ---------------------------------------------------------------------------------------------
// It works while you are away: a weekday schedule runs on each morning of a week.

const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

function away(theme) {
	const W = 960;
	const H = 214;
	const L = 12000;
	const fig = new Figure(W, H, 'A schedule that sends Reed a message every weekday at 9:00 AM. As a week passes, Reed runs each weekday morning and is done, and the line reads: Ran today at 9:00 AM. Next run on Monday at 9:00 AM.', 's');
	const back = L - 260;
	const start = (d) => 1000 + d * 1450;
	const ran = (d) => start(d) + 800;

	const runs = DAYS.slice(0, 5).map((_, d) => [start(d) + 150, ran(d)]);
	const rests = DAYS.slice(0, 5).map((_, d) => [ran(d), d < 4 ? start(d + 1) + 150 : back]);
	fig.add(
		character(fig, theme, {
			...REED,
			x: 76,
			foot: STAGE - 16,
			r: 40,
			states: [
				{ cls: 'i', mood: 'idle', word: 'resting', tone: 'quiet' },
				{ cls: 'r', mood: 'working', word: 'running a tool', tone: 'working' },
				{ cls: 'd', mood: 'done', word: 'done', tone: 'moss', still: true }
			]
		})
	);

	const x = 196;
	const w = W - x;
	const y = 10;
	const h = H - y - 12;
	fig.add(rect(x, y, w, h, { fill: theme.panel, stroke: theme.rule, radius: 8 * K }));
	const inX = x + 18;
	fig.add(fig.runs(inX, y + 32, [
		{ text: 'Morning build check', face: 'b', fill: theme.ink, gap: 12 },
		{ text: 'Reed, weekdays at 9:00 AM', fill: theme.quiet }
	], { size: TEXT }).markup);

	const lines = [
		['l0', "Hasn't run yet. First run today at 9:00 AM.", [[0, ran(0)], [back, L + 1]]],
		['l1', 'Ran today at 9:00 AM. Next run tomorrow at 9:00 AM.', [[ran(0), ran(4)]]],
		['l2', 'Ran today at 9:00 AM. Next run on Monday at 9:00 AM.', [[ran(4), back]]]
	];
	for (const [cls, text] of lines) {
		const markup = fig.text(inX, y + 60, text, { size: SMALL, fill: theme.quiet });
		fig.add(cls === 'l2' ? shown(markup, cls) : hidden(markup, cls));
	}
	fig.add(`<path d="M${x + 1} ${y + 80.5}H${x + w - 1}" stroke="${theme.rule}"/>`);

	// The week, one column a day.
	const colW = (w - 36) / 7;
	const plan = [];
	DAYS.forEach((day, d) => {
		const cx = inX + colW * d;
		const weekday = d < 5;
		fig.add(fig.text(cx, y + 110, day, { face: 'b', size: SMALL, fill: weekday ? theme.ink : theme.faint }));
		if (!weekday) {
			fig.add(fig.text(cx, y + 136, 'No run', { size: SMALL, fill: theme.faint }));
			return;
		}
		fig.add(fig.text(cx, y + 136, '9:00 AM', { size: SMALL, fill: theme.quiet }));
		const running = `<circle cx="${num(cx + 6)}" cy="${num(y + 160)}" r="4" fill="${theme.working}"/>` + fig.text(cx + 18, y + 165.5, 'Running', { size: SMALL, fill: theme.working });
		const done = tick(cx + 6, y + 160, theme.moss) + fig.text(cx + 18, y + 165.5, 'Done', { size: SMALL, fill: theme.moss });
		fig.add(hidden(running, `u${d}`));
		fig.add(shown(done, `o${d}`));
		plan.push([`u${d}`, [runs[d]], { fade: 0 }], [`o${d}`, [[ran(d), back]], { fade: 0 }]);
	});
	// Where the week is now: a short bar under the day.
	const marks = DAYS.slice(0, 5).map((_, d) => {
		const markup = `<path d="M${num(inX + colW * d)} ${y + 118.5}h${measure(DAYS[d], 'b', SMALL)}" stroke="${theme.ink}" stroke-width="2"/>`;
		return d === 4 ? shown(markup, `n${d}`) : hidden(markup, `n${d}`);
	});
	fig.add(marks.join(''));
	DAYS.slice(0, 5).forEach((_, d) => plan.push([`n${d}`, [[d === 0 ? 0 : start(d), d < 4 ? start(d + 1) : back]], { fade: 0 }]));

	plays(fig, L, [
		['i', [[0, runs[0][0]], [back, L + 1]], { fade: 0 }],
		['r', runs, { fade: 0 }],
		['d', rests, { fade: 0 }],
		...lines.map(([cls, , when]) => [cls, when, { fade: 0 }]),
		...plan
	]);
	return fig;
}

// ---------------------------------------------------------------------------------------------
// You can talk to it while it works: a message held until the current step is done.

function talk(theme) {
	const W = 960;
	const H = 330;
	const L = 12000;
	const fig = new Figure(W, H, 'While Reed runs the tests, a message is typed and sent, and held under the conversation with the words: Reed reads this after its current step. When the step finishes, Reed takes the message up and replies.', 't');
	const back = L - 260;
	const sent = 1700;
	const tick0 = 1000;
	const stepDone = 5200;
	const taken = 5700;
	const replied = 7700;
	const reset = L - 330;

	fig.add(
		character(fig, theme, {
			...REED,
			x: 76,
			foot: 200,
			r: 40,
			states: [
				{ cls: 'r', mood: 'working', word: 'running a tool', tone: 'working', still: true },
				{ cls: 'h', mood: 'thinking', word: 'thinking', tone: 'working' },
				{ cls: 'd', mood: 'done', word: 'done', tone: 'moss' }
			]
		})
	);

	const px = 196;
	const py = 10;
	fig.add(rect(px, py, W - px, H - py - 12, { fill: theme.panel, stroke: theme.rule, radius: 8 * K }));
	const x = px + 20;
	const w = W - px - 40;

	// The conversation scrolls as the app's does: what is newest sits just above the message box.
	const view = { top: py + 18, height: 186 };
	const items = [];
	const ask = message(fig, theme, x, 0, { who: 'You', yours: true, lines: ['Fix the flaky reconnect test in gateway-client.', "Don't change the public API."] });
	items.push(ask.markup);
	const sayY = ask.height + 16;
	const say = message(fig, theme, x, sayY, { who: 'Reed', lines: ['The test fails when the socket closes during the replay window.'] });
	items.push(say.markup);
	const rowY = sayY + say.height + 14;
	const row = toolRow(fig, theme, x, rowY, w, { command: 'terminal: pnpm test gateway -- --repeat 20' });
	items.push(row.markup);
	items.push(shown(overRow(fig, theme, row, { mark: 'running' }), 'g'));
	['0:41', '0:42', '0:43', '0:44'].forEach((time, i) => items.push((i === 0 ? shown : hidden)(overRow(fig, theme, row, { time }), `c${i}`)));
	items.push(hidden(overRow(fig, theme, row, { mark: 'ok', result: '20 of 20 passed', time: '44.1 s' }), 'k'));

	// The held message. Its words are dimmed until the bot takes it up.
	const heldY = rowY + ROW + 20;
	const held = message(fig, theme, x, heldY, { who: 'You', yours: true, lines: ['Leave the retry timings as they are.'], note: 'Reed reads this after its current step.' });
	items.push(shown(held.markup, 'm'));
	fig.css.push('.m .body{opacity:.6}');
	// The reply takes the note's place, which is gone by the time it comes.
	const replyY = heldY + held.height - 22 + 16;
	const reply = message(fig, theme, x, replyY, { who: 'Reed', lines: ['Done. The retry timings are as they were, and 20 of 20 runs pass.'] });
	items.push(hidden(reply.markup, 'y'));

	const at = (bottom) => view.top + view.height - bottom;
	const first = at(rowY + ROW);
	const middle = at(heldY + held.height);
	// At the end the tool row heads the view, with the room left shared above and below.
	const last = view.top + (view.height - (replyY + reply.height - rowY)) / 2 - rowY;
	fig.add(`<clipPath id="tv"><rect x="${px}" y="${view.top - 2}" width="${W - px}" height="${view.height + 10}"/></clipPath>`);
	fig.add(`<g clip-path="url(#tv)"><g class="v"><g class="sc" transform="translate(0 ${num(middle)})">${items.join('')}</g></g></g>`);
	const glide = 300;
	track(fig, '.sc', L, 'transform', [
		[0, first],
		[sent, first],
		[sent + glide, middle],
		[replied, middle],
		[replied + glide, last],
		[reset, last],
		[reset + 1, first],
		[L, first]
	].map(([t, y]) => [t, `translateY(${num(y)}px)`]));

	// The message box, with the message typed and then sent.
	const boxY = view.top + view.height + 14;
	const boxH = 74;
	fig.add(rect(x, boxY, w, boxH, { stroke: theme.control }));
	const typed = fig.text(x + 14, boxY + 28, 'Leave the retry timings as they are.', { size: TEXT, fill: theme.ink });
	const empty = fig.text(x + 14, boxY + 28, 'Message Reed', { size: TEXT, fill: theme.faint });
	fig.add(hidden(typed, 'e'));
	fig.add(shown(empty, 'b'));
	const hint = (text) => fig.text(x + w - 14, boxY + boxH - 16, text, { size: SMALL, fill: theme.quiet, anchor: 'end' });
	fig.add(shown(hint('Enter sends. Reed reads it after its current step.'), 'q'));
	fig.add(hidden(hint('Enter sends. Shift+Enter adds a line.'), 'z'));

	plays(fig, L, [
		['r', [[0, stepDone], [back, L + 1]], { fade: 0 }],
		['h', [[stepDone, replied]], { fade: 0 }],
		['d', [[replied, back]], { fade: 0 }],
		['g', [[0, stepDone], [reset, L + 1]], { fade: 0 }],
		['c0', [[0, tick0], [reset, L + 1]], { fade: 0 }],
		['c1', [[tick0, tick0 + 1400]], { fade: 0 }],
		['c2', [[tick0 + 1400, tick0 + 2800]], { fade: 0 }],
		['c3', [[tick0 + 2800, stepDone]], { fade: 0 }],
		['k', [[stepDone, reset]], { fade: 0 }],
		['m', [[sent, reset]], { fade: 240, out: 0 }],
		['y', [[replied, reset]], { fade: 240, out: 0 }],
		['v', [[0, reset - 220], [reset + 30, L + 1]], { fade: 220 }],
		['e', [[0, sent], [back, L + 1]], { fade: 0 }],
		['b', [[sent, back]], { fade: 0 }],
		['q', [[0, replied], [back, L + 1]], { fade: 0 }],
		['z', [[replied, back]], { fade: 0 }]
	]);
	spans(fig, '.m .body', L, [[taken, reset]], { from: 0.6, to: 1, fade: 300, out: 0 });
	spans(fig, '.m .note', L, [[0, taken], [reset, L + 1]], { fade: 300, out: 300 });
	return fig;
}

// ---------------------------------------------------------------------------------------------

function write(name, build) {
	for (const theme of Object.values(THEMES)) {
		const fig = build(theme);
		const subsets = {};
		const keys = Object.keys(fig.used).filter((k) => fig.used[k].size > 0);
		const answer = python({ subsets: keys.map((k) => ({ font: FACES[k].file, text: [...fig.used[k]].sort().join('') })) }).subsets;
		keys.forEach((k, i) => (subsets[k] = answer[i]));
		const file = join(OUT, `${name}-${theme.name}.svg`);
		writeFileSync(file, fig.render(subsets));
		console.log(`wrote ${file}`);
	}
}

mkdirSync(OUT, { recursive: true });
write('hero', hero);
write('asks', asks);
write('away', away);
write('talk', talk);
