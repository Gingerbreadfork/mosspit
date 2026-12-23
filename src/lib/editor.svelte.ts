// The bot editor's draft: identity, backend and model, and how it compares with what is saved.

import { chosenModel, chosenOptions, sameOptions } from './agents';
import {
	app,
	chooseEffort,
	editBot,
	getIdentity,
	loadAgentOptions,
	loadClaudeModels,
	loadCodexModels,
	loadModels,
	newBot,
	newGroup,
	setBotGroup
} from './app.svelte';
import { asModels, effortFor as claudeEffortFor } from './claude';
import { effortFor } from './codex';
import type {
	Access,
	AgentOption,
	AgentSettings,
	BotId,
	BotView,
	CodexModel,
	CodexSettings,
	CommandError,
	InterviewDraft
} from './core/index';
import { formatLook, type Colour, type Top } from './critter/look';
import { EXAMPLES, freshLook, identityChanged, newDraftHasWork, unusedName, type SavedIdentity } from './identity';
import { putBack, useDraft, type Replaced } from './interview';

/** The group choice that stands for one still to be made. */
export const NEW_GROUP = '+new';

export class BotDraft {
	mode = $state<'new' | 'edit'>('new');
	bot = $state<BotId | null>(null);
	/** What is saved, when editing. */
	saved = $state<SavedIdentity | null>(null);

	name = $state('');
	role = $state('');
	instructions = $state('');
	look = $state('');
	/** False while a new bot's look still follows its name. */
	lookPicked = $state(false);
	/** The colour and top a new bot starts with, until a look is picked. */
	fresh = $state<{ colour: Colour; top: Top }>({ colour: 'moss', top: 'none' });
	/** True from applying an example until the role or instructions are edited. */
	example = $state(false);
	/** The role and instructions an interview draft replaced, until the role or instructions are edited. */
	replaced = $state<Replaced | null>(null);

	/** The group it is in: an id, empty for none, or `NEW_GROUP` with a name in `groupName`. */
	group = $state('');
	savedGroup = $state('');
	groupName = $state('');

	backendId = $state('');
	/** The backend and model saved, when editing. */
	savedBackend = $state('');
	savedModel = $state('');
	/** The Hermes bot it runs on, empty for the server's default agent. */
	handle = $state('');
	savedHandle = $state('');
	model = $state('');
	models = $state<string[]>([]);
	loadingModels = $state(false);
	modelError = $state('');
	/** The models a ChatGPT or Claude Code backend offers, with their names and efforts. */
	codexModels = $state<CodexModel[]>([]);
	/** Where a bot on Codex, Claude Code or an agent works, empty for its own folder. */
	folder = $state('');
	access = $state<Access>('read');
	effort = $state('');
	/** What is saved of the bot's place on Codex or Claude Code, when editing. */
	savedCodex = $state<CodexSettings | null>(null);
	/** The thinking effort saved for a bot on an OpenAI-compatible server, when editing. */
	savedEffort = $state('');
	/** The options an agent backend offers its sessions. */
	agentOptions = $state<AgentOption[]>([]);
	loadingOptions = $state(false);
	optionsError = $state('');
	/** The value chosen for each of the agent's options by id, empty for the agent's own default. */
	chosen = $state<Record<string, string>>({});
	/** The backend `agentOptions` and `chosen` belong to. */
	private optionsFor = '';
	/** What is saved of the bot's settings on an agent, when editing. */
	savedAgent = $state<AgentSettings | null>(null);

	/** False while an edited bot's identity is loading. */
	ready = $state(true);
	loadError = $state('');

