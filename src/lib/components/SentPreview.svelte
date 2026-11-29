<script lang="ts">
	import { composeIdentity } from '$lib/app.svelte';
	import { untrack } from 'svelte';
	import type { CommandError } from '$lib/core/index';
	import type { BotDraft } from '$lib/editor.svelte';
	import { nameOr, sentNote } from '$lib/identity';

	let { draft, open = $bindable(false) }: { draft: BotDraft; open?: boolean } = $props();

	const DELAY = 250;

	let sent = $state<string | null>(null);
	const told = $derived(draft.backend !== undefined && draft.backend.note_on && draft.backend.note.trim() !== '');
	let loaded = $state(false);
	let error = $state('');

	// Asks the core again once the draft has been still for a moment, while the text is shown.
	// The backend's note is read here so a change to it asks again.
	$effect(() => {
		if (!open) return;
		const { name, role, instructions, backendId } = draft;
		void [draft.backend?.note_on, draft.backend?.note];
		let current = true;
		const timer = setTimeout(
			async () => {
				try {
					const text = await composeIdentity(name.trim(), role, instructions, backendId || null);
					if (!current) return;
					sent = text;
					error = '';
				} catch (e) {
					if (current) error = (e as CommandError).message;
				} finally {
					if (current) loaded = true;
				}
			},
			untrack(() => (loaded ? DELAY : 0))
		);
		return () => {
			current = false;
			clearTimeout(timer);
		};
	});
</script>

<details class="sent" bind:open>
	<summary>What {nameOr(draft.name)} is sent</summary>
	{#if error}
		<p class="note" role="alert">{error}</p>
	{:else if loaded}
		{#if sent !== null}
			<pre class="text">{sent}</pre>
		{/if}
		<p class="note">{sentNote(draft.backend?.kind, draft.name, sent, told)}</p>
	{/if}
</details>

<style>
	summary {
		width: fit-content;
		min-height: var(--target);
		line-height: var(--target);
		color: var(--quiet);
		cursor: pointer;
	}

	.text {
		margin: 4px 0 6px;
		padding: 8px 10px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
		background: var(--surface);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
</style>
