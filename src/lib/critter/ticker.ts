// Runs the face clock: ten ticks a second while the window is focused, a quarter of that while
// it is only visible, and none while it is hidden or the person has asked for less motion.

import { Clock, FRAME_MS, QUIET_TICK_MS, TICK_MS, type Face } from './clock';

export const clock = new Clock(true);

let timer: ReturnType<typeof setInterval> | undefined;
let frames: ReturnType<typeof setTimeout> | undefined;
let rate = 0;
let watching = false;

/** Draws the faces that are easing, a frame at a time, until none is. */
function ease() {
	if (frames !== undefined || !clock.gliding) return;
	const step = () => {
		frames = clock.frame(performance.now()) ? setTimeout(step, FRAME_MS) : undefined;
	};
	frames = setTimeout(step, FRAME_MS);
}

function still(): boolean {
	return document.hidden || window.matchMedia('(prefers-reduced-motion: reduce)').matches || clock.faces.size === 0;
}

/** Starts, slows or stops the clock to suit the window. */
function retime() {
	if (still()) {
		clearInterval(timer);
		timer = undefined;
		rate = 0;
		if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) clock.reset();
		return;
	}
	const focused = document.hasFocus();
	const want = focused ? TICK_MS : QUIET_TICK_MS;
	if (timer !== undefined && rate === want) return;
	clearInterval(timer);
	rate = want;
	timer = setInterval(() => {
		clock.tick(performance.now(), rate === TICK_MS);
		ease();
	}, want);
}

function watch() {
	if (watching) return;
	watching = true;
	document.addEventListener('visibilitychange', retime);
	window.addEventListener('focus', retime);
	window.addEventListener('blur', retime);
	window.addEventListener('resize', () => clock.remeasure());
	window.matchMedia('(prefers-reduced-motion: reduce)').addEventListener('change', retime);
	if (import.meta.env.DEV) (window as unknown as { faceClock: Clock }).faceClock = clock;
}

/** Lets the clock move a face. Returns the function that lets it go. */
export function join(face: Face): () => void {
	if (typeof window === 'undefined') return () => {};
	watch();
	clock.add(face);
	retime();
	return () => {
		clock.remove(face);
		retime();
	};
}

/** The pointer is over the list. */
export function point(x: number, y: number) {
	clock.point(x, y, performance.now());
}

export function leave() {
	clock.leave(performance.now());
}

/** The pointer is on this bot's row, or on no row. */
export function hover(id: string | null) {
	clock.hover(id, performance.now());
}

/** The list has scrolled, so the faces are measured again. */
export function remeasure() {
	clock.remeasure();
}
