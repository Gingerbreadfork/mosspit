// Rules and words for a bot's conversations: starting one, switching, and the History rows.

import { turnTime } from './core/cost';
import type { ConversationView, RunState } from './core/index';

/** Whether a turn is running, so the core refuses to start or open another conversation. */
export function isBusy(state: RunState): boolean {
	return state === 'thinking' || state === 'tool' || state === 'waiting' || state === 'stop_unconfirmed';
}

/** The core's sentence for refusing a switch, or null when the bot is at rest. */
export function busyReason(name: string, state: RunState): string | null {
	if (!isBusy(state)) return null;
	return state === 'waiting'
		? `${name} is waiting on you in this conversation.`
		: `${name} is still working on this conversation.`;
}

/** The line under the History tab's button while the bot is busy. */
export function busyNote(name: string, state: RunState): string | null {
	if (!isBusy(state)) return null;
	const doing = state === 'waiting' ? 'is waiting on you in' : 'is working on';
	return `${name} ${doing} the open conversation. Others can be opened when it is done.`;
}

export interface NewConversation {
	enabled: boolean;
	/** Why it is disabled, for the button's title. Null when it is enabled or the conversation is empty. */
	reason: string | null;
}

/** Whether a new conversation can be started. The core does nothing while the open one is empty. */
export function newConversation(name: string, state: RunState, empty: boolean): NewConversation {
	const reason = busyReason(name, state);
	if (reason) return { enabled: false, reason };
	return { enabled: !empty, reason: null };
}

/** Whether the open conversation has nothing in it yet. */
export function isEmptyConversation(title: string, items: number): boolean {
	return title === '' && items === 0;
}

export type StateTone = 'live' | 'waiting' | 'stuck';

/** A conversation's state in words for its row, or null when it is resting. */
export function stateWords(state: RunState): { text: string; tone: StateTone } | null {
	switch (state) {
		case 'thinking':
		case 'tool':
			return { text: 'working', tone: 'live' };
		case 'waiting':
			return { text: 'waiting on you', tone: 'waiting' };
		case 'error':
		case 'stop_unconfirmed':
			return { text: 'stuck', tone: 'stuck' };
		default:
			return null;
	}
}

export interface Row {
	title: string;
	/** True when the conversation has no title yet and reads "New conversation". */
	untitled: boolean;
	time: string;
	state: { text: string; tone: StateTone } | null;
	/** Whether it can be deleted now. */
	deletable: boolean;
}

/** What a History row shows. */
export function row(conversation: Pick<ConversationView, 'title' | 'updated_at_ms' | 'state'>, nowMs: number): Row {
	return {
		title: conversation.title || 'New conversation',
		untitled: !conversation.title,
		time: turnTime(conversation.updated_at_ms, nowMs),
		state: stateWords(conversation.state),
		deletable: !isBusy(conversation.state)
	};
}

/** The question asked before a bot and all its conversations are deleted. */
export function deleteBotQuestion(name: string, conversations: number): string {
	return conversations === 1
		? `Delete ${name} and its conversation?`
		: `Delete ${name} and its ${conversations} conversations?`;
}
