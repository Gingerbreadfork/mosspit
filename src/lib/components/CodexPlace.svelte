<script lang="ts">
	import { chooseFolder } from '$lib/app.svelte';
	import { ACCESS_CHOICES, ACCESS_HINT, effortLabel, efforts, folderLabel } from '$lib/codex';
	import type { CommandError } from '$lib/core/index';
	import type { BotDraft } from '$lib/editor.svelte';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();
	let choosing = $state(false);
	let error = $state('');

	const choices = $derived(efforts(draft.codexModel));

	async function choose() {
		choosing = true;
		error = '';
		try {
			const folder = await chooseFolder();
			if (folder !== null) draft.folder = folder;
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			choosing = false;
		}
	}
</script>

<section class="place" aria-label="Where it works">
	{#if choices.length > 0}
		<label class="field">
			<span>Thinking effort</span>
			<select bind:value={draft.effort}>
				{#each choices as effort (effort)}
					<option value={effort}>
						{effortLabel(effort)}{effort === draft.codexModel?.default_effort ? ', the default' : ''}
					</option>
				{/each}
			</select>
		</label>
	{/if}

	<div class="field">
		<span id="{id}-folder-label">Folder</span>
		<div class="folder" role="group" aria-labelledby="{id}-folder-label">
			<span class="where" class:mono={draft.folder !== ''} title={folderLabel(draft.folder)}>{folderLabel(draft.folder)}</span>
			<button type="button" class="quiet-btn" disabled={choosing} onclick={choose}>Choose a folder</button>
			{#if draft.folder !== ''}
				<button type="button" class="quiet-btn" onclick={() => (draft.folder = '')}>Use its own</button>
			{/if}
		</div>
		{#if error}
			<p class="note" role="alert">{error}</p>
		{/if}
	</div>

	<fieldset aria-describedby="{id}-access-hint">
		<legend>In its folder it may</legend>
		{#each ACCESS_CHOICES as choice (choice.value)}
			<label class="choice">
				<input type="radio" name="{id}-access" value={choice.value} bind:group={draft.access} />
				{choice.label}
			</label>
		{/each}
		<p class="note" id="{id}-access-hint">{ACCESS_HINT}</p>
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

	.folder {
		display: flex;
		align-items: center;
		gap: 6px;
		min-height: var(--target);
		min-width: 0;
	}

	.where {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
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
		accent-color: var(--moss);
	}

	.quiet-btn {
		flex: none;
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.quiet-btn:hover:not(:disabled) {
		background: var(--hover);
	}

	.quiet-btn:disabled {
		opacity: 0.5;
	}
</style>
