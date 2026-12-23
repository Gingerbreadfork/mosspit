// The editor's scratch conversation: opened on the first send, closed by Start over or by leaving.

import * as core from './core/api';
import type { AgentSettings, Answer, BotView, CodexSettings, SessionId, ViewUpdate } from './core/index';
import { applyNumbered, type ThreadState } from './core/patches';
import { toError } from './errors';

interface Trial {
	id: SessionId | null;
	/** The trial's row, for its run state. */
	row: BotView | null;
	thread: ThreadState | null;
	/** What the open trial runs on, as `runsOn` writes it. */
	on: string;
	/** True from pressing Send until the core accepts the message. */
	sending: boolean;
	error: string;
	/** The role and instructions of the last message sent. */
	last: { role: string; instructions: string } | null;
}

export interface TrialDraft {
	name: string;
	role: string;
	instructions: string;
	/** Where a trial on Codex works and what it may do. */
	codex?: CodexSettings | null;
	/** Where a trial on an agent works and the options it uses. */
	agent?: AgentSettings | null;
}

export const trial = $state<Trial>({ id: null, row: null, thread: null, on: '', sending: false, error: '', last: null });

/** Bumped whenever the trial is thrown away, so replies for an older one are ignored. */
let generation = 0;
/** Requests whose answer is on its way to the core. */
const answering = new Set<string>();
/** The request the core took an answer for, while it still waits. */
let answered: string | null = null;

/** A key for the trial's waiting request. */
function waitingKey(): string | null {
	const request = trial.thread?.request;
	return trial.id && request ? `${trial.id}/${request.id}` : null;
}

/** A key for what a trial runs on, to notice when the editor's choice changes. */
export function runsOn(
	backend: string,
	handle: string,
	model: string | null,
	codex: CodexSettings | null = null,
	agent: AgentSettings | null = null
): string {
	const place = codex ? `\n${codex.folder}\n${codex.access}\n${codex.effort}` : '';
	const options = agent ? Object.entries(agent.options).sort(([a], [b]) => a.localeCompare(b)) : [];
	const onAgent = agent ? `\n${agent.folder}\n${JSON.stringify(options)}` : '';
	return `${backend}\n${handle}\n${model ?? ''}${place}${onAgent}`;
}

export function isTrial(session: SessionId): boolean {
	return trial.id !== null && trial.id === session;
}

export function trialRow(row: BotView) {
	if (isTrial(row.conversation)) trial.row = row;
}

export function trialThread(update: Extract<ViewUpdate, { type: 'thread' }>) {
	if (!isTrial(update.session) || !trial.thread) return;
	trial.thread = applyNumbered(trial.thread, update.seq, update.patches) ?? trial.thread;
	if (answered !== waitingKey()) answered = null;
}

export function trialRunning(): boolean {
	const state = trial.row?.state;
	return trial.sending || state === 'thinking' || state === 'tool' || state === 'waiting' || state === 'stop_unconfirmed';
}

/** Sends a message with the draft, opening a trial first when there is none. Returns whether the core took it. */
export async function sendTrial(
	backend: string,
	handle: string,
	model: string | null,
	draft: TrialDraft,
	text: string
): Promise<boolean> {
	const at = generation;
	trial.error = '';
	trial.sending = true;
	try {
		if (!trial.id) {
			const view = await core.trialOpen(backend, handle, model);
			if (at !== generation) {
				core.trialClose(view.bot.conversation).catch(() => {});
				return false;
			}
			trial.id = view.bot.conversation;
			trial.row = view.bot;
			trial.on = runsOn(backend, handle, model, draft.codex ?? null, draft.agent ?? null);
			trial.thread = {
				items: view.thread.items,
				request: view.thread.request,
				draft: '',
				loaded: true,
				lastSeq: view.thread.last_seq,
				lastTurn: view.thread.last_turn,
				waiting: [],
				waitingRev: 0,
				attachments: []
			};
		}
		await core.trialSend(trial.id, { ...draft, model }, text);
		if (at !== generation) return false;
		trial.last = { role: draft.role, instructions: draft.instructions };
		return true;
	} catch (error) {
		if (at === generation) trial.error = toError(error).message;
		return false;
	} finally {
		if (at === generation) trial.sending = false;
	}
}

/** Closes the trial and clears its conversation. */
export function resetTrial() {
	generation += 1;
	const id = trial.id;
	Object.assign(trial, { id: null, row: null, thread: null, on: '', sending: false, error: '', last: null });
	// The trial goes either way, and nothing is left on screen to report a failure on.
	if (id) core.trialClose(id).catch(() => {});
}

export async function stopTrial() {
	if (!trial.id) return;
	try {
		await core.stop(trial.id);
	} catch (error) {
		trial.error = toError(error).message;
	}
}

/** Answers the trial's waiting request. A second answer to the same request is ignored. */
export async function answerTrial(choice: Answer) {
	const id = trial.id;
	const request = trial.thread?.request;
	const key = waitingKey();
	if (!id || !request || !key || key === answered || answering.has(key)) return;
	answering.add(key);
	try {
		await core.answer(id, request.id, choice);
		if (key === waitingKey()) answered = key;
	} catch (error) {
		if (isTrial(id)) trial.error = toError(error).message;
	} finally {
		answering.delete(key);
	}
}
