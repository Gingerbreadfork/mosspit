// The person's choice of how faces move, kept in localStorage.

import { setStageChoice } from './critter/smooth';
import { MOTION_KEY, readMotion, type FaceMotion } from './motion';

function stored(): string | null {
	try {
		return localStorage.getItem(MOTION_KEY);
	} catch {
		return null;
	}
}

export const motion = $state<{ choice: FaceMotion }>({ choice: readMotion(stored()) });

setStageChoice(motion.choice);

export function setMotion(choice: FaceMotion) {
	motion.choice = choice;
	setStageChoice(choice);
	try {
		localStorage.setItem(MOTION_KEY, choice);
	} catch {
		// The choice still holds until the app closes.
	}
}
