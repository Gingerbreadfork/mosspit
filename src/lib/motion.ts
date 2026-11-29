// How the bots' faces move, kept in localStorage, and when the smooth ways hold them still.

export type FaceMotion = 'here' | 'always' | 'steps';

export const MOTION_KEY = 'mosspit.face-motion';

export const MOTION_CHOICES: readonly { value: FaceMotion; label: string; hint: string }[] = [
	{
		value: 'here',
		label: "Smooth while you're here",
		hint: 'Faces move smoothly while you use Mosspit and rest when you step away. Uses power only while they move.'
	},
	{
		value: 'always',
		label: 'Always smooth',
		hint: 'Faces move smoothly whenever the window is in front. Uses the most power.'
	},
	{
		value: 'steps',
		label: 'In steps',
		hint: 'Faces hold each pose for a moment, then step to the next. Uses a little power all the time.'
	}
];

/** The stored choice, or smooth while you're here when nothing usable is stored. */
export function readMotion(stored: string | null): FaceMotion {
	return stored === 'always' || stored === 'steps' ? stored : 'here';
}

/** How long after the last press or move of the pointer the faces keep moving. */
export const IDLE_MS = 20_000;
/** How long a bot's change of state keeps the faces moving. */
export const CHANGE_MS = 5_000;

export interface Moment {
	now: number;
	hidden: boolean;
	focused: boolean;
	/** The person asked for less motion. */
	reduced: boolean;
	/** When the pointer last moved or a key was last pressed in the window. */
	input: number;
	/** When a bot's state last changed. */
	change: number;
}

/** Whether faces move smoothly at this moment. Never for the stepped choice, which has its own clock. */
export function smoothNow(choice: FaceMotion, m: Moment): boolean {
	if (choice === 'steps' || m.hidden || m.reduced || !m.focused) return false;
	if (choice === 'always') return true;
	return m.now - m.input < IDLE_MS || m.now - m.change < CHANGE_MS;
}

/** How long until the faces may come to rest by themselves, or null if only an event can stop them. */
export function restsIn(choice: FaceMotion, m: Moment): number | null {
	if (choice !== 'here' || !smoothNow(choice, m)) return null;
	return Math.max(m.input + IDLE_MS, m.change + CHANGE_MS) - m.now;
}
