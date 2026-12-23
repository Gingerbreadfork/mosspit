// A fake core for a plain browser, so the UI can be tried without the Tauri app.
// It answers the same commands with sample data held in memory.

import type { Channel } from '@tauri-apps/api/core';
import { mockIPC } from '@tauri-apps/api/mocks';
import { version } from '../../../package.json';
import { tagged } from '../mentions';
import { DEFAULT_NOTES } from './bindings/DefaultNotes';
import type {
	AbilitiesView,
	AcpStatus,
	AgentBackendView,
	AgentOption,
	AgentSettings,
	AgentView,
	Answer,
	Attachment,
	ConversationView,
	BackendKind,
	BackendView,
	Billing,
	BotView,
	Capabilities,
	CatchUp,
	ClaudeModel,
	ClaudeStatus,
	CodexModel,
	CodexSettings,
	CodexStatus,
	CommandError,
	Cost,
	GroupView,
	HermesConversationView,
	HermesSectionView,
	IdentityView,
	InterviewContext,
	InterviewDraft,
	InterviewQuestion,
	LastTurn,
	NotificationSettings,
	PendingView,
	Price,
	PriceView,
	Probe,
	RemoteConversationView,
	Repeat,
	RequestLogView,
	RequestView,
	RunEnding,
	RunState,
	SenderView,
	ScheduleView,
	ThreadItem,
	ThreadPatch,
	TrialView,
	TurnUsageView,
	UpdateSettings,
	Usage,
	ViewUpdate,
	WaitingView
} from './index';
import { shorten } from './fact';
import {
	cannotAttach,
	MAX_IMAGE_BYTES,
	MAX_TEXT_BYTES,
	notAnImage,
	roomFor,
	TOO_LARGE_TOGETHER,
	TOO_MANY,
	isSendableText,
	tooLong
} from '../attach/intake';
import { LONG_IMAGE_PNG, longConversation, longTurns } from './long-demo';
import { NO_LAST_TURN } from './patches';
import { isBusy } from '../conversations';
import type { FoundUpdate } from './updates';

interface Session {
	/** The bot it belongs to, or null for a trial. */
	bot: string | null;
	/** Taken from the first message. */
	title: string;
	created_at_ms: number;
	/** The last activity, which orders a bot's conversations. */
	updated_at_ms: number;
	/** The state it was left in when another conversation was opened. */
	rest: RunState;
	/** Counts thread updates, as the core numbers its events. */
	seq: number;
	items: ThreadItem[];
	request: RequestView | null;
	draft: string;
	/** Pending steps of the simulated turn. */
	timers: ReturnType<typeof setTimeout>[];
	/** What a turn does once its waiting request is answered. */
	resume?: () => [number, () => void][];
	/** Whether the backend took the last turn on. A Hermes turn it never saw can be replaced. */
	accepted: boolean;
	/** The bots the turn under way passes its reply to when it ends. */
	passTo?: string[];
	/** True when the person asked for the work to come back, so whoever gets it answers. */
	wantsBack?: boolean;
	/** What the UI was last told the last turn allows. */
	lastTurn: LastTurn;
	/** Messages sent while the bot works that have not reached the conversation yet. */
	waiting: WaitingView[];
	waitingRev: number;
	/** The attachments in the draft. */
	attachments: Attachment[];
	/** Whether it began as a copy of a conversation held elsewhere, whose turns can't be taken back. */
	continued?: boolean;
}

const HERMES: Capabilities = {
	tools: 'on_server',
	approvals: 'while_attached',
	stop: 'endpoint',
	replay: 'by_sequence',
	sessions: 'server',
	usage: 'tokens'
};

const OPENAI: Capabilities = {
	tools: 'none',
	approvals: 'none',
	stop: 'drop_stream',
	replay: 'none',
	sessions: 'client',
	usage: 'tokens'
};

const CODEX: Capabilities = {
	tools: 'on_this_computer',
	approvals: 'while_attached',
	stop: 'endpoint',
	replay: 'none',
	sessions: 'server',
	usage: 'tokens'
};

const ACP: Capabilities = { ...CODEX };
const CLAUDE: Capabilities = { ...CODEX };

// Command-line agents. The demo finds opencode signed in, Cursor signed out and nothing else,
// unless "Where it is" names the program.

const AGENTS: (AgentView & { sign_in: string })[] = [
	{ id: 'copilot', name: 'GitHub Copilot', command: 'copilot --acp --stdio', schedules: true, sign_in: 'copilot login' },
	{ id: 'cursor', name: 'Cursor', command: 'agent acp', schedules: true, sign_in: 'agent login' },
	{ id: 'grok', name: 'Grok', command: 'grok agent stdio', schedules: true, sign_in: 'grok login' },
	{ id: 'mistral', name: 'Mistral Vibe', command: 'vibe-acp', schedules: true, sign_in: 'vibe --setup' },
	{ id: 'antigravity', name: 'Google Antigravity', command: 'agy acp', schedules: false, sign_in: 'agy' },
	{ id: 'opencode', name: 'opencode', command: 'opencode acp', schedules: true, sign_in: 'opencode auth login' },
	{ id: 'qwen', name: 'Qwen Code', command: 'qwen --acp', schedules: true, sign_in: 'qwen' },
	{ id: 'kiro', name: 'Kiro', command: 'kiro-cli acp', schedules: true, sign_in: 'kiro-cli login' }
];

/** What each found agent calls itself. */
const AGENT_INFO: Record<string, { name: string; version: string; signed_in: boolean }> = {
	opencode: { name: 'OpenCode', version: '2.3.2', signed_in: true },
	cursor: { name: 'Cursor Agent', version: '2026.11.20', signed_in: false }
};

function signInSentence(name: string, id: string): string {
	const known = AGENTS.find((a) => a.id === id);
	if (!known) return `${name} isn't signed in. Sign in to it in a terminal, then try again.`;
	const program = known.command.split(' ')[0];
	return known.sign_in === program
		? `${name} isn't signed in. Run \`${known.sign_in}\` in a terminal and sign in there, then try again.`
		: `${name} isn't signed in. Run \`${known.sign_in}\` in a terminal, then try again.`;
}

/** Splits a command line into a program and arguments, never through a shell. */
function splitCommand(line: string): { program: string; args: string[] } {
	const words = line.trim().split(/\s+/).filter(Boolean);
	if (words.length === 0) fail('invalid', 'Enter the command that starts the agent.');
	if (!words[0].startsWith('/')) fail('invalid', 'Give the program’s full path, such as /usr/local/bin/some-agent.');
	return { program: words[0], args: words.slice(1) };
}

function acpStatus(agent: string, path: string, label: string): AcpStatus {
	if (agent === 'other') {
		const { program } = splitCommand(path);
		const found = !program.includes('missing');
		return {
			found,
			name: found ? label.trim() || 'some-agent' : null,
			version: found ? '0.4.1' : null,
			signed_in: found ? true : null,
			sign_in: signInSentence(label.trim() || 'The agent', 'other')
		};
	}
	const known = AGENTS.find((a) => a.id === agent);
	if (!known) fail('invalid', 'Mosspit doesn’t know that agent.');
	const typed = path.trim();
	const info = AGENT_INFO[agent] ?? (typed.endsWith(known.command.split(' ')[0]) ? { name: known.name, version: '1.0.0', signed_in: true } : undefined);
	return {
		found: info !== undefined,
		name: info?.name ?? null,
		version: info?.version ?? null,
		signed_in: info ? info.signed_in : null,
		sign_in: signInSentence(known.name, agent)
	};
}

function agentView(agent: string, label: string, path: string): AgentBackendView {
	const known = AGENTS.find((a) => a.id === agent);
	return {
		agent,
		name: known?.name ?? label,
		schedules: known?.schedules ?? true,
		command: agent === 'other' ? splitCommand(path) : null,
		status: acpStatus(agent, path, label)
	};
}

/** The options opencode offered in a recorded session. */
const AGENT_OPTIONS: AgentOption[] = [
	{
		id: 'model',
		name: 'Model',
		category: 'model',
		current: 'opencode/seaglass-alpha-free',
		choices: [
			{ value: 'opencode/beam-free', name: 'opencode/Beam Free' },
			{ value: 'opencode/big-pickle', name: 'opencode/Big Pickle' },
			{ value: 'opencode/seaglass-alpha-free', name: 'opencode/Seaglass Alpha Free' },
			{ value: 'opencode/tidepool-alpha-free', name: 'opencode/Tidepool Alpha Free' },
			{ value: 'opencode-go/deepseek-v4-pro', name: 'opencode-go/DeepSeek V4 Pro' },
			{ value: 'opencode-go/glm-5.3', name: 'opencode-go/GLM-5.3' }
		]
	},
	{
		id: 'effort',
		name: 'Effort',
		category: 'thought_level',
		current: 'default',
		choices: [
			{ value: 'minimal', name: 'Minimal' },
			{ value: 'low', name: 'Low' },
			{ value: 'medium', name: 'Medium' },
			{ value: 'high', name: 'High' },
			{ value: 'xhigh', name: 'Xhigh' },
			{ value: 'max', name: 'Max' },
			{ value: 'default', name: 'Default' }
		]
	},
	{
		id: 'mode',
		name: 'Session Mode',
		category: 'mode',
		current: 'build',
		choices: [
			{ value: 'build', name: 'Build' },
			{ value: 'plan', name: 'Plan' }
		]
	}
];

/** A bot's settings on an agent as the core checks them: a whole folder path and known options. */
function checkedAgent(settings: AgentSettings | null): AgentSettings {
	const chosen = settings ?? { folder: '', options: {} };
	const folder = chosen.folder.trim();
	if (folder && !folder.startsWith('/')) fail('invalid', "Choose the bot's folder with the folder picker.");
	return { folder, options: { ...chosen.options } };
}

// A ChatGPT backend through Codex. `?codex=missing` or `?codex=signedout` in the address starts
// the demo without one, finding no Codex or one that isn't signed in, so the form can be tried.

type CodexMode = 'missing' | 'signedout' | 'ready';

function codexMode(): CodexMode {
	const wanted = new URLSearchParams(location.search).get('codex');
	return wanted === 'missing' || wanted === 'signedout' ? wanted : 'ready';
}

const CODEX_USAGE = [
	{ label: '5-hour limit', used_percent: 12, resets_at_ms: null },
	{ label: 'weekly limit', used_percent: 3, resets_at_ms: null }
];

/** What the demo's Codex is, and the sign-in under way. */
const codex = {
	found: codexMode() !== 'missing',
	signedIn: codexMode() === 'ready',
	signingIn: null as ReturnType<typeof setTimeout> | null
};

function codexStatus(path: string): CodexStatus {
	const found = codex.found || path.trim().endsWith('codex');
	return {
		found,
		version: found ? '0.167.0' : null,
		signed_in: found && codex.signedIn,
		plan: found && codex.signedIn ? 'ChatGPT Plus' : null,
		signing_in: codex.signingIn !== null,
		usage: found && codex.signedIn ? CODEX_USAGE : []
	};
}

const CODEX_MODELS: CodexModel[] = [
	{ id: 'gpt-6.2-sol', name: 'GPT-6.2-Sol', efforts: ['low', 'medium', 'high', 'xhigh'], default_effort: 'low', images: true },
	{ id: 'gpt-6.2-astra', name: 'GPT-6.2-Astra', efforts: ['low', 'medium', 'high', 'xhigh'], default_effort: 'medium', images: true },
	{ id: 'gpt-6-luna', name: 'GPT-6-Luna', efforts: ['low', 'medium', 'high'], default_effort: 'medium', images: true }
];

// Claude Code. `?claude=missing`, `?claude=signedout` or `?claude=metered` in the address starts
// the demo without a Claude Code backend, finding none, one that isn't signed in, or one that pays
// per token, so the form can be tried. `Check again` finds it signed in.

type ClaudeMode = 'missing' | 'signedout' | 'metered' | 'ready';

function claudeMode(): ClaudeMode {
	const wanted = new URLSearchParams(location.search).get('claude');
	return wanted === 'missing' || wanted === 'signedout' || wanted === 'metered' ? wanted : 'ready';
}

const CLAUDE_USAGE = [
	{ label: '5-hour limit', used_percent: 34, resets_at_ms: null },
	{ label: 'weekly limit', used_percent: 8, resets_at_ms: null }
];

const CLAUDE_EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];
const CLAUDE_MODELS: ClaudeModel[] = [
	{ id: 'default', name: 'Default (recommended)', efforts: CLAUDE_EFFORTS },
	{ id: 'opus', name: 'Opus 5.5', efforts: CLAUDE_EFFORTS },
	{ id: 'sonnet', name: 'Sonnet 5.5', efforts: CLAUDE_EFFORTS },
	{ id: 'haiku', name: 'Haiku 5.5', efforts: CLAUDE_EFFORTS },
	{ id: 'claude-haiku-4-5-20251001', name: 'Haiku 4.5', efforts: [] }
];

/** What the demo's Claude Code is. */
const claude = {
	found: claudeMode() !== 'missing',
	signedIn: claudeMode() === 'ready' || claudeMode() === 'metered',
	/** Whether the next check finds it signed in, as after running `claude` in a terminal. */
	signsIn: claudeMode() === 'signedout'
};

function claudeStatus(path: string): ClaudeStatus {
	const found = claude.found || path.trim().endsWith('claude');
	const signedIn = found && claude.signedIn;
	const plan = signedIn && claudeMode() !== 'metered' ? 'Claude Max' : null;
	return {
		found,
		version: found ? '2.1.332' : null,
		signed_in: signedIn,
		plan,
		models: signedIn ? structuredClone(CLAUDE_MODELS) : [],
		usage: plan ? CLAUDE_USAGE : []
	};
}

/** A look at Claude Code from the Backends dialog. A demo that started signed out is found signed in the second time. */
function checkClaude(path: string): ClaudeStatus {
	const status = claudeStatus(path);
	if (status.found && !status.signed_in && claude.signsIn) claude.signedIn = true;
	else if (status.found && !status.signed_in) claude.signsIn = true;
	return status;
}

const CLAUDE_SIGNED_OUT = "Claude Code isn't signed in. Run claude in a terminal and sign in there, then try again.";
const CLAUDE_KEEPS = "Claude Code keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const CLAUDE_SANDBOXED = "A Claude Code backend needs Mosspit to start Claude Code, which a sandboxed copy of Mosspit can't do.";

const MINUTE = 60_000;
let nextId = 100;
const fresh = (prefix: string) => `${prefix}${++nextId}`;

let channel: Channel<ViewUpdate> | undefined;
const now = () => Date.now();

const NOTES: Record<BackendKind, string> = DEFAULT_NOTES;

/** A backend's note fields as the core starts them: on, following the default for its kind. */
const noteFor = (kind: BackendKind) => ({ note_on: true, note: NOTES[kind], note_default: NOTES[kind] });

const backends: BackendView[] = [
	{ id: 'b1', kind: 'hermes', label: 'Hermes Agent on devbox', base_url: 'http://192.168.1.20:8642', has_key: true, capabilities: HERMES, ...noteFor('hermes'), codex: null, claude: null, acp: null },
	{ id: 'b2', kind: 'open_ai', label: 'Ollama', base_url: 'http://localhost:11434/v1', has_key: false, capabilities: OPENAI, ...noteFor('open_ai'), codex: null, claude: null, acp: null },
	{ id: 'b3', kind: 'codex', label: 'ChatGPT', base_url: '', has_key: false, capabilities: CODEX, ...noteFor('codex'), codex: codexStatus(''), claude: null, acp: null },
	{ id: 'b4', kind: 'acp', label: 'opencode', base_url: '', has_key: false, capabilities: ACP, ...noteFor('acp'), codex: null, claude: null, acp: agentView('opencode', 'opencode', '') },
	{
		id: 'b5',
		kind: 'acp',
		label: 'Workshop agent',
		base_url: '/opt/workshop/bin/workshop-agent --acp',
		has_key: false,
		capabilities: ACP,
		...noteFor('acp'),
		codex: null,
		claude: null,
		acp: agentView('other', 'Workshop agent', '/opt/workshop/bin/workshop-agent --acp')
	},
	{
		id: 'b6',
		kind: 'claude_code',
		label: 'Claude Code',
		base_url: '',
		has_key: false,
		capabilities: CLAUDE,
		...noteFor('claude_code'),
		codex: null,
		claude: claudeStatus(''),
		acp: null
	}
]
	.filter((b) => b.kind !== 'codex' || codexMode() === 'ready')
	.filter((b) => b.kind !== 'claude_code' || claudeMode() === 'ready' || claudeMode() === 'metered') as BackendView[];

const hasClaude = () => backends.some((b) => b.kind === 'claude_code');

const CODEX_PLACE: CodexSettings = { folder: '/work/garden-site', access: 'change', effort: 'medium' };
const CLAUDE_PLACE: CodexSettings = { folder: '/work/recipe-box', access: 'read', effort: '' };

function bot(id: string, name: string, title: string, state: RunState, sinceMs: number, detail: string | null, backend = 'b1'): BotView {
	const b = backends.find((x) => x.id === backend) ?? { kind: 'codex', label: 'ChatGPT' };
	return {
		id,
		conversation: `${id}-c0`,
		conversations: 1,
		name,
		title,
		state,
		state_since_ms: now() - sinceMs,
		detail,
		stopping: false,
		strained: false,
		worked: 0,
		density: 'desk',
		backend,
		backend_label: b.label,
		model:
			b.kind === 'hermes' || b.kind === 'acp'
				? null
				: b.kind === 'codex'
					? 'gpt-6.2-sol'
					: b.kind === 'claude_code'
						? 'default'
						: 'llama3.2',
		role: '',
		group: null,
		look: name,
		steers: b.kind !== 'open_ai' && b.kind !== 'acp',
		codex: b.kind === 'codex' ? { ...CODEX_PLACE } : b.kind === 'claude_code' ? { ...CLAUDE_PLACE } : null,
		agent: b.kind === 'acp' ? { folder: '', options: {} } : null,
		effort: b.kind === 'codex' ? CODEX_PLACE.effort : '',
		handle: '',
		unmovable: null
	};
}

// The demo starts with three groups. `?groups=none` in the address starts it without any.
const groups: GroupView[] =
	new URLSearchParams(location.search).get('groups') === 'none'
		? []
		: [
				{ id: 'g1', name: 'Gateway' },
				{ id: 'g2', name: 'Garden site' },
				{ id: 'g3', name: 'Home' }
			];

const GROUP_OF: Record<string, string> = {
	reed: 'g1',
	sedge: 'g1',
	alder: 'g1',
	fern: 'g1',
	rowan: 'g2',
	bramble: 'g2',
	clover: 'g3',
	wren: 'g3',
	sorrel: 'g3'
};

function emitGroups() {
	emit({ type: 'groups', groups: structuredClone(groups) });
}

function findGroup(id: string): GroupView {
	const group = groups.find((g) => g.id === id);
	if (!group) fail('not_found', 'That group no longer exists.');
	return group;
}

/** A group's name as it is saved, refused as the core refuses it. */
function checkedGroupName(name: string, own: string | null): string {
	const tidy = name.trim();
	if (!tidy) fail('invalid', 'Give the group a name.');
	if ([...tidy].length > 40) fail('invalid', "Keep the group's name to 40 characters or fewer.");
	const taken = groups.find((g) => g.id !== own && g.name.toLowerCase() === tidy.toLowerCase());
	if (taken) fail('invalid', `There is already a group called "${taken.name}".`);
	return tidy;
}

const bots: BotView[] = [
	{ ...bot('reed', 'Reed', 'Fix flaky reconnect test', 'waiting', 2 * MINUTE, 'approve git push'), role: 'Fixes flaky tests', look: '~willow~grass~Reed' },
	{ ...bot('fern', 'Fern', 'Release notes v2.3', 'waiting', 6 * MINUTE, 'answer a question'), role: 'Writes release notes', look: '~moss~curl~Fern' },
	{ ...bot('heath', 'Heath', 'Clear the old build caches', 'waiting', 4 * MINUTE, 'delete in root path'), role: 'Keeps the build machines tidy', look: '~heather~bud~Heath' },
	{ ...bot('sedge', 'Sedge', 'Compare queue libraries', 'thinking', 31_000, null), role: 'Researches libraries before we pick one', look: '~pine~twin~Sedge', strained: true },
	{ ...bot('alder', 'Alder', 'Nightly triage', 'error', 12 * MINUTE, 'Backend returned 429: too many requests'), role: 'Triages new issues', look: '~birch~leaf~Alder' },
	{ ...bot('clover', 'Clover', 'Books appointments', 'done', 48 * MINUTE, null, 'b2'), look: '~bluebell~sprout~Clover' },
	{ ...bot('wren', 'Wren', 'Summarise the meeting notes', 'idle', 90 * MINUTE, null, 'b2'), model: 'qwen2.5-coder', effort: 'high', role: 'Summarises meetings', look: '~sage~none~Wren' },
	{ ...bot('rowan', 'Rowan', 'Tidy the garden site', 'waiting', 3 * MINUTE, 'wants to run a command in /work/garden-site.', 'b3'), role: 'Looks after the garden website', look: '~moss~sprout~Rowan' },
	{
		...bot('bramble', 'Bramble', 'Speed up the seed catalogue tests', 'waiting', MINUTE, 'wants to run a command in its folder.', 'b4'),
		role: 'Keeps the seed catalogue fast',
		look: '~heather~curl~Bramble',
		model: 'opencode/big-pickle',
		agent: { folder: '/work/seed-catalogue', options: { model: 'opencode/big-pickle', mode: 'build' } }
	},
	{
		...bot('sorrel', 'Sorrel', 'Scale the soup recipes', 'waiting', 2 * MINUTE, 'wants to run a command in its folder.', 'b6'),
		role: 'Keeps the family recipe box in order',
		look: '~bluebell~bud~Sorrel'
	}
]
	.filter((b) => b.backend !== 'b3' || codexMode() === 'ready')
	.filter((b) => b.backend !== 'b6' || hasClaude())
	.map((b) => ({ ...b, group: groups.length > 0 ? (GROUP_OF[b.id] ?? null) : null }));

