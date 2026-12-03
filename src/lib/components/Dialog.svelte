<script lang="ts" module>
	// Whether the person last acted with the pointer or with a key.
	let byPointer = false;
	if (typeof window !== 'undefined') {
		window.addEventListener('pointerdown', () => (byPointer = true), true);
		window.addEventListener('keydown', () => (byPointer = false), true);
	}
</script>

<script lang="ts">
	import type { Snippet } from 'svelte';
	import { clickedAway, letsGoOfFocus, outside } from '$lib/dialog';

	interface Props {
		title: string;
		/** Gives room for wider content, such as requests with commands. */
		wide?: boolean;
		/** A large two-pane frame whose content fills it and handles its own scrolling. */
		large?: boolean;
		/** When given, Esc and a click away from the dialog call this instead of closing. */
		onrequestclose?: () => void;
		/** Called when the dialog closes, including by Esc. */
		onclose: () => void;
		children: Snippet;
		/** Kept in view under the content, which scrolls above it. */
		footer?: Snippet;
	}

	let { title, wide = false, large = false, onrequestclose, onclose, children, footer }: Props = $props();

	const id = $props.id();
	let dialog = $state<HTMLDialogElement>();

	let pressedBackdrop = false;

	$effect(() => {
		dialog?.showModal();
	});

	/** Takes focus off the button that opened the dialog, once it has it back, after a close by pointer. */
	function letGo() {
		const pointer = byPointer;
		requestAnimationFrame(() => {
			const focused = document.activeElement;
			if (focused instanceof HTMLElement && letsGoOfFocus(pointer, focused.tagName, focused.isContentEditable)) focused.blur();
		});
	}

	// The dialog can also go by being taken off the page, with no close event.
	$effect(() => letGo);

	function closed() {
		letGo();
		onclose();
	}

	/** True for a pointer event on the backdrop, which the browser reports on the dialog itself. */
	function onBackdrop(event: MouseEvent): boolean {
		if (event.target !== dialog || !dialog) return false;
		return outside(dialog.getBoundingClientRect(), event.clientX, event.clientY);
	}

	function onkeydown(event: KeyboardEvent) {
		if (!onrequestclose || event.key !== 'Escape' || event.defaultPrevented) return;
		event.preventDefault();
		onrequestclose();
	}

	function oncancel(event: Event) {
		if (!onrequestclose) return;
		event.preventDefault();
		onrequestclose();
	}

	function onpointerdown(event: PointerEvent) {
		pressedBackdrop = onBackdrop(event);
	}

	// A click away closes the dialog as Esc does.
	function onclick(event: MouseEvent) {
		if (clickedAway(pressedBackdrop, onBackdrop(event))) {
			if (onrequestclose) onrequestclose();
			else dialog?.close();
		}
		pressedBackdrop = false;
	}
</script>

<dialog
	bind:this={dialog}
	class="panel"
	class:wide
	class:large
	aria-labelledby="{id}-title"
	onclose={closed}
	{oncancel}
	{onkeydown}
	{onpointerdown}
	{onclick}
>
	<h2 id="{id}-title">{title}</h2>
	{#if large}
		{@render children()}
	{:else}
		<div class="body">{@render children()}</div>
	{/if}
	{#if footer}
		<div class="foot">{@render footer()}</div>
	{/if}
</dialog>

<style>
	.panel {
		margin: auto;
		width: min(480px, calc(100vw - 32px));
		max-height: calc(100vh - 32px);
		padding: 0;
		overflow: hidden;
		border: 1px solid var(--rule);
		border-radius: var(--radius-l);
		background: var(--panel);
		color: var(--ink);
	}

	.panel.wide {
		width: min(600px, calc(100vw - 32px));
	}

	/* The title stays put and the content scrolls under it. */
	.panel[open] {
		display: flex;
		flex-direction: column;
	}

	.panel.large {
		width: min(1000px, calc(100vw - 48px));
		height: min(700px, calc(100vh - 48px));
		max-height: none;
	}

	.body {
		min-height: 0;
		overflow-y: auto;
		padding: 0 18px 16px;
	}

	/* The scrolling area is not a control, so it shows no ring when an engine gives it the focus. */
	.body:focus-visible {
		outline: none;
	}

	.foot {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 6px;
		padding: 10px 18px;
		border-top: 1px solid var(--rule);
	}

	.panel.large > h2 {
		margin: 0;
		padding: 12px 18px;
		border-bottom: 1px solid var(--rule);
	}

	.panel::backdrop {
		background: rgb(0 0 0 / 0.55);
	}

	h2 {
		font-size: var(--text-l);
		font-weight: 600;
		padding: 16px 18px 12px;
	}

	/* Shared form parts for the dialogs' own markup. */
	.panel :global(form) {
		display: flex;
		flex-direction: column;
		gap: 10px;
	}

	.panel :global(.field) {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.panel :global(.field > span) {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.panel :global(input),
	.panel :global(select) {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
	}

	.panel :global(input:focus-visible),
	.panel :global(select:focus-visible) {
		outline-offset: 0;
	}

	.panel :global(.note) {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.panel :global(.actions) {
		display: flex;
		justify-content: flex-end;
		align-items: center;
		gap: 6px;
		margin-top: 6px;
	}

	.panel :global(.btn) {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		padding: 0 10px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		transition: background-color 120ms var(--ease);
	}

	.panel :global(.btn:hover:not(:disabled)) {
		background: var(--hover);
	}

	/* The press that deletes or discards, after the question was asked. */
	.panel :global(.btn.danger) {
		color: var(--stuck);
	}

	.panel :global(.btn.primary) {
		background: var(--moss);
		border-color: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
	}

	.panel :global(.btn.primary:hover:not(:disabled)) {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}
</style>
