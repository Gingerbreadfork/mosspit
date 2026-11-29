import { describe, expect, it } from 'vitest';
import {
	agentChoice,
	agentEntries,
	agentOf,
	canSchedule,
	chosenModel,
	chosenOptions,
	codeParts,
	commandLine,
	defaultLabel,
	folderLabel,
	formState,
	foundLine,
	noScheduleLine,
	notFoundLine,
	OTHER,
	OWN_FOLDER,
	placeHint,
	programOf,
	rowLine,
	sameOptions,
	unpricedLine
} from './agents';
import type { AcpStatus, AgentBackendView, AgentOption, BackendView } from './core/index';

const status = (over: Partial<AcpStatus> = {}): AcpStatus => ({
	found: true,
	name: 'OpenCode',
	version: '2.3.2',
	signed_in: true,
	sign_in: "opencode isn't signed in. Run `opencode auth login` in a terminal, then try again.",
	...over
});

const agentView = (over: Partial<AgentBackendView> = {}): AgentBackendView => ({
	agent: 'opencode',
	name: 'opencode',
	schedules: true,
	command: null,
	status: status(),
	...over
});

const backend = (id: string, acp: AgentBackendView | null): BackendView => ({
	id,
	kind: acp ? 'acp' : 'hermes',
	label: id,
	base_url: '',
	has_key: false,
	capabilities: null,
	note_on: true,
	note: '',
	note_default: '',
	codex: null,
	claude: null,
	acp
});

describe('the Kind list', () => {
	const agents = [
		{ id: 'copilot', name: 'GitHub Copilot', command: 'copilot --acp --stdio', schedules: true },
		{ id: 'opencode', name: 'opencode', command: 'opencode acp', schedules: true }
	];

	it('lists the named agents in order and another agent last', () => {
		expect(agentEntries(agents).map((a) => a.name)).toEqual(['GitHub Copilot', 'opencode', 'Another agent']);
		expect(agentEntries([])).toEqual([{ id: OTHER, name: 'Another agent' }]);
	});

	it('tells an agent choice from a kind', () => {
		expect(agentOf(agentChoice('opencode'))).toBe('opencode');
		expect(agentOf(agentChoice(OTHER))).toBe(OTHER);
		expect(agentOf('codex')).toBeNull();
	});

	it('takes the program from the command', () => {
		expect(programOf(agents[0])).toBe('copilot');
	});
});

describe('the form', () => {
	it('follows what Mosspit found', () => {
		expect(formState(null, false, false)).toBe('checking');
		expect(formState(status(), true, false)).toBe('checking');
		expect(formState(status(), false, true)).toBe('failed');
		expect(formState(status({ found: false }), false, false)).toBe('missing');
		expect(formState(status({ signed_in: false }), false, false)).toBe('signed_out');
		expect(formState(status(), false, false)).toBe('found');
		expect(formState(status({ signed_in: null }), false, false)).toBe('found');
	});

	it('names what it found by the agent’s own name and version', () => {
		expect(foundLine(status(), 'opencode')).toBe('Found OpenCode 2.3.2.');
		expect(foundLine(status({ version: null }), 'opencode')).toBe('Found OpenCode.');
		expect(foundLine(status({ name: null, version: null }), 'opencode')).toBe('Found opencode.');
	});

	it('says where to look when the program is missing', () => {
		expect(notFoundLine('Cursor')).toBe(
			"Mosspit can't find Cursor on this computer. Install it, or say where it is, then try again."
		);
	});

	it('shows the sign-in command as code', () => {
		expect(codeParts(status().sign_in)).toEqual([
			{ text: "opencode isn't signed in. Run ", code: false },
			{ text: 'opencode auth login', code: true },
			{ text: ' in a terminal, then try again.', code: false }
		]);
		expect(codeParts('No command here.')).toEqual([{ text: 'No command here.', code: false }]);
	});
});

describe('a backend row', () => {
	it('says what Mosspit last found', () => {
		expect(rowLine(agentView())).toBe('Found OpenCode 2.3.2.');
		expect(rowLine(agentView({ status: status({ found: false }) }))).toBe("opencode isn't on this computer.");
		expect(rowLine(agentView({ status: status({ signed_in: false }) }))).toBe(status().sign_in);
		expect(rowLine(null)).toBe('');
	});

	it('shows a typed command as one line', () => {
		expect(commandLine({ program: '/usr/local/bin/some-agent', args: ['acp'] })).toBe('/usr/local/bin/some-agent acp');
		expect(commandLine({ program: '/opt/my agent/run', args: ['--mode', 'two words', ''] })).toBe(
			"'/opt/my agent/run' --mode 'two words' ''"
		);
	});
});

describe('a bot on an agent', () => {
	const options: AgentOption[] = [
		{ id: 'model', name: 'Model', category: 'model', current: 'a', choices: [{ value: 'a', name: 'A' }, { value: 'b', name: 'B' }] },
		{ id: 'mode', name: 'Session Mode', category: 'mode', current: 'build', choices: [{ value: 'build', name: 'Build' }] }
	];

	it('works in its own folder until one is chosen', () => {
		expect(folderLabel('')).toBe(OWN_FOLDER);
	});

	it('sends only the options the person chose', () => {
		expect(chosenOptions({ model: 'b', mode: '' })).toEqual({ model: 'b' });
		expect(defaultLabel('opencode')).toBe("opencode's default");
	});

	it('shows the chosen model on its row', () => {
		expect(chosenModel(options, { model: 'b' })).toBe('b');
		expect(chosenModel(options, { model: '' })).toBeNull();
		expect(chosenModel([options[1]], { mode: 'build' })).toBeNull();
	});

	it('compares options without the defaults', () => {
		expect(sameOptions({ model: 'b', mode: '' }, { model: 'b' })).toBe(true);
		expect(sameOptions({ model: 'b' }, { model: 'a' })).toBe(false);
		expect(sameOptions({}, { mode: 'plan' })).toBe(false);
	});

	it('says plainly who decides when to ask, true for an agent that never asks', () => {
		expect(placeHint('opencode')).toBe(
			'Commands run on this computer. opencode decides for itself when to ask first, from its own settings, and Mosspit shows you every request it makes.'
		);
	});

	it('can be scheduled unless its agent forbids it', () => {
		const backends = [
			backend('b1', null),
			backend('b2', agentView()),
			backend('b3', agentView({ agent: 'antigravity', name: 'Google Antigravity', schedules: false }))
		];
		expect(canSchedule({ backend: 'b1' }, backends)).toBe(true);
		expect(canSchedule({ backend: 'b2' }, backends)).toBe(true);
		expect(canSchedule({ backend: 'b3' }, backends)).toBe(false);
		expect(canSchedule({ backend: 'gone' }, backends)).toBe(true);
		expect(noScheduleLine('Google Antigravity')).toBe(
			"Google Antigravity's terms allow it to run only for a person at the keyboard, so its bots can't be given a schedule."
		);
	});

	it('says who covers a turn with no price', () => {
		expect(unpricedLine('opencode')).toBe("opencode's own plan or billing covers these turns, and Mosspit can't see their price.");
	});
});
