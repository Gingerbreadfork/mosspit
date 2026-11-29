// Which bots are pleased right now, and the pause for a hidden window.

import { CHEER_MS, CHEER_REST_MS, cheerFor, type Cheer } from './alive';

/** Which bots are pleased right now, by bot id. */
export const alive = $state<{ cheers: Record<string, Cheer> }>({ cheers: {} });

interface Seen {
	state: string;
	worked: number;
	strained: boolean;
	cheeredAt: number;
}

const seen = new Map<string, Seen>();

/**
 * Looks at the bots' rows after a change and makes a bot pleased for a moment when one of its
 * tool calls has just worked.
 */
export function noteProgress(bots: readonly { id: string; state: string; worked: number; strained: boolean }[]) {
	const now = Date.now();
	for (const bot of bots) {
		const before = seen.get(bot.id);
		const cheer = cheerFor(before, bot);
		const rested = !before || now - before.cheeredAt >= CHEER_REST_MS;
		const cheers = cheer !== null && (cheer === 'relief' || rested);
		seen.set(bot.id, { state: bot.state, worked: bot.worked, strained: bot.strained, cheeredAt: cheers ? now : (before?.cheeredAt ?? 0) });
		if (!cheers) continue;
		alive.cheers[bot.id] = cheer;
		setTimeout(() => {
			if (seen.get(bot.id)?.cheeredAt === now) delete alive.cheers[bot.id];
		}, CHEER_MS[cheer]);
	}
	for (const id of seen.keys()) {
		if (!bots.some((bot) => bot.id === id)) seen.delete(id);
	}
}

/**
 * Marks the root with `window-hidden` while the window cannot be seen, which pauses every
 * animation. Returns the function that stops watching.
 */
export function pauseWhenHidden(): () => void {
	if (typeof document === 'undefined') return () => {};
	const root = document.documentElement;
	const mark = () => root.classList.toggle('window-hidden', document.hidden);
	mark();
	document.addEventListener('visibilitychange', mark);
	return () => {
		document.removeEventListener('visibilitychange', mark);
		root.classList.remove('window-hidden');
	};
}
