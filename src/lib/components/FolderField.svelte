<script lang="ts">
	import { chooseFolder } from '$lib/app.svelte';
	import { folderLabel } from '$lib/codex';
	import type { CommandError } from '$lib/core/index';

	/** The folder a bot works in, empty for its own empty folder. */
	let { folder = $bindable() }: { folder: string } = $props();

	const id = $props.id();
	let choosing = $state(false);
	let error = $state('');

	async function choose() {
		choosing = true;
		error = '';
		try {
			const chosen = await chooseFolder();
			if (chosen !== null) folder = chosen;
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			choosing = false;
		}
	}
</script>

<div class="field">
	<span id="{id}-folder-label">Folder</span>
	<div class="folder" role="group" aria-labelledby="{id}-folder-label">
		<span class="where" class:mono={folder !== ''} title={folderLabel(folder)}>{folderLabel(folder)}</span>
		<button type="button" class="quiet-btn" disabled={choosing} onclick={choose}>Choose a folder</button>
		{#if folder !== ''}
			<button type="button" class="quiet-btn" onclick={() => (folder = '')}>Use its own</button>
		{/if}
	</div>
	{#if error}
		<p class="note" role="alert">{error}</p>
	{/if}
</div>

<style>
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
