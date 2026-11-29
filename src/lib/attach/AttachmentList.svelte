<script lang="ts">
	import type { Attachment } from '$lib/core/index';
	import AttachmentImage from './AttachmentImage.svelte';
	import { formatSize, shortName, thumbSize } from './intake';

	interface Props {
		attachments: readonly Attachment[];
		onopen?: (attachment: Attachment) => void;
	}

	let { attachments, onopen }: Props = $props();

	const images = $derived(attachments.filter((a) => a.kind === 'image'));
	const files = $derived(attachments.filter((a) => a.kind !== 'image'));
</script>

{#if images.length > 0}
	<div class="images">
		{#each images as attachment (attachment.id)}
			{@const size = thumbSize(attachment)}
			<button
				type="button"
				class="image"
				title={attachment.name}
				aria-label="Open {attachment.name}, image"
				style:width="{size.width}px"
				onclick={() => onopen?.(attachment)}
			>
				<AttachmentImage {attachment} width={size.width} height={size.height} lazy />
			</button>
		{/each}
	</div>
{/if}
{#if files.length > 0}
	<div class="files">
		{#each files as attachment (attachment.id)}
			<button
				type="button"
				class="file"
				title={attachment.name}
				aria-label="Open {attachment.name}, {formatSize(attachment.size)}"
				onclick={() => onopen?.(attachment)}
			>
				<span class="name">{shortName(attachment.name, 36)}</span>
				<span class="size">{formatSize(attachment.size)}</span>
			</button>
		{/each}
	</div>
{/if}

<style>
	.images,
	.files {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin-top: 6px;
	}

	.image {
		display: block;
		max-width: 100%;
		padding: 0;
		border-radius: var(--radius-m);
		cursor: zoom-in;
	}

	.file {
		display: flex;
		align-items: center;
		gap: 6px;
		max-width: 100%;
		min-height: var(--row-s);
		padding: 0 10px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
		font-size: var(--text-s);
		transition: border-color 120ms var(--ease);
	}

	.file:hover {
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
</style>