const ago = (minutes: number) => now() - minutes * MINUTE;
const HOUR = 60;
const DAY = 24 * HOUR;

/** An empty conversation for `bot`, created and last active the given minutes ago. */
function base(bot: string | null, createdAgo = 0, updatedAgo = createdAgo): Session {
	return {
		bot,
		title: '',
		created_at_ms: ago(createdAgo),
		updated_at_ms: ago(updatedAgo),
		rest: 'idle',
		seq: 0,
		items: [],
		request: null,
		draft: '',
		timers: [],
		accepted: true,
		lastTurn: NO_LAST_TURN,
		waiting: [],
		waitingRev: 0,
		attachments: []
	};
}

const you = (id: string, minutes: number, text: string): ThreadItem => ({ kind: 'message', id, author: 'you', from: null, at_ms: ago(minutes), text, reasoning: '', attachments: [] });
const said = (id: string, minutes: number, text: string): ThreadItem => ({ kind: 'message', id, author: 'bot', from: null, at_ms: ago(minutes), text, reasoning: '', attachments: [] });

const sessions: Record<string, Session> = {
	'reed-c0': {
		...base('reed', 9, 2),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(9), text: "Fix the flaky reconnect test in gateway-client. Don't change the public API.", reasoning: '', attachments: [] },
			{
				kind: 'message',
				id: 'm2',
				author: 'bot',
				from: null,
				at_ms: ago(8),
				text: 'The test fails when the socket closes during the replay window. I held replay until the resume ack arrives.',
				reasoning: 'The failures cluster around runs where the socket drops mid-replay, so the cursor must be racing the ack.',
				attachments: []
			},
			{
				kind: 'tools',
				id: 't1',
				calls: [
					{ id: 'c1', name: 'terminal', input: 'rg -n "replay" src/gateway', status: 'ok', summary: '12 matches', output: '', started_at_ms: ago(8), finished_at_ms: ago(8) + 200 },
					{
						id: 'c2',
						name: 'terminal',
						input: 'pnpm test gateway -- --repeat 20',
						status: 'failed',
						summary: '3 of 20 failed',
						output: 'reconnect › replays events after a dropped socket\nexpected 12 events, received 9, runs 4, 11 and 17',
						started_at_ms: ago(7),
						finished_at_ms: ago(7) + 38_400
					},
					{ id: 'c3', name: 'edit', input: 'src/gateway/socket.ts', status: 'ok', summary: '+9 −3', output: '', started_at_ms: ago(5), finished_at_ms: ago(5) + 1_100 },
					{ id: 'c4', name: 'terminal', input: 'pnpm test gateway -- --repeat 20', status: 'ok', summary: '20 of 20 passed', output: '', started_at_ms: ago(4), finished_at_ms: ago(4) + 44_100 }
				]
			},
			{ kind: 'usage', id: 'u1', at_ms: ago(3), input_tokens: 12123, output_tokens: 917, reasoning_tokens: 260, working_ms: 21_400 }
		],
		request: {
			id: 'r1',
			kind: 'approval',
			summary: 'wants to push fix/reconnect to origin and open a pull request.',
			command: 'git push -u origin fix/reconnect',
			choices: ['once', 'session', 'always', 'deny'],
			at_ms: ago(2),
			flagged: false
		},
		seq: 0,
		draft: '',
		timers: []
	},
	'fern-c0': {
		...base('fern', 10, 6),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(10), text: 'Draft the release notes for v2.3 from the merged pull requests.', reasoning: '', attachments: [] },
			{ kind: 'message', id: 'm2', author: 'bot', from: null, at_ms: ago(7), text: 'I have a draft with 14 changes grouped into fixes and features.', reasoning: '', attachments: [] }
		],
		request: {
			id: 'r2',
			kind: 'question',
			summary: 'asks: should the notes go out on Friday or wait for Monday?',
			command: null,
			choices: ['Friday', 'Monday'],
			at_ms: ago(6),
			flagged: false
		},
		seq: 0,
		draft: '',
		timers: []
	},
	'heath-c0': {
		...base('heath', 5, 4),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(5), text: 'Clear out the build caches older than a week.', reasoning: '', attachments: [] }
		],
		request: {
			id: 'r3',
			kind: 'approval',
			summary: 'wants to run a command Hermes flagged: delete in root path.',
			command: 'rm -rf /tmp/build-cache/2026-11-*',
			choices: ['once', 'deny'],
			at_ms: ago(4),
			flagged: true
		},
		seq: 0,
		draft: '',
		timers: []
	},
	'sedge-c0': {
		...base('sedge', 1, 1),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(1), text: 'Compare BullMQ, pg-boss and Graphile Worker for our job queue.', reasoning: '', attachments: [] },
			{ kind: 'message', id: 'm2', author: 'bot', from: null, at_ms: ago(1), text: '', reasoning: 'Start with how each one stores jobs, since we already run Postgres.', attachments: [] },
			{
				kind: 'tools',
				id: 't1',
				calls: [
					{
						id: 'c1',
						name: 'terminal',
						input: 'npm view graphile-worker time --json',
						status: 'failed',
						summary: 'exit 1',
						output: 'npm error code ETIMEDOUT\nnpm error network request to https://registry.npmjs.org/graphile-worker failed',
						started_at_ms: ago(1),
						finished_at_ms: ago(1) + 9_200
					}
				]
			},
			{ kind: 'message', id: 'm3', author: 'bot', from: null, at_ms: ago(1), text: '', reasoning: 'The registry timed out. Try the changelog on GitHub instead.', attachments: [] }
		],
		request: null,
		seq: 0,
		draft: '',
		timers: []
	},
	'alder-c0': {
		...base('alder', 14, 12),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(14), text: 'Triage the new issues from last night.', reasoning: '', attachments: [] },
			{ kind: 'note', id: 'n1', at_ms: ago(12), tone: 'stuck', text: 'Backend returned 429: too many requests.' }
		],
		request: null,
		seq: 0,
		draft: '',
		timers: [],
		// The server refused the run, so nothing of this turn exists on it.
		accepted: false
	},
	'clover-c0': {
		...base('clover', 50, 48),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(50), text: 'Find me a dentist appointment next week, after 3:30 pm.', reasoning: '', attachments: [] },
			{ kind: 'message', id: 'm2', author: 'bot', from: null, at_ms: ago(48), text: 'Tuesday at 15:40 or Thursday at 16:10 are free at Harbour Dental.', reasoning: '', attachments: [] },
			{ kind: 'usage', id: 'u1', at_ms: ago(48), input_tokens: 2210, output_tokens: 64, reasoning_tokens: null, working_ms: 1_900 }
		],
		request: null,
		seq: 0,
		draft: '',
		timers: []
	},
	'wren-c0': {
		...base('wren', 92, 90),
		items: [
			{ kind: 'message', id: 'm1', author: 'you', from: null, at_ms: ago(92), text: 'Summarise the notes from the planning meeting.', reasoning: '', attachments: [] },
			{ kind: 'message', id: 'm2', author: 'bot', from: null, at_ms: ago(90), text: 'Three decisions: ship on the 4th, freeze the API, and hire one more tester.', reasoning: '', attachments: [] },
			{ kind: 'usage', id: 'u1', at_ms: ago(90), input_tokens: 1830, output_tokens: 412, reasoning_tokens: null, working_ms: 8_300 }
		],
		request: null,
		seq: 0,
		draft: '',
		timers: []
	},
	'rowan-c0': {
		...base('rowan', 8, 3),
		items: [
			you('m1', 8, 'The plant pages show the old watering table. Update it from notes/watering.md and check the site still builds.'),
			{
				kind: 'message',
				id: 'm2',
				author: 'bot',
				from: null,
				at_ms: ago(7),
				text: 'I’ll read the notes and the current table first.',
				reasoning: 'The table lives in one data file, so the change should be small.',
				attachments: []
			},
			{
				kind: 'tools',
				id: 't1',
				calls: [
					{
						id: 'c1',
						name: 'shell',
						input: 'cat notes/watering.md',
						status: 'ok',
						summary: 'exit 0',
						output: '| Plant | Summer | Winter |\n| Fern | every 2 days | weekly |\n| Moss | daily mist | every 3 days |',
						started_at_ms: ago(7),
						finished_at_ms: ago(7) + 300
					},
					{
						id: 'c2',
						name: 'edit',
						input: 'src/data/watering.json',
						status: 'ok',
						summary: '+4 \u22122',
						output: 'src/data/watering.json\n@@ -2,4 +2,6 @@\n-  "fern": { "summer": "weekly" },\n-  "moss": { "summer": "daily" },\n+  "fern": { "summer": "every 2 days", "winter": "weekly" },\n+  "moss": { "summer": "daily mist", "winter": "every 3 days" },\n+  "_source": "notes/watering.md",\n+  "_checked": true',
						started_at_ms: ago(5),
						finished_at_ms: ago(5) + 900
					}
				]
			},
			{ kind: 'message', id: 'm3', author: 'bot', from: null, at_ms: ago(4), text: 'The table is updated. Now I need to build the site to check it.', reasoning: '', attachments: [] }
		],
		request: {
			id: 'r4',
			kind: 'approval',
			summary: 'wants to run a command in /work/garden-site.',
			command: "/bin/bash -lc 'pnpm build'",
			choices: ['once', 'session', 'deny'],
			at_ms: ago(3),
			flagged: false
		},
		seq: 0,
		draft: '',
		timers: []
	},
	'sorrel-c0': {
		...base('sorrel', 9, 2),
		items: [
			you('m1', 9, 'Scale the three soup recipes in soups/ from four servings to ten, and keep the old ones as they are.'),
			{
				kind: 'message',
				id: 'm2',
				author: 'bot',
				from: null,
				at_ms: ago(8),
				text: 'I’ll look at how the recipes are written first.',
				reasoning: 'If the quantities are plain numbers, a small script can scale them all the same way.',
				attachments: []
			},
			{
				kind: 'tools',
				id: 't1',
				calls: [
					{
						id: 'c1',
						name: 'search',
						input: '*.md in soups',
						status: 'ok',
						summary: '',
						output: 'soups/leek-and-potato.md\nsoups/minestrone.md\nsoups/pea-and-mint.md',
						started_at_ms: ago(8),
						finished_at_ms: ago(8) + 200
					},
					{
						id: 'c2',
						name: 'read',
						input: 'soups/minestrone.md',
						status: 'ok',
						summary: '',
						output: '',
						started_at_ms: ago(7),
						finished_at_ms: ago(7) + 150
					}
				]
			},
			{
				kind: 'message',
				id: 'm3',
				author: 'bot',
				from: null,
				at_ms: ago(3),
				text: 'Each recipe lists its quantities in a table, so I’ll write the scaled copies beside the originals as `*-for-ten.md` with a short script.',
				reasoning: '',
				attachments: []
			}
		],
		request: {
			id: 'r9',
			kind: 'approval',
			summary: 'wants to run a command in its folder. Write scaled copies of the soup recipes.',
			command: 'python3 scripts/scale.py soups --from 4 --to 10',
			choices: ['once', 'session', 'deny'],
			at_ms: ago(2),
			flagged: false
		}
	},
	'bramble-c0': {
		...base('bramble', 12, 1),
		items: [
			you('m1', 12, 'The catalogue tests take over a minute. Find the slow ones and make them faster without changing what they check.'),
			{
				kind: 'message',
				id: 'm2',
				author: 'bot',
				from: null,
				at_ms: ago(11),
				text: 'I’ll time the suite first to see where the minute goes.',
				reasoning: 'A test runner with timings will show the slow files at once.',
				attachments: []
			},
			{
				kind: 'tools',
				id: 't1',
				calls: [
					{
						id: 'c1',
						name: 'shell',
						input: 'pnpm vitest run --reporter=verbose',
						status: 'ok',
						summary: 'exit 0',
						output: '✓ src/search.test.ts (12 tests) 41812ms\n✓ src/prices.test.ts (8 tests) 902ms\n✓ src/stock.test.ts (15 tests) 1220ms\n\nTest Files  3 passed (3)\n     Tests  35 passed (35)\n  Duration  44.10s',
						started_at_ms: ago(11),
						finished_at_ms: ago(10)
					},
					{
						id: 'c2',
						name: 'read',
						input: 'src/search.test.ts',
						status: 'ok',
						summary: '',
						output: '',
						started_at_ms: ago(10),
						finished_at_ms: ago(10) + 200
					}
				]
			},
			{ kind: 'usage', id: 'u1', at_ms: ago(9), input_tokens: 14_210, output_tokens: 388, reasoning_tokens: null, working_ms: 9_700 },
			{
				kind: 'message',
				id: 'm3',
				author: 'bot',
				from: null,
				at_ms: ago(6),
				text: 'Nearly all of it is `search.test.ts`, which builds the whole search index again before each of its twelve tests. Building it once for the file is enough, since no test changes it.',
				reasoning: '',
				attachments: []
			},
			{
				kind: 'tools',
				id: 't2',
				calls: [
					{
						id: 'c3',
						name: 'edit',
						input: 'src/search.test.ts',
						status: 'ok',
						summary: '+3 \u22122',
						output: 'src/search.test.ts\n@@ -4,8 +4,9 @@\n-import { beforeEach, describe, expect, it } from \'vitest\';\n+import { beforeAll, describe, expect, it } from \'vitest\';\n import { buildIndex } from \'./search\';\n \n let index: SearchIndex;\n-beforeEach(async () => {\n+// Every test only reads the index, so one build serves the file.\n+beforeAll(async () => {\n \tindex = await buildIndex(\'fixtures/catalogue.json\');\n });',
						started_at_ms: ago(5),
						finished_at_ms: ago(5) + 700
					}
				]
			},
			{ kind: 'message', id: 'm4', author: 'bot', from: null, at_ms: ago(2), text: 'Changed. Now I’ll run the suite again to check the time and that every test still passes.', reasoning: '', attachments: [] }
		],
		request: {
			id: 'r7',
			kind: 'approval',
			summary: 'wants to run a command in its folder.',
			command: 'pnpm vitest run',
			choices: ['once', 'always', 'deny'],
			at_ms: ago(1),
			flagged: false
		}
	},
	'reed-c1': {
		...base('reed', 26 * HOUR, 26 * HOUR - 4),
		items: [
			you('m1', 26 * HOUR, 'Find out why the upload worker test times out on CI'),
			said('m2', 26 * HOUR - 4, 'It waits on a real 30 second timer. I switched it to the fake clock the other worker tests use, and it now finishes in under a second.'),
			you('m3', 26 * HOUR - 6, 'Does the download worker test have the same problem?'),
			said('m4', 26 * HOUR - 7, 'No. It already uses the fake clock and finishes in 0.4 seconds.')
		]
	},
	'reed-c2': {
		...base('reed', 3 * DAY + 2 * HOUR, 3 * DAY + 2 * HOUR - 6),
		rest: 'error',
		items: [
			you('m1', 3 * DAY + 2 * HOUR, 'Make the date formatting tests pass in every time zone'),
			{ kind: 'note', id: 'n1', at_ms: ago(3 * DAY + 2 * HOUR - 6), tone: 'stuck', text: 'Backend returned 503: service unavailable.' }
		]
	},
	'reed-c3': {
		...base('reed', 6 * DAY + 5 * HOUR, 6 * DAY + 4 * HOUR),
		items: [
			you('m1', 6 * DAY + 5 * HOUR, 'The login end-to-end test fails about one run in ten on the Linux runners. Check the shared user fixture first.'),
			said('m2', 6 * DAY + 4 * HOUR, 'Two workers were signing in as the same fixture user. Each worker now gets its own user, and 50 runs in a row passed.')
		]
	},
	'sedge-c1': {
		...base('sedge', 20 * HOUR, 20 * HOUR - 9),
		items: [
			you('m1', 20 * HOUR, 'Which Postgres driver should the billing service use?'),
			said('m2', 20 * HOUR - 9, 'Use postgres.js. It is faster than pg in our benchmarks, has typed queries, and the pool behaves well under the retry load billing sees.')
		]
	},
	'sedge-c2': {
		...base('sedge', 4 * DAY + 3 * HOUR, 4 * DAY + 3 * HOUR - 12),
		items: [
			you('m1', 4 * DAY + 3 * HOUR, 'Find a date library that handles time zones without a big bundle'),
			said('m2', 4 * DAY + 3 * HOUR - 12, 'Temporal with the polyfill is the best fit later on. For now date-fns-tz adds about 4 kB and covers what the scheduler needs.')
		]
	},
	'wren-c1': {
		...base('wren', 2 * DAY + 1 * HOUR, 2 * DAY + 1 * HOUR - 3),
		items: [
			you('m1', 2 * DAY + 1 * HOUR, 'Summarise the design review notes from Tuesday'),
			said('m2', 2 * DAY + 1 * HOUR - 3, 'Decisions: keep the side panel, drop the onboarding tour. Actions: Mia redraws the empty states by Friday.')
		]
	},
	'wren-c2': {
		...base('wren', 8 * DAY, 8 * DAY - 2),
		items: [
			you('m1', 8 * DAY, 'Summarise the retro notes and pull out the actions'),
			said('m2', 8 * DAY - 2, 'Actions: Sam moves the release checklist into the repo. Jo books a session on flaky tests. No owner yet: the staging outage write-up.')
		]
	},
	'wren-c3': {
		...base('wren', 13 * DAY + 6 * HOUR, 13 * DAY + 6 * HOUR - 4),
		items: [
			you('m1', 13 * DAY + 6 * HOUR, 'Turn the customer interview notes into a one-page summary'),
			said('m2', 13 * DAY + 6 * HOUR - 4, 'Five of the seven people asked for offline mode first. Pricing came up twice, both times about the team plan.')
		]
	}
};

// Hermes sections: what the server holds from elsewhere, and Mosspit's own conversations there.

/** Mosspit's own section conversations. Each row's id is its conversation's. */
const hermesRows: BotView[] = [];
const hermesMeta: Record<string, { remote_id: string | null; continued_from: string; created_at_ms: number }> = {};
/** The Hermes bots added to each server. */
const hermesBots: Record<string, string[]> = { b1: ['researcher'] };
/** The handles the demo server answers to. */
const KNOWN_HANDLES = ['researcher', 'writer', 'ops'];
/** Handles with a key of their own, which every call for them needs. */
const OWN_KEYS: Record<string, string> = { ops: 'ops-key' };
/** The keys entered for Hermes bots, by server and handle. */
const hermesKeys: Record<string, string> = {};

interface RemoteDemo {
	view: RemoteConversationView;
	items: ThreadItem[];
}

/** A conversation from elsewhere: the person's message and the agent's reply. */
function remote(id: string, source: string, title: string, minutes: number, first: string, answer: string, count = 2): RemoteDemo {
	return {
		view: { id, source, title, message_count: count, started_at_ms: ago(minutes + 3), last_active_ms: ago(minutes) },
		items: [you(`${id}-1`, minutes + 3, first), said(`${id}-2`, minutes, answer)]
	};
}

function uploadWorker(): RemoteDemo {
	const at = 2 * DAY + 3 * HOUR;
	return {
		view: { id: 'desk-upload', source: 'desktop', title: 'Refactor the upload worker', message_count: 7, started_at_ms: ago(at + 20), last_active_ms: ago(at) },
		items: [
			you('desk-upload-1', at + 20, 'Refactor the upload worker so retries live in one place.'),
			{ kind: 'message', id: 'desk-upload-2', author: 'bot', from: null, at_ms: ago(at + 19), text: '', reasoning: 'Find every place that retries an upload before moving anything.', attachments: [] },
			{
				kind: 'tools',
				id: 'desk-upload-3',
				calls: [
					{ id: 'du-c1', name: 'terminal', input: 'rg -n "retry" src/worker', status: 'ok', summary: '4 matches', output: 'src/worker/upload.ts:31\nsrc/worker/upload.ts:77\nsrc/worker/chunk.ts:12\nsrc/worker/queue.ts:58', started_at_ms: ago(at + 19), finished_at_ms: ago(at + 19) }
				]
			},
			said('desk-upload-4', at + 18, 'Retries happen in three files. I moved them into `withRetry` in `queue.ts` and the upload tests pass.'),
			you('desk-upload-5', at + 4, 'Keep the backoff at two seconds.'),
			said('desk-upload-6', at, 'Done. The backoff starts at two seconds and doubles up to thirty.')
		]
	};
}

