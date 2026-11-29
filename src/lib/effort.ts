// The thinking effort control in the message box: the levels a bot can be given and the word
// it shows for the one in force.

import type { AgentOption, BackendKind, BotView, CodexModel } from './core/index';
import { effortLabel } from './codex';

/** The levels Mosspit sends to an OpenAI-compatible server, lowest first. */
export const CHAT_EFFORTS = ['low', 'medium', 'high', 'xhigh'] as const;

/** The category an agent gives the option that sets how hard it thinks. */
export const THOUGHT_LEVEL = 'thought_level';

/** What the control says for a default whose level the app doesn't know. */
export const DEFAULT = 'Default';

/** The editor's name for an OpenAI-compatible server's default, which sends nothing. */
export const SERVER_DEFAULT = "The server's default";

export const CHAT_EFFORT_HINT = 'Not every server or model takes a thinking effort. The default sends none.';

/** Said in the menu while the bot works. */
export const NEXT_MESSAGE = 'Takes effect from the next message.';

export interface EffortChoice {
	/** What the core is sent: a level, or empty for the default. */
	value: string;
	name: string;
	/** Whether this is the model's, agent's or server's own default. */
	isDefault: boolean;
}

export interface EffortControl {
	choices: EffortChoice[];
	/** The value of the choice in force. */
	current: string;
	/** The word the control shows. */
	label: string;
}

/** What the app knows of the levels behind a bot. */
export interface EffortSources {
	/** A ChatGPT or Claude Code backend's models, or undefined until they are known. */
	models?: readonly CodexModel[];
	/** An agent's options, or undefined until they are known. */
	options?: readonly AgentOption[];
}

/**
 * The control for a bot, or null when there is nothing to choose: on Hermes, on an agent that
 * offers no such option, for a model that lists no efforts, or while that isn't known yet.
 * `chosen` stands in for the bot's own while a choice is being saved.
 */
export function effortControl(
	kind: BackendKind | undefined,
	bot: Pick<BotView, 'model' | 'effort' | 'agent'>,
	sources: EffortSources,
	chosen: string | null = null
): EffortControl | null {
	const effort = chosen ?? bot.effort;
	switch (kind) {
		case 'open_ai':
			return ownDefault([...CHAT_EFFORTS], effort);
		case 'claude_code': {
			const model = sources.models?.find((m) => m.id === (bot.model ?? 'default'));
			return model && model.efforts.length > 0 ? ownDefault(model.efforts, effort) : null;
		}
		case 'codex': {
			const model = bot.model ? sources.models?.find((m) => m.id === bot.model) : sources.models?.[0];
			if (!model || model.efforts.length === 0) return null;
			const current = effort || model.default_effort || '';
			const levels = current && !model.efforts.includes(current) ? [current, ...model.efforts] : model.efforts;
			return {
				choices: levels.map((value) => ({ value, name: effortLabel(value), isDefault: value === model.default_effort })),
				current,
				label: current ? effortLabel(current) : DEFAULT
			};
		}
		case 'acp': {
			const option = sources.options?.find((o) => o.category === THOUGHT_LEVEL);
			if (!option || option.choices.length === 0) return null;
			const current = (chosen ?? bot.agent?.options[option.id]) || option.current;
			const choices = option.choices.map((c) => ({ value: c.value, name: c.name, isDefault: c.value === option.current }));
			if (current && !choices.some((c) => c.value === current)) {
				choices.unshift({ value: current, name: current, isDefault: false });
			}
			return { choices, current, label: choices.find((c) => c.value === current)?.name ?? DEFAULT };
		}
		default:
			return null;
	}
}

/** A server's or Claude Code's levels, after a default whose level the app doesn't know. */
function ownDefault(levels: readonly string[], effort: string): EffortControl {
	const choices = [
		{ value: '', name: DEFAULT, isDefault: true },
		...levels.map((value) => ({ value, name: effortLabel(value), isDefault: false }))
	];
	if (effort && !levels.includes(effort)) choices.push({ value: effort, name: effortLabel(effort), isDefault: false });
	return { choices, current: effort, label: effort ? effortLabel(effort) : DEFAULT };
}

/** Whether a choice's name needs the word "default" after it, which one named Default doesn't. */
export function saysDefault(choice: EffortChoice): boolean {
	return choice.isDefault && choice.name.trim().toLowerCase() !== DEFAULT.toLowerCase();
}

/** The control's accessible name. */
export function effortName(control: EffortControl): string {
	return `Thinking effort, ${control.label}. Change it`;
}
