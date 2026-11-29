<script lang="ts">
	import { tick } from 'svelte';
	import { app, loadAgentOptions, loadClaudeModels, loadCodexModels, loadModels, moveBot } from '$lib/app.svelte';
	import { defaultLabel } from '$lib/agents';
	import { asModels } from '$lib/claude';
	import { isUnencrypted } from '$lib/core/address';
	import type { AgentOption, BotView, CommandError } from '$lib/core/index';
	import { chipLabel, startingModel, withModel, withOwn, type ModelChoice } from '$lib/model-menu';
	import { askNames, learnNames, modelName } from '$lib/model-names.svelte';

	interface Props {
		bot: BotView;
		/** Opens the bot's editor, for everything the menu leaves out. Without it the chip only says where the bot runs. */
		onedit?: () => void;
	}

	let { bot, onedit }: Props = $props();

	const id = $props.id();
	let open = $state(false);
	let backendId = $state('');
	let model = $state('');
	let choices = $state<ModelChoice[]>([]);
	/** An agent's model option, which holds its models. */
	let option = $state<AgentOption | null>(null);
	let loading = $state(false);
	let saving = $state(false);
	let error = $state('');
	let wrap = $state<HTMLElement>();
	let chip = $state<HTMLButtonElement>();
	let first = $state<HTMLSelectElement>();
	let more = $state<HTMLButtonElement>();

	const backend = $derived(app.backends.find((b) => b.id === backendId));
	const home = $derived(app.backends.find((b) => b.id === bot.backend));
	const label = $derived(chipLabel(bot, home?.kind, modelName(home, bot.model)));
	const plain = $derived(home !== undefined && isUnencrypted(home.base_url));
	const plainChoice = $derived(backend !== undefined && isUnencrypted(backend.base_url));

	$effect(() => askNames(home));
	const kind = $derived(backend?.kind);
	const fixed = $derived(bot.unmovable !== null);
	const changed = $derived(backendId !== bot.backend || (model || null) !== (bot.model ?? null));
	const ready = $derived(!fixed && !saving && !loading && changed && (kind !== 'open_ai' || model !== ''));

	async function toggle() {
		if (open) return close(true);
		backendId = bot.backend;
		model = bot.model ?? '';
		error = '';
		open = true;
		fill();
		await tick();
		(fixed ? more : first)?.focus();
	}

	function close(refocus: boolean) {
		open = false;
		if (refocus) chip?.focus();
	}

	/** Reads the models of the chosen backend. A slower earlier answer is dropped. */
	async function fill() {
		const wanted = backendId;
		const k = kind;
		choices = [];
		option = null;
		error = '';
		if (k === 'hermes') {
			model = '';
			return;
		}
		loading = true;
		try {
			let list: ModelChoice[];
			let found: AgentOption | null = null;
			if (k === 'codex') list = (await loadCodexModels(wanted)).map((m) => ({ value: m.id, name: m.name }));
			else if (k === 'claude_code') list = asModels(await loadClaudeModels(wanted)).map((m) => ({ value: m.id, name: m.name }));
			else if (k === 'acp') {
				found = (await loadAgentOptions(wanted)).find((o) => o.category === 'model') ?? null;
				list = found?.choices.map((c) => ({ value: c.value, name: c.name })) ?? [];
			} else list = (await loadModels(wanted)).map((m) => ({ value: m, name: m }));
			if (wanted !== backendId) return;
			option = found;
			learnNames(wanted, list);
			model = startingModel(k, list, bot, wanted);
			choices = withOwn(list, model);
		} catch (e) {
			if (wanted === backendId) error = (e as CommandError).message;
		} finally {
			if (wanted === backendId) loading = false;
		}
	}

	async function change() {
		if (!ready) return;
		saving = true;
		error = '';
		try {
			const own = backendId === bot.backend ? (bot.agent?.options ?? {}) : {};
			const options = kind === 'acp' && option ? withModel(option, model, own) : null;
			await moveBot(bot.id, backendId, model || null, options);
			close(true);
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			saving = false;
		}
	}

	function edit() {
		close(false);
		onedit?.();
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key !== 'Escape' || !open) return;
		event.preventDefault();
		event.stopPropagation();
		close(true);
	}

	function onpointerdown(event: PointerEvent) {
		if (open && wrap && event.target instanceof Node && !wrap.contains(event.target)) close(false);
	}