const remoteLists: Record<string, RemoteDemo[]> = {
	'b1/': [
		uploadWorker(),
		remote('cli-cron', 'cli', 'Why is the cron job failing', 3 * DAY, 'Why is the nightly cron job failing?', 'It runs as root but the script expects your home folder. I set HOME in the crontab line.', 4),
		remote('tg-groceries', 'telegram', 'Groceries for the weekend', 50, 'What do I need for the weekend?', 'Eggs, rye bread, lemons, and coffee beans. The milk is fine until Monday.'),
		remote('one-errors', 'oneshot', "Summarise yesterday's error log in three lines", 5 * HOUR, "Summarise yesterday's error log in three lines", 'Two timeouts from the mail relay. One disk warning on /var. Nothing else stood out.'),
		remote('slack-release', 'slack', 'Draft the release announcement', 26 * HOUR, 'Draft the release announcement for 2.3', 'Mosspit 2.3 lets bots wait on you without blocking the others, and fixes the spend counter at midnight.'),
		remote('dc-games', 'discord', 'Pick a board game for Friday', 4 * DAY, 'Pick a board game for five people on Friday', 'Try Codenames. It plays well with five and takes about twenty minutes a round.'),
		remote('dash-nas', 'dashboard', 'Disk usage on the NAS', 6 * DAY, 'How full is the NAS?', 'It is at 81 percent. The photo backups take most of it.'),
		remote('web-flights', 'hermes_browser', 'Compare two flights to Lisbon', 9 * DAY, 'Compare the morning and evening flights to Lisbon', 'The morning flight is cheaper by 40 euros but leaves at 6:10.'),
		remote('local-photos', 'local', 'Rename the photo folders by date', 12 * DAY, 'Rename the photo folders by date', 'Renamed 214 folders to YYYY-MM-DD and left the 3 without dates alone.'),
		remote('cron-backup', 'cron', 'Nightly backup report', 15 * DAY, 'Report on last night’s backup', 'The backup finished in 41 minutes and every checksum matched.')
	],
	'b1/researcher': [
		remote('r-raft', 'cli', 'Read the Raft paper', 7 * HOUR, 'Read the Raft paper and tell me the one idea to keep', 'Keep the idea of a strong leader: every change goes through one node, which makes the log easy to reason about.'),
		remote('r-moss', 'desktop', 'Sources on moss growth rates', 2 * DAY, 'Find sources on how fast moss grows', 'Three field studies agree on 1 to 2 cm a year for cushion mosses in shade.'),
		remote('r-attention', 'telegram', 'Summarise the attention survey', 8 * DAY, 'Summarise the attention survey in a paragraph', 'Most of the gains since 2020 come from making attention cheaper, not from changing what it computes.')
	],
	'b1/writer': [
		remote('w-intro', 'desktop', 'Tighten the README intro', 3 * HOUR, 'Tighten the README intro', 'Cut it to two sentences: what Mosspit is, and who it is for.')
	]
};

function agentName(backend: string, handle: string): string {
	return handle || backends.find((b) => b.id === backend)?.label || '';
}

function hermesRow(id: string, backend: string, handle: string, title: string): BotView {
	const b = backends.find((x) => x.id === backend)!;
	const name = agentName(backend, handle);
	return { ...bot(id, name, title, 'idle', 0, null, backend), conversation: id, look: name, handle, backend_label: b.label };
}

/** Adds one of Mosspit's own section conversations with its session. */
function addHermesConversation(backend: string, handle: string, session: Session, meta: { remote_id: string | null; continued_from: string }): BotView {
	const id = fresh('h');
	const row = hermesRow(id, backend, handle, session.title);
	sessions[id] = { ...session, bot: id };
	hermesMeta[id] = { ...meta, created_at_ms: session.created_at_ms };
	hermesRows.push(row);
	return row;
}

function sectionsView(): HermesSectionView[] {
	return backends
		.filter((b) => b.kind === 'hermes')
		.map((b) => ({
			backend: b.id,
			label: b.label,
			agents: ['', ...(hermesBots[b.id] ?? [])].map((handle) => ({
				handle,
				name: agentName(b.id, handle),
				look: agentName(b.id, handle),
				conversations: hermesRows
					.filter((r) => r.backend === b.id && r.handle === handle)
					.map((r) => conversationView(r))
					.sort((x, y) => y.updated_at_ms - x.updated_at_ms)
			}))
		}));
}

function conversationView(r: BotView): HermesConversationView {
	const meta = hermesMeta[r.id];
	return {
		row: structuredClone(r),
		remote_id: meta.remote_id,
		continued_from: meta.continued_from,
		created_at_ms: meta.created_at_ms,
		updated_at_ms: sessions[r.id]?.updated_at_ms ?? meta.created_at_ms
	};
}

function emitHermes() {
	emit({ type: 'hermes', sections: structuredClone(sectionsView()) });
}

function findRemote(backend: string, handle: string, id: string): RemoteDemo {
	const found = remoteLists[`${backend}/${handle}`]?.find((r) => r.view.id === id);
	if (!found) fail('not_found', 'That conversation is no longer on the server.');
	return found;
}

/** Checks the server has the agent, and that it is one Mosspit lists. */
function hermesAgent(backend: string, handle: string): BackendView {
	const b = backends.find((x) => x.id === backend);
	if (!b) fail('not_found', 'That backend no longer exists.');
	if (b.kind !== 'hermes') fail('invalid', `${b.label} isn't a Hermes server.`);
	if (handle && !(hermesBots[backend] ?? []).includes(handle)) fail('invalid', `${b.label} has no Hermes bot called ${handle} on its list.`);
	return b;
}

/** The toolsets every demo Hermes agent has, as the server lists them after the core cleans the labels. */
const DEMO_TOOLSETS: AbilitiesView['toolsets'] = [
	{ name: 'web', label: 'Web Search & Scraping', enabled: true, configured: true, tools: ['web_extract', 'web_search'] },
	{ name: 'browser', label: 'Browser Automation', enabled: true, configured: true, tools: ['browser_cdp', 'browser_dialog', 'browser_exec', 'browser_vault'] },
	{ name: 'terminal', label: 'Terminal & Processes', enabled: true, configured: true, tools: ['process_manage', 'terminal'] },
	{ name: 'file', label: 'File Operations', enabled: true, configured: true, tools: ['patch', 'read_file', 'search_files', 'write_file'] },
	{ name: 'code_execution', label: 'Code Execution', enabled: true, configured: true, tools: ['execute_code'] },
	{ name: 'vision', label: 'Vision / Image Analysis', enabled: true, configured: true, tools: ['vision_analyze'] },
	{ name: 'skills', label: 'Skills', enabled: true, configured: true, tools: ['skill_manage', 'skill_view', 'skills_list'] },
	{ name: 'todo', label: 'Task Planning', enabled: true, configured: true, tools: ['todo'] },
	{ name: 'memory', label: 'Memory', enabled: true, configured: true, tools: ['memory'] },
	{ name: 'video', label: 'Video Analysis', enabled: false, configured: true, tools: ['video_analyze'] },
	{ name: 'tts', label: 'Text-to-Speech', enabled: false, configured: true, tools: ['text_to_speech'] },
	{ name: 'stt', label: 'Speech-to-Text', enabled: false, configured: true, tools: [] },
	{ name: 'kanban', label: 'Kanban', enabled: false, configured: true, tools: ['kanban_board', 'kanban_card', 'kanban_move'] },
	{ name: 'discord', label: 'Discord (read/participate)', enabled: false, configured: false, tools: ['discord'] }
];

const demoSkill = (name: string, category: string | null, description: string) => ({ name, category, description });

const DEMO_SKILLS: AbilitiesView['skills'] = [
	demoSkill('garden-planner', null, 'Plan beds, planting times and companion plants for a garden.'),
	demoSkill('recipe-scaler', null, 'Scale a recipe up or down and convert its units.'),
	demoSkill('claude-code', 'autonomous-ai-agents', 'Delegate coding to Claude Code CLI (features, PRs).'),
	demoSkill('codex', 'autonomous-ai-agents', 'Delegate coding to OpenAI Codex CLI (features, PRs).'),
	demoSkill('opencode', 'autonomous-ai-agents', 'Delegate coding to OpenCode CLI (features, PR review).'),
	demoSkill('hermes-agent', 'autonomous-ai-agents', 'Use, configure, theme, extend, and orchestrate Hermes Agent.'),
	demoSkill('arxiv', 'research', 'Search arXiv papers by keyword, author and category, and read their abstracts.'),
	demoSkill('blogwatcher', 'research', 'Follow blogs and RSS feeds and say what is new since the last look.'),
	demoSkill('literature-review', 'research', 'Gather sources on a question, read them and write a short review with citations.'),
	demoSkill('polymarket', 'research', 'Read prediction market odds for a question.'),
	demoSkill('release-notes', 'software-development', 'Draft release notes from the merged pull requests since the last tag.'),
	demoSkill('code-review', 'software-development', 'Review a diff for bugs, unclear names and missing tests.'),
	demoSkill('test-driven-development', 'software-development', 'Write the failing test first, then the code that makes it pass.'),
	demoSkill('systematic-debugging', 'software-development', 'Find the cause of a bug by narrowing it down one step at a time.'),
	demoSkill('github-pr-workflow', 'software-development', 'Open, update and merge pull requests with the gh command line.'),
	demoSkill('plan', 'software-development', 'Write a step by step plan before changing code.'),
	demoSkill('requesting-code-review', 'software-development', 'Ask for a review with a clear summary of what changed and why.'),
	demoSkill('subagent-driven-development', 'software-development', 'Split a large change into parts and hand each to a helper agent.'),
	demoSkill('writing-plans', 'software-development', 'Turn a rough idea into a plan another person can follow.'),
	demoSkill('obsidian', null, 'Read and write notes in an Obsidian vault.')
];

/**
 * What a demo agent can use. `?abilities=unreachable` and `?abilities=old` fail both lists as an
 * unreachable or older server would, and `?abilities=fault` fails the skills as current Hermes does.
 */
function demoAbilities(): AbilitiesView {
	const failure = new URLSearchParams(location.search).get('abilities');
	const sentence = (what: string) => {
		if (failure === 'unreachable') return `Couldn't reach Hermes to list its ${what}.`;
		if (failure === 'old') return `This Hermes server is too old to list its ${what}.`;
		if (failure === 'fault' && what === 'skills') return 'Hermes couldn\'t list its skills. That is a fault on the server, not in Mosspit.';
		return null;
	};
	const toolsets_error = sentence('tools');
	const skills_error = sentence('skills');
	return {
		hermes: true,
		toolsets: toolsets_error ? [] : structuredClone(DEMO_TOOLSETS),
		toolsets_error,
		skills: skills_error ? [] : structuredClone(DEMO_SKILLS),
		skills_error
	};
}

/** With `?hermes=unreachable` in the address, each agent's first listing fails as an unreachable server would. */
const listedOnce = new Set<string>();

function listingFails(key: string): boolean {
	if (new URLSearchParams(location.search).get('hermes') !== 'unreachable' || listedOnce.has(key)) return false;
	listedOnce.add(key);
	return true;
}

// One of Mosspit's own conversations waits on an approval, and one continued from the desktop app rests.
{
	const docker = addHermesConversation(
		'b1',
		'',
		{
			...base(null, 6, 3),
			title: 'Prune old docker images',
			items: [
				you('dk1', 6, 'Free some disk space on the build box by pruning old docker images.'),
				{ kind: 'message', id: 'dk2', author: 'bot', from: null, at_ms: ago(5), text: 'Unused images take 38 GB. Pruning them is the quickest win.', reasoning: 'Check what takes the space before deleting anything.', attachments: [] }
			],
			request: {
				id: 'r-dk',
				kind: 'approval',
				summary: 'wants to run a command Hermes flagged: delete unused images.',
				command: 'docker image prune -a',
				choices: ['once', 'session', 'always', 'deny'],
				at_ms: ago(3),
				flagged: true
			}
		},
		{ remote_id: 'api_1795850001_aa', continued_from: '' }
	);
	Object.assign(docker, { state: 'waiting', state_since_ms: ago(3), detail: 'delete unused images' });
	const garden = addHermesConversation(
		'b1',
		'',
		{
			...base(null, 3 * DAY, 26 * HOUR),
			title: 'Plan the garden beds',
			continued: true,
			items: [
				you('gd1', 3 * DAY, 'Plan three raised beds for a shady garden.'),
				said('gd2', 3 * DAY - 1, 'Ferns and hostas in the shadiest bed, lettuce and chard in the one with morning sun, and moss along the path.'),
				{ kind: 'note', id: 'gd3', at_ms: ago(26 * HOUR + 2), tone: 'quiet', text: 'Continued in Mosspit.' },
				you('gd4', 26 * HOUR + 1, 'How deep should the beds be?'),
				{
					kind: 'tools',
					id: 'gd-t',
					calls: [
						{ id: 'gd-c1', name: 'skill_view', input: 'garden-planner', status: 'ok', summary: 'Loaded', output: '', started_at_ms: ago(26 * HOUR + 1), finished_at_ms: ago(26 * HOUR + 1) + 300 },
						{ id: 'gd-c2', name: 'skill_view', input: 'garden-planner → beds/depths.md', status: 'ok', summary: 'Read', output: '', started_at_ms: ago(26 * HOUR + 1), finished_at_ms: ago(26 * HOUR + 1) + 400 },
						{ id: 'gd-c3', name: 'mcp_weather_get_forecast', input: 'Lisbon', status: 'ok', summary: 'Mild, light rain', output: '', started_at_ms: ago(26 * HOUR), finished_at_ms: ago(26 * HOUR) + 900 }
					]
				},
				said('gd5', 26 * HOUR, 'Thirty centimetres is enough for everything on the list.')
			]
		},
		{ remote_id: 'api_1795850002_bb', continued_from: 'desktop' }
	);
	garden.state_since_ms = ago(26 * HOUR);
}

/** A title as the core takes it from a first message. */
function titleOf(text: string): string {
	return shorten(text.split('\n')[0], 60);
}

for (const s of Object.values(sessions)) {
	const first = s.items.find((i) => i.kind === 'message' && i.author === 'you');
	if (first?.kind === 'message') s.title = titleOf(first.text);
}

// The open conversations keep the shorter titles the bot list was drawn with.
for (const b of bots) {
	const open = sessions[b.conversation];
	if (open) open.title = b.title;
	b.conversations = Object.values(sessions).filter((s) => s.bot === b.id).length;
}

// Attachments, with their bytes, as the core keeps them.

interface Stored {
	attachment: Attachment;
	bytes: Uint8Array;
	session: string;
	/** In a draft, added to an edit and not used yet, or part of a message. */
	place: 'draft' | 'loose' | 'kept';
}

const stored = new Map<string, Stored>();

/** The type and size of a PNG or JPEG, read from its header as the core does. */
function imageInfo(bytes: Uint8Array): { type: string; width: number; height: number } | null {
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	const png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
	if (bytes.length >= 24 && png.every((b, i) => bytes[i] === b)) {
		return { type: 'image/png', width: view.getUint32(16), height: view.getUint32(20) };
	}
	if (bytes[0] !== 0xff || bytes[1] !== 0xd8) return null;
	let at = 2;
	while (at + 9 < bytes.length) {
		if (bytes[at] !== 0xff) {
			at += 1;
			continue;
		}
		const marker = bytes[at + 1];
		if (marker === 0xff || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd9)) {
			at += 2;
			continue;
		}
		if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
			return { type: 'image/jpeg', height: view.getUint16(at + 5), width: view.getUint16(at + 7) };
		}
		at += 2 + view.getUint16(at + 2);
	}
	return null;
}

/** Checks and keeps a file, as the core's `attach` does. */
async function attachFile(bytes: Uint8Array, headers: Record<string, string>): Promise<Attachment> {
	const header = (name: string) => decodeURIComponent(headers[name] ?? '');
	const session = header('x-session');
	const name = header('x-name').split(/[\\/]/).pop()?.trim() || 'file';
	const declared = header('x-type').toLowerCase();
	if (trials[session]) fail('invalid', "Attachments can't be added while trying out a bot.");
	const [, s] = find(session);
	// Long enough to see the chip that says the file is being read.
	await wait(350);
	const image = imageInfo(bytes);
	let attachment: Attachment;
	const id = fresh('a');
	if (image) {
		if (bytes.length > MAX_IMAGE_BYTES) fail('invalid', `${name} is too large to attach. Images can be up to 1.5 MB.`);
		attachment = { id, kind: 'image', name, media_type: image.type, size: bytes.length, width: image.width, height: image.height };
	} else {
		if (declared === 'image/png' || declared === 'image/jpeg') fail('invalid', notAnImage(name));
		if (declared.startsWith('image/') && declared !== 'image/svg+xml') fail('invalid', cannotAttach(name));
		if (!isSendableText(bytes)) fail('invalid', cannotAttach(name));
		if (bytes.length > MAX_TEXT_BYTES) fail('invalid', tooLong(name));
		attachment = { id, kind: 'text', name, media_type: declared || 'text/plain', size: bytes.length, width: null, height: null };
	}
	const place = header('x-to') === 'edit' ? 'loose' : 'draft';
	if (place === 'draft') {
		const room = roomFor(s.attachments, attachment.kind, attachment.size);
		if (room) fail('invalid', room);
		s.attachments.push(attachment);
	}
	stored.set(id, { attachment, bytes: bytes.slice(), session, place });
	return structuredClone(attachment);
}

function keep(attachments: readonly Attachment[]) {
	for (const a of attachments) {
		const entry = stored.get(a.id);
		if (entry) entry.place = 'kept';
	}
}

function forget(attachments: readonly Attachment[]) {
	for (const a of attachments) stored.delete(a.id);
}

/** What a demo bot says to show it got the attachments: each one's name and what it holds. */
function acknowledge(attachments: readonly Attachment[]): string {
	if (attachments.length === 0) return '';
	const parts = attachments.map((a) => {
		if (a.kind === 'image') return `${a.name} (an image, ${a.width} × ${a.height})`;
		const bytes = stored.get(a.id)?.bytes;
		const lines = bytes ? new TextDecoder().decode(bytes).split('\n').filter((line) => line.trim()).length : 0;
		return `${a.name} (${lines === 1 ? '1 line' : `${lines} lines`} of text)`;
	});
	const list = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(', ')} and ${parts.at(-1)}`;
	return `I got ${list}. `;
}

// Prices and costs. The real core does this in Rust; the demo only needs plausible numbers.

const MICROS = 1_000_000;

const prices = new Map<string, Price>([
	['hermes-agent', { input: 3 * MICROS, output: 15 * MICROS, cached_input: 300_000, billing: 'metered', source: 'user' }],
	['llama3.2', { input: 0, output: 0, cached_input: null, billing: 'local', source: 'user' }]
]);

function usd(micros: number): string {
	if (micros === 0) return '$0.00';
	if (micros < 10_000) return '<$0.01';
	const cents = Math.floor((micros + 5_000) / 10_000);
	return `$${Math.floor(cents / 100).toLocaleString('en-US')}.${String(cents % 100).padStart(2, '0')}`;
}

function exactUsd(micros: number): string {
	const fraction = String(micros % MICROS).padStart(6, '0').replace(/0+$/, '').padEnd(2, '0');
	return `$${Math.floor(micros / MICROS).toLocaleString('en-US')}.${fraction}`;
}

function parseUsd(text: string, field: string): number {
	const match = /^\$?(\d+)(?:\.(\d{1,6}))?$/.exec(text.trim());
	const micros = match ? Number(match[1]) * MICROS + Number((match[2] ?? '').padEnd(6, '0')) : NaN;
	if (!Number.isSafeInteger(micros)) fail('invalid', `The ${field} price isn't a valid amount.`);
	return micros;
}

function priceView(model: string, price: Price): PriceView {
	return {
		model,
		price,
		input_text: exactUsd(price.input),
		output_text: exactUsd(price.output),
		cached_input_text: price.cached_input === null ? null : exactUsd(price.cached_input)
	};
}

function findPrice(model: string): Price | undefined {
	const exact = prices.get(model);
	if (exact) return exact;
	const prefixes = [...prices.keys()].filter((k) => k.endsWith('*') && model.startsWith(k.slice(0, -1)));
	prefixes.sort((a, b) => b.length - a.length);
	return prefixes.length ? prices.get(prefixes[0]) : undefined;
}

function costOf(model: string | null, usage: Usage): Cost {
	const price = model === null ? undefined : findPrice(model);
	if (!price) return { type: 'unknown' };
	if (price.billing === 'subscription') return { type: 'subscription' };
	if (usage.input_tokens === null || usage.output_tokens === null) return { type: 'unknown' };
	const cached = Math.min(usage.cached_input_tokens ?? 0, usage.input_tokens);
	const total =
		(usage.input_tokens - cached) * price.input +
		cached * (price.cached_input ?? price.input) +
		usage.output_tokens * price.output;
	return { type: 'known', micros: Math.floor((total + MICROS / 2) / MICROS), billing: price.billing };
}

/** The name a bot's turns are priced by, as the core picks it. */
function priceKey(session: string): string | null {
	const b = owner(session);
	if (!b) return null;
	if (backends.find((x) => x.id === b.backend)?.kind === 'codex') return b.model ?? 'codex';
	if (backends.find((x) => x.id === b.backend)?.kind === 'acp') return b.model ?? 'agent';
	if (backends.find((x) => x.id === b.backend)?.kind === 'claude_code') return b.model ?? 'claude-code';
	if (b.model) return b.model;
	return backends.find((x) => x.id === b.backend)?.kind === 'hermes' ? 'hermes-agent' : null;
}

/** Each conversation's turns, newest first. */
const usage: Record<string, TurnUsageView[]> = {};
/** The bot each conversation's turns count for, kept after the conversation is deleted. */
const spentBy: Record<string, string> = {};

