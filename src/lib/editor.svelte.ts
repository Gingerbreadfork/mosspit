// The bot editor's draft: identity, backend and model, and how it compares with what is saved.

import { app, editBot, getIdentity, loadModels, newBot } from './app.svelte';
import type { BotId, BotView, CommandError, InterviewDraft } from './core/index';
import { formatLook, type Colour, type Top } from './critter/look';
import { EXAMPLES, freshLook, identityChanged, newDraftHasWork, unusedName, type SavedIdentity } from './identity';
import { putBack, useDraft, type Replaced } from './interview';

export class BotDraft {
	mode = $state<'new' | 'edit'>('new');
	bot = $state<BotId | null>(null);
	/** What is saved, when editing. */
	saved = $state<SavedIdentity | null>(null);
	backendLabel = $state('');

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

	backendId = $state('');
	/** The Hermes bot it runs on, empty for the server's default agent. */
	handle = $state('');
	savedHandle = $state('');
	model = $state('');
	models = $state<string[]>([]);
	loadingModels = $state(false);
	modelError = $state('');

	/** False while an edited bot's identity is loading. */
	ready = $state(true);
	loadError = $state('');

	backend = $derived(app.backends.find((b) => b.id === this.backendId));
	/** The agents the backend's Hermes section lists, the default first. Empty for a chat backend. */
	agents = $derived(app.hermes.find((s) => s.backend === this.backendId)?.agents ?? []);
	/** Hermes picks its own model, so there is nothing to choose. */
	needsModel = $derived(this.backend !== undefined && this.backend.kind !== 'hermes');
	face = $derived(this.lookPicked ? this.look : formatLook(this.fresh.colour, this.fresh.top, this.name.trim()));
	/** Whether a trial message or an interview call could be sent. */
	sendable = $derived(this.backend !== undefined && (!this.needsModel || this.model !== ''));
	valid = $derived(this.ready && this.name.trim() !== '' && this.backendId !== '' && (!this.needsModel || this.model !== ''));
	changed = $derived(
		this.saved !== null &&
			(this.handle !== this.savedHandle ||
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

	constructor(bot?: BotView) {
		if (!bot) {
			this.name = unusedName(app.bots.map((b) => b.name));
			this.fresh = freshLook(app.bots.map((b) => b.look), this.name);
			// The most recently added backend, which is the only one when there is one.
			this.backendId = app.backends.at(-1)?.id ?? '';
			this.fillModels();
			return;
		}
		this.mode = 'edit';
		this.bot = bot.id;
		this.backendId = bot.backend;
		this.backendLabel = bot.backend_label;
		this.handle = this.savedHandle = bot.handle;
		this.name = bot.name;
		this.look = bot.look;
		this.lookPicked = true;
		this.model = bot.model ?? '';
		this.models = bot.model ? [bot.model] : [];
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

	/** Fills the model list for the backend. A slower earlier answer is dropped. */
	async fillModels(keep = '') {
		const id = this.backendId;
		const editing = this.mode === 'edit';
		this.modelError = '';
		if (!editing) {
			this.models = [];
			this.model = '';
			this.handle = '';
		}
		this.loadingModels = false;
		if (!this.needsModel) return;
		this.loadingModels = true;
		try {
			const list = await loadModels(id);
			if (id !== this.backendId) return;
			// The current or kept model stays even when the backend doesn't offer it.
			const current = editing ? this.model : keep;
			this.models = current && !list.includes(current) ? [current, ...list] : list;
			if (!editing) this.model = keep || (list[0] ?? '');
			if (this.models.length === 0) this.modelError = 'This backend offers no models.';
		} catch (e) {
			if (id !== this.backendId) return;
			const message = (e as CommandError).message;
			this.modelError = editing ? `The models couldn't be loaded: ${message} You can still rename the bot.` : message;
		} finally {
			if (id === this.backendId) this.loadingModels = false;
		}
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
		const model = this.needsModel ? this.model : null;
		const identity = { role: this.role, instructions: this.instructions, look: this.face };
		if (this.mode === 'new') await newBot(this.backendId, this.handle, this.name, model, identity);
		else if (this.bot) await editBot(this.bot, this.handle, this.name, model, identity);
		this.savedHandle = this.handle;
	}
}
