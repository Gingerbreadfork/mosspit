import type { RunState } from './core/index';
import type { Mood } from './critter/draw';

export const MOOD_FOR: Record<RunState, Mood> = {
	idle: 'idle',
	thinking: 'thinking',
	tool: 'working',
	waiting: 'needs',
	done: 'done',
	error: 'error',
	stop_unconfirmed: 'unsure'
};

/**
 * The face a bot wears. One that is still working after a tool call failed is grinding:
 * frustrated, and pushing on. One whose tool call has just worked is pleased for a moment.
 */
export function moodOf(bot: { state: RunState; strained: boolean }, pleased = false): Mood {
	const working = bot.state === 'thinking' || bot.state === 'tool';
	if (!working) return MOOD_FOR[bot.state];
	if (bot.strained) return 'grinding';
	return pleased ? 'pleased' : MOOD_FOR[bot.state];
}

/** The list groups, in the order they appear. */
export const GROUPS = [
	{ label: 'Waiting on you', states: ['waiting'] },
	{ label: 'Working', states: ['thinking', 'tool'] },
	{ label: 'Stuck', states: ['error', 'stop_unconfirmed'] },
	{ label: 'Resting', states: ['done', 'idle'] }
] as const satisfies readonly { label: string; states: readonly RunState[] }[];

export function inGroup(states: readonly RunState[], state: RunState): boolean {
	return states.includes(state);
}