/** `reported` is the price an agent gave for the turn, in micros. */
function recordUsage(session: string, atMs: number, input: number, output: number, reported: number | null = null) {
	const by = sessions[session]?.bot;
	if (by) spentBy[session] = by;
	const model = priceKey(session);
	const counts: Usage = { input_tokens: input, output_tokens: output, reasoning_tokens: null, cached_input_tokens: null };
	const kind = backends.find((x) => x.id === owner(session)?.backend)?.kind;
	const cost: Cost =
		kind === 'acp'
			? reported === null
				? { type: 'subscription' }
				: { type: 'known', micros: reported, billing: 'metered' }
			: kind === 'codex' || (kind === 'claude_code' && claudeMode() !== 'metered')
				? { type: 'subscription' }
				: kind === 'claude_code'
					? { type: 'known', micros: reported ?? 0, billing: 'metered' }
					: costOf(model, counts);
	const turn = { at_ms: atMs, model, usage: counts, cost, amount_text: cost.type === 'known' ? usd(cost.micros) : null };
	(usage[session] ??= []).unshift(turn);
}

recordUsage('alder-c0', ago(26 * 60), 20_000, 1_500);
recordUsage('reed-c0', ago(40), 8_410, 1_204);
recordUsage('reed-c0', ago(3), 12_123, 917);
recordUsage('reed-c1', ago(26 * HOUR - 4), 9_870, 640);
recordUsage('reed-c2', ago(3 * DAY + 2 * HOUR - 8), 6_120, 0);
recordUsage('reed-c3', ago(6 * DAY + 4 * HOUR), 14_300, 1_120);
recordUsage('fern-c0', ago(7), 5_320, 688);
recordUsage('sedge-c1', ago(20 * HOUR - 9), 7_400, 910);
recordUsage('sedge-c2', ago(4 * DAY + 3 * HOUR - 12), 6_050, 720);
recordUsage('clover-c0', ago(48), 2_210, 64);
recordUsage('wren-c0', ago(90), 1_830, 412);
recordUsage('wren-c1', ago(2 * DAY + 1 * HOUR - 3), 2_400, 380);
recordUsage('wren-c2', ago(8 * DAY - 2), 2_150, 340);
recordUsage('bramble-c0', ago(9), 14_210, 388, 21_000);
recordUsage('bramble-c0', ago(4), 19_870, 512);
if (codexMode() === 'ready') recordUsage('rowan-c0', ago(5), 18_940, 212);
else delete sessions['rowan-c0'];
if (hasClaude()) recordUsage('sorrel-c0', ago(6), 24_310, 296, 41_200);
else delete sessions['sorrel-c0'];

function spend(turns: TurnUsageView[]) {
	let known = 0;
	let unknown = 0;
	let subscription = 0;
	for (const t of turns) {
		if (t.cost.type === 'known') known += t.cost.micros;
		else if (t.cost.type === 'unknown') unknown += 1;
		else subscription += 1;
	}
	return { known, known_text: usd(known), unknown_turns: unknown, subscription_turns: subscription };
}

// Schedules. The demo runs its own small scheduler: one schedule comes due a minute or two
// after the page opens, and Run now plays a run as a turn does.

interface DemoRun {
	id: number;
	due_ms: number;
	at_ms: number;
	ending: RunEnding;
	reason: string;
	late: boolean;
	manual: boolean;
	/** The run's conversation, which is also its row's id. */
	session: string | null;
	/** Whether the run's own first turn has ended, which is what counts towards pausing. */
	ended: boolean;
}

interface DemoSchedule {
	id: string;
	bot: string;
	name: string;
	message: string;
	repeat: Repeat;
	catch_up: CatchUp;
	paused: boolean;
	pause_reason: string | null;
	failures: number;
	anchor_ms: number;
	next_due_ms: number | null;
	done: boolean;
	created_at_ms: number;
	/** Newest first. */
	runs: DemoRun[];
}

/** The rows of runs' conversations, keyed by their own ids as the core keys them. */
const runRows: BotView[] = [];
let demoHour12 = false;
let nextRun = 1;
const STILL_GOING = 'the last run was still going.';

/** Monday 1 to Sunday 7. */
const weekday = (d: Date) => ((d.getDay() + 6) % 7) + 1;

function atTime(day: Date, hour: number, minute: number): number {
	const d = new Date(day);
	d.setHours(hour, minute, 0, 0);
	return d.getTime();
}

function dayOffset(from: number, days: number): Date {
	const d = new Date(from);
	d.setHours(0, 0, 0, 0);
	d.setDate(d.getDate() + days);
	return d;
}

/** The local times a rule comes due on one day. */
function timesOn(r: Repeat, day: Date): number[] {
	switch (r.kind) {
		case 'daily':
			return [atTime(day, r.at.hour, r.at.minute)];
		case 'weekdays':
			return weekday(day) <= 5 ? [atTime(day, r.at.hour, r.at.minute)] : [];
		case 'days':
			return r.days.includes(weekday(day)) ? [atTime(day, r.at.hour, r.at.minute)] : [];
		case 'hours': {
			const times = [];
			for (let h = 0; h < 24; h += r.every) times.push(atTime(day, h, r.minute));
			return times;
		}
		default:
			return [];
	}
}

/** When a rule next comes due after `after`, as the core works it out, on the browser's clock. */
function demoNext(r: Repeat, after: number, anchor: number): number | null {
	if (r.kind === 'minutes') {
		const step = r.every * MINUTE;
		return anchor + (Math.floor(Math.max(0, after - anchor) / step) + 1) * step;
	}
	if (r.kind === 'once') {
		const due = new Date(r.on.year, r.on.month - 1, r.on.day, r.at.hour, r.at.minute).getTime();
		return due > after ? due : null;
	}
	for (let i = -1; i < 9; i++) {
		const found = timesOn(r, dayOffset(after, i)).find((t) => t > after);
		if (found !== undefined) return found;
	}
	return null;
}

/** The last `count` times a rule came due before `before`, newest first. */
function demoPrevious(r: Repeat, before: number, count: number): number[] {
	const out: number[] = [];
	for (let i = 0; out.length < count && i < 60; i++) {
		out.push(...timesOn(r, dayOffset(before, -i)).filter((t) => t < before).reverse());
	}
	return out.slice(0, count);
}

function demoClock(hour: number, minute: number): string {
	const mm = String(minute).padStart(2, '0');
	if (!demoHour12) return `${String(hour).padStart(2, '0')}:${mm}`;
	return `${hour % 12 === 0 ? 12 : hour % 12}:${mm} ${hour < 12 ? 'AM' : 'PM'}`;
}

/** The rule in words, as the core says it. */
function demoRule(r: Repeat): string {
	const SHORT = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
	const MONTH = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
	switch (r.kind) {
		case 'daily':
			return `Every day at ${demoClock(r.at.hour, r.at.minute)}`;
		case 'weekdays':
			return `Weekdays at ${demoClock(r.at.hour, r.at.minute)}`;
		case 'days': {
			const days = [...r.days].sort();
			const key = days.join('');
			const when =
				key === '1234567'
					? 'Every day'
					: key === '12345'
						? 'Weekdays'
						: key === '67'
							? 'Weekends'
							: days.length === 1
								? `${['Mondays', 'Tuesdays', 'Wednesdays', 'Thursdays', 'Fridays', 'Saturdays', 'Sundays'][days[0] - 1]}`
								: `${days.slice(0, -1).map((d) => SHORT[d - 1]).join(', ')} and ${SHORT[days[days.length - 1] - 1]}`;
			return `${when} at ${demoClock(r.at.hour, r.at.minute)}`;
		}
		case 'hours': {
			const past = r.minute === 0 ? 'on the hour' : `at ${r.minute} past`;
			if (r.every === 24) return `Every day at ${demoClock(0, r.minute)}`;
			return r.every === 1 ? `Every hour, ${past}` : `Every ${r.every} hours, ${past}`;
		}
		case 'minutes':
			return `Every ${r.every} minutes`;
		case 'once': {
			const year = r.on.year === new Date().getFullYear() ? '' : ` ${r.on.year}`;
			return `Once on ${r.on.day} ${MONTH[r.on.month - 1]}${year} at ${demoClock(r.at.hour, r.at.minute)}`;
		}
	}
}

function checkRepeat(r: Repeat) {
	if (r.kind === 'days' && r.days.length === 0) fail('invalid', 'Choose at least one day.');
	if (r.kind === 'minutes' && r.every < 5) fail('invalid', 'The shortest is 5 minutes.');
	if (r.kind === 'minutes' && r.every > 720) fail('invalid', 'The longest is 720 minutes. For longer, use every few hours.');
	if (r.kind === 'hours' && (r.every < 1 || r.every > 24)) fail('invalid', 'Choose every 1 to 24 hours.');
}

/** A run's row: the bot's name and face, with the schedule's name as its title. */
function runRow(id: string, s: DemoSchedule, state: RunState, sinceMs: number): BotView {
	const b = bots.find((x) => x.id === s.bot)!;
	return { ...structuredClone(b), id, conversation: id, conversations: 1, title: s.name, role: '', group: null, state, state_since_ms: sinceMs, detail: null, stopping: false, strained: false, worked: 0 };
}

/** A past run with its conversation, as the demo starts with. */
function pastRun(s: DemoSchedule, due: number, ending: RunEnding, extra: Partial<DemoRun> = {}, state: RunState = 'idle'): DemoRun {
	const at = extra.at_ms ?? due + 4000;
	const run: DemoRun = { id: nextRun++, due_ms: due, at_ms: at, ending, reason: '', late: false, manual: false, session: null, ended: true, ...extra };
	if (ending === 'skipped' || ending === 'missed') return run;
	const id = fresh('run');
	run.session = id;
	const minutes = (now() - at) / MINUTE;
	const items: ThreadItem[] = [you(`${id}-1`, minutes, s.message)];
	if (ending === 'finished') {
		items.push(said(`${id}-2`, minutes - 1, s.bot === 'reed' ? 'The build is green. One test was slow: `reconnect` took 41 seconds, which is twice its usual time.' : 'Nothing new needs you.'));
		items.push({ kind: 'usage', id: `${id}-3`, at_ms: at + 60_000, input_tokens: 4_210, output_tokens: 180, reasoning_tokens: null, working_ms: 4_100 });
	} else if (ending === 'stuck') {
		items.push({ kind: 'note', id: `${id}-2`, at_ms: at + 2000, tone: 'stuck', text: run.reason });
	} else if (ending === 'stopped') {
		items.push(said(`${id}-2`, minutes - 0.5, 'Looking at the last'));
		items.push({ kind: 'note', id: `${id}-3`, at_ms: at + 40_000, tone: 'quiet', text: 'Stopped.' });
	}
	sessions[id] = { ...base(id, minutes, minutes - 1), title: s.name, items };
	runRows.push(runRow(id, s, state, at + 60_000));
	if (ending === 'finished') recordUsage(id, at + 60_000, 4_210, 180);
	return run;
}

const LIMITING = 'The backend is limiting requests.';

const demoSchedules: DemoSchedule[] = (() => {
	const t = now();
	const make = (id: string, bot: string, name: string, message: string, repeat: Repeat, patch: Partial<DemoSchedule> = {}): DemoSchedule => ({
		id,
		bot,
		name,
		message,
		repeat,
		catch_up: 'run_late',
		paused: false,
		pause_reason: null,
		failures: 0,
		anchor_ms: t - 9 * DAY * MINUTE,
		next_due_ms: null,
		done: false,
		created_at_ms: t - 9 * DAY * MINUTE,
		runs: [],
		...patch
	});

	const build = make('sch-build', 'reed', 'Morning build check', 'Check last night’s build and tell me what broke, if anything.', { kind: 'weekdays', at: { hour: 9, minute: 0 } });
	const due = demoPrevious(build.repeat, t, 6);
	build.runs = [
		pastRun(build, due[0], 'finished'),
		pastRun(build, due[1], 'stuck', { reason: LIMITING }),
		pastRun(build, due[2], 'stopped'),
		pastRun(build, due[3], 'skipped', { reason: STILL_GOING }),
		pastRun(build, due[4], 'missed'),
		pastRun(build, due[5], 'finished', { late: true, at_ms: due[5] + 42 * MINUTE })
	];

	const sweep = make('sch-sweep', 'fern', 'Inbox sweep', 'Sweep the support inbox and draft replies to anything urgent.', { kind: 'minutes', every: 30 }, { anchor_ms: t - 4 * MINUTE - 9 * HOUR * MINUTE });
	sweep.runs = [pastRun(sweep, t - 64 * MINUTE, 'finished'), pastRun(sweep, t - 34 * MINUTE, 'finished')].reverse();
	const waitingRun = pastRun(sweep, t - 4 * MINUTE, 'waiting', { ended: false }, 'waiting');
	const ws = sessions[waitingRun.session!];
	ws.items = [you(`${waitingRun.session}-1`, 4, sweep.message), said(`${waitingRun.session}-2`, 3, 'Two messages look urgent. I drafted replies to both.')];
	ws.request = { id: fresh('r'), kind: 'approval', summary: 'wants to send the two drafted replies.', command: 'mail send --drafts urgent', choices: ['once', 'deny'], at_ms: ago(2), flagged: false };
	runRows[runRows.length - 1].detail = 'send the two drafted replies';
	runRows[runRows.length - 1].state_since_ms = ago(2);
	sweep.runs.unshift(waitingRun);

	const later = new Date(t + 5 * DAY * MINUTE);
	const reminder = make('sch-release', 'fern', 'Release reminder', 'Remind me to tag the release and post the notes.', {
		kind: 'once',
		on: { year: later.getFullYear(), month: later.getMonth() + 1, day: later.getDate() },
		at: { hour: 14, minute: 0 }
	}, { paused: true, catch_up: 'skip' });

	const audit = make('sch-audit', 'alder', 'Dependency audit', 'Check our dependencies for new security advisories.', { kind: 'daily', at: { hour: 7, minute: 30 } }, {
		paused: true,
		pause_reason: LIMITING,
		failures: 3
	});
	audit.runs = demoPrevious(audit.repeat, t, 3).map((d) => pastRun(audit, d, 'stuck', { reason: LIMITING }));

	// Comes due a minute or two after the page opens.
	const soon = new Date(t + 90_000);
	soon.setSeconds(0, 0);
	if (soon.getTime() < t + 60_000) soon.setMinutes(soon.getMinutes() + 1);
	const standup = make('sch-standup', 'clover', 'Standup notes', 'Write three lines for standup from yesterday’s commits.', { kind: 'daily', at: { hour: soon.getHours(), minute: soon.getMinutes() } }, { created_at_ms: t - MINUTE, anchor_ms: t - MINUTE });

	const all = [build, sweep, reminder, audit, standup];
	for (const s of all) s.next_due_ms = s.paused ? null : demoNext(s.repeat, t, s.anchor_ms);
	return all;
})();

function scheduleOfRun(session: string): DemoSchedule | undefined {
	return demoSchedules.find((s) => s.runs.some((r) => r.session === session));
}

function scheduleView(s: DemoSchedule): ScheduleView {
	const b = bots.find((x) => x.id === s.bot);
	const withSession = s.runs.filter((r) => r.session);
	const latest = withSession[0]?.session ?? null;
	const row = latest ? runRows.find((r) => r.id === latest) ?? null : null;
	const awake = withSession
		.slice(1)
		.map((r) => runRows.find((x) => x.id === r.session))
		.filter((x): x is BotView => !!x && x.state !== 'idle');
	const last = s.runs[0];
	const ran = s.runs.find((r) => r.session);
	return structuredClone({
		id: s.id,
		bot: s.bot,
		bot_name: b?.name ?? '',
		look: b?.look ?? '',
		name: s.name,
		message: s.message,
		repeat: s.repeat,
		rule_text: demoRule(s.repeat),
		catch_up: s.catch_up,
		paused: s.paused,
		pause_reason: s.pause_reason,
		failures: s.failures,
		next_due_ms: s.paused || s.done ? null : s.next_due_ms,
		done: s.done,
		runs: s.runs.length,
		last_ran_ms: ran?.at_ms ?? null,
		last: last ? { kind: last.session ? 'ran' : last.ending === 'missed' ? 'missed' : 'skipped', due_ms: last.due_ms, at_ms: last.at_ms, late: last.late } : null,
		row,
		awake,
		created_at_ms: s.created_at_ms
	} satisfies ScheduleView);
}

function schedulesView(): ScheduleView[] {
	return demoSchedules.map(scheduleView);
}

function emitSchedules() {
	emit({ type: 'schedules', schedules: schedulesView() });
}

function findSchedule(id: string): DemoSchedule {
	const s = demoSchedules.find((x) => x.id === id);
	if (!s) fail('not_found', 'That schedule no longer exists.');
	return s;
}

function lastRunGoing(s: DemoSchedule): boolean {
	const latest = s.runs.find((r) => r.session)?.session;
	const r = latest ? runRows.find((x) => x.id === latest) : undefined;
	return !!r && isBusy(r.state);
}

/** Starts a run: a new conversation for it, sent the schedule's message. */
function startRun(s: DemoSchedule, due: number, manual: boolean) {
	const id = fresh('run');
	sessions[id] = { ...base(id), title: s.name };
	runRows.push(runRow(id, s, 'idle', now()));
	s.runs.unshift({ id: nextRun++, due_ms: due, at_ms: now(), ending: 'working', reason: '', late: false, manual, session: id, ended: false });
	startTurn(id, s.message, false);
	emitSchedules();
}

/** Keeps a run's record in step with its conversation's state, as the core does when a turn ends. */
function noteRun(session: string, state: RunState, detail: string | null) {
	const s = scheduleOfRun(session);
	const run = s?.runs.find((r) => r.session === session);
	if (!s || !run) return;
	const first = !run.ended;
	if (state === 'thinking' || state === 'tool') run.ending = 'working';
	else if (state === 'waiting') run.ending = 'waiting';
	else if (state === 'done') {
		run.ending = 'finished';
		run.ended = true;
		if (first) s.failures = 0;
	} else if (state === 'error') {
		run.ending = 'stuck';
		run.reason = detail ?? '';
		run.ended = true;
		if (first) s.failures += 1;
		if (first && s.failures >= 3 && !s.paused) {
			s.paused = true;
			s.pause_reason = run.reason;
		}
	} else if (state === 'idle' && (run.ending === 'working' || run.ending === 'waiting')) {
		run.ending = 'stopped';
		run.ended = true;
	}
	emitSchedules();
}

/** Looks at the clock every few seconds, as the core's scheduler does at least every thirty. */
function demoScheduler() {
	setInterval(() => {
		const t = now();
		let changed = false;
		for (const s of demoSchedules) {
			if (s.paused || s.done || s.next_due_ms === null || s.next_due_ms > t) continue;
			const due = s.next_due_ms;
			s.next_due_ms = s.repeat.kind === 'once' ? null : demoNext(s.repeat, t, s.anchor_ms);
			s.done = s.repeat.kind === 'once';
			changed = true;
			if (lastRunGoing(s)) {
				s.runs.unshift({ id: nextRun++, due_ms: due, at_ms: t, ending: 'skipped', reason: STILL_GOING, late: false, manual: false, session: null, ended: true });
			} else {
				startRun(s, due, false);
			}
		}
		if (changed) emitSchedules();
	}, 5000);
}

function scheduleFields(args: Args): Pick<DemoSchedule, 'bot' | 'name' | 'message' | 'repeat' | 'catch_up'> {
	const name = ((args.name as string) ?? '').trim();
	const message = ((args.message as string) ?? '').trim();
	const repeat = args.repeat as Repeat;
	if (!bots.some((b) => b.id === args.bot)) fail('invalid', 'Choose a bot.');
	if (!name) fail('invalid', 'Give the schedule a name.');
	if ([...name].length > 60) fail('invalid', "A schedule's name can be at most 60 characters.");
	if (!message) fail('invalid', 'Write the message to send.');
	checkRepeat(repeat);
	return { bot: args.bot as string, name, message, repeat, catch_up: args.catchUp as CatchUp };
}

/** Removes a schedule's runs and their conversations. */
function dropRuns(s: DemoSchedule) {
	for (const run of s.runs) {
		if (!run.session) continue;
		cancel(run.session);
		delete sessions[run.session];
		const at = runRows.findIndex((r) => r.id === run.session);
		if (at !== -1) runRows.splice(at, 1);
	}
}

