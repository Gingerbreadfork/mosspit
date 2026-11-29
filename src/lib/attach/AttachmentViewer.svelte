<script lang="ts">
	import Dialog from '$lib/components/Dialog.svelte';
	import type { Attachment } from '$lib/core/index';
	import { copyText } from '$lib/last-turn';
	import AttachmentImage from './AttachmentImage.svelte';
	import { details } from './intake';
	import { readText } from './urls';

	interface Props {
		attachment: Attachment;
		onclose: () => void;
	}

	let { attachment, onclose }: Props = $props();

	let text = $state<string | null>(null);
	let failed = $state(false);
	let copied = $state<'copied' | 'failed' | null>(null);
	let copyTimer: ReturnType<typeof setTimeout> | undefined;

	// The opener gets the cursor back when the viewer closes.
	const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
	$effect(() => () => {
		clearTimeout(copyTimer);
		opener?.focus();
	});

	$effect(() => {
		if (attachment.kind !== 'text') return;
		let gone = false;
		readText(attachment).then(
			(read) => {
				if (!gone) text = read;
			},
			() => {
				if (!gone) failed = true;
			}
		);
		return () => {
			gone = true;
		};
	});

	async function copy() {
		if (text === null) return;
		copied = (await copyText(text)) ? 'copied' : 'failed';
		clearTimeout(copyTimer);
		copyTimer = setTimeout(() => (copied = null), 1500);
	}
</script>

<Dialog title={attachment.name} large onrequestclose={onclose} {onclose}>
	<div class="body" class:picture={attachment.kind === 'image'}>
		{#if attachment.kind === 'image'}
			<AttachmentImage
				{attachment}
				width={attachment.width ?? 400}
				height={attachment.height ?? 400}
				fit="contain"
			/>
		{:else if text !== null}
			<pre class="text">{text}</pre>
		{:else if failed}
			<p class="quiet">This file couldn't be read.</p>
		{:else}
			<p class="quiet">Reading…</p>
		{/if}
	</div>
	<div class="foot">
		<span class="facts">{details(attachment)}</span>
		{#if attachment.kind === 'text'}
			<button type="button" class="btn" disabled={text === null} onclick={copy} aria-live="polite">
				{copied === 'copied' ? 'Copied' : copied === 'failed' ? 'Copy failed' : 'Copy'}
			</button>
		{/if}
		<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
	</div>
</Dialog>

<style>
	.body {
		flex: 1;
		min-height: 0;
		overflow: auto;
	}

	.body.picture {
		display: flex;
		align-items: center;
		justify-content: center;
		padding: 16px;
		overflow: hidden;
	}

	.text {
		margin: 0;
		padding: 12px 18px;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		line-height: var(--line);
	}

	.quiet {
		padding: 12px 18px;
		color: var(--faint);
	}

	.foot {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 10px 18px;
		border-top: 1px solid var(--rule);
	}

	.facts {
		margin-right: auto;
		color: var(--quiet);
		font-size: var(--text-s);
	}
</style>
