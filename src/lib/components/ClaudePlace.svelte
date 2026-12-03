<script lang="ts">
	import { DEFAULT_EFFORT, PLACE_HINT } from '$lib/claude';
	import { ACCESS_CHOICES, effortLabel, efforts } from '$lib/codex';
	import type { BotDraft } from '$lib/editor.svelte';
	import FolderField from './FolderField.svelte';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();

	const choices = $derived(efforts(draft.codexModel));
</script>

<section class="place" aria-label="Where it works">
	{#if choices.length > 0}
		<label class="field">
			<span>Thinking effort</span>
			<select bind:value={draft.effort}>
				<option value="">{DEFAULT_EFFORT}</option>
				{#each choices as effort (effort)}
					<option value={effort}>{effortLabel(effort)}</option>
				{/each}
			</select>
		</label>
	{/if}

	<FolderField bind:folder={draft.folder} />

	<fieldset aria-describedby="{id}-access-hint">
		<legend>In its folder it may</legend>
		{#each ACCESS_CHOICES as choice (choice.value)}
			<label class="choice">
				<input type="radio" name="{id}-access" value={choice.value} bind:group={draft.access} />
				{choice.label}
			</label>
		{/each}
		<p class="note" id="{id}-access-hint">{PLACE_HINT}</p>
	</fieldset>
</section>

<style>
	.place {
		display: flex;
		flex-direction: column;
		gap: 12px;
	}

	.field > span {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	fieldset {
		display: flex;
		flex-direction: column;
		gap: 4px;
		border: 0;
		padding: 0;
		margin: 0;
	}

	legend {
		padding: 0;
		margin-bottom: 4px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.choice {
		display: flex;
		align-items: flex-start;
		gap: 8px;
	}

	.choice input {
		min-height: 0;
		margin: 3px 0 0;
		accent-color: var(--quiet);
	}
</style>
