<script lang="ts">
	import { app } from '$lib/app.svelte';
	import type { BotDraft } from '$lib/editor.svelte';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();
	const editing = $derived(draft.mode === 'edit');
	/** The backend and model stay as they are while the bot works, unless already changed here. */
	const fixed = $derived(draft.unmovable !== null && !draft.moving && draft.handle === draft.savedHandle);
	const moved = $derived(editing && (draft.moving || draft.handle !== draft.savedHandle));
	const where = $derived(draft.handle || draft.backend?.label || 'the new backend');
</script>

<section class="runs" class:single={!draft.needsModel} aria-label="Runs on">
	<label class="field">
		<span>Backend</span>
		<select
			bind:value={draft.backendId}
			disabled={fixed}
			aria-describedby={fixed ? `${id}-why` : undefined}
			onchange={() => draft.backendChanged()}
		>
			{#each app.backends as b (b.id)}
				<option value={b.id}>{b.label}</option>
			{/each}
		</select>
	</label>
	{#if draft.agents.length > 1}
		<label class="field wide">
			<span>Hermes bot</span>
			<select bind:value={draft.handle} disabled={fixed}>
				{#each draft.agents as agent (agent.handle)}
					<option value={agent.handle}>{agent.handle ? agent.name : `${agent.name}, the default`}</option>
				{/each}
			</select>
		</label>
	{/if}
	{#if draft.needsModel}
		<label class="field">
			<span>Model</span>
			<select
				bind:value={draft.model}
				disabled={fixed || draft.loadingModels || draft.models.length === 0}
				onchange={() => draft.modelChanged()}
			>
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
	{#if fixed}
		<p class="note wide" id="{id}-why">{draft.unmovable}</p>
	{:else if moved}
		<p class="note wide">
			{draft.name.trim() || 'The bot'} carries on in the same conversation, and its next message brings {where} up to date
			with what was said so far.
		</p>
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
</style>