function scheduleCommand(cmd: string, args: Args): unknown {
	const id = args.schedule as string;
	switch (cmd) {
		case 'new_schedule': {
			if (demoSchedules.length >= 50) fail('invalid', 'Mosspit keeps at most 50 schedules. Delete one to make another.');
			const fields = scheduleFields(args);
			const t = now();
			const next = demoNext(fields.repeat, t, t);
			if (next === null) fail('invalid', "Choose a time that hasn't passed yet.");
			const s: DemoSchedule = { id: fresh('sch'), ...fields, paused: false, pause_reason: null, failures: 0, anchor_ms: t, next_due_ms: next, done: false, created_at_ms: t, runs: [] };
			demoSchedules.push(s);
			emitSchedules();
			return scheduleView(s);
		}
		case 'edit_schedule': {
			const s = findSchedule(id);
			const fields = scheduleFields(args);
			const t = now();
			const same = JSON.stringify(fields.repeat) === JSON.stringify(s.repeat);
			if (!same) {
				const next = demoNext(fields.repeat, t, t);
				if (next === null) fail('invalid', "Choose a time that hasn't passed yet.");
				Object.assign(s, { anchor_ms: t, next_due_ms: next, done: false });
			}
			Object.assign(s, fields);
			for (const run of s.runs) {
				const r = runRows.find((x) => x.id === run.session);
				if (r) r.title = s.name;
			}
			emitSchedules();
			return scheduleView(s);
		}
		case 'delete_schedule': {
			const s = findSchedule(id);
			dropRuns(s);
			demoSchedules.splice(demoSchedules.indexOf(s), 1);
			emitSchedules();
			emitPending();
			return null;
		}
		case 'pause_schedule': {
			const s = findSchedule(id);
			Object.assign(s, { paused: true, pause_reason: null });
			emitSchedules();
			return scheduleView(s);
		}
		case 'resume_schedule': {
			const s = findSchedule(id);
			const t = now();
			const next = demoNext(s.repeat, t, t);
			if (next === null && !s.done) fail('invalid', 'Its time has passed. Edit the schedule to choose another.');
			Object.assign(s, { paused: false, pause_reason: null, failures: 0, anchor_ms: t, next_due_ms: next });
			emitSchedules();
			return scheduleView(s);
		}
		case 'run_schedule_now': {
			const s = findSchedule(id);
			if (lastRunGoing(s)) fail('busy', `The last run of ${s.name} is still going. Run it again once it finishes.`);
			startRun(s, now(), true);
			return null;
		}
		case 'schedule_runs': {
			const s = findSchedule(id);
			const runs = s.runs.slice(0, args.limit as number).map((run) => ({
				id: run.id,
				due_ms: run.due_ms,
				at_ms: run.at_ms,
				ending: run.ending,
				reason: run.reason,
				late: run.late,
				manual: run.manual,
				spend: run.session ? spend(usage[run.session] ?? []) : null,
				row: (run.session && runRows.find((r) => r.id === run.session)) || null
			}));
			const total = spend(s.runs.flatMap((r) => (r.session ? (usage[r.session] ?? []) : [])));
			return structuredClone({ runs, count: s.runs.length, total });
		}
		case 'schedule_preview': {
			const repeat = args.repeat as Repeat;
			checkRepeat(repeat);
			return { next_due_ms: demoNext(repeat, now(), now()), rule_text: demoRule(repeat) };
		}
		case 'set_hour12':
			demoHour12 = !!args.hour12;
			emitSchedules();
			return null;
	}
	return undefined;
}

// Requests. Each bot's history, newest first, with the open ones still waiting.

const requestLogs: Record<string, RequestLogView[]> = {
	'reed-c0': [
		{ id: 'r0', asked_at_ms: ago(30), kind: 'approval', summary: 'wants to run the gateway tests 20 times.', command: 'pnpm test gateway -- --repeat 20', result_text: 'Allowed for this session', waiting: false, closed_at_ms: ago(29) },
		{ id: 'r00', asked_at_ms: ago(26 * 60), kind: 'approval', summary: 'wants to force-push main.', command: 'git push --force origin main', result_text: 'Denied', waiting: false, closed_at_ms: ago(26 * 60 - 1) }
	],
	'fern-c0': [
		{ id: 'r01', asked_at_ms: ago(9), kind: 'question', summary: 'asks: group the changes by area or by type?', command: null, result_text: 'Answered: by type, fixes first', waiting: false, closed_at_ms: ago(9) }
	]
};

function logRequest(session: string, request: RequestView) {
	(requestLogs[session] ??= []).unshift({
		id: request.id,
		asked_at_ms: request.at_ms,
		kind: request.kind,
		summary: request.summary,
		command: request.command,
		result_text: 'Waiting on you',
		waiting: true,
		closed_at_ms: null
	});
}

function closeRequest(session: string, id: string, resultText: string) {
	const entry = requestLogs[session]?.find((e) => e.id === id);
	if (entry) Object.assign(entry, { result_text: resultText, waiting: false, closed_at_ms: now() });
}

for (const [id, s] of Object.entries(sessions)) if (s.request) logRequest(id, s.request);

function pendingList(): PendingView[] {
	return [...bots, ...hermesRows, ...runRows]
		.filter((b) => sessions[b.conversation]?.request)
		.map((b) => ({ session: b.conversation, bot: b.id, bot_name: b.name, request: sessions[b.conversation].request! }))
		.sort((a, b) => a.request.at_ms - b.request.at_ms);
}

function emitPending() {
	emit({ type: 'pending', requests: structuredClone(pendingList()) });
}

function emit(update: ViewUpdate) {
	channel?.onmessage(update);
}

function emitBots() {
	for (const b of bots) b.unmovable = unmovableOf(b);
	emit({ type: 'bots', bots: structuredClone(bots) });
}

/** Why a bot's backend and model can't change now, in the core's words, or null when they can. */
function unmovableOf(b: BotView): string | null {
	if (b.state === 'waiting') return `${b.name} is waiting on you, so its backend and model can't change until you answer.`;
	if ((sessions[b.conversation]?.waiting.length ?? 0) > 0) {
		return `${b.name} has a message waiting to be sent, so its backend and model can't change until it goes.`;
	}
	if (isBusy(b.state)) return `${b.name} is working, so its backend and model can't change until it finishes.`;
	return null;
}

/** Where each bot last worked and what it could do there, kept while it runs elsewhere. */
const places: Record<string, CodexSettings> = {};

interface Move {
	backend: string;
	handle: string;
	model: string | null;
	codex: CodexSettings | null;
	agent: AgentSettings | null;
}

/** Moves a demo bot as the core does: refused while it works, noted in its conversation. */
function moveDemoBot(b: BotView, to: Move) {
	const target = backends.find((x) => x.id === to.backend);
	if (!target) fail('not_found', 'That backend no longer exists.');
	const handle = checkedHandle(target, to.handle);
	const model = target.kind === 'hermes' ? null : (to.model ?? '').trim() || null;
	if (target.kind === 'open_ai' && !model) fail('invalid', 'Choose a model for the bot.');
	const moved = target.id !== b.backend || handle !== b.handle;
	const remodelled = model !== b.model;
	if (moved || remodelled) {
		const why = unmovableOf(b);
		if (why) fail('busy', why);
	}
	if (moved && target.acp && !target.acp.schedules && demoSchedules.some((x) => x.bot === b.id)) {
		fail(
			'invalid',
			`${target.acp.name}'s terms allow it to run only for a person at the keyboard, so ${b.name} can't move there while it has schedules. Delete its schedules first.`
		);
	}
	const kind = target.kind;
	const place = b.codex ?? (b.agent ? { ...places[b.id], folder: b.agent.folder } : places[b.id]);
	if (kind === 'codex' || kind === 'claude_code') {
		const kept = place ? { folder: place.folder ?? '', access: place.access ?? 'read', effort: '' } : null;
		b.codex = checkedPlace(to.codex ?? (moved ? kept : b.codex));
		b.agent = null;
	} else if (kind === 'acp') {
		const kept = { folder: place?.folder ?? '', options: {} };
		b.agent = checkedAgent(to.agent ?? (moved ? kept : b.agent));
		b.codex = null;
	} else {
		if (place) places[b.id] = { folder: place.folder ?? '', access: place.access ?? 'read', effort: '' };
		b.codex = null;
		b.agent = null;
	}
	if (b.codex) places[b.id] = { ...b.codex };
	// An effort is kept only on the same backend with the same model.
	if (b.codex) b.effort = b.codex.effort;
	else if (kind !== 'open_ai' || moved || remodelled) b.effort = '';
	b.backend = target.id;
	b.backend_label = target.label;
	b.handle = handle;
	b.model = model;
	b.steers = kind !== 'open_ai' && kind !== 'acp';
	if (moved || remodelled) {
		const where = handle ? `${handle} on ${target.label}` : target.label;
		const named = [...CLAUDE_MODELS, ...CODEX_MODELS].find((m) => m.id === model)?.name;
		const shown = kind === 'claude_code' || kind === 'codex' ? (named ?? model) : model;
		noteIdentity(b.conversation, `Now on ${where}${shown ? ` with ${shown}` : ''}.`);
	}
}

function patch(session: string, ...patches: ThreadPatch[]) {
	const s = sessions[session];
	if (!s) return;
	for (const p of patches) {
		if (p.op === 'push') s.items.push(p.item);
		else if (p.op === 'replace') s.items = s.items.map((i) => (i.id === p.item.id ? p.item : i));
		else if (p.op === 'request') s.request = p.request;
		else if (p.op === 'truncate') {
			const i = s.items.findIndex((item) => item.id === p.id);
			if (i !== -1) s.items = s.items.slice(0, i);
		} else if (p.op === 'last_turn') s.lastTurn = p.last_turn;
		else if (p.op === 'waiting') s.waiting = p.waiting;
		else {
			const item = s.items.find((i) => i.id === p.id);
			if (item?.kind === 'message') {
				if (p.op === 'append_text') item.text += p.delta;
				else item.reasoning += p.delta;
			}
		}
	}
	const lastTurn = lastTurnOf(session);
	if (!sameLastTurn(lastTurn, s.lastTurn)) {
		s.lastTurn = lastTurn;
		patches.push({ op: 'last_turn', last_turn: lastTurn });
	}
	s.seq += 1;
	s.updated_at_ms = now();
	emit({ type: 'thread', session, seq: s.seq, patches: structuredClone(patches) });
	if (patches.some((p) => p.op === 'request')) emitPending();
}

const HERMES_KEEPS = "Hermes keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const CODEX_KEEPS = "Codex keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";
const AGENT_KEEPS = "The agent keeps its own record of this conversation, so this reply can't be taken back. Send a new message instead.";

const isYou = (item: ThreadItem) => item.kind === 'message' && item.author === 'you';

function sameLastTurn(a: LastTurn, b: LastTurn): boolean {
	return a.try_again === b.try_again && a.edit === b.edit && a.tools === b.tools && a.start === b.start;
}

/**
 * Where the last turn starts. A turn begun in the demo starts with a message whose id is a
 * number, as the core's are, and messages that joined it have other ids. The sample turns
 * written above come first, so one of them is last only when no turn has begun since.
 */
function turnStart(s: Session): number {
	const numbered = s.items.findLastIndex((item) => isYou(item) && /^\d+$/.test(item.id));
	return numbered !== -1 ? numbered : s.items.findLastIndex(isYou);
}

/** What a conversation's last turn allows, by the core's rules. */
function lastTurnOf(session: string): LastTurn {
	const s = sessions[session];
	const b = owner(session);
	if (!s || !b) return NO_LAST_TURN;
	const at = turnStart(s);
	if (at === -1) return NO_LAST_TURN;
	const start = /^\d+$/.test(s.items[at].id) ? Number(s.items[at].id) : null;
	const after = s.items.slice(at + 1);
	const tools = after.reduce((n, i) => n + (i.kind === 'tools' ? i.calls.length : 0), 0);
	const state = b.conversation === session ? b.state : s.rest;
	if (isBusy(state) || s.waiting.length > 0) return { try_again: false, edit: false, tools, start };
	// A turn another bot's message started is not the person's to take back.
	const opened = s.items[at];
	if (opened.kind === 'message' && opened.from) return { try_again: false, edit: false, tools, start };
	const first = !s.continued && !s.items.slice(0, at).some(isYou);
	if (s.continued && start === null) return { try_again: false, edit: false, tools, start };
	if (kindOf(b) === 'open_ai' || !s.accepted || first) return { try_again: true, edit: true, tools, start };
	const failed = after.some((i) => i.kind === 'note' && (i.tone === 'stuck' || i.text === 'Stopped.'));
	return { try_again: failed, edit: false, tools, start };
}

function kindOf(b: BotView): BackendKind | undefined {
	return backends.find((x) => x.id === b.backend)?.kind;
}

/** Tells the UI when a change of state changed what the last turn allows. */
function syncLastTurn(session: string) {
	const s = sessions[session];
	if (s && !sameLastTurn(lastTurnOf(session), s.lastTurn)) patch(session);
}

/** Takes back the last turn as the core would and sends it again, or `edited` with `ids` in its place. */
function redoTurn(session: string, edited: string | null, ids: string[] | null) {
	const [b, s] = find(session);
	if (b.conversation !== session) fail('invalid', `This isn't ${b.name}'s current conversation. Open it to continue it.`);
	if (isBusy(b.state)) fail('busy', 'The bot is still working on the last message.');
	const text = edited?.trim() ?? null;
	if (text === '' && !ids?.length) fail('invalid', 'The message is empty.');
	const at = turnStart(s);
	const message = s.items[at];
	if (message?.kind !== 'message') {
		fail('invalid', text === null ? 'There is no message to send again yet.' : 'There is no message to edit yet.');
	}
	const attachments =
		text === null || ids === null
			? message.attachments
			: ids.map((id) => {
					const own = message.attachments.find((a) => a.id === id);
					const entry = stored.get(id);
					if (own) return own;
					if (entry?.session !== session || entry.place !== 'loose') {
						fail('invalid', 'One of the attachments is no longer there. Attach it again.');
					}
					return entry.attachment;
				});
	const allowed = lastTurnOf(session);
	if (!(text === null ? allowed.try_again : allowed.edit)) {
		const kind = kindOf(b);
		fail('invalid', kind === 'codex' ? CODEX_KEEPS : kind === 'claude_code' ? CLAUDE_KEEPS : kind === 'acp' ? AGENT_KEEPS : HERMES_KEEPS);
	}
	const first = !s.continued && !s.items.slice(0, at).some(isYou);
	// A failed Hermes turn the server saw stays, and the same message goes again.
	if (kindOf(b) === 'open_ai' || !s.accepted || first) {
		if (first && text !== null) s.title = '';
		patch(session, { op: 'truncate', id: message.id });
	}
	startTurn(session, text ?? message.text, false, attachments);
}

/** The row of the bot whose open conversation this is, or a trial's. */
function row(session: string): BotView | undefined {
	return (
		bots.find((x) => x.conversation === session) ??
		hermesRows.find((x) => x.conversation === session) ??
		runRows.find((x) => x.conversation === session) ??
		trials[session]
	);
}

/** The bot a conversation belongs to, open or not, or a trial's row. */
function owner(session: string): BotView | undefined {
	const by = sessions[session]?.bot;
	return by ? (bots.find((x) => x.id === by) ?? hermesRows.find((x) => x.id === by) ?? runRows.find((x) => x.id === by)) : trials[session];
}

/** A bot by its id, or a trial by its own. */
function findBot(id: string): BotView {
	const b = bots.find((x) => x.id === id) ?? hermesRows.find((x) => x.id === id) ?? runRows.find((x) => x.id === id) ?? trials[id];
	if (!b) fail('not_found', 'That bot no longer exists.');
	return b;
}

function setState(session: string, state: RunState, detail: string | null = null) {
	const b = row(session);
	if (!b) return;
	b.state = state;
	b.detail = detail;
	b.state_since_ms = now();
	if (state === 'idle' || state === 'done' || state === 'error') {
		b.stopping = false;
		b.strained = false;
		b.worked = 0;
	}
	emitRow(session);
	syncLastTurn(session);
	if (runRows.includes(b)) noteRun(session, state, detail);
}

/** Tells the UI a row changed: the bot list for a bot, its own view for a trial. */
function emitRow(session: string) {
	const t = trials[session];
	if (t) emit({ type: 'trial', bot: structuredClone(t) });
	else if (hermesRows.some((r) => r.conversation === session)) emitHermes();
	else if (runRows.some((r) => r.conversation === session)) emitSchedules();
	else emitBots();
}

const WREN_INSTRUCTIONS = `Summarise the meeting notes I give you for people who were not in the room. They will read the summary on a phone between other things, so it has to make sense on its own and in a minute or two.

Start with the decisions. A decision is anything the group agreed to do, stop doing or leave as it is. Write each one as a plain sentence that names what was decided and, when the notes say so, who decided it. Do not soften a decision into a discussion, and do not turn a discussion into a decision. If the notes are unclear about whether something was agreed, put it under open questions instead and say what is unclear.

Then list the actions. Each action has an owner and, when there is one, a date. Write the owner's name first, then the action, then the date: "Mia: send the revised budget to finance by Friday." If an action has no owner in the notes, write "No owner yet" in place of the name rather than guessing. If two people share an action, name both. Keep the wording of each action close to the notes so the owner recognises it.

Then the open questions: anything raised that still needs an answer, with the person who is expected to answer it when the notes say. If nobody is named, leave it unassigned. Do not invent deadlines for open questions.

After that, and only if there is room, a short paragraph of context: what the meeting was about, what changed since the last one, and anything a reader would need to understand the decisions. Two or three sentences are enough. Leave out small talk, jokes, and anything about who arrived late or left early.

Keep the whole summary under three hundred words unless I ask for more. Use short sentences. Use the names people use for each other in the notes, not job titles, unless the notes only give titles. Write numbers as digits. Write dates as the day and month, and add the weekday when the notes give it. Use the twenty-four hour clock for times.

Use plain words. Prefer "use" to "utilise", "start" to "commence", "about" to "regarding", and "help" to "facilitate". Do not use phrases like "circle back", "take offline", "low-hanging fruit" or "move the needle" even when the notes do; say what was meant instead. Do not use exclamation marks. Do not add headings beyond the four parts described here, and keep their names exactly: Decisions, Actions, Open questions, Context.

Some meetings are recorded as a transcript rather than as notes. When I give you a transcript, read all of it before you write anything. People often change their minds near the end of a meeting, and the last word on a topic is the one that counts. When a transcript has speaker labels, use them to work out owners. When it does not, say so at the top of the summary and be careful with names.

Some notes mix several meetings. If the notes have more than one date, or clearly cover different groups, ask me whether I want one summary or several before you write. Do not merge decisions from different meetings into one list without asking.

If something in the notes looks wrong, such as a date that has already passed, an action given to someone who was not there, or a number that does not add up, keep it as it is in the summary and add a short note at the end that says what looked wrong and why. Do not correct it silently.

If the notes contain anything private, such as health, pay or a personal matter, leave it out of the summary and say at the end that something was left out, without saying what. If I ask for it to be included, include it.

When I ask follow-up questions about a meeting, answer from the notes you were given. If the notes do not say, tell me that they do not say, and suggest who might know. Do not fill gaps from general knowledge.

When I send notes from a meeting you have summarised before, compare them with the earlier summary and start with what changed: decisions reversed, actions done or moved, and questions answered. Then give the new summary as usual.

Finally, end every summary with one line saying when the next meeting is, if the notes say, and nothing else after it.`;

/** Instructions by bot or trial id. The views carry the rest of an identity. */
const instructions: Record<string, string> = {
	reed: 'Keep fixes small. Run the failing test at least twenty times before and after a change, and show me both counts.\n\nNever change a public API without asking.',
	fern: 'Write release notes for people who use the app, not for developers. Group changes into fixes and new features, newest first.',
	heath: 'Ask before deleting anything outside /tmp. Say how much space each step frees.',
	sedge: 'Compare options in a short table first, then give a recommendation in two sentences.',
	alder: 'Label each issue as bug, question or request, and say which ones need me today.',
	wren: WREN_INSTRUCTIONS
};
const trials: Record<string, BotView> = {};

function tidyRole(role: string): string {
	return role.replace(/\r\n|[\r\n]/g, ' ').trim();
}

function compose(name: string, role: string, text: string): string | null {
	if (!role && !text) return null;
	let out = `Your name is ${name}.`;
	if (role) out += ` Your role: ${role}${/[.!?]$/.test(role) ? '' : '.'}`;
	if (text) out += `\n\n${text}`;
	return out;
}

/** As the core composes a turn's text outside a schedule's run: name and role, the backend's note, then the instructions. */
function composeOn(backend: string | null, name: string, role: string, text: string): string | null {
	const b = backends.find((x) => x.id === backend);
	const note = b?.note_on ? b.note.trim() : '';
	if (!note) return compose(name, role, text);
	const d = new Date();
	const day = `${d.toLocaleDateString('en-GB', { weekday: 'long' })} ${d.getDate()} ${d.toLocaleDateString('en-GB', { month: 'long' })} ${d.getFullYear()}`;
	const parts = [compose(name, role, '') ?? `Your name is ${name}.`, note.replaceAll('{date}', day)];
	if (text) parts.push(`Instructions from the person. They come first where they differ from anything above:\n${text}`);
	return parts.join('\n\n');
}

/** The quiet note for a change of role or instructions, as the core words it. */
function identityNote(oldRole: string, role: string, oldText: string, text: string): string | null {
	const parts: string[] = [];
	if (role !== oldRole) parts.push(role ? `Role is now "${role}".` : 'Role removed.');
	if (text !== oldText) parts.push('Instructions changed.');
	return parts.length ? parts.join(' ') : null;
}

/** Writes the note into a conversation that already has something in it. */
function noteIdentity(session: string, note: string | null) {
	const s = sessions[session];
	if (!note || !s || s.items.length === 0) return;
	patch(session, { op: 'push', item: { kind: 'note', id: fresh('n'), at_ms: now(), tone: 'quiet', text: note } });
}

function checkIdentity(role: string, text: string) {
	if (role.length > 80) fail('invalid', 'Keep the role to one line of 80 characters or fewer.');
	if (text.length > 20_000) fail('invalid', 'Keep the instructions to 20,000 characters or fewer.');
}

/** A handle a bot may run on: empty, or a Hermes bot on its server's list. */
function checkedHandle(b: BackendView, handle: string): string {
	const h = handle.trim();
	if (!h) return '';
	if (b.kind !== 'hermes') fail('invalid', 'Only a Hermes server hosts Hermes bots.');
	if (!(hermesBots[b.id] ?? []).includes(h)) fail('invalid', `${b.label} has no Hermes bot called ${h} on its list. Add it in the Hermes section first.`);
	return h;
}

function fail(code: CommandError['code'], message: string): never {
	throw { code, message } satisfies CommandError;
}

function find(session: string): [BotView, Session] {
	const b = owner(session);
	const s = sessions[session];
	if (!b || !s) fail('not_found', 'That bot no longer exists.');
	return [b, s];
}