	backend = $derived(app.backends.find((b) => b.id === this.backendId));
	/** Whether an edited bot is set to move to another backend. */
	moving = $derived(this.mode === 'edit' && this.backendId !== this.savedBackend);
	/** Why an edited bot's backend and model can't change now, in the core's words. */
	unmovable = $derived(this.mode === 'edit' ? (app.bots.find((b) => b.id === this.bot)?.unmovable ?? null) : null);
	/** The agents the backend's Hermes section lists, the default first. Empty for a chat backend. */
	agents = $derived(app.hermes.find((s) => s.backend === this.backendId)?.agents ?? []);
	/** Hermes picks its own model, and an agent offers its model among its options. */
	needsModel = $derived(this.backend !== undefined && this.backend.kind !== 'hermes' && this.backend.kind !== 'acp');
	isCodex = $derived(this.backend?.kind === 'codex');
	isClaude = $derived(this.backend?.kind === 'claude_code');
	/** Whether the bot works in a folder with one of the two choices of what it may do there. */
	hasPlace = $derived(this.isCodex || this.isClaude);
	isAgent = $derived(this.backend?.kind === 'acp');
	/** Whether the bot is on an OpenAI-compatible server, where only its thinking effort is chosen here. */
	isChat = $derived(this.backend?.kind === 'open_ai');
	/** Whether a chat bot's effort differs from what is saved. */
	chatChanged = $derived(this.isChat && this.mode === 'edit' && this.effort !== this.savedEffort);
	/** The agent's own name, for a bot on an agent. */
	agentName = $derived(this.backend?.acp?.name || 'The agent');
	agentSettings = $derived<AgentSettings>({ folder: this.folder, options: chosenOptions(this.chosen) });
	/** Whether the folder or options on an agent differ from what is saved. */
	agentChanged = $derived(
		this.isAgent &&
			this.savedAgent !== null &&
			(this.folder !== this.savedAgent.folder || !sameOptions(this.chosen, this.savedAgent.options))
	);
	/** The model a bot sends: the one chosen, or on an agent the value of its model option. */
	sentModel = $derived.by(() => {
		if (this.needsModel) return this.model;
		if (!this.isAgent) return null;
		// Options that couldn't be read leave the model as it was.
		return this.agentOptions.length > 0 ? chosenModel(this.agentOptions, this.chosen) : this.model || null;
	});
	codexModel = $derived(this.codexModels.find((m) => m.id === this.model));
	codexSettings = $derived<CodexSettings>({ folder: this.folder, access: this.access, effort: this.effort });
	/** Whether what the bot may do on Codex or Claude Code differs from what is saved. */
	codexChanged = $derived(
		this.hasPlace &&
			this.savedCodex !== null &&
			(this.folder !== this.savedCodex.folder || this.access !== this.savedCodex.access || this.effort !== this.savedCodex.effort)
	);
	face = $derived(this.lookPicked ? this.look : formatLook(this.fresh.colour, this.fresh.top, this.name.trim()));
	/** Whether a trial message or an interview call could be sent. */
	sendable = $derived(this.backend !== undefined && (!this.needsModel || this.model !== ''));
	valid = $derived(
		this.ready &&
			this.name.trim() !== '' &&
			this.backendId !== '' &&
			(!this.needsModel || this.model !== '') &&
			(this.group !== NEW_GROUP || this.groupName.trim() !== '')
	);
	changed = $derived(
		this.saved !== null &&
			(this.moving ||
				this.group !== this.savedGroup ||
				this.handle !== this.savedHandle ||
				this.codexChanged ||
				this.chatChanged ||
				this.agentChanged ||
				identityChanged(
					this.saved,
					{ name: this.name, role: this.role, instructions: this.instructions, look: this.look, model: this.model },
					this.needsModel
				))
	);
	unsaved = $derived(
		this.mode === 'new'
			? newDraftHasWork({ role: this.role, instructions: this.instructions, lookPicked: this.lookPicked })
			: this.changed
	);
	canSave = $derived(this.valid && (this.mode === 'new' || this.changed));

