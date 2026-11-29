// The words for a Claude Code backend: what Mosspit found of it and the account, and what a
// bot on it may do. Mosspit never signs anyone in to Claude Code.

import type { ClaudeModel, ClaudeStatus, CodexModel } from './core/index';

export const NOT_FOUND = "Mosspit can't find Claude Code on this computer. Install it, then try again.";
export const LOOKING = 'Looking for Claude Code…';
export const ONE_ONLY = 'Mosspit already has a Claude Code backend, and one is all it needs.';
export const SIGNED_OUT_BEFORE = "Claude Code isn't signed in. Run ";
export const SIGNED_OUT_AFTER = ' in a terminal and sign in there, then check again.';
export const SIGNED_OUT = `${SIGNED_OUT_BEFORE}\`claude\`${SIGNED_OUT_AFTER}`;
export const PLACE_HINT =
	'Commands run on this computer. Your own Claude Code settings still apply, so anything they already allow runs without asking.';
export const DEFAULT_EFFORT = "Claude Code's default";

/** What the Add a backend form shows for Claude Code. */
export type FormState = 'checking' | 'failed' | 'missing' | 'signed_out' | 'signed_in';

export function formState(status: ClaudeStatus | null, checking: boolean, failed: boolean): FormState {
	if (failed) return 'failed';
	if (checking || !status) return 'checking';
	if (!status.found) return 'missing';
	return status.signed_in ? 'signed_in' : 'signed_out';
}

/** The version found, as a sentence. */
export function foundLine(status: ClaudeStatus): string {
	return status.version ? `Found Claude Code ${status.version}.` : 'Found Claude Code.';
}

/** The account in a sentence: "Signed in, Claude Max." A person who pays per token has no plan. */
export function signedInLine(status: ClaudeStatus): string {
	if (!status.signed_in) return 'Not signed in.';
	return status.plan ? `Signed in, ${status.plan}.` : 'Signed in.';
}

/** What a backend's row says of the account, before any usage. */
export function rowLine(status: ClaudeStatus | null): string {
	if (!status) return '';
	if (!status.found) return "Claude Code isn't on this computer.";
	if (!status.signed_in) return status.version ? 'Not signed in to Claude Code.' : '';
	return status.plan ?? 'Signed in, paying per token.';
}

/** Claude Code's models in the shape the bot editor lists models in. */
export function asModels(models: readonly ClaudeModel[]): CodexModel[] {
	return models.map((model) => ({
		id: model.id,
		name: model.name,
		efforts: [...model.efforts],
		default_effort: null,
		images: true
	}));
}

/** The effort to keep when the model changes: the one chosen when the model has it, else Claude Code's own. */
export function effortFor(model: CodexModel | undefined, current: string): string {
	if (!model) return current;
	return current && model.efforts.includes(current) ? current : '';
}
