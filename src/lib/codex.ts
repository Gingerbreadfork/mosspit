// The words for a ChatGPT backend: what Mosspit found of Codex, the usage limits, and what a
// bot on it may do.

import type { Access, CodexModel, CodexStatus, UsageWindow } from './core/index';

/** At this share used and over, a usage figure takes the waiting colour. */
export const HIGH_USE = 90;

export const NOT_FOUND =
	"Mosspit uses OpenAI's Codex tool to reach your ChatGPT subscription, and can't find it on this computer. Install it, then try again.";
export const WAITING = 'Waiting for you to sign in in your browser…';
export const NO_CODEX_HERE = "This copy of Mosspit runs in a sandbox, which can't start Codex or any other command-line agent.";

export const ACCESS_CHOICES: readonly { value: Access; label: string }[] = [
	{ value: 'read', label: 'Read. It asks before running or changing anything.' },
	{ value: 'change', label: 'Read and change files. It asks before anything beyond that.' }
];
export const ACCESS_HINT = "Commands run on this computer, inside Codex's own sandbox.";
export const OWN_FOLDER = 'Its own empty folder';

export interface UsagePart {
	text: string;
	/** True at `HIGH_USE` and over. */
	high: boolean;
}

/** Each window the server reported, as "5-hour limit 12% used", the first one capitalised. */
export function usageParts(usage: readonly UsageWindow[]): UsagePart[] {
	return usage.map((window, index) => {
		const text = `${window.label} ${window.used_percent}% used`;
		return { text: index === 0 ? capitalised(text) : text, high: window.used_percent >= HIGH_USE };
	});
}

/** The usage in one line, or nothing when the server sent no windows. */
export function usageWords(usage: readonly UsageWindow[]): string {
	return usageParts(usage)
		.map((part) => part.text)
		.join(', ');
}

/** What the Add a backend form shows for Codex. */
export type FormState = 'checking' | 'failed' | 'missing' | 'signed_out' | 'signing_in' | 'signed_in';

export function formState(status: CodexStatus | null, checking: boolean, failed: boolean): FormState {
	if (failed) return 'failed';
	if (checking || !status) return 'checking';
	if (!status.found) return 'missing';
	if (status.signing_in) return 'signing_in';
	return status.signed_in ? 'signed_in' : 'signed_out';
}

/** The version found, as a sentence. */
export function foundLine(status: CodexStatus): string {
	return status.version ? `Found Codex ${status.version}.` : 'Found Codex.';
}

/** The account in a sentence: "Signed in, ChatGPT Plus." */
export function signedInLine(status: CodexStatus): string {
	if (!status.signed_in) return 'Not signed in.';
	return status.plan ? `Signed in, ${status.plan}.` : 'Signed in.';
}

/** What a backend's row says of the account, before its usage. */
export function rowLine(status: CodexStatus | null): string {
	if (!status) return '';
	if (!status.found) return "Codex isn't on this computer.";
	if (!status.signed_in) return 'Not signed in to ChatGPT.';
	return status.plan ?? 'Signed in to ChatGPT.';
}

export function folderLabel(folder: string): string {
	return folder.trim() === '' ? OWN_FOLDER : folder;
}

/** The thinking efforts a model supports, in the server's order. */
export function efforts(model: CodexModel | undefined): string[] {
	return model?.efforts ?? [];
}

/** The effort to keep when the model changes: the one chosen when the model has it, else its default. */
export function effortFor(model: CodexModel | undefined, current: string): string {
	if (!model) return current;
	if (current && model.efforts.includes(current)) return current;
	return model.default_effort ?? model.efforts[0] ?? '';
}

const EFFORT_WORDS: Record<string, string> = {
	none: 'None',
	minimal: 'Minimal',
	low: 'Low',
	medium: 'Medium',
	high: 'High',
	xhigh: 'Extra high',
	max: 'Maximum',
	ultra: 'Ultra'
};

export function effortLabel(effort: string): string {
	return EFFORT_WORDS[effort] ?? capitalised(effort);
}

function capitalised(text: string): string {
	return text.charAt(0).toUpperCase() + text.slice(1);
}