	/** `group` is the group a new bot starts in. */
	constructor(bot?: BotView, group: string | null = null) {
		const known = (id: string | null) => (id !== null && app.groups.some((g) => g.id === id) ? id : '');
		if (!bot) {
			this.group = known(group);
			this.name = unusedName(app.bots.map((b) => b.name));
			this.fresh = freshLook(app.bots.map((b) => b.look), this.name);
			// The most recently added backend, which is the only one when there is one.
			this.backendId = app.backends.at(-1)?.id ?? '';
			this.fillModels();
			return;
		}
		this.mode = 'edit';
		this.bot = bot.id;
		this.group = this.savedGroup = known(bot.group);
		this.backendId = this.savedBackend = bot.backend;
		this.savedModel = bot.model ?? '';
		this.handle = this.savedHandle = bot.handle;
		this.name = bot.name;
		this.look = bot.look;
		this.lookPicked = true;
		this.model = bot.model ?? '';
		this.models = bot.model ? [bot.model] : [];
		if (bot.codex) {
			this.folder = bot.codex.folder;
			this.access = bot.codex.access;
			this.effort = bot.codex.effort;
			this.savedCodex = { ...bot.codex };
		}
		if (!bot.codex && !bot.agent) this.effort = this.savedEffort = bot.effort;
		if (bot.agent) {
			this.folder = bot.agent.folder;
			this.chosen = { ...bot.agent.options };
			this.savedAgent = { folder: bot.agent.folder, options: { ...bot.agent.options } };
			this.optionsFor = bot.backend;
		}
		this.ready = false;
		this.load(bot.id);
		this.fillModels();
	}

	private async load(id: BotId) {
		try {
			const saved = await getIdentity(id);
			this.saved = { name: saved.name, role: saved.role, instructions: saved.instructions, look: saved.look, model: saved.model };
			this.name = saved.name;
			this.role = saved.role;
			this.instructions = saved.instructions;
			this.look = saved.look;
			this.ready = true;
		} catch (error) {
			this.loadError = (error as CommandError).message;
		}
	}

	/**
	 * Called when another backend is chosen. Going back to the saved one brings back what the
	 * bot has there; another starts on that backend's own choices, keeping the folder.
	 */
	backendChanged() {
		if (this.mode === 'edit' && !this.moving) {
			this.handle = this.savedHandle;
			this.model = this.savedModel;
			this.models = this.model ? [this.model] : [];
			if (this.savedCodex) this.effort = this.savedCodex.effort;
			else this.effort = this.savedEffort;
			if (this.savedAgent) {
				this.chosen = { ...this.savedAgent.options };
				this.optionsFor = this.backendId;
			}
		} else {
			this.handle = '';
			// A server starts on its own default.
			if (this.isChat) this.effort = '';
		}
		this.fillModels();
	}

	/** Fills the model list for the backend. A slower earlier answer is dropped. */
	async fillModels(keep = '') {
		const id = this.backendId;
		// A new bot, or one moving elsewhere, starts on the backend's own choices.
		const editing = this.mode === 'edit' && !this.moving;
		this.modelError = '';
		if (!editing) {
			this.models = [];
			this.model = '';
		}
		this.loadingModels = false;
		if (this.isAgent) {
			await this.fillOptions();
			return;
		}
		if (!this.needsModel) return;
		this.loadingModels = true;
		try {
			const kind = this.backend?.kind;
			const codex =
				kind === 'codex' ? await loadCodexModels(id) : kind === 'claude_code' ? asModels(await loadClaudeModels(id)) : null;
			const list = codex ? codex.map((m) => m.id) : await loadModels(id);
			if (id !== this.backendId) return;
			this.codexModels = codex ?? [];
			// The current or kept model stays even when the backend doesn't offer it.
			const current = editing ? this.model : keep;
			this.models = current && !list.includes(current) ? [current, ...list] : list;
			if (!editing) this.model = keep || (list[0] ?? '');
			if (codex) this.effort = this.effortFor();
			if (this.models.length === 0) this.modelError = 'This backend offers no models.';
		} catch (e) {
			if (id !== this.backendId) return;
			const message = (e as CommandError).message;
			this.modelError = editing ? `The models couldn't be loaded: ${message} You can still rename the bot.` : message;
		} finally {
			if (id === this.backendId) this.loadingModels = false;
		}
	}