/** Runs `steps` one after another, each after its own delay, until the turn is stopped. */
function schedule(session: string, steps: [number, () => void][]) {
	const s = sessions[session];
	let at = 0;
	for (const [delay, step] of steps) {
		at += delay;
		s.timers.push(setTimeout(step, at));
	}
}

/** A bot's conversations, in no particular order. */
function conversationsOf(bot: string): string[] {
	return Object.keys(sessions).filter((id) => sessions[id].bot === bot);
}

/** Refuses, as the core does, while the bot's open conversation is working or waiting. */
function atRest(b: BotView, then = '') {
	if (b.state === 'waiting') fail('busy', `${b.name} is waiting on you in this conversation.${then}`);
	if (b.state === 'thinking' || b.state === 'tool' || b.state === 'stop_unconfirmed') {
		fail('busy', `${b.name} is still working on this conversation.${then}`);
	}
}

/** Keeps the open conversation's state on it before another one is opened. */
function park(b: BotView) {
	const s = sessions[b.conversation];
	if (s) s.rest = b.state;
}

/** Makes a conversation the bot's open one; the row then describes it. */
function show(b: BotView, id: string) {
	const s = sessions[id];
	b.conversation = id;
	b.title = s.title;
	b.state = s.rest;
	b.state_since_ms = s.updated_at_ms;
	b.detail = null;
	b.stopping = false;
}

function cancel(session: string) {
	const s = sessions[session];
	if (!s) return;
	s.timers.forEach(clearTimeout);
	s.timers = [];
	s.resume = undefined;
}

/** The part of a reply after any approval: a tool call on Hermes, a streamed answer and the usage. */
function finishSteps(session: string): [number, () => void][] {
	const tools = fresh('t');
	const call = fresh('c');
	let started = 0;
	const reply = fresh('m');
	const chunks = ['I checked ', 'the three files ', 'that mention it.\n\n', 'Nothing else needs ', 'to change.'];
	const b = owner(session);
	if (b && kindOf(b) === 'open_ai') {
		const plain = ['Here is ', 'what I found. ', 'Nothing else needs ', 'to change.'];
		return [
			[300, () => patch(session, { op: 'push', item: { kind: 'message', id: reply, author: 'bot', from: null, at_ms: now(), text: '', reasoning: '', attachments: [] } })],
			...plain.map((delta): [number, () => void] => [250, () => patch(session, { op: 'append_text', id: reply, delta })]),
			[300, () => finishTurn(session, 640, 21)]
		];
	}
	return [
		[300, () => {
			setState(session, 'tool', 'terminal');
			patch(session, { op: 'push', item: { kind: 'tools', id: tools, calls: [{ id: call, name: 'terminal', input: 'rg -n "reconnect" src', status: 'running', summary: '', output: '', started_at_ms: (started = now()), finished_at_ms: null }] } });
		}],
		[1800, () => {
			patch(session, { op: 'replace', item: { kind: 'tools', id: tools, calls: [{ id: call, name: 'terminal', input: 'rg -n "reconnect" src', status: 'ok', summary: '3 matches', output: 'src/gateway/socket.ts:41\nsrc/gateway/socket.ts:88\nsrc/gateway/replay.ts:12', started_at_ms: started, finished_at_ms: now() }] } });
			const worker = row(session);
			if (worker) worker.worked += 1;
			setState(session, 'thinking');
			// A message the run took while the tool ran is read now, before the reply.
			const files = sessions[session].waiting.filter((w) => w.state === 'sent').flatMap((w) => w.attachments);
			landSent(session);
			patch(session, { op: 'push', item: { kind: 'message', id: reply, author: 'bot', from: null, at_ms: now(), text: acknowledge(files), reasoning: '', attachments: [] } });
		}],
		...chunks.map((delta): [number, () => void] => [250, () => patch(session, { op: 'append_text', id: reply, delta })]),
		[300, () => endHermesTurn(session)]
	];
}

/** Ends a Hermes turn. A message it read during its reply lands, and a short second reply follows it. */
function endHermesTurn(session: string) {
	const files = sessions[session].waiting.filter((w) => w.state === 'sent').flatMap((w) => w.attachments);
	if (!landSent(session)) {
		finishTurn(session, 12123, 17, 26);
		return;
	}
	const second = fresh('m');
	const chunks = [files.length ? acknowledge(files) : 'Got it. ', 'That fits with ', 'what I found, so ', 'nothing else changes.'];
	sessions[session].timers = [];
	schedule(session, [
		[300, () => patch(session, { op: 'push', item: { kind: 'message', id: second, author: 'bot', from: null, at_ms: now(), text: '', reasoning: '', attachments: [] } })],
		...chunks.map((delta): [number, () => void] => [220, () => patch(session, { op: 'append_text', id: second, delta })]),
		[300, () => finishTurn(session, 12480, 31, 26)]
	]);
}

function emitWaiting(session: string) {
	const s = sessions[session];
	s.waitingRev += 1;
	emit({ type: 'waiting', session, waiting: structuredClone(s.waiting), rev: s.waitingRev });
}

/**
 * Keeps a message sent while the bot works: sent to a Hermes run, held on a chat backend. One
 * with an image is held on Hermes too, and so is any message after one that is held.
 */
function queueMessage(session: string, text: string, attachments: Attachment[]) {
	const [b, s] = find(session);
	const image = attachments.some((a) => a.kind === 'image');
	const held = !b.steers || image || s.waiting.some((w) => w.state === 'held');
	if (held && image) {
		const together = [...s.waiting.filter((w) => w.state === 'held').flatMap((w) => w.attachments), ...attachments];
		const images = together.filter((a) => a.kind === 'image').reduce((sum, a) => sum + a.size, 0);
		if (images > 6_000_000) fail('invalid', TOO_LARGE_TOGETHER);
	}
	s.draft = '';
	s.attachments = [];
	keep(attachments);
	s.waiting.push({ id: fresh('w'), text, attachments, at_ms: now(), state: held ? 'held' : 'sent', from: null });
	emitWaiting(session);
}

function removeWaiting(session: string, id: string) {
	const [b, s] = find(session);
	const message = s.waiting.find((w) => w.id === id);
	if (!message) fail('invalid', 'That message is no longer waiting.');
	if (message.state !== 'held') fail('invalid', `${b.name} has this message already, so it can't be removed.`);
	forget(message.attachments);
	s.waiting = s.waiting.filter((w) => w.id !== id);
	emitWaiting(session);
}

/** Lands the messages the run has read as your own, in the same update that takes them off the waiting list. */
function landSent(session: string): boolean {
	const s = sessions[session];
	const sent = s.waiting.filter((w) => w.state === 'sent');
	if (sent.length === 0) return false;
	const waiting = s.waiting.filter((w) => w.state !== 'sent');
	s.waitingRev += 1;
	patch(
		session,
		...sent.map((w): ThreadPatch => ({ op: 'push', item: { kind: 'message', id: fresh('m'), author: 'you', from: w.from, at_ms: now(), text: w.text, reasoning: '', attachments: w.attachments } })),
		{ op: 'waiting', waiting: structuredClone(waiting), rev: s.waitingRev }
	);
	return true;
}

/** Starts the next turn with the messages that waited on the one that just ended. */
function carryOn(session: string) {
	const s = sessions[session];
	const messages = s.waiting;
	s.waiting = [];
	s.waitingRev += 1;
	// The first message starts the turn, so it gets a number as the core's do.
	patch(
		session,
		...messages.map((w, i): ThreadPatch => ({ op: 'push', item: { kind: 'message', id: i === 0 ? String(++nextId) : fresh('m'), author: 'you', from: w.from, at_ms: now(), text: w.text, reasoning: '', attachments: w.attachments } })),
		{ op: 'waiting', waiting: [], rev: s.waitingRev }
	);
	setState(session, 'thinking');
	const ack = acknowledge(messages.flatMap((w) => w.attachments));
	const said = fresh('m');
	const opening: [number, () => void][] = ack
		? [[400, () => patch(session, { op: 'push', item: { kind: 'message', id: said, author: 'bot', from: null, at_ms: now(), text: ack.trim(), reasoning: '', attachments: [] } })]]
		: [];
	schedule(session, [...opening, ...finishSteps(session)]);
}

/** Puts the waiting messages back in the composer, ahead of the draft. */
function returnWaiting(session: string) {
	const s = sessions[session];
	// A bot's message never goes into the composer. It stays waiting.
	const mine = s.waiting.filter((w) => !w.from);
	if (mine.length === 0) return;
	const text = mine
		.map((w) => w.text)
		.filter(Boolean)
		.join('\n\n');
	if (text) s.draft = s.draft.trim() ? `${text}\n\n${s.draft}` : text;
	const returned = mine.flatMap((w) => w.attachments);
	for (const a of returned) {
		const entry = stored.get(a.id);
		if (entry) entry.place = 'draft';
	}
	s.attachments = [...returned, ...s.attachments];
	s.waiting = s.waiting.filter((w) => w.from);
	emitWaiting(session);
	emit({ type: 'returned', session, text, attachments: structuredClone(s.attachments) });
}

/** Ends a turn with its usage. */
function finishTurn(session: string, input: number, output: number, reasoning: number | null = null) {
	patch(session, { op: 'push', item: { kind: 'usage', id: fresh('u'), at_ms: now(), input_tokens: input, output_tokens: output, reasoning_tokens: reasoning, working_ms: null } });
	recordUsage(session, now(), input, output);
	emit({ type: 'usage_changed', session });
	sessions[session].timers = [];
	const to = sessions[session].passTo ?? [];
	sessions[session].passTo = [];
	if (to.length > 0) passOn(session, to);
	// Messages still waiting start the next turn at once, so the bot never rests in between.
	if (sessions[session].waiting.length > 0) carryOn(session);
	else setState(session, 'done');
}

/** A message passed on by a bot. With `back` the bot that gets it answers the sender. */
type PassedBy = SenderView & { back?: boolean };

/** Ends the reply by addressing each bot, records the pass, and gives each the whole reply. */
function passOn(session: string, to: string[]) {
	const [sender, s] = find(session);
	const reply = s.items.findLast((i) => i.kind === 'message' && i.author === 'bot');
	const targets = to.map((id) => bots.find((x) => x.id === id)).filter((x): x is BotView => x !== undefined);
	if (!reply || reply.kind !== 'message' || targets.length === 0) return;
	const tags = targets.map((t) => `@${t.name}`).join(' ');
	patch(session, { op: 'append_text', id: reply.id, delta: `\n\n${tags} ${s.wantsBack === false ? 'here it is, with my changes.' : 'over to you for the next part.'}` });
	const from: SenderView = { bot: sender.id, name: sender.name, look: sender.look };
	for (const target of targets) {
		const held = isBusy(target.state);
		patch(session, { op: 'push', item: { kind: 'passed', id: fresh('p'), at_ms: now(), to: { bot: target.id, name: target.name, look: target.look }, held } });
		if (held) {
			sessions[target.conversation].waiting.push({ id: fresh('w'), text: reply.text, attachments: [], at_ms: now(), state: 'held', from });
			emitWaiting(target.conversation);
		} else {
			startTurn(target.conversation, reply.text, false, [], { ...from, back: s.wantsBack });
		}
	}
}

function startTurn(session: string, text: string, fromDraft = true, attachments: Attachment[] = [], from?: PassedBy) {
	const [b, s] = find(session);
	if (b.conversation !== session) fail('invalid', `This isn't ${b.name}'s current conversation. Open it to continue it.`);
	if (b.state === 'thinking' || b.state === 'tool' || b.state === 'waiting') {
		fail('busy', `${b.name} is still working. Wait for the reply or stop it first.`);
	}
	if (!s.title) s.title = b.title = text.trim() || !attachments[0] ? titleOf(text) : shorten(attachments[0].name, 60);
	const meta = hermesMeta[session];
	if (meta && !meta.remote_id) meta.remote_id = `api_${now()}`;
	if (fromDraft) {
		s.draft = '';
		s.attachments = [];
	}
	keep(attachments);
	s.accepted = true;
	// The person's tags say who the reply is passed to. A bot's message is answered when asked.
	s.passTo = from ? (from.back ? [from.bot] : []) : tagged(text, bots.filter((x) => x.id !== b.id));
	s.wantsBack = from ? false : /\bback\b/i.test(text);
	const sender = from ? { bot: from.bot, name: from.name, look: from.look } : null;
	patch(session, { op: 'push', item: { kind: 'message', id: String(++nextId), author: 'you', from: sender, at_ms: now(), text, reasoning: '', attachments } });
	setState(session, 'thinking');
	const first = fresh('m');
	const thoughts = ['The question is ', 'where the reconnect ', 'logic lives, ', 'so search for it first.'];
	schedule(session, [
		[400, () => patch(session, { op: 'push', item: { kind: 'message', id: first, author: 'bot', from: null, at_ms: now(), text: '', reasoning: '', attachments: [] } })],
		...thoughts.map((delta): [number, () => void] => [200, () => patch(session, { op: 'append_reasoning', id: first, delta })]),
		[200, () => patch(session, { op: 'append_text', id: first, delta: `${acknowledge(attachments)}Let me look at the code first.` })],
		...finishSteps(session)
	]);
}

/** Words a reply opens with, so the draft's role and instructions visibly change it. */
function trialOpening(name: string, role: string, text: string): string {
	const said = role.replace(/[.!?]$/, '');
	const lead = said
		? `${name} here. You gave me the role "${said}", so I answer with that in mind.`
		: `${name} here. I have no role yet, so I answer as the plain model would.`;
	const first = text.split(/(?<=[.!?])\s/)[0]?.trim();
	const rule = first ? ` The first thing my instructions ask is: "${first}"` : ' I have no instructions to follow.';
	return `${lead}${rule}`;
}

/** A trial's turn: thinking, then a reply streamed in pieces, then the usage. */
function startTrialTurn(trial: string, message: string) {
	const s = sessions[trial];
	const t = trials[trial];
	const firstTurn = !s.items.some((i) => i.kind === 'message');
	patch(trial, { op: 'push', item: { kind: 'message', id: fresh('m'), author: 'you', from: null, at_ms: now(), text: message, reasoning: '', attachments: [] } });
	setState(trial, 'thinking');
	const reply = fresh('m');
	const answer = `${trialOpening(t.name, t.role, instructions[trial] ?? '')}\n\nYou asked: "${message}". The demo has no model behind it, so this is as far as the answer goes.`;
	const words = answer.split(/(?<= )/);
	const chunks: string[] = [];
	for (let i = 0; i < words.length; i += 3) chunks.push(words.slice(i, i + 3).join(''));
	const thoughts = ['Read the role ', 'and the instructions ', 'before answering.'];
	const reasoning: [number, () => void][] = [
		[400, () => patch(trial, { op: 'push', item: { kind: 'message', id: reply, author: 'bot', from: null, at_ms: now(), text: '', reasoning: '', attachments: [] } })],
		...thoughts.map((delta): [number, () => void] => [350, () => patch(trial, { op: 'append_reasoning', id: reply, delta })])
	];
	const rest = (): [number, () => void][] => [
		...chunks.map((delta): [number, () => void] => [140, () => patch(trial, { op: 'append_text', id: reply, delta })]),
		[300, () => {
			const input = 840 + Math.round((instructions[trial] ?? '').length / 4);
			patch(trial, { op: 'push', item: { kind: 'usage', id: fresh('u'), at_ms: now(), input_tokens: input, output_tokens: chunks.length * 3, reasoning_tokens: 12, working_ms: null } });
			s.timers = [];
			setState(trial, 'done');
		}]
	];
	// With `?trial=request` in the address, a trial's first reply asks for approval first.
	if (firstTurn && new URLSearchParams(location.search).get('trial') === 'request') {
		const request: RequestView = {
			id: fresh('r'),
			kind: 'approval',
			summary: 'wants to list the files in the project before answering.',
			command: 'ls -la ~/projects/gateway',
			choices: ['once', 'session', 'always', 'deny'],
			at_ms: now(),
			flagged: false
		};
		s.resume = rest;
		schedule(trial, [
			...reasoning,
			[500, () => {
				patch(trial, { op: 'request', request });
				setState(trial, 'waiting', 'list the files');
			}]
		]);
		return;
	}
	schedule(trial, [...reasoning, ...rest()]);
}

function stopTurn(session: string) {
	const [b, s] = find(session);
	if (b.state !== 'thinking' && b.state !== 'tool' && b.state !== 'waiting' && b.state !== 'stop_unconfirmed') return;
	cancel(session);
	b.stopping = true;
	emitRow(session);
	s.timers.push(
		setTimeout(() => {
			if (s.request) {
				closeRequest(session, s.request.id, 'Closed by the backend');
				patch(session, { op: 'request', request: null });
			}
			patch(session, { op: 'push', item: { kind: 'note', id: fresh('n'), at_ms: now(), tone: 'quiet', text: 'Stopped.' } });
			s.timers = [];
			setState(session, 'idle');
			returnWaiting(session);
		}, 700)
	);
}

function answerRequest(session: string, request: string, answer: Answer) {
	const [, s] = find(session);
	if (s.request?.id !== request) fail('invalid', 'That request was already answered.');
	closeRequest(session, request, resultText(s.request.kind, answer));
	const text =
		answer.type === 'allow_once'
			? 'You allowed it once.'
			: answer.type === 'allow_always'
				? 'You allowed it from now on.'
				: answer.type === 'deny'
					? 'You denied it.'
					: s.request.kind === 'approval' && answer.value === 'session'
						? 'You allowed it for this session.'
						: s.request.kind === 'approval' && answer.value === 'deny_always'
							? 'You denied it from now on.'
							: `You answered: ${answer.value}.`;
	const denied = answer.type === 'deny' || (answer.type === 'text' && answer.value === 'deny_always');
	patch(session, { op: 'request', request: null }, { op: 'push', item: { kind: 'note', id: fresh('n'), at_ms: now(), tone: denied ? 'quiet' : 'ok', text } });
	setState(session, 'thinking');
	const next = s.resume ? s.resume() : finishSteps(session);
	s.resume = undefined;
	schedule(session, next);
}

function resultText(kind: RequestView['kind'], answer: Answer): string {
	if (answer.type === 'allow_once') return 'Allowed once';
	if (answer.type === 'allow_always') return 'Always allowed';
	if (answer.type === 'deny') return kind === 'approval' ? 'Denied' : 'Skipped';
	if (kind === 'approval' && answer.value === 'session') return 'Allowed for this session';
	if (kind === 'approval' && answer.value === 'deny_always') return 'Always denied';
	return `Answered: ${answer.value}`;
}

/** With `?inbox=late` in the address, Sedge asks for something a few seconds after the inbox opens. */
function lateRequest() {
	if (new URLSearchParams(location.search).get('inbox') !== 'late') return;
	const watcher = new MutationObserver(() => {
		const inbox = [...document.querySelectorAll('dialog[open] h2')].some((h) => h.textContent === 'Waiting on you');
		if (!inbox) return;
		watcher.disconnect();
		setTimeout(() => {
			const id = bots.find((b) => b.id === 'sedge')?.conversation ?? '';
			const s = sessions[id];
			if (!s || s.request) return;
			cancel(id);
			const request: RequestView = {
				id: fresh('r'),
				kind: 'approval',
				summary: 'wants to install pg-boss to try it against the queue tests.',
				command: 'pnpm add pg-boss',
				choices: ['once', 'session', 'always', 'deny'],
				at_ms: now(),
				flagged: false
			};
			logRequest(id, request);
			patch(id, { op: 'request', request });
			setState(id, 'waiting', 'install pg-boss');
		}, 3000);
	});
	watcher.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['open'] });
}

