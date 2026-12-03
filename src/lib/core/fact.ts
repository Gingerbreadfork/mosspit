// The short fact on the right of a bot's row, built from its state.

import type { BotView, RequestView, RunState } from './index';

export type FactTone = 'waiting' | 'stuck' | '';

export interface Fact {
	text: string;
	/** A running time or a clock time shown after the text, which is never cut. */
	time?: string;
	tone: FactTone;
}

/** Details longer than this are cut so the bot's name keeps its room. */
export const DETAIL_LIMIT = 40;

/** Whether a bot is in the middle of a turn. */
export function isActive(state: RunState): boolean {
	return state === 'thinking' || state === 'tool' || state === 'waiting';
}

/** Whether the row's fact counts up and needs the shared ticker. */
export function isTimed(state: RunState): boolean {
	return state === 'thinking' || state === 'tool';
}

/** Elapsed time as m:ss. Minutes keep counting past an hour. */
export function elapsed(fromMs: number, nowMs: number): string {
	const seconds = Math.max(0, Math.floor((nowMs - fromMs) / 1000));
	const m = Math.floor(seconds / 60);
	const s = seconds % 60;
	return `${m}:${String(s).padStart(2, '0')}`;
}

let twelveHour = false;

/** Says which clock times are written on. The app sets it once, from the system's own habit. */
export function setTwelveHour(value: boolean) {
	twelveHour = value;
}

/** A time of day: "09:05" on a 24-hour clock, "9:05 AM" on a 12-hour one. */
export function clockText(hour: number, minute: number, hour12 = twelveHour): string {
	const mm = String(minute).padStart(2, '0');
	if (!hour12) return `${String(hour).padStart(2, '0')}:${mm}`;
	return `${hour % 12 === 0 ? 12 : hour % 12}:${mm} ${hour < 12 ? 'AM' : 'PM'}`;
}

/** A moment's local time of day, on the clock the system uses. */
export function clockTime(ms: number): string {
	const date = new Date(ms);
	return clockText(date.getHours(), date.getMinutes());
}

/** Puts a detail on one line and cuts it with an ellipsis when it is long. */
export function shorten(text: string, limit = DETAIL_LIMIT): string {
	const line = text.replace(/\s+/g, ' ').trim();
	return line.length > limit ? `${line.slice(0, limit - 1).trimEnd()}…` : line;
}

export interface RequestFact {
	text: string;
	/** True when the text is a command, which is set in the code face. */
	code: boolean;
}

/**
 * What a waiting row says about its request: the command itself, or the question asked. Null
 * when the request has neither, and the bot's own detail stands.
 */
export function requestFact(request: Pick<RequestView, 'kind' | 'summary' | 'command'> | undefined): RequestFact | null {
	if (!request) return null;
	if (request.kind === 'approval') {
		const lines = (request.command ?? '').split('\n').filter((line) => line.trim() !== '');
		if (lines.length === 0) return null;
		return { text: shorten(lines.length > 1 ? `${lines[0]} …` : lines[0]), code: true };
	}
	const question = request.summary.replace(/^asks:\s*/, '').trim();
	return question && question !== request.summary.trim() ? { text: shorten(question), code: false } : null;
}

export function fact(
	bot: Pick<BotView, 'state' | 'state_since_ms' | 'detail' | 'stopping'>,
	nowMs: number
): Fact {
	const detail = bot.detail ? shorten(bot.detail) : '';
	if (bot.stopping && isActive(bot.state)) return { text: 'stopping', tone: '' };
	switch (bot.state) {
		case 'waiting':
			return { text: detail || 'needs you', tone: 'waiting' };
		case 'thinking':
			return { text: 'thinking', time: elapsed(bot.state_since_ms, nowMs), tone: '' };
		case 'tool':
			return { text: 'running a tool', time: elapsed(bot.state_since_ms, nowMs), tone: '' };
		case 'error':
			return { text: detail || 'stuck', tone: 'stuck' };
		case 'stop_unconfirmed':
			return { text: 'stop not confirmed', tone: 'stuck' };
		case 'done':
			return { text: 'done', time: clockTime(bot.state_since_ms), tone: '' };
		case 'idle':
			return { text: '', tone: '' };
	}
}
