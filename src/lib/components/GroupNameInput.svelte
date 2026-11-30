<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import type { CommandError } from '$lib/core/index';
	import { GROUP_NAME_LENGTH } from '$lib/groups';

	interface Props {
		/** The name the field starts with, selected so typing replaces it. */
		start?: string;
		label: string;
		/** Whether leaving the field saves what was typed. Enter always does. */
		blurSaves?: boolean;
		/** Saves the name. A rejection's `CommandError` is shown under the field. */
		oncommit: (name: string) => Promise<void>;
		/** Called by Escape, and by leaving the field with nothing new in it. */
		oncancel: () => void;
	}

	let { start = '', label, blurSaves = true, oncommit, oncancel }: Props = $props();

	let value = $state(untrack(() => start));
	let input = $state<HTMLInputElement>();
	let busy = $state(false);
	let error = $state('');
	/** The name last refused, so leaving the field with it still there gives up. */
	let refused = '';

	onMount(() => {
		input?.focus();
		input?.select();
	});

	async function commit() {
		if (busy) return;
		const name = value.trim();
		if (!name || name === start) return oncancel();
		busy = true;
		error = '';
		try {
			await oncommit(name);
		} catch (e) {
			error = (e as CommandError).message;
			refused = name;
			busy = false;
			input?.focus();
		}
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.isComposing) {
			event.preventDefault();
			commit();
		} else if (event.key === 'Escape') {
			event.preventDefault();
			event.stopPropagation();
			oncancel();
		}
	}

	function onblur() {
		if (busy) return;
		if (!blurSaves || value.trim() === refused) oncancel();
		else commit();
	}
</script>

<div class="name">
	<input
		bind:this={input}
		bind:value
		aria-label={label}
		aria-invalid={error ? 'true' : undefined}
		placeholder="Group name"
		maxlength={GROUP_NAME_LENGTH}
		autocomplete="off"
		spellcheck="false"
		disabled={busy}
		{onkeydown}
		{onblur}
		oninput={() => (error = '')}
	/>
	{#if error}
		<p role="alert">{error}</p>
	{/if}
</div>

<style>
	.name {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	input {
		width: 100%;
		min-height: var(--target);
		padding: 0 7px;
		border: 1px solid var(--live);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
		font-size: var(--text-s);
		outline: none;
	}

	input::placeholder {
		color: var(--faint);
	}

	p {
		color: var(--stuck);
		font-size: var(--text-s);
	}
</style>
