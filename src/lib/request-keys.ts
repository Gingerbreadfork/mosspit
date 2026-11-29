// What a request offers, and which key answers it. Shared by the dock and the inbox.

import type { Answer, RequestView } from './core/index';

/** How long a newly shown request ignores keys, so a keystroke meant for something else can't answer it. */
export const ARM_MS = 400;

export interface KeyPress {
	key: string;
	shiftKey: boolean;
	ctrlKey: boolean;
	altKey: boolean;
	metaKey: boolean;
	repeat: boolean;
}

export function offersAlways(request: RequestView): boolean {
	return request.kind === 'approval' && request.choices.includes('always');
}

/** Approval choices beyond once, always and deny, such as "session". */
export function extraChoices(request: RequestView): string[] {
	if (request.kind !== 'approval') return [];
	return request.choices.filter((c) => c !== 'once' && c !== 'always' && c !== 'deny');
}

export function choiceLabel(choice: string): string {
	if (choice === 'session') return 'Allow for this session';
	return choice.charAt(0).toUpperCase() + choice.slice(1);
}

/** Y allows once, Shift+Y always allows when offered, N denies. Never Enter or Esc. */
export function answerForKey(press: KeyPress, request: RequestView): Answer | null {
	if (request.kind !== 'approval' || press.repeat) return null;
	if (press.ctrlKey || press.altKey || press.metaKey) return null;
	const key = press.key.toLowerCase();
	if (key === 'y' && !press.shiftKey) return { type: 'allow_once' };
	if (key === 'y' && offersAlways(request)) return { type: 'allow_always' };
	if (key === 'n' && !press.shiftKey) return { type: 'deny' };
	return null;
}

export function isTextField(el: Element | null): boolean {
	return (
		el instanceof HTMLInputElement ||
		el instanceof HTMLTextAreaElement ||
		el instanceof HTMLSelectElement ||
		(el instanceof HTMLElement && el.isContentEditable)
	);
}

/** Moves through a list by Arrow Up and Down, or K and J. Returns the new index, or null. */
export function moveForKey(press: KeyPress, index: number, length: number): number | null {
	if (length === 0 || press.ctrlKey || press.altKey || press.metaKey || press.shiftKey) return null;
	const key = press.key.length === 1 ? press.key.toLowerCase() : press.key;
	if (key === 'ArrowDown' || key === 'j') return Math.min(index + 1, length - 1);
	if (key === 'ArrowUp' || key === 'k') return Math.max(index - 1, 0);
	return null;
}

/** How many lines a request's command box shows before it scrolls. */
export const COMMAND_ROWS = 8;

/** The lines a command has, each newline starting one, a trailing one included. */
export function commandLines(command: string): number {
	return command.split('\n').length;
}

/** The line under a command box that scrolls, so nothing of the command is out of sight unsaid. */
export function scrollNote(command: string): string {
	const lines = commandLines(command);
	return `${lines} ${lines === 1 ? 'line' : 'lines'}. Scroll to read all of it.`;
}
