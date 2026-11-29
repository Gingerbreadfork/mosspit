// Plain sentences for what a backend can do.

import type { BackendKind, Capabilities } from './index';

export const KIND_NAMES: Record<BackendKind, string> = {
	hermes: 'Hermes Agent',
	open_ai: 'OpenAI-compatible',
	codex: 'ChatGPT subscription'
};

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

/** One sentence per capability, in a fixed order. A ChatGPT backend has its own words for asking and usage. */
export function capabilitySentences(caps: Capabilities, kind?: BackendKind): string[] {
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
