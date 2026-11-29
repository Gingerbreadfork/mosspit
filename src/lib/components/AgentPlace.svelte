<script lang="ts">
	import { defaultLabel, placeHint } from '$lib/agents';
	import type { BotDraft } from '$lib/editor.svelte';
	import CodeText from './CodeText.svelte';
	import FolderField from './FolderField.svelte';

	let { draft }: { draft: BotDraft } = $props();
</script>

<section class="place" aria-label="Where it works">
	{#if draft.loadingOptions && draft.agentOptions.length === 0}
		<p class="note">Reading what {draft.agentName} offers…</p>
	{:else if draft.optionsError}
		<p class="note" role="alert"><CodeText text={draft.optionsError} /></p>
	{/if}
	{#if draft.agentOptions.length > 0}
		<div class="options">
			{#each draft.agentOptions as option (option.id)}
				{@const value = draft.chosen[option.id] ?? ''}
				<label class="field">
					<span>{option.name}</span>
					<select
						{value}
						onchange={(event) => (draft.chosen = { ...draft.chosen, [option.id]: event.currentTarget.value })}
					>
						<option value="">{defaultLabel(draft.agentName)}</option>
						{#if value !== '' && !option.choices.some((choice) => choice.value === value)}
							<option {value}>{value}</option>
						{/if}
						{#each option.choices as choice (choice.value)}
							<option value={choice.value}>{choice.name}</option>
						{/each}
					</select>
				</label>
			{/each}
		</div>
	{/if}

	<FolderField bind:folder={draft.folder} />

	<p class="note">{placeHint(draft.agentName)}</p>
</section>

<style>
	.place {
		display: flex;
		flex-direction: column;
		gap: 12px;
	}

	.options {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
		gap: 6px 12px;
	}

	.field {
		min-width: 0;
	}

	.field > span {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	select {
		width: 100%;
		min-width: 0;
	}
</style>