</script>

<svelte:window {onpointerdown} />

<!-- Esc closes the menu from the chip or from anything in it. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="wrap" bind:this={wrap} {onkeydown}>
	{#if onedit}
		<button
			type="button"
			class="chip"
			bind:this={chip}
			aria-expanded={open}
			aria-controls="{id}-menu"
			title="Change the backend or model"
			aria-label="Runs on {label}{plain ? ', not encrypted' : ''}. Change the backend or model"
			onclick={toggle}
		>
			{label}
		</button>
	{:else}
		<span class="chip still">{label}</span>
	{/if}
	{#if plain}
		<span class="plain">not encrypted</span>
	{/if}
	{#if open}
		<div class="menu" id="{id}-menu" role="dialog" aria-label="Backend and model">
			<label class="field">
				<span>Backend</span>
				<select bind:this={first} bind:value={backendId} disabled={fixed || saving} onchange={fill}>
					{#each app.backends as b (b.id)}
						<option value={b.id}>{b.label}</option>
					{/each}
				</select>
			</label>
			{#if plainChoice}
				<p class="note">This backend is not encrypted. Anyone on that network can read what is sent.</p>
			{/if}
			{#if kind === 'hermes'}
				<p class="note">Hermes chooses its own model.</p>
			{:else}
				<label class="field">
					<span>Model</span>
					<select bind:value={model} disabled={fixed || saving || loading}>
						{#if loading}
							<option value={model}>Loading models…</option>
						{:else}
							{#if kind === 'acp'}
								<option value="">{defaultLabel(backend?.acp?.name || 'The agent')}</option>
							{:else if kind !== 'open_ai'}
								{#if choices.length === 0}
									<option value="">The default model</option>
								{/if}
							{:else if !model}
								<option value="" disabled>Choose a model</option>
							{/if}
							{#each choices as choice (choice.value)}
								<option value={choice.value}>{choice.name}</option>
							{/each}
						{/if}
					</select>
				</label>
			{/if}
			{#if fixed}
				<p class="note">{bot.unmovable}</p>
			{:else if error}
				<p class="note error" role="alert">{error}</p>
			{/if}
			<div class="actions">
				<button type="button" class="tool" bind:this={more} onclick={edit}>More in Edit</button>
				<button type="button" class="action" disabled={!ready} onclick={change}>{saving ? 'Changing…' : 'Change'}</button>
			</div>
		</div>
	{/if}
</div>

<style>
	.wrap {
		position: relative;
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}

	.chip {
		border: 1px solid var(--rule);
		border-radius: var(--radius-s);
		padding: 0 7px;
		color: inherit;
		font-size: inherit;
		white-space: nowrap;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.chip.still {
		border-color: transparent;
		padding-inline: 0;
	}

	.plain {
		flex: none;
		color: var(--waiting);
		white-space: nowrap;
	}

	button.chip:hover,
	.chip[aria-expanded='true'] {
		border-color: var(--control);
		color: var(--ink);
	}

	/* Opens above the chip, over the conversation, so nothing below it moves. */
	.menu {
		position: absolute;
		bottom: calc(100% + 8px);
		left: 0;
		z-index: 5;
		display: flex;
		flex-direction: column;
		gap: 10px;
		width: min(320px, calc(100vw - 32px));
		padding: 12px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--panel);
		color: var(--ink);
		font-size: var(--text);
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.field > span,
	.note {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.note.error {
		color: var(--stuck);
	}

	select {
		min-height: var(--target);
		min-width: 0;
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 6px;
	}

	.tool,
	.action {
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 10px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.tool {
		color: var(--quiet);
	}

	.tool:hover:not(:disabled) {
		background: var(--hover);
	}

	.action {
		border-color: var(--moss);
		background: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
	}
</style>
