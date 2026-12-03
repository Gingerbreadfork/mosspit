<script lang="ts">
	import { tick } from 'svelte';
	import type { CommandError } from '$lib/core/index';
	import type { Section } from '$lib/groups';
	import GroupNameInput from './GroupNameInput.svelte';

	interface Props {
		section: Section;
		/** True for a group the person made, which can be renamed, moved and deleted. */
		own: boolean;
		/** True while something is dragged over the list, which keeps the actions out of the way. */
		dragging: boolean;
		ontoggle: () => void;
		/** Starts a new bot in the group. */
		onnew: () => void;
		/** Rejects with a `CommandError`. */
		onrename: (name: string) => Promise<void>;
		/** Rejects with a `CommandError`. */
		ondelete: () => Promise<void>;
		/** Moves the group one place up or down. */
		onshift: (by: -1 | 1) => void;
		/** A press on the heading, which may turn into a drag. */
		ongrab: (event: PointerEvent) => void;
	}

	let { section, own, dragging, ontoggle, onnew, onrename, ondelete, onshift, ongrab }: Props = $props();

	let renaming = $state(false);
	let asking = $state(false);
	let problem = $state('');
	let button = $state<HTMLButtonElement>();
	let keepButton = $state<HTMLButtonElement>();

	const stays = $derived(section.total === 1 ? "Its bot stays, in no group." : `Its ${section.total} bots stay, in no group.`);

	async function rename(name: string) {
		await onrename(name);
		await stopRenaming();
	}

	async function stopRenaming() {
		renaming = false;
		await tick();
		button?.focus();
	}

	async function remove() {
		problem = '';
		try {
			await ondelete();
		} catch (e) {
			problem = (e as CommandError).message;
			asking = false;
		}
	}

	/** An empty group goes at once. One with bots asks first. */
	async function askDelete() {
		problem = '';
		if (section.total === 0) return remove();
		asking = true;
		await tick();
		keepButton?.focus();
	}

	async function keep() {
		asking = false;
		await tick();
		button?.focus();
	}

	function onkeydown(event: KeyboardEvent) {
		if (!own) return;
		if (event.key === 'F2') {
			event.preventDefault();
			renaming = true;
		} else if (event.altKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
			event.preventDefault();
			onshift(event.key === 'ArrowUp' ? -1 : 1);
			tick().then(() => button?.focus());
		}
	}
</script>

<div class="head" class:quiet={dragging} class:renaming>
	{#if renaming}
		<span class="tri" aria-hidden="true">{section.folded ? '▸' : '▾'}</span>
		<GroupNameInput start={section.name} label="Rename {section.name}" oncommit={rename} oncancel={stopRenaming} />
	{:else}
		<button
			bind:this={button}
			type="button"
			class="disclosure"
			aria-expanded={!section.folded}
			onclick={ontoggle}
			onpointerdown={own ? ongrab : undefined}
			{onkeydown}
		>
			<span class="tri" aria-hidden="true">{section.folded ? '▸' : '▾'}</span>
			<span class="label">{section.name}</span>
			{#if own && section.waiting > 0}
				<span class="attn waiting">{section.waiting} waiting</span>
			{/if}
			{#each section.summary as a (a.text)}
				<span class="attn {a.tone}">{a.text}</span>
			{/each}
			<span class="gap"></span>
			{#if section.total > 0}<span class="count">{section.total}</span>{/if}
		</button>
		{#if own}
			<span class="actions">
				<button type="button" class="act" aria-label="Rename {section.name}" onclick={() => (renaming = true)}>Rename</button>
				<button type="button" class="act" aria-label="Delete the group {section.name}" onclick={askDelete}>Delete</button>
				<button type="button" class="act" aria-label="New bot in {section.name}" onclick={onnew}>New</button>
			</span>
		{/if}
	{/if}
</div>
{#if asking}
	<p class="ask" role="group" aria-label="Delete the group {section.name}">
		<span>Delete {section.name}? {stays}</span>
		<button type="button" class="act danger" onclick={remove}>Delete</button>
		<button bind:this={keepButton} type="button" class="act" onclick={keep}>Keep</button>
	</p>
{/if}
{#if problem}
	<p class="said" role="alert">{problem}</p>
{/if}

<style>
	.head {
		position: relative;
		display: flex;
		align-items: center;
		gap: 8px;
		margin-right: 8px;
	}

	.disclosure {
		display: flex;
		align-items: baseline;
		gap: 8px;
		flex: 1;
		min-width: 0;
		min-height: var(--target);
		padding: 0 8px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		text-align: left;
	}

	.disclosure:hover {
		background: var(--hover);
	}

	.tri {
		width: 10px;
		flex: none;
		color: var(--faint);
	}

	/* The triangle beside the name field stays where the heading's is, whatever is said under the field. */
	.head.renaming {
		align-items: flex-start;
	}

	.head > .tri {
		margin-left: 8px;
		font-size: var(--text-s);
		line-height: var(--target);
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-weight: 600;
	}

	.gap {
		flex: 1;
	}

	.count {
		color: var(--faint);
	}

	.attn {
		white-space: nowrap;
		font-weight: 600;
	}

	/* Those bots are listed above every group, where the colour that calls for the person is. */
	.attn.waiting {
		color: var(--faint);
		font-weight: 400;
	}

	.attn.live {
		color: var(--live);
	}

	.attn.stuck {
		color: var(--stuck);
	}

	.attn.done {
		color: var(--ink);
	}

	/* The actions cover the end of the heading while it is hovered or focused, so nothing moves. */
	.actions {
		position: absolute;
		right: 0;
		top: 0;
		bottom: 0;
		display: flex;
		align-items: center;
		padding-left: 6px;
		background: var(--panel);
		box-shadow: -10px 0 8px -2px var(--panel);
		opacity: 0;
		pointer-events: none;
	}

	.head:hover .actions,
	.actions:focus-within {
		opacity: 1;
		pointer-events: auto;
	}

	.head.quiet .actions {
		opacity: 0;
		pointer-events: none;
	}

	.act {
		flex: none;
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--faint);
		font-size: var(--text-s);
		line-height: var(--line);
		white-space: nowrap;
	}

	.act:hover {
		background: var(--hover);
		color: var(--ink);
	}

	.act.danger,
	.act.danger:hover {
		color: var(--stuck);
	}

	.ask,
	.said {
		margin-right: 8px;
		padding: 2px 8px 6px 20px;
		font-size: var(--text-s);
	}

	.ask {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 2px;
		color: var(--quiet);
	}

	.ask > span {
		padding: 0 6px;
	}

	.said {
		padding-left: 26px;
		color: var(--stuck);
	}
</style>
