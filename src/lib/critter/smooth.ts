// Runs the smooth stage in the window: tells it when the person uses Mosspit and when the window
// changes, and hands it the faces.

import type { FaceMotion } from '../motion';
import { Stage, type StageFace } from './stage';

const reducedQuery = () => window.matchMedia('(prefers-reduced-motion: reduce)');

export const stage = new Stage({
	now: () => performance.now(),
	random: Math.random,
	hidden: () => document.hidden,
	focused: () => document.hasFocus(),
	reduced: () => reducedQuery().matches,
	current: (target, property) => getComputedStyle(target as Element)[property],
	later: (fn, ms) => setTimeout(fn, ms),
	cancel: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout> | undefined)
});

let watching = false;

function watch() {
	if (watching) return;
	watching = true;
	const input = () => stage.noteInput();
	const refresh = () => stage.refresh();
	for (const name of ['pointermove', 'pointerdown', 'keydown', 'wheel'] as const) {
		window.addEventListener(name, input, { capture: true, passive: true });
	}
	window.addEventListener('focus', refresh);
	window.addEventListener('blur', refresh);
	document.addEventListener('visibilitychange', refresh);
	window.addEventListener('resize', () => stage.remeasure());
	reducedQuery().addEventListener('change', refresh);
	if (import.meta.env.DEV) (window as unknown as { faceStage: Stage }).faceStage = stage;
}

/** Lets the stage move a face. Returns how to tell it the face was drawn again, and how to let it go. */
export function joinStage(face: StageFace): { update(face: StageFace): void; leave(): void } {
	watch();
	let shown = face;
	stage.add(face);
	return {
		update(next) {
			stage.update(next, shown);
			shown = next;
		},
		leave() {
			stage.remove(shown);
		}
	};
}

export function setStageChoice(choice: FaceMotion) {
	stage.setChoice(choice);
}