	/** Reads what the agent offers. A slower earlier answer is dropped. */
	private async fillOptions() {
		const id = this.backendId;
		if (this.optionsFor !== id) {
			this.chosen = {};
			this.agentOptions = [];
			this.optionsFor = id;
		}
		this.optionsError = '';
		this.loadingOptions = true;
		try {
			const options = await loadAgentOptions(id);
			if (id !== this.backendId) return;
			this.agentOptions = options;
		} catch (e) {
			if (id !== this.backendId) return;
			this.agentOptions = [];
			this.optionsError = (e as CommandError).message;
		} finally {
			if (id === this.backendId) this.loadingOptions = false;
		}
	}

	/** The name a model is shown by. */
	modelName(id: string): string {
		return this.codexModels.find((m) => m.id === id)?.name ?? id;
	}

	/** Keeps the thinking effort when the new model has it, and starts on its default otherwise. */
	modelChanged() {
		if (this.hasPlace) this.effort = this.effortFor();
		// On a server the effort stays only with the backend and model it was chosen for.
		else if (this.isChat) {
			const same = this.backendId === this.savedBackend && this.model === this.savedModel;
			this.effort = same ? this.savedEffort : '';
		}
	}

	private effortFor(): string {
		return this.isClaude ? claudeEffortFor(this.codexModel, this.effort) : effortFor(this.codexModel, this.effort);
	}

	pickLook(look: string) {
		this.look = look;
		this.lookPicked = true;
	}

	applyExample(label: string) {
		const example = EXAMPLES.find((e) => e.label === label);
		if (!example) return;
		this.role = example.role;
		this.instructions = example.instructions;
		this.example = true;
		this.replaced = null;
	}

	clearExample() {
		this.role = '';
		this.instructions = '';
		this.example = false;
		this.replaced = null;
	}

	/** Called when the person types in the role or instructions. */
	edited() {
		this.example = false;
		this.replaced = null;
	}

	useInterviewDraft(draft: InterviewDraft) {
		this.setText(useDraft(this, draft));
	}

	putBack() {
		this.setText(putBack(this));
	}

	private setText(text: { role: string; instructions: string; example: boolean; replaced: Replaced | null }) {
		this.role = text.role;
		this.instructions = text.instructions;
		this.example = text.example;
		this.replaced = text.replaced;
	}

	/** Turns the editor into a new-bot editor with the same role, instructions, backend and model. */
	duplicate() {
		const model = this.model;
		this.mode = 'new';
		this.bot = null;
		this.saved = null;
		this.name = unusedName(app.bots.map((b) => b.name));
		this.fresh = freshLook(app.bots.map((b) => b.look), this.name);
		this.look = '';
		this.lookPicked = false;
		this.example = false;
		this.fillModels(model);
	}

	/** Creates or saves the bot. Throws a `CommandError`. */
	async save() {
		const model = this.sentModel;
		const identity = { role: this.role, instructions: this.instructions, look: this.face };
		const codex = this.hasPlace ? { ...this.codexSettings } : null;
		const agent = this.isAgent ? { folder: this.folder, options: { ...this.agentSettings.options } } : null;
		// A new group is made first, so a name that is refused stops the save before anything changes.
		if (this.group === NEW_GROUP) {
			this.group = (await newGroup(this.groupName)).id;
			this.groupName = '';
		}
		const group = this.group || null;
		let saved: BotView | null = null;
		if (this.mode === 'new') {
			saved = await newBot(this.backendId, this.handle, this.name, model, identity, codex, agent, group);
		} else if (this.bot) {
			saved = await editBot(this.bot, this.backendId, this.handle, this.name, model, identity, codex, agent);
			if (this.group !== this.savedGroup) await setBotGroup(this.bot, group);
		}
		this.savedGroup = this.group;
		if (saved && this.isChat && saved.effort !== this.effort) await chooseEffort(saved.id, this.effort);
		if (this.isChat) this.savedEffort = this.effort;
		this.savedHandle = this.handle;
		this.savedBackend = this.backendId;
		this.savedModel = this.model;
		if (codex) this.savedCodex = codex;
		if (agent) this.savedAgent = agent;
	}
}