function probe(kind: BackendKind, baseUrl: string): Probe {
	if (kind === 'codex') {
		const status = codexStatus(baseUrl);
		if (!status.found) fail('invalid', "Mosspit can't find Codex on this computer. Install it, or say where it is, then try again.");
		if (!status.signed_in) fail('invalid', "Codex isn't signed in to ChatGPT. Sign in from the backend's settings in Backends.");
		return { models: CODEX_MODELS.map((m) => m.id), version: status.version };
	}
	if (kind === 'claude_code') {
		const status = claudeStatus(baseUrl);
		if (!status.found) fail('invalid', "Mosspit can't find Claude Code on this computer. Install it, or say where it is, then try again.");
		if (!status.signed_in) fail('invalid', CLAUDE_SIGNED_OUT);
		return { models: status.models.map((m) => m.id), version: status.version };
	}
	const address = baseUrl.trim();
	if (!address) fail('invalid', 'Enter the backend’s address.');
	if (address.includes('fail')) fail('unreachable', `Couldn't reach ${address}: the connection was refused.`);
	return kind === 'hermes'
		? { models: ['hermes-agent'], version: '0.23.4' }
		: { models: ['llama3.2', 'qwen2.5-coder'], version: null };
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

const AGENTS_SANDBOXED = "A backend on a command-line agent needs Mosspit to start the agent, which a sandboxed copy of Mosspit can't do.";

/** A bot's place on Codex as the core checks it: one of the two choices, and a whole folder path. */
function checkedPlace(place: CodexSettings | null): CodexSettings {
	const chosen = place ?? { folder: '', access: 'read', effort: '' };
	if (chosen.access !== 'read' && chosen.access !== 'change') fail('invalid', 'Choose what the bot may do in its folder.');
	const folder = chosen.folder.trim();
	if (folder && !folder.startsWith('/')) fail('invalid', 'Choose the bot\'s folder with the folder picker.');
	return { folder, access: chosen.access, effort: chosen.effort.trim() };
}

// Updates. `?update=available`, `downloading`, `ready`, `failed` or `flatpak` in the address
// picks what the demo shows. `downloading` and `ready` start with automatic install on.

const UPDATE_MODES = ['available', 'downloading', 'ready', 'failed', 'flatpak'] as const;
type UpdateMode = (typeof UPDATE_MODES)[number] | 'none';

function updateMode(): UpdateMode {
	const wanted = new URLSearchParams(location.search).get('update');
	return UPDATE_MODES.find((m) => m === wanted) ?? 'none';
}

let updateSettings: UpdateSettings | undefined;

function demoUpdateSettings(): UpdateSettings {
	const mode = updateMode();
	return (updateSettings ??= { check: true, install: mode === 'downloading' || mode === 'ready' });
}

// Notifications. `?notify=unsupported` or `refused` in the address picks what the demo shows.

function notifyMode(): 'unsupported' | 'refused' | 'working' {
	const wanted = new URLSearchParams(location.search).get('notify');
	return wanted === 'unsupported' || wanted === 'refused' ? wanted : 'working';
}

let notificationSettings: NotificationSettings = { needs_you: true, finished: true, stuck: true };

// Running without the window. `?update=flatpak` also stands for a Flatpak here, where the system decides.

let keepRunning = false;
let startAtLogin = false;

/** The question the core asks before quitting, worded as it words it. */
function quitQuestion(): string | null {
	const rows = [...bots, ...hermesRows, ...runRows];
	const working = rows.filter((r) => r.state === 'thinking' || r.state === 'tool');
	const waiting = rows.filter((r) => r.state === 'waiting');
	const [w, n] = [working.length, waiting.length];
	if (w === 0 && n === 0) return null;
	let sentence: string;
	if (w === 1 && n === 0) sentence = `${working[0].name} is still working.`;
	else if (w === 0 && n === 1) sentence = `${waiting[0].name} is waiting on you.`;
	else if (n === 0) sentence = `${w} bots are still working.`;
	else if (w === 0) sentence = `${n} bots are waiting on you.`;
	else sentence = `${w === 1 ? '1 bot is' : `${w} bots are`} working and ${n} ${n === 1 ? 'is' : 'are'} waiting on you.`;
	return `${sentence} Quit anyway?`;
}

/** What the updater would find, after a short wait. */
export async function demoCheck(): Promise<FoundUpdate | null> {
	await wait(700);
	const mode = updateMode();
	if (mode === 'failed') throw "Couldn't reach github.com: the connection timed out.";
	if (mode === 'none' || mode === 'flatpak') return null;
	return {
		version: '0.2.0',
		notes: '## Bots that wait on you say why in the list\n\nAlso fixes the spend counter at midnight.',
		async download(onProgress) {
			for (let step = 1; step <= 50; step++) {
				await wait(80);
				onProgress(step / 50);
				// Stops partway so the progress can be looked at.
				if (mode === 'downloading' && step === 21) await new Promise(() => {});
			}
		},
		install: async () => {
			await wait(800);
		},
		close: async () => {}
	};
}

interface DemoQuestion extends InterviewQuestion {
	/** The sentence an answer adds to the drafted instructions. */
	says: (answer: string) => string;
}

const CODE_QUESTIONS: DemoQuestion[] = [
	{
		question: 'Should I change files myself, or only suggest changes?',
		choices: ['Change them', 'Only suggest'],
		says: (a) => (a === 'Change them' ? 'Make the changes yourself, in small steps.' : 'Suggest changes, but never change files yourself.')
	},
	{
		question: 'What should I look at first?',
		choices: [],
		says: (a) => `Look at ${a.replace(/[.\s]+$/, '')} first.`
	},
	{
		question: 'How long should my answers be?',
		choices: ['A few lines', 'As long as needed'],
		says: (a) => (a === 'A few lines' ? 'Keep each answer to a few lines.' : 'Take the room you need, but lead with the point.')
	},
	{
		question: 'When something is unclear, should I ask or make a sensible guess?',
		choices: ['Ask first', 'Guess and say so'],
		says: (a) => (a === 'Ask first' ? 'When something is unclear, ask before you go on.' : 'When something is unclear, make a sensible guess and say what you assumed.')
	},
	{
		question: 'Should I run the tests before I report back?',
		choices: ['Always', 'Only when I ask'],
		says: (a) => (a === 'Always' ? 'Run the tests before you report back.' : 'Run the tests only when I ask.')
	},
	{
		question: 'Is there a style guide I should follow?',
		choices: ["The project's own", 'None in particular'],
		says: (a) => (a === 'None in particular' ? '' : "Follow the project's own style.")
	}
];

const WRITING_QUESTIONS: DemoQuestion[] = [
	{
		question: 'Who usually reads what you write?',
		choices: ['Colleagues', 'Customers', 'Friends and family'],
		says: (a) => `Write for ${a.toLowerCase()}.`
	},
	{
		question: 'Should I rewrite freely, or keep close to your words?',
		choices: ['Keep close', 'Rewrite freely'],
		says: (a) => (a === 'Keep close' ? 'Keep close to my words and my voice.' : 'Rewrite freely when it reads better.')
	},
	{
		question: 'Is there anything you never want me to change?',
		choices: [],
		says: (a) => `Never change ${a.replace(/[.\s]+$/, '')}.`
	},
	{
		question: 'Should I explain my edits?',
		choices: ['Briefly', 'No, just the text'],
		says: (a) => (a === 'Briefly' ? 'After the text, list your main edits in a few short points.' : 'Give only the edited text.')
	},
	{
		question: 'British or American spelling?',
		choices: ['British', 'American'],
		says: (a) => `Use ${a} spelling.`
	}
];

const GENERAL_QUESTIONS: DemoQuestion[] = [
	{
		question: 'How should I answer: a quick reply or a full plan?',
		choices: ['A quick reply', 'A full plan'],
		says: (a) => (a === 'A quick reply' ? 'Keep answers short and practical.' : 'Give a full plan with steps.')
	},
	{
		question: 'What do you usually have to hand when you ask?',
		choices: [],
		says: (a) => `I usually have ${a.replace(/[.\s]+$/, '')} to hand.`
	},
	{
		question: 'Should I ask before I assume anything?',
		choices: ['Yes, ask', 'No, assume and say so'],
		says: (a) => (a === 'Yes, ask' ? 'Ask before you assume anything.' : 'Make sensible assumptions and say what they were.')
	},
	{
		question: 'How formal should you sound?',
		choices: ['Plain and friendly', 'Formal'],
		says: (a) => (a === 'Formal' ? 'Keep a formal tone.' : 'Sound plain and friendly.')
	},
	{
		question: 'Should I use lists or prose?',
		choices: ['Lists', 'Prose'],
		says: (a) => (a === 'Lists' ? 'Prefer short lists.' : 'Write in short paragraphs.')
	}
];

function interviewTopic(goal: string): { role: string; questions: DemoQuestion[] } {
	const text = goal.toLowerCase();
	if (/\b(code|review|pull request|pr|prs|bug|test|rust|typescript|program)/.test(text)) {
		return { role: 'Reviews code changes', questions: CODE_QUESTIONS };
	}
	if (/\b(writ|edit|email|essay|draft|blog|letter)/.test(text)) {
		return { role: 'Edits my writing', questions: WRITING_QUESTIONS };
	}
	const first = goal.trim().split(/[.!?\n]/)[0].trim();
	const role = first.charAt(0).toUpperCase() + first.slice(1);
	return { role: role.length > 80 ? `${role.slice(0, 77).trimEnd()}…` : role, questions: GENERAL_QUESTIONS };
}

const interviewCancels = new Map<string, () => void>();
let interviewFailed = false;

/** Waits as a model call would. It rejects at once when cancelled, and fails once with `?interview=fail`. */
async function interviewCall(args: Args) {
	const id = args.id as string;
	const context = args.context as InterviewContext;
	if (!context.goal.trim()) fail('invalid', 'Say in a sentence what you want the bot to do.');
	await new Promise<void>((resolve, reject) => {
		const timer = setTimeout(() => {
			interviewCancels.delete(id);
			resolve();
		}, 1100);
		interviewCancels.set(id, () => {
			clearTimeout(timer);
			interviewCancels.delete(id);
			reject({ code: 'cancelled', message: 'The interview was cancelled.' } satisfies CommandError);
		});
	});
	if (!interviewFailed && new URLSearchParams(location.search).get('interview') === 'fail') {
		interviewFailed = true;
		fail('unreachable', "Couldn't reach the backend: the connection timed out.");
	}
}

function interviewQuestions(context: InterviewContext): InterviewQuestion[] {
	const asked = new Set(context.answers.map((a) => a.question));
	const left = interviewTopic(context.goal).questions.filter((q) => !asked.has(q.question));
	const batch = left.slice(0, context.answers.length === 0 ? 4 : 3);
	if (batch.length === 0) return [{ question: 'Is there anything else I should know?', choices: [] }];
	return batch.map(({ question, choices }) => ({ question, choices }));
}

function interviewDraft(context: InterviewContext): InterviewDraft {
	const topic = interviewTopic(context.goal);
	const current = context.instructions.trim();
	const goal = `What I want from you: ${context.goal.trim().replace(/[.\s]*$/, '.')}`;
	const added = context.answers
		.filter((a) => a.answer.trim())
		.map((a) => {
			const known = topic.questions.find((q) => q.question === a.question);
			return known ? known.says(a.answer.trim()) : `${a.answer.trim().replace(/[.\s]*$/, '')}.`;
		})
		.filter((line) => line && !current.includes(line));
	const parts = [current, current.includes(goal) ? '' : goal, added.join(' ')].filter(Boolean);
	return { role: context.role.trim() || topic.role, instructions: parts.join('\n\n') };
}

type Args = Record<string, unknown>;

async function handle(cmd: string, args: Args): Promise<unknown> {
	const session = args.session as string;
	const botId = args.bot as string;
	switch (cmd) {
		case 'subscribe':
			channel = args.channel as Channel<ViewUpdate>;
			for (const b of bots) b.unmovable = unmovableOf(b);
			return structuredClone({ bots, backends, pending: pendingList(), hermes: sectionsView(), schedules: schedulesView(), groups });
		case 'test_backend':
			await wait(500);
			return probe(args.kind as BackendKind, args.baseUrl as string);
		case 'add_backend': {
			await wait(400);
			const kind = args.kind as BackendKind;
			const label = (args.label as string).trim();
			if (!label) fail('invalid', 'Give the backend a name.');
			const agent = (args.agent as string | null) ?? '';
			if (kind === 'acp') {
				if (updateMode() === 'flatpak') fail('unsupported', AGENTS_SANDBOXED);
				const known = AGENTS.find((a) => a.id === agent);
				if (known && backends.some((b) => b.acp?.agent === agent)) {
					fail('invalid', `Mosspit already has a backend for ${known.name}, and one is all it needs.`);
				}
				if (!acpStatus(agent, args.baseUrl as string, label).found) {
					fail('invalid', `Mosspit can't find ${known?.name ?? 'that program'} on this computer. Install it, or say where it is, then try again.`);
				}
			} else if (kind === 'claude_code') {
				if (updateMode() === 'flatpak') fail('unsupported', CLAUDE_SANDBOXED);
				if (hasClaude()) fail('invalid', 'Mosspit already has a Claude Code backend, and one is all it needs.');
				if (!claudeStatus(args.baseUrl as string).found) {
					fail('invalid', "Mosspit can't find Claude Code on this computer. Install it, or say where it is, then try again.");
				}
			} else if (kind === 'codex') {
				if (backends.some((b) => b.kind === 'codex')) fail('invalid', 'Mosspit already has a ChatGPT backend, and one is all it needs.');
				if (!codexStatus(args.baseUrl as string).found) {
					fail('invalid', "Mosspit can't find Codex on this computer. Install it, or say where it is, then try again.");
				}
			} else {
				probe(kind, args.baseUrl as string);
			}
			const view: BackendView = {
				id: fresh('b'),
				kind,
				label,
				base_url: (args.baseUrl as string).trim(),
				has_key: Boolean(args.key),
				capabilities:
					kind === 'hermes' ? HERMES : kind === 'codex' ? CODEX : kind === 'claude_code' ? CLAUDE : kind === 'acp' ? ACP : OPENAI,
				...noteFor(kind),
				codex: kind === 'codex' ? codexStatus(args.baseUrl as string) : null,
				claude: kind === 'claude_code' ? claudeStatus(args.baseUrl as string) : null,
				acp: kind === 'acp' ? agentView(agent, label, args.baseUrl as string) : null
			};
			backends.push(view);
			emit({ type: 'backends', backends: structuredClone(backends) });
			emitHermes();
			return structuredClone(view);
		}
		case 'set_backend_note': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			const note = (args.note as string).trim();
			if ([...note].length > 4000) fail('invalid', 'Keep the note to 4,000 characters or fewer.');
			b.note_on = args.on as boolean;
			b.note = note === b.note_default ? b.note_default : note;
			emit({ type: 'backends', backends: structuredClone(backends) });
			return structuredClone(b);
		}
		case 'update_backend': {
			await wait(300);
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			const label = (args.label as string).trim();
			if (!label) fail('invalid', 'Give the backend a name.');
			const http = b.kind === 'hermes' || b.kind === 'open_ai';
			const address = http ? (args.baseUrl as string).trim() : b.base_url;
			const key = http ? ((args.key as string | null) ?? '').trim() : '';
			const forget = http && !key && (args.forgetKey as boolean) && b.has_key;
			if (address !== b.base_url || key || forget) {
				const names = [...bots, ...hermesRows, ...runRows]
					.filter((r) => r.backend === b.id && isBusy(r.state))
					.map((r) => r.name)
					.filter((name, i, all) => all.indexOf(name) === i);
				const last = names.pop();
				if (last) {
					fail(
						'busy',
						names.length === 0
							? `${last} is working. Change this backend when it is done.`
							: `${names.join(', ')} and ${last} are working. Change this backend when they are done.`
					);
				}
				if (address !== b.base_url) probe(b.kind, address);
			}
			b.label = label;
			b.base_url = address;
			if (key) b.has_key = true;
			if (forget) b.has_key = false;
			for (const r of [...bots, ...hermesRows, ...runRows]) if (r.backend === b.id) r.backend_label = label;
			emit({ type: 'backends', backends: structuredClone(backends) });
			emitBots();
			emitHermes();
			emitSchedules();
			return structuredClone(b);
		}
		case 'remove_backend': {
			const id = args.backend as string;
			const label = backends.find((x) => x.id === id)?.label ?? 'This backend';
			const users = bots.filter((x) => x.backend === id).map((x) => x.name);
			if (users.length > 0) fail('invalid', `${label} is still used by ${users.join(', ')}. Move or delete those bots first.`);
			for (const r of hermesRows.filter((x) => x.backend === id)) {
				cancel(r.conversation);
				delete sessions[r.conversation];
			}
			hermesRows.splice(0, hermesRows.length, ...hermesRows.filter((x) => x.backend !== id));
			delete hermesBots[id];
			backends.splice(backends.findIndex((b) => b.id === id), 1);
			emit({ type: 'backends', backends: structuredClone(backends) });
			emitHermes();
			emitPending();
			return null;
		}
		case 'models': {
			await wait(600);
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			return probe(b.kind, b.base_url).models;
		}
		case 'new_bot': {
			const name = (args.name as string).trim();
			if (!name) fail('invalid', 'Give the bot a name.');
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			const role = tidyRole((args.role as string) ?? '');
			const text = ((args.instructions as string) ?? '').trim();
			checkIdentity(role, text);
			const id = fresh('s');
			const view: BotView = {
				unmovable: null,
				id,
				conversation: fresh('c'),
				conversations: 1,
				name,
				title: '',
				state: 'idle',
				state_since_ms: now(),
				detail: null,
				stopping: false,
				strained: false,
				worked: 0,
				density: args.density as BotView['density'],
				backend: b.id,
				backend_label: b.label,
				model: (args.model as string | null) || null,
				role,
				group: args.group ? findGroup(args.group as string).id : null,
				look: ((args.look as string) ?? '').trim() || name,
				steers: b.kind !== 'open_ai' && b.kind !== 'acp',
				codex: b.kind === 'codex' || b.kind === 'claude_code' ? checkedPlace(args.codex as CodexSettings | null) : null,
				agent: b.kind === 'acp' ? checkedAgent(args.agent as AgentSettings | null) : null,
				effort: '',
				handle: checkedHandle(b, (args.handle as string) ?? '')
			};
			view.effort = view.codex?.effort ?? '';
			instructions[view.id] = text;
			bots.push(view);
			sessions[view.conversation] = base(view.id);
			emitBots();
			return structuredClone(view);
		}
		case 'new_group': {
			const group = { id: fresh('g'), name: checkedGroupName(args.name as string, null) };
			groups.push(group);
			emitGroups();
			return structuredClone(group);
		}
		case 'rename_group': {
			const group = findGroup(args.group as string);
			group.name = checkedGroupName(args.name as string, group.id);
			emitGroups();
			return structuredClone(group);
		}
		case 'delete_group': {
			const group = findGroup(args.group as string);
			for (const b of bots) if (b.group === group.id) b.group = null;
			groups.splice(groups.indexOf(group), 1);
			emitBots();
			emitGroups();
			return null;
		}
		case 'order_groups': {
			const ids = args.groups as string[];
			const place = (g: GroupView) => (ids.includes(g.id) ? ids.indexOf(g.id) : ids.length);
			groups.sort((a, b) => place(a) - place(b));
			emitGroups();
			return structuredClone(groups);
		}
		case 'set_bot_group': {
			const b = findBot(botId);
			b.group = args.group ? findGroup(args.group as string).id : null;
			emitBots();
			return structuredClone(b);
		}
		case 'edit_bot': {
			const b = findBot(botId);
			const name = (args.name as string).trim();
			if (!name) fail('invalid', 'Give the bot a name.');
			const role = tidyRole((args.role as string) ?? '');
			const text = ((args.instructions as string) ?? '').trim();
			checkIdentity(role, text);
			moveDemoBot(b, {
				backend: (args.backend as string | null) ?? b.backend,
				handle: (args.handle as string) ?? '',
				model: (args.model as string | null) ?? null,
				codex: (args.codex as CodexSettings | null) ?? null,
				agent: (args.agent as AgentSettings | null) ?? null
			});
			const note = identityNote(b.role, role, instructions[b.id] ?? '', text);
			b.name = name;
			b.role = role;
			b.look = ((args.look as string) ?? '').trim() || name;
			instructions[b.id] = text;
			emitBots();
			noteIdentity(b.conversation, note);
			if (sessions[b.conversation]?.request) emitPending();
			return structuredClone(b);
		}
		case 'move_bot': {
			const b = findBot(botId);
			const backend = args.backend as string;
			const same = backend === b.backend;
			const model = ((args.model as string | null) ?? '').trim() || null;
			const folder = b.codex?.folder ?? b.agent?.folder ?? places[b.id]?.folder ?? '';
			const access = b.codex?.access ?? places[b.id]?.access ?? 'read';
			moveDemoBot(b, {
				backend,
				handle: (args.handle as string | null) ?? (same ? b.handle : ''),
				model,
				codex: { folder, access, effort: same && model === b.model ? (b.codex?.effort ?? '') : '' },
				agent: { folder, options: (args.options as Record<string, string> | null) ?? (same ? { ...(b.agent?.options ?? {}) } : {}) }
			});
			emitBots();
			return structuredClone(b);
		}
		case 'set_effort': {
			const b = findBot(botId);
			const target = backends.find((x) => x.id === b.backend);
			const effort = ((args.effort as string) ?? '').trim();
			const offers = (levels: readonly string[]) => {
				if (effort && !levels.includes(effort)) fail('invalid', "That thinking effort isn't one this model offers. Choose another.");
			};
			switch (target?.kind) {
				case 'open_ai':
					offers(['low', 'medium', 'high', 'xhigh']);
					break;
				case 'codex':
					offers(CODEX_MODELS.find((m) => m.id === b.model)?.efforts ?? []);
					break;
				case 'claude_code':
					offers(CLAUDE_MODELS.find((m) => m.id === (b.model ?? 'default'))?.efforts ?? []);
					break;
				case 'acp': {
					const option = (target.acp?.agent === 'opencode' ? AGENT_OPTIONS : []).find((o) => o.category === 'thought_level');
					if (!option) fail('invalid', `${target.acp?.name ?? 'The agent'} has no thinking effort to choose.`);
					if (effort && !option.choices.some((c) => c.value === effort)) {
						fail('invalid', `That thinking effort isn't one ${target.acp?.name ?? 'the agent'} offers. Choose another.`);
					}
					const options = { ...(b.agent?.options ?? {}) };
					if (effort) options[option.id] = effort;
					else delete options[option.id];
					b.agent = { folder: b.agent?.folder ?? '', options };
					emitBots();
					return structuredClone(b);
				}
				default:
					fail('invalid', 'Hermes chooses its own thinking effort.');
			}
			b.effort = effort;
			if (b.codex) b.codex = { ...b.codex, effort };
			emitBots();
			return structuredClone(b);
		}
		case 'identity': {
			const b = findBot(botId);
			const text = instructions[b.id] ?? '';
			return {
				name: b.name,
				role: b.role,
				instructions: text,
				look: b.look,
				model: b.model,
				sent: composeOn(b.backend, b.name, b.role, text)
			} satisfies IdentityView;
		}
		case 'compose_identity':
			return composeOn(
				args.backend as string | null,
				(args.name as string).trim(),
				tidyRole(args.role as string),
				(args.instructions as string).trim()
			);
		case 'trial_open': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			const handle = checkedHandle(b, args.handle as string);
			const model = ((args.model as string | null) ?? '').trim() || null;
			if (b.kind === 'open_ai' && !model) fail('invalid', 'Choose a model for the bot.');
			const id = fresh('t');
			trials[id] = { ...bot(id, '', '', 'idle', 0, null, b.id), conversation: id, model: b.kind === 'hermes' ? null : model, look: '', handle };
			sessions[id] = base(null);
			const view: TrialView = {
				bot: structuredClone(trials[id]),
				thread: {
					session: id,
					items: [],
					request: null,
					draft: '',
					draft_attachments: [],
					last_seq: 0,
					last_turn: NO_LAST_TURN,
					waiting: [],
					waiting_rev: 0
				}
			};
			return view;
		}
		case 'trial_send': {
			const trial = args.trial as string;
			const t = trials[trial];
			if (!t) fail('invalid', "This conversation isn't a trial.");
			const message = (args.text as string).trim();
			if (!message) fail('invalid', 'The message is empty.');
			const name = (args.name as string).trim();
			if (!name) fail('invalid', 'Give the bot a name.');
			const role = tidyRole(args.role as string);
			const text = (args.instructions as string).trim();
			checkIdentity(role, text);
			if (t.state === 'thinking' || t.state === 'tool' || t.state === 'waiting') {
				fail('busy', `${t.name} is still working. Wait for the reply or stop it first.`);
			}
			const note = identityNote(t.role, role, instructions[trial] ?? '', text);
			Object.assign(t, { name, role });
			instructions[trial] = text;
			noteIdentity(trial, note);
			startTrialTurn(trial, message);
			return null;
		}
		case 'trial_close': {
			const trial = args.trial as string;
			if (sessions[trial]) cancel(trial);
			delete trials[trial];
			delete sessions[trial];
			delete instructions[trial];
			return null;
		}
		case 'interview_questions':
			await interviewCall(args);
			return interviewQuestions(args.context as InterviewContext);
		case 'interview_draft':
			await interviewCall(args);
			return interviewDraft(args.context as InterviewContext);
		case 'interview_cancel':
			interviewCancels.get(args.id as string)?.();
			return null;
		case 'delete_bot': {
			findBot(botId);
			for (const id of conversationsOf(botId)) {
				cancel(id);
				delete sessions[id];
				delete usage[id];
				delete requestLogs[id];
			}
			bots.splice(bots.findIndex((b) => b.id === botId), 1);
			for (const s of demoSchedules.filter((x) => x.bot === botId)) {
				dropRuns(s);
				demoSchedules.splice(demoSchedules.indexOf(s), 1);
			}
			emitBots();
			emitSchedules();
			emitPending();
			return null;
		}
		case 'new_conversation': {
			const b = findBot(botId);
			atRest(b);
			if (sessions[b.conversation]?.items.length === 0) return structuredClone(b);
			const id = fresh('c');
			sessions[id] = base(b.id);
			park(b);
			show(b, id);
			b.conversations += 1;
			emitBots();
			return structuredClone(b);
		}
		case 'conversations': {
			const b = findBot(botId);
			return conversationsOf(botId)
				.map((id): ConversationView => {
					const s = sessions[id];
					const current = id === b.conversation;
					return {
						id,
						title: s.title,
						created_at_ms: s.created_at_ms,
						updated_at_ms: s.updated_at_ms,
						state: current ? b.state : s.rest,
						current
					};
				})
				.sort((x, y) => y.updated_at_ms - x.updated_at_ms);
		}
		case 'open_conversation': {
			const b = findBot(botId);
			const s = sessions[session];
			if (!s) fail('not_found', 'That conversation no longer exists.');
			if (s.bot !== b.id) fail('invalid', `That conversation isn't one of ${b.name}'s.`);
			if (b.conversation === session) return structuredClone(b);
			atRest(b);
			const left = b.conversation;
			park(b);
			show(b, session);
			// As in the core, an empty conversation left behind is deleted.
			if (sessions[left]?.items.length === 0) {
				delete sessions[left];
				b.conversations -= 1;
			}
			emitBots();
			return structuredClone(b);
		}
		case 'delete_conversation': {
			const s = sessions[session];
			if (!s) fail('not_found', 'That conversation no longer exists.');
			if (!s.bot) fail('invalid', "This conversation is a trial, not a bot's.");
			const b = findBot(s.bot);
			if (b.conversation === session) {
				atRest(b, ' Stop it before deleting it.');
				const other = conversationsOf(b.id)
					.filter((id) => id !== session)
					.sort((x, y) => sessions[y].updated_at_ms - sessions[x].updated_at_ms)[0];
				if (other) {
					show(b, other);
				} else {
					const id = fresh('c');
					sessions[id] = base(b.id);
					show(b, id);
					b.conversations += 1;
				}
			}
			cancel(session);
			delete sessions[session];
			delete requestLogs[session];
			b.conversations -= 1;
			emitBots();
			return structuredClone(b);
		}
		case 'bot_spend':
			findBot(botId);
			return spend(
				Object.entries(usage)
					.filter(([id]) => spentBy[id] === botId)
					.flatMap(([, turns]) => turns)
			);
		case 'agent_abilities': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			if (b.kind !== 'hermes') return { hermes: false, toolsets: [], toolsets_error: null, skills: [], skills_error: null };
			await wait(500);
			return demoAbilities();
		}
		case 'hermes_list': {
			const backend = args.backend as string;
			const handle = args.handle as string;
			const b = hermesAgent(backend, handle);
			await wait(450);
			const key = `${backend}/${handle}`;
			if (listingFails(key)) fail('unreachable', `Couldn't reach the backend at ${new URL(b.base_url).host}. Check that it is running and the address is right.`);
			return structuredClone((remoteLists[key] ?? []).map((r) => r.view).sort((x, y) => y.last_active_ms - x.last_active_ms));
		}
		case 'hermes_read': {
			const found = findRemote(args.backend as string, args.handle as string, args.id as string);
			await wait(350);
			return structuredClone(found.items);
		}
		case 'hermes_continue': {
			const backend = args.backend as string;
			const handle = args.handle as string;
			hermesAgent(backend, handle);
			const found = findRemote(backend, handle, args.id as string);
			await wait(700);
			const copied = found.items.map((item) => ({ ...structuredClone(item), id: fresh('i') }));
			const row = addHermesConversation(
				backend,
				handle,
				{
					...base(null),
					title: found.view.title,
					continued: true,
					items: [...copied, { kind: 'note', id: fresh('n'), at_ms: now(), tone: 'quiet', text: 'Continued in Mosspit.' }]
				},
				{ remote_id: `api_${now()}_copy`, continued_from: found.view.source }
			);
			emitHermes();
			return conversationView(row);
		}
		case 'hermes_new': {
			const backend = args.backend as string;
			const handle = args.handle as string;
			hermesAgent(backend, handle);
			const empty = hermesRows.find(
				(r) => r.backend === backend && r.handle === handle && !hermesMeta[r.id].remote_id && !hermesMeta[r.id].continued_from && sessions[r.id]?.items.length === 0
			);
			if (empty) return conversationView(empty);
			const row = addHermesConversation(backend, handle, base(null), { remote_id: null, continued_from: '' });
			emitHermes();
			return conversationView(row);
		}
		case 'hermes_remove': {
			const r = hermesRows.find((x) => x.conversation === session);
			if (!r) fail('invalid', "That conversation isn't one of a Hermes section's.");
			atRest(r, ' Stop it before removing it.');
			cancel(session);
			delete sessions[session];
			hermesRows.splice(hermesRows.indexOf(r), 1);
			emitHermes();
			emitPending();
			return null;
		}
		case 'hermes_add_bot': {
			const backend = args.backend as string;
			const handle = ((args.handle as string) ?? '').trim();
			const b = hermesAgent(backend, '');
			if (!handle) fail('invalid', "Enter the Hermes bot's handle.");
			if (/[\s/?#%]/.test(handle)) fail('invalid', 'A handle is one word, such as researcher.');
			if (['hermes', 'default'].includes(handle.toLowerCase())) fail('invalid', `${handle} is Hermes on ${b.label} itself, which the section already shows.`);
			const list = (hermesBots[backend] ??= []);
			const key = ((args.key as string | null) ?? '').trim();
			await wait(500);
			if (!KNOWN_HANDLES.includes(handle)) fail('invalid', `Hermes on ${b.label} has no bot called ${handle}.`);
			// With `ops`, enter "ops-key"; the other handles take the server's key.
			const needed = OWN_KEYS[handle];
			if (needed && !key) fail('unauthorized', `${handle} has its own key on ${b.label}. Enter it to add this bot.`);
			if ((needed && key !== needed) || (!needed && key)) fail('unauthorized', `${b.label} didn't accept that key for ${handle}.`);
			if (key) hermesKeys[`${backend}/${handle}`] = key;
			else delete hermesKeys[`${backend}/${handle}`];
			if (!list.includes(handle)) list.push(handle);
			emitHermes();
			return null;
		}
		case 'hermes_remove_bot': {
			const backend = args.backend as string;
			const handle = args.handle as string;
			const users = bots.filter((x) => x.backend === backend && x.handle === handle).map((x) => x.name);
			if (users.length === 1) fail('invalid', `${users[0]} runs on ${handle}. Change what it runs on first.`);
			if (users.length > 1) fail('invalid', `${users.join(', ')} run on ${handle}. Change what they run on first.`);
			const rows = hermesRows.filter((x) => x.backend === backend && x.handle === handle);
			for (const r of rows) atRest({ ...r, name: handle }, ' Stop it before removing it.');
			for (const r of rows) {
				cancel(r.conversation);
				delete sessions[r.conversation];
				hermesRows.splice(hermesRows.indexOf(r), 1);
			}
			hermesBots[backend] = (hermesBots[backend] ?? []).filter((h) => h !== handle);
			delete hermesKeys[`${backend}/${handle}`];
			emitHermes();
			emitPending();
			return null;
		}
		case 'open_session': {
			const [b, s] = find(session);
			if (b.conversation !== session) {
				if (s.rest === 'done') s.rest = 'idle';
			} else if (b.state === 'done') {
				setState(session, 'idle');
			}
			s.lastTurn = lastTurnOf(session);
			return structuredClone({
				session,
				items: s.items,
				request: s.request,
				draft: s.draft,
				draft_attachments: s.attachments,
				last_seq: s.seq,
				last_turn: s.lastTurn,
				waiting: s.waiting,
				waiting_rev: s.waitingRev
			});
		}
		case 'send': {
			const text = (args.text as string).trim();
			const [b, s] = find(session);
			const attachments = s.attachments;
			if (!text && attachments.length === 0) fail('invalid', 'The message is empty.');
			if (attachments.length > 10) fail('invalid', TOO_MANY);
			if (b.conversation === session && isBusy(b.state)) queueMessage(session, text, attachments);
			else startTurn(session, text, true, attachments);
			return null;
		}
		case 'remove_attachment': {
			const [, s] = find(session);
			const entry = stored.get(args.id as string);
			if (!entry || entry.session !== session) fail('not_found', 'That attachment no longer exists.');
			if (entry.place === 'kept') fail('invalid', 'That attachment was already sent, so it can\'t be removed.');
			stored.delete(args.id as string);
			s.attachments = s.attachments.filter((a) => a.id !== args.id);
			return null;
		}
		case 'attachment': {
			const entry = stored.get(args.id as string);
			if (!entry) fail('not_found', 'That attachment no longer exists.');
			await wait(120);
			return entry.bytes.slice().buffer;
		}
		case 'copied_files':
			return [];
		case 'copied_file':
			return fail('invalid', 'That file is no longer on the clipboard. Copy it again.');
		case 'remove_waiting':
			removeWaiting(session, args.id as string);
			return null;
		case 'redo':
			redoTurn(session, (args.text as string | null) ?? null, (args.attachments as string[] | null) ?? null);
			return null;
		case 'stop':
			stopTurn(session);
			return null;
		case 'answer':
			answerRequest(session, args.request as string, args.answer as Answer);
			return null;
		case 'request_log':
			find(session);
			return structuredClone(requestLogs[session] ?? []);
		case 'set_draft':
			find(session)[1].draft = args.text as string;
			return null;
		case 'prices':
			return [...prices.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([model, price]) => priceView(model, price));
		case 'set_price': {
			const model = (args.model as string).trim();
			if (!model) fail('invalid', "Enter the model's name.");
			const cached = (args.cachedInputUsd as string | null)?.trim();
			prices.set(model, {
				input: parseUsd(args.inputUsd as string, 'input'),
				output: parseUsd(args.outputUsd as string, 'output'),
				cached_input: cached ? parseUsd(cached, 'cached input') : null,
				billing: args.billing as Billing,
				source: 'user'
			});
			// As in the core, turns that had no price are costed with the new one.
			for (const [id, turns] of Object.entries(usage)) {
				let changed = false;
				for (const turn of turns) {
					if (turn.cost.type !== 'unknown') continue;
					const cost = costOf(turn.model, turn.usage);
					if (cost.type === 'unknown') continue;
					turn.cost = cost;
					turn.amount_text = cost.type === 'known' ? usd(cost.micros) : null;
					changed = true;
				}
				if (changed) emit({ type: 'usage_changed', session: id });
			}
			return null;
		}
		case 'delete_price':
			prices.delete(args.model as string);
			return null;
		case 'usage':
			find(session);
			return structuredClone(usage[session] ?? []);
		case 'session_spend':
			find(session);
			return spend(usage[session] ?? []);
		case 'spend_since': {
			const since = args.sinceMs as number;
			return spend(Object.values(usage).flat().filter((t) => t.at_ms >= since));
		}
		case 'codex_status':
			await wait(500);
			if (updateMode() === 'flatpak') fail('unsupported', "A ChatGPT backend needs Mosspit to start Codex, which a sandboxed copy of Mosspit can't do.");
			return codexStatus(args.path as string);
		case 'codex_sign_in': {
			await wait(300);
			if (codex.signingIn) clearTimeout(codex.signingIn);
			// The browser is pretended: the sign-in completes a few seconds later.
			codex.signingIn = setTimeout(() => {
				codex.signingIn = null;
				codex.signedIn = true;
			}, 5000);
			return null;
		}
		case 'codex_cancel_sign_in':
			if (codex.signingIn) clearTimeout(codex.signingIn);
			codex.signingIn = null;
			return null;
		case 'codex_check': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			b.codex = codexStatus(b.base_url);
			emit({ type: 'backends', backends: structuredClone(backends) });
			return structuredClone(b);
		}
		case 'codex_models':
			await wait(400);
			return structuredClone(CODEX_MODELS);
		case 'claude_status':
			await wait(500);
			if (updateMode() === 'flatpak') fail('unsupported', CLAUDE_SANDBOXED);
			return checkClaude(args.path as string);
		case 'claude_check': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			b.claude = claudeStatus(b.base_url);
			emit({ type: 'backends', backends: structuredClone(backends) });
			return structuredClone(b);
		}
		case 'claude_models': {
			await wait(400);
			const b = backends.find((x) => x.id === args.backend);
			if (!b) fail('not_found', 'That backend no longer exists.');
			const status = claudeStatus(b.base_url);
			if (!status.signed_in) fail('invalid', CLAUDE_SIGNED_OUT);
			return status.models;
		}
		case 'acp_status':
			await wait(500);
			if (updateMode() === 'flatpak') fail('unsupported', AGENTS_SANDBOXED);
			return acpStatus(args.agent as string, args.path as string, args.label as string);
		case 'acp_check': {
			const b = backends.find((x) => x.id === args.backend);
			if (!b?.acp) fail('not_found', 'That backend no longer exists.');
			b.acp = agentView(b.acp.agent, b.label, b.acp.agent === 'other' ? b.base_url : '');
			emit({ type: 'backends', backends: structuredClone(backends) });
			return structuredClone(b);
		}
		case 'acp_options': {
			await wait(700);
			const b = backends.find((x) => x.id === args.backend);
			if (!b?.acp) fail('not_found', 'That backend no longer exists.');
			if (!b.acp.status.found) fail('invalid', `Mosspit can't find ${b.acp.name} on this computer. Say where it is in Backends, then try again.`);
			if (b.acp.status.signed_in === false) fail('unauthorized', b.acp.status.sign_in);
			return b.acp.agent === 'opencode' ? structuredClone(AGENT_OPTIONS) : [];
		}
		case 'choose_folder':
			await wait(300);
			return '/work/garden-site';
		case 'app_info':
			return {
				version,
				self_updates: updateMode() !== 'flatpak',
				codex: updateMode() !== 'flatpak',
				agents: AGENTS.map(({ id, name, command, schedules }) => ({ id, name, command, schedules }))
			};
		case 'update_settings':
			return { ...demoUpdateSettings() };
		case 'set_update_settings':
			updateSettings = { ...(args.settings as UpdateSettings) };
			return null;
		case 'notification_settings':
			return { settings: { ...notificationSettings }, supported: notifyMode() !== 'unsupported' };
		case 'set_notification_settings':
			notificationSettings = { ...(args.settings as NotificationSettings) };
			return null;
		case 'set_faces':
		case 'set_bot_on_screen':
			return null;
		case 'test_notification':
			await wait(300);
			if (notifyMode() === 'unsupported') fail('unsupported', "Notifications aren't available on this system yet.");
			if (notifyMode() === 'refused') fail('desktop', 'The notification service is not running.');
			return null;
		case 'running_settings': {
			const switches = updateMode() !== 'flatpak';
			return {
				keep_running: switches && keepRunning,
				start_at_login: switches && startAtLogin,
				switches,
				can_quit: true
			};
		}
		case 'set_keep_running':
			keepRunning = args.on as boolean;
			return null;
		case 'set_start_at_login':
			await wait(200);
			startAtLogin = args.on as boolean;
			return startAtLogin;
		case 'quit':
			// A browser tab can't be ended from here, so a quit simply does nothing.
			return args.anyway ? null : quitQuestion();
		case 'problem_details':
			return demoDetails();
		case 'open_log_folder':
			await wait(150);
			return null;
		case 'report_window_error':
		case 'note_update':
			return null;
		default: {
			const answered = scheduleCommand(cmd, args);
			if (answered !== undefined) return answered;
			fail('unsupported', `The demo can't do "${cmd}".`);
		}
	}
}

