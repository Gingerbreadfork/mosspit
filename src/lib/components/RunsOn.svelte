<script lang="ts">
	import { app } from '$lib/app.svelte';
	import type { BotDraft } from '$lib/editor.svelte';

	let { draft }: { draft: BotDraft } = $props();

	const editing = $derived(draft.mode === 'edit');
</script>

<section class="runs" class:single={!draft.needsModel} aria-label="Runs on">
	{#if editing}
		<div class="field">
			<span>Backend</span>
			<p class="fixed">{draft.backendLabel}</p>
		</div>
	{:else}
		<label class="field">
			<span>Backend</span>
			<select bind:value={draft.backendId} onchange={() => draft.fillModels()}>
				{#each app.backends as b (b.id)}
					<option value={b.id}>{b.label}</option>
				{/each}
			</select>
		</label>
	{/if}
	{#if draft.agents.length > 1}
		<label class="field wide">
			<span>Hermes bot</span>
			<select bind:value={draft.handle}>
				{#each draft.agents as agent (agent.handle)}
					<option value={agent.handle}>{agent.handle ? agent.name : `${agent.name}, the default`}</option>
				{/each}
			</select>
		</label>
		{#if editing && draft.handle !== draft.savedHandle}
			<p class="note wide">
				Hermes keeps each of its bots' conversations apart, so {draft.name.trim() || 'the bot'} starts a new conversation.
			</p>
		{/if}
	{/if}
	{#if draft.needsModel}
		<label class="field">
			<span>Model</span>
			<select bind:value={draft.model} disabled={draft.loadingModels || draft.models.length === 0} onchange={() => draft.modelChanged()}>
				{#if draft.loadingModels && (!editing || draft.models.length === 0)}
					<option value="">Loading models…</option>
				{:else}
					{#if editing && !draft.model}
						<option value="" disabled>Choose a model</option>
					{/if}
					{#each draft.models as m (m)}
						<option value={m}>{draft.modelName(m)}</option>
					{/each}
				{/if}
			</select>
		</label>
		{#if draft.modelError}
			<p class="note wide" role="alert">{draft.modelError}</p>
		{/if}
	{:else if draft.backend?.kind === 'hermes'}
		<p class="note wide">Hermes chooses its own model.</p>
	{/if}
</section>

<style>
	/* Backend and model side by side, so neither falls below the fold. Model names are the longer ones. */
	.runs {
		display: grid;
		grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
		gap: 6px 12px;
	}

	.runs.single {
		grid-template-columns: minmax(0, 1fr);
	}

	.wide {
		grid-column: 1 / -1;
	}

	.fixed {
		display: flex;
		align-items: center;
		min-height: var(--target);
	}
</style>
