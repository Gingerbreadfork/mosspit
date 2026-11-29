// The optional interview in the bot editor: its steps, what each call is sent, and what a used draft does.

import type { InterviewAnswer, InterviewContext, InterviewDraft, InterviewQuestion } from './core/index';
import { INSTRUCTIONS_LENGTH, ROLE_LENGTH, tidyRole, wordCount } from './identity';

/** What the editor holds when a call is made. */
export interface EditorNow {
	backend: string;
	model: string | null;
	name: string;
	role: string;
	instructions: string;
}

export type Line =
	| { id: number; kind: 'bot'; text: string; at: number }
	/** An empty text means the question was skipped. */
	| { id: number; kind: 'you'; text: string; at: number }
	| { id: number; kind: 'error'; text: string; at: number }
	| { id: number; kind: 'draft'; draft: InterviewDraft; at: number };

/** Where Stop goes back to: the state before the call and the text to put back in the composer. */
export interface Back {
	state: InterviewState;
	text: string;
}

export type Step =
	| { kind: 'goal' }
	| { kind: 'asking'; back: Back }
	| { kind: 'question' }
	| { kind: 'drafting'; back: Back }
	| { kind: 'draft' }
	| { kind: 'failed'; call: 'questions' | 'draft' };

export interface InterviewState {
	step: Step;
	lines: Line[];
	nextId: number;
	goal: string;
	/** The batch being asked and the position in it. */
	questions: InterviewQuestion[];
	index: number;
	answers: InterviewAnswer[];
	draft: InterviewDraft | null;
	/** The role and instructions to send instead of the editor's, once a draft has been asked to improve. */
	base: InterviewDraft | null;
}

export function firstLine(role: string, instructions: string): string {
	return role.trim() || instructions.trim()
		? 'I already have a role. What should change, or what else should I help with?'
		: 'What should I help you with? A sentence or two is enough.';
}

type DistributiveOmit<T, K extends keyof T> = T extends unknown ? Omit<T, K> : never;

function add(state: InterviewState, line: DistributiveOmit<Line, 'id'>): InterviewState {
	return { ...state, lines: [...state.lines, { ...line, id: state.nextId } as Line], nextId: state.nextId + 1 };
}

export function start(editor: Pick<EditorNow, 'role' | 'instructions'>, now = Date.now()): InterviewState {
	const empty: InterviewState = {
		step: { kind: 'goal' },
		lines: [],
		nextId: 0,
		goal: '',
		questions: [],
		index: 0,
		answers: [],
		draft: null,
		base: null
	};
	return add(empty, { kind: 'bot', text: firstLine(editor.role, editor.instructions), at: now });
}

/** True while a call is running. */
export function busy(state: InterviewState): boolean {
	return state.step.kind === 'asking' || state.step.kind === 'drafting';
}

/** The person's goal, which starts the first call. Empty text is ignored. */
export function sendGoal(state: InterviewState, text: string, now = Date.now()): InterviewState {
	const goal = text.trim();
	if (state.step.kind !== 'goal' || !goal) return state;
	const next = add({ ...state, goal }, { kind: 'you', text: goal, at: now });
	return { ...next, step: { kind: 'asking', back: { state, text } } };
}

/** What the next call is sent. */
export function contextFor(state: InterviewState, editor: EditorNow): InterviewContext {
	const current = state.base ?? { role: editor.role, instructions: editor.instructions };
	return {
		backend: editor.backend,
		model: editor.model,
		name: editor.name,
		goal: state.goal,
		role: current.role,
		instructions: current.instructions,
		answers: state.answers
	};
}

/** Shows the first of the new questions, or goes straight to the draft when there are none. */
export function gotQuestions(state: InterviewState, questions: InterviewQuestion[], now = Date.now()): InterviewState {
	if (state.step.kind !== 'asking') return state;
	const asked = questions.filter((q) => q.question.trim() !== '');
	if (asked.length === 0) return { ...state, step: { kind: 'drafting', back: state.step.back } };
	const next = add({ ...state, questions: asked, index: 0 }, { kind: 'bot', text: asked[0].question, at: now });
	return { ...next, step: { kind: 'question' } };
}

export function currentQuestion(state: InterviewState): InterviewQuestion | null {
	return state.step.kind === 'question' ? (state.questions[state.index] ?? null) : null;
}