/** The block "Copy details" copies, shaped as the core writes it. */
function demoDetails(): string {
	const count = (kind: BackendKind) => backends.filter((b) => b.kind === kind).length;
	const on = (value: boolean) => (value ? 'on' : 'off');
	const managed = updateMode() === 'flatpak';
	const n = notificationSettings;
	const updates = managed
		? 'updates: from the store'
		: `updates: check ${on(demoUpdateSettings().check)}, install automatically ${on(demoUpdateSettings().install)}`;
	const log = [
		'2026-11-29T08:00:00.120Z INFO  app started version=' + version + ' install=development os=debian os_version=13 desktop=gnome display=wayland webkit=2.48.1 schema=10',
		'2026-11-29T08:00:00.150Z INFO  database backed_up from=9',
		'2026-11-29T08:00:00.180Z INFO  database migrated from=9 to=10',
		'2026-11-29T08:00:00.410Z INFO  recovery recovered picked_up=1 cut_short=0',
		'2026-11-29T08:00:01.020Z INFO  updates checked outcome=current',
		'2026-11-29T09:00:00.030Z INFO  scheduler run_started schedule=sch-demo-1'
	];
	return [
		'Mosspit details',
		'',
		`version: ${version}`,
		'install: development',
		'os: debian',
		'os_version: 13',
		'desktop: gnome',
		'display: wayland',
		'webkit: 2.48.1',
		'schema: 10',
		`backends: ${count('hermes')} hermes, ${count('open_ai')} openai`,
		`bots: ${bots.length}`,
		`schedules: ${demoSchedules.length}`,
		`notifications: waiting on you ${on(n.needs_you)}, finished ${on(n.finished)}, stuck ${on(n.stuck)}`,
		`keep running: ${managed ? 'managed by the system' : on(keepRunning)}`,
		`start at login: ${managed ? 'managed by the system' : on(startAtLogin)}`,
		updates,
		'',
		`Last ${log.length} lines of the log:`,
		'```',
		...log,
		'```'
	].join('\n');
}

/** With `?long=N`, Wren's open conversation holds N turns, to see how a long one behaves. */
function addLongConversation() {
	const turns = longTurns(location.search);
	if (turns === 0) return;
	const s = sessions['wren-c0'];
	s.items = longConversation(turns, ago(90));
	s.title = `A conversation of ${turns} turns`;
	findBot('wren').title = s.title;
	const bytes = Uint8Array.from(atob(LONG_IMAGE_PNG), (c) => c.charCodeAt(0));
	for (const item of s.items) {
		if (item.kind !== 'message') continue;
		for (const attachment of item.attachments) stored.set(attachment.id, { attachment, bytes, session: 'wren-c0', place: 'kept' });
	}
}

/** Answers every core command from memory. */
export function installDemo() {
	addLongConversation();
	mockIPC((cmd, args) => handle(cmd, (args ?? {}) as Args));
	// The mock leaves out the headers a raw request carries, so attaching is answered here.
	const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
	const invoke = internals.invoke;
	internals.invoke = (cmd, args, options) =>
		cmd === 'attach'
			? attachFile(args as Uint8Array, (options?.headers ?? {}) as Record<string, string>)
			: invoke(cmd, args, options);
	lateRequest();
	demoScheduler();
}

type Invoke = (cmd: string, args?: unknown, options?: { headers?: unknown }) => Promise<unknown>;
