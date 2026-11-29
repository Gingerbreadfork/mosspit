// The words and choices of the menu behind the model chip in the message box.

import type { AgentOption, BackendKind, BotView } from './core/index';

/** One model the menu offers: the value the backend takes and the name it is shown by. */
export interface ModelChoice {
	value: string;
	name: string;
}

/** What the chip says: the bot's model, or its backend when it has none. */
export function chipLabel(bot: Pick<BotView, 'model' | 'backend_label'>): string {
	return bot.model || bot.backend_label;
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
