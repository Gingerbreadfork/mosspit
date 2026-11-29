<script lang="ts">
	import { tick } from 'svelte';
	import type { Reading } from '$lib/app.svelte';
	import type { Attachment } from '$lib/core/index';
	import AttachmentImage from './AttachmentImage.svelte';
	import { formatSize, shortName } from './intake';

	interface Props {
		attachments: readonly Attachment[];
		/** Files still being read, shown as chips until they arrive. */
		reading: readonly Reading[];
		onremove: (attachment: Attachment) => void;
		onopen: (attachment: Attachment) => void;
		/** Called when the last attachment goes while the tray had focus. */
		onempty: () => void;
	}

	let { attachments, reading, onremove, onopen, onempty }: Props = $props();

	let list = $state<HTMLElement>();

	/** Removes one and keeps the cursor in the tray: on the next one, else the one before. */
	async function remove(attachment: Attachment, index: number) {
		onremove(attachment);
		await tick();
		const buttons = list?.querySelectorAll<HTMLButtonElement>('button.open') ?? [];
		const next = buttons[Math.min(index, buttons.length - 1)];
		if (next) next.focus();
		else onempty();
	}

	function onkeydown(event: KeyboardEvent, attachment: Attachment, index: number) {
		if (event.key !== 'Delete' && event.key !== 'Backspace') return;
		event.preventDefault();
		remove(attachment, index);
	}

	const label = (a: Attachment) =>
		a.kind === 'image' ? `${a.name}, image, ${formatSize(a.size)}` : `${a.name}, ${formatSize(a.size)}`;
</script>

{#if attachments.length > 0 || reading.length > 0}
	<ul class="tray" aria-label="Attachments" bind:this={list}>
		{#each attachments as attachment, index (attachment.id)}
			<li class="item" class:image={attachment.kind === 'image'}>
				<button
					type="button"
					class="open"
					title={attachment.name}
					aria-label={label(attachment)}
					onclick={() => onopen(attachment)}
					onkeydown={(e) => onkeydown(e, attachment, index)}
				>
					{#if attachment.kind === 'image'}
						<AttachmentImage {attachment} width={48} height={48} />
					{:else}
						<span class="name">{shortName(attachment.name)}</span>
						<span class="size">{formatSize(attachment.size)}</span>
					{/if}
				</button>
				<button
					type="button"
					class="remove"
					aria-label="Remove {attachment.name}"
					onclick={() => remove(attachment, index)}>×</button
				>
			</li>
		{/each}
		{#each reading as file (file.key)}
			<li class="item">
				<span class="open reading" title={file.name}>
					<span class="name">{shortName(file.name)}</span>
					<span class="size">Reading…</span>
				</span>
			</li>
		{/each}
	</ul>
{/if}

<style>
	.tray {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		margin: 0 0 8px;
		padding: 0;
		list-style: none;
	}

	.item {
		position: relative;
		max-width: 100%;
	}

	.open {
		display: flex;
		align-items: center;
		gap: 6px;
		max-width: 100%;
		height: var(--row-s);
		padding: 0 10px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
		background: var(--surface);
		font-size: var(--text-s);
		transition: border-color 120ms var(--ease);
	}

	.image .open {
		width: 48px;
		height: 48px;
		padding: 0;
		overflow: hidden;
	}

	.open:hover {
		border-color: var(--control);
	}

	.name {
		min-width: 0;
		overflow: hidden;
		white-space: nowrap;
		color: var(--ink);
	}

	.size {
		flex: none;
		color: var(--faint);
	}

	.reading {
		cursor: default;
		border-style: dashed;
	}

	.reading .name {
		color: var(--quiet);
	}

	/* Over the corner, so showing it moves nothing. */
	.remove {
		position: absolute;
		top: -7px;
		right: -7px;
		display: flex;
		align-items: center;
		justify-content: center;
		width: 18px;
		height: 18px;
		border: 1px solid var(--control);
		border-radius: var(--radius-s);
		background: var(--panel);
		color: var(--ink);
		font-size: 13px;
		line-height: 1;
		opacity: 0;
		transition: opacity 120ms var(--ease);
	}

	.item:hover .remove,
	.item:focus-within .remove {
		opacity: 1;
	}

	.remove:hover {
		background: var(--hover);
	}
</style>