/** Records an answer, where an empty one is a skip, and moves to the next question or the draft. */
export function answer(state: InterviewState, text: string, now = Date.now()): InterviewState {
	const question = currentQuestion(state);
	if (!question) return state;
	const reply = text.trim();
	let next = add(
		{ ...state, answers: [...state.answers, { question: question.question, answer: reply }] },
		{ kind: 'you', text: reply, at: now }
	);
	const index = state.index + 1;
	if (index >= state.questions.length) return { ...next, step: { kind: 'drafting', back: { state, text } } };
	next = add({ ...next, index }, { kind: 'bot', text: state.questions[index].question, at: now });
	return next;
}

/** Answers with one of the question's choices. Stopping the call that follows leaves the composer empty. */
export function choose(state: InterviewState, choice: string, now = Date.now()): InterviewState {
	const next = answer(state, choice, now);
	if (next.step.kind !== 'drafting') return next;
	return { ...next, step: { ...next.step, back: { ...next.step.back, text: '' } } };
}

/** Shows a new draft at the end of the transcript, in place of an earlier one. */
export function gotDraft(state: InterviewState, draft: InterviewDraft, now = Date.now()): InterviewState {
	if (state.step.kind !== 'drafting') return state;
	const tidy = { role: clipRole(draft.role), instructions: draft.instructions.trim().slice(0, INSTRUCTIONS_LENGTH) };
	const kept = { ...state, lines: state.lines.filter((l) => l.kind !== 'draft'), draft: tidy };
	return { ...add(kept, { kind: 'draft', draft: tidy, at: now }), step: { kind: 'draft' } };
}

/** Asks for more questions, sending the draft as the current role and instructions. */
export function askMore(state: InterviewState): InterviewState {
	if (state.step.kind !== 'draft' || !state.draft) return state;
	return { ...state, base: state.draft, step: { kind: 'asking', back: { state, text: '' } } };
}

export function failed(state: InterviewState, message: string, now = Date.now()): InterviewState {
	if (!busy(state)) return state;
	const call = state.step.kind === 'asking' ? 'questions' : 'draft';
	return { ...add(state, { kind: 'error', text: message, at: now }), step: { kind: 'failed', call } };
}

/** Repeats the call that failed. */
export function retry(state: InterviewState): InterviewState {
	if (state.step.kind !== 'failed') return state;
	const back = { state, text: '' };
	return { ...state, step: state.step.call === 'questions' ? { kind: 'asking', back } : { kind: 'drafting', back } };
}

/** Goes back to just before the running call, with what the person had typed. */
export function stop(state: InterviewState): Back {
	if (state.step.kind === 'asking' || state.step.kind === 'drafting') return state.step.back;
	return { state, text: '' };
}

export function workingText(state: InterviewState): string {
	if (state.step.kind === 'asking') return 'Thinking about what to ask…';
	if (state.step.kind === 'drafting') return 'Writing a draft…';
	return '';
}

export function placeholder(state: InterviewState, name: string): string {
	if (state.step.kind === 'goal') return `Say what you want ${name} to do`;
	const question = currentQuestion(state);
	if (question) return question.choices.length > 0 ? 'Or answer in your own words' : 'Your answer';
	return '';
}

/** "Question 2 of 4", or empty outside a question. */
export function progress(state: InterviewState): string {
	return currentQuestion(state) ? `Question ${state.index + 1} of ${state.questions.length}` : '';
}

export function wordsLine(instructions: string): string {
	const n = wordCount(instructions);
	return `${n.toLocaleString('en-US')} ${n === 1 ? 'word' : 'words'}.`;
}

function clipRole(role: string): string {
	return tidyRole(role).slice(0, ROLE_LENGTH).trim();
}

/** Whether using the draft would replace a role or instructions the editor holds. */
export function replacesWork(editor: { role: string; instructions: string }, draft: InterviewDraft): boolean {
	if (!editor.role.trim() && !editor.instructions.trim()) return false;
	return tidyRole(editor.role) !== clipRole(draft.role) || editor.instructions.trim() !== draft.instructions.trim();
}

/** The editor's role and instructions, kept so a used draft can be undone. */
export interface Replaced {
	role: string;
	instructions: string;
	example: boolean;
}

export interface EditorText {
	role: string;
	instructions: string;
	example: boolean;
	replaced: Replaced | null;
}

/** The editor's text after using a draft. What it replaced is kept when there was anything to lose. */
export function useDraft(editor: EditorText, draft: InterviewDraft): EditorText {
	const replaced = replacesWork(editor, draft)
		? { role: editor.role, instructions: editor.instructions, example: editor.example }
		: null;
	return { role: clipRole(draft.role), instructions: draft.instructions.trim(), example: false, replaced };
}

/** The editor's text after "Put back what was there". */
export function putBack(editor: EditorText): EditorText {
	if (!editor.replaced) return editor;
	return { ...editor.replaced, replaced: null };
}
