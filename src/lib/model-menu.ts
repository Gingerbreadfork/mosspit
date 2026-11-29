// The words and choices of the menu behind the model chip in the message box.

import type { AgentOption, BackendKind, BotView } from './core/index';

/** One model the menu offers: the value the backend takes and the name it is shown by. */
export interface ModelChoice {
	value: string;
	name: string;
}

/**
 * Where a bot runs, as the chip says it: its model by name on its backend, or the backend alone
 * when the backend chooses the model.
 */
export function chipLabel(
	bot: Pick<BotView, 'model' | 'backend_label'>,
	kind?: BackendKind,
	name?: string
): string {
	const { lead, on } = chipParts(bot, kind, name);
	return on ? `${lead} on ${on}` : lead;
}

/**
 * The chip's words in two parts: what leads, the model or else the backend, and the backend it
 * runs on when the model leads. The second part is the one cut short when room runs out.
 */
export function chipParts(
	bot: Pick<BotView, 'model' | 'backend_label'>,
	kind?: BackendKind,
	name?: string
): { lead: string; on: string } {
	const model = kind === 'hermes' || (kind === 'claude_code' && bot.model === 'default') ? null : bot.model;
	if (!model) return { lead: bot.backend_label, on: '' };
	return { lead: name || model, on: bot.backend_label };
}

/**
 * The model to start on after choosing a backend. The bot's own stays on its own backend; on
 * another a chat server or a subscription starts on its first model, and an agent on its default.
 */
export function startingModel(
	kind: BackendKind | undefined,
	choices: readonly ModelChoice[],
	own: { backend: string; model: string | null },
	backend: string
): string {
	if (kind === 'hermes') return '';
	if (backend === own.backend) return own.model ?? '';
	if (kind === 'acp') return '';
	return choices[0]?.value ?? '';
}

/** The choices with the bot's own model first when the backend no longer lists it. */
export function withOwn(choices: readonly ModelChoice[], model: string): ModelChoice[] {
	if (!model || choices.some((c) => c.value === model)) return [...choices];
	return [{ value: model, name: model }, ...choices];
}

/** An agent's option values with its model option set to `value`, or left to the agent when empty. */
export function withModel(option: AgentOption, value: string, base: Record<string, string>): Record<string, string> {
	const options = { ...base };
	if (value) options[option.id] = value;
	else delete options[option.id];
	return options;
}
