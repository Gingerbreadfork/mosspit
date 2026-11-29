// Words for prices, turn costs and spend. Amounts arrive already formatted by the core.

import { clockTime } from './fact';
import type { Billing, SpendView, TurnUsageView } from './index';

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

export const BILLING_NAMES: Record<Billing, string> = {
	metered: 'Charged per token',
	subscription: 'Covered by a subscription',
	local: 'Runs on my own hardware'
};

/** A token count with thousands separators, or a dash when the backend gave none. */
export function tokenCount(count: number | null): string {
	return count === null ? '–' : count.toLocaleString('en-US');
}

/** What a turn cost, in words. */
export function costWords(turn: TurnUsageView): string {
	switch (turn.cost.type) {
		case 'known':
			return turn.cost.billing === 'local' ? `${turn.amount_text}, own hardware` : (turn.amount_text ?? '');
		case 'subscription':
			return 'covered by a subscription';
		case 'unknown':
			return hasTokens(turn) ? 'no price set' : 'no token counts';
	}
}

/** Whether a turn is unpriced only because no price matches its model. */
export function needsPrice(turn: TurnUsageView): boolean {
	return turn.cost.type === 'unknown' && hasTokens(turn);
}

function hasTokens(turn: TurnUsageView): boolean {
	return turn.usage.input_tokens !== null && turn.usage.output_tokens !== null;
}

/** The model of the newest turn that has no price, if any. */
export function unpricedModel(turns: TurnUsageView[]): string | null | undefined {
	return turns.find(needsPrice)?.model;
}

/** A spend line such as "Today $1.12, 2 turns with no price". */
export function spendText(prefix: string, spend: SpendView): string {
	const n = spend.unknown_turns;
	const unknown = n > 0 ? `, ${n} ${n === 1 ? 'turn' : 'turns'} with no price` : '';
	return `${prefix} ${spend.known_text}${unknown}`;
}

/** The day's spend at the foot of the rail: the amount first, then any turns with no price. */
export function todaySpend(spend: SpendView): { amount: string; unpriced: string } {
	const n = spend.unknown_turns;
	return {
		amount: `${spend.known_text} today`,
		unpriced: n > 0 ? `, ${n} ${n === 1 ? 'turn' : 'turns'} with no price` : ''
	};
}

/** When a turn ran: HH:MM today, with the date in front on any other day. */
export function turnTime(ms: number, nowMs: number): string {
	if (startOfDay(ms) === startOfDay(nowMs)) return clockTime(ms);
	const date = new Date(ms);
	return `${date.getDate()} ${MONTHS[date.getMonth()]} ${clockTime(ms)}`;
}

/** Local midnight at the start of the day that contains `ms`. */
export function startOfDay(ms: number): number {
	const date = new Date(ms);
	date.setHours(0, 0, 0, 0);
	return date.getTime();
}

/** Local midnight at the end of the day that contains `ms`. */
export function nextMidnight(ms: number): number {
	const date = new Date(ms);
	date.setHours(24, 0, 0, 0);
	return date.getTime();
}
