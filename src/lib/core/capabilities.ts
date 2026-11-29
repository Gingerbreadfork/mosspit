// Plain sentences for what a backend can do.

import type { BackendKind, BackendView, Capabilities } from './index';

export const KIND_NAMES: Record<BackendKind, string> = {
	hermes: 'Hermes Agent',
	open_ai: 'OpenAI-compatible',
	codex: 'ChatGPT subscription',
	claude_code: 'Claude Code',
	acp: 'Command-line agent'
};

/** What a backend is, in words. An agent backend goes by its agent's own name. */
export function kindName(backend: Pick<BackendView, 'kind' | 'acp'>): string {
	return backend.acp?.name || KIND_NAMES[backend.kind];
}

const TOOLS = {
	on_server: "Tools run on the backend's machine.",
	on_this_computer: "Commands run on this computer, inside Codex's own sandbox.",
	none: 'This backend only chats. It has no tools.'
} as const;

const APPROVALS = {
	while_attached:
		'It asks before risky actions while Mosspit is connected. With nothing connected it follows its own settings.',
	none: 'It never asks for approval.'
} as const;

const STOP = {
	endpoint: 'Stop asks the backend to stop, and Mosspit waits for it to confirm.',
	drop_stream: 'Stop closes the connection. The backend is not told.'
} as const;

const REPLAY = {
	by_sequence: 'After a dropped connection Mosspit picks up where it left off.',
	none: 'After a dropped connection the reply so far is kept and marked.'
} as const;

const SESSIONS = {
	server: 'The backend keeps the conversation.',
	client: 'Mosspit keeps the conversation on this device.'
} as const;

const USAGE = {
	tokens: 'It reports token counts. Money is worked out from your prices.',
	none: 'It reports no usage.'
} as const;

/**
 * One sentence per capability, in a fixed order. A ChatGPT backend, a Claude Code backend and an
 * agent backend have their own words for tools, asking and usage. `agent` is the agent's name.
 */
export function capabilitySentences(caps: Capabilities, kind?: BackendKind, agent = 'The agent'): string[] {
	if (kind === 'acp') {
		return [
			caps.tools === 'none' ? TOOLS.none : 'Commands run on this computer.',
			`${agent} decides for itself when to ask first, from its own settings, and Mosspit shows you every request it makes.`,
			STOP[caps.stop],
			REPLAY[caps.replay],
			SESSIONS[caps.sessions],
			caps.usage === 'tokens' ? `It reports token counts, and a price when ${agent} reports one.` : USAGE.none
		];
	}
	if (kind === 'claude_code') {
		return [
			'Commands run on this computer.',
			"It asks before doing anything its bot's folder settings and your own Claude Code settings don't allow.",
			STOP[caps.stop],
			REPLAY[caps.replay],
			SESSIONS[caps.sessions],
			'It reports token counts, and a price when you pay per token.'
		];
	}
	const codex = kind === 'codex';
	return [
		TOOLS[caps.tools],
		codex && caps.approvals !== 'none'
			? "It asks before doing anything its bot's folder settings don't allow."
			: APPROVALS[caps.approvals],
		STOP[caps.stop],
		REPLAY[caps.replay],
		SESSIONS[caps.sessions],
		codex && caps.usage === 'tokens' ? 'It reports token counts, which your ChatGPT plan covers.' : USAGE[caps.usage]
	];
}
