// The words for a backend on a command-line agent: what Mosspit found of it, its row, and what
// a bot on it may choose.

import type { AcpStatus, AgentOption, AgentView, BackendView, BotView, TypedCommand } from './core/index';

export { folderLabel, OWN_FOLDER } from './codex';

/** The id the core takes for an agent it doesn't know by name. */
export const OTHER = 'other';
export const OTHER_NAME = 'Another agent';
export const COMMAND_PLACEHOLDER = '/usr/local/bin/some-agent acp';
export const COMMAND_HINT =
	'The program and its arguments, as you would type them. Mosspit never gives them to a shell, and asks you before it first runs them.';

/** What the Kind list holds: a kind, or one agent by its id. */
export type KindChoice = 'hermes' | 'open_ai' | 'codex' | 'claude_code' | `acp:${string}`;

export function agentChoice(id: string): KindChoice {
	return `acp:${id}`;
}

/** The agent's id when the choice is an agent, else null. */
export function agentOf(choice: KindChoice): string | null {
	return choice.startsWith('acp:') ? choice.slice(4) : null;
}

/** The named agents in the core's order, then "Another agent" last. */
export function agentEntries(agents: readonly AgentView[]): { id: string; name: string }[] {
	return [...agents.map((a) => ({ id: a.id, name: a.name })), { id: OTHER, name: OTHER_NAME }];
}

/** The program a named agent runs, for the "Where it is" placeholder. */
export function programOf(agent: AgentView): string {
	return agent.command.trim().split(/\s+/)[0] ?? '';
}

/** What the Add a backend form shows for an agent. */
export type FormState = 'checking' | 'failed' | 'missing' | 'signed_out' | 'found';

export function formState(status: AcpStatus | null, checking: boolean, failed: boolean): FormState {
	if (failed) return 'failed';
	if (checking || !status) return 'checking';
	if (!status.found) return 'missing';
	return status.signed_in === false ? 'signed_out' : 'found';
}

export function lookingLine(name: string): string {
	return `Looking for ${name}…`;
}

export function notFoundLine(name: string): string {
	return `Mosspit can't find ${name} on this computer. Install it, or say where it is, then try again.`;
}

/** The name and version the agent gives itself, as a sentence. */
export function foundLine(status: AcpStatus, name: string): string {
	const shown = status.name?.trim() || name;
	return status.version ? `Found ${shown} ${status.version}.` : `Found ${shown}.`;
}

/** What a backend's row says of its agent. */
export function rowLine(view: BackendView['acp']): string {
	if (!view) return '';
	const { status, name } = view;
	if (!status.found) return `${name} isn't on this computer.`;
	if (status.signed_in === false) return status.sign_in;
	return foundLine(status, name);
}

export interface TextPart {
	text: string;
	code: boolean;
}

/** Splits a sentence at its backticks, so the command inside can be shown as code. */
export function codeParts(sentence: string): TextPart[] {
	return sentence
		.split('`')
		.map((text, i) => ({ text, code: i % 2 === 1 }))
		.filter((part) => part.text !== '');
}

/** A typed command as one line. An argument with spaces in it is quoted. */
export function commandLine(command: TypedCommand): string {
	const quote = (word: string) => (word === '' || /\s/.test(word) ? `'${word}'` : word);
	return [command.program, ...command.args].map(quote).join(' ');
}

/** The two sentences shown where a ChatGPT bot chooses what it may do. */
export function placeHint(name: string): string {
	return `Commands run on this computer. ${name} decides for itself when to ask first, from its own settings, and Mosspit shows you every request it makes.`;
}

/** The first choice of each option, which leaves it out so the agent uses its own. */
export function defaultLabel(name: string): string {
	return `${name}'s default`;
}

/** The options to send: only those the person chose, never the "default" choice. */
export function chosenOptions(chosen: Record<string, string>): Record<string, string> {
	return Object.fromEntries(Object.entries(chosen).filter(([, value]) => value !== ''));
}

/** The chosen value of the agent's model option, to show on the bot's row. */
export function chosenModel(options: readonly AgentOption[], chosen: Record<string, string>): string | null {
	const model = options.find((o) => o.category === 'model');
	return (model && chosen[model.id]) || null;
}

export function sameOptions(a: Record<string, string>, b: Record<string, string>): boolean {
	const left = chosenOptions(a);
	const right = chosenOptions(b);
	const keys = Object.keys(left);
	return keys.length === Object.keys(right).length && keys.every((key) => left[key] === right[key]);
}

/** The agent backend a bot runs on, or undefined when it isn't on one. */
export function agentBackend(bot: Pick<BotView, 'backend'>, backends: readonly BackendView[]): BackendView['acp'] | undefined {
	return backends.find((b) => b.id === bot.backend)?.acp ?? undefined;
}

/** Whether a schedule may send this bot messages. */
export function canSchedule(bot: Pick<BotView, 'backend'>, backends: readonly BackendView[]): boolean {
	return agentBackend(bot, backends)?.schedules !== false;
}

export function noScheduleLine(name: string): string {
	return `${name}'s terms allow it to run only for a person at the keyboard, so its bots can't be given a schedule.`;
}

/** The Cost tab's line for turns the agent reported no price for. */
export function unpricedLine(name: string): string {
	return `${name}'s own plan or billing covers these turns, and Mosspit can't see their price.`;
}
