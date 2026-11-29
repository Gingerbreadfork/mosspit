<script lang="ts">
	import { untrack } from 'svelte';
	import { setBackendNote } from '$lib/app.svelte';
	import type { BackendView, CommandError } from '$lib/core/index';
	import { noteDraft } from '$lib/note';
	import Dialog from './Dialog.svelte';

	let { backend, onclose }: { backend: BackendView; onclose: () => void } = $props();

	const id = $props.id();
	// The editor starts from what is saved and keeps its own copy until Save.
	let on = $state(untrack(() => backend.note_on));
	let text = $state(untrack(() => backend.note));
	let saving = $state(false);
	let error = $state('');

	const check = $derived(noteDraft(backend, on, text));

	async function save(event: SubmitEvent) {
		event.preventDefault();
		if (!check.saveable || saving) return;
		saving = true;
		error = '';
		try {
			await setBackendNote(backend.id, on, text);
			onclose();
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			saving = false;
		}
	}
</script>

<Dialog title="What bots on {backend.label} are told" wide {onclose}>
	<form onsubmit={save}>
		<div class="option">
			<label class="check">
				<input
					type="checkbox"
					bind:checked={on}
					aria-describedby={backend.kind === 'hermes' ? `${id}-switch-hint` : undefined}
				/>
				<span>Tell bots on {backend.label} they are running in Mosspit</span>
			</label>
			{#if backend.kind === 'hermes'}
				<p class="note" id="{id}-switch-hint">Without it, Hermes tells its agent to write plain text with no Markdown.</p>
			{/if}
		</div>

		<label class="field" class:off={!on}>
			<span>Note</span>
			<textarea bind:value={text} disabled={!on} rows="12" spellcheck="false" aria-describedby="{id}-hint"></textarea>
		</label>
		<p class="note" id="{id}-hint">
			Sent with every message, after a bot's name and role and before your instructions for it. {'{date}'} becomes
			today's date. On a schedule's run Mosspit adds a line naming the schedule.
		</p>

		{#if error}
			<p class="failed" role="alert">{error}</p>
		{/if}

		<div class="actions">
			<button
				type="button"
				class="btn reset"
				disabled={!check.resettable}
				onclick={() => (text = backend.note_default)}>Reset to default</button
			>
			{#if check.reason}
				<span class="reason" role="status">{check.reason}</span>
			{/if}
			<button type="button" class="btn" onclick={onclose}>Cancel <kbd>Esc</kbd></button>
			<button type="submit" class="btn primary" disabled={!check.saveable || saving}>Save</button>
		</div>
	</form>
</Dialog>

<style>
	.option {
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.check {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		width: fit-content;
	}

	/* The dialog styles text inputs; a checkbox keeps its own size. */
	.check input {
		width: 16px;
		height: 16px;
		min-height: 0;
		margin: 0;
		padding: 0;
		accent-color: var(--quiet);
	}

	.option .note {
		padding-left: 24px;
	}

	textarea {
		height: calc(12 * 1.5em + 14px);
		padding: 6px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
		line-height: 1.5;
		resize: vertical;
	}

	textarea:focus-visible {
		outline-offset: 0;
	}

	.off textarea {
		color: var(--faint);
		opacity: 0.6;
	}

	.reset {
		margin-right: auto;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.reason {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.failed {
		color: var(--stuck);
	}
</style>
