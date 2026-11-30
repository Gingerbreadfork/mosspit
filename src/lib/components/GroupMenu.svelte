<script lang="ts">
	import { onMount, tick } from 'svelte';
	import type { BotView, GroupView } from '$lib/core/index';
	import { NO_GROUP, NO_GROUP_NAME, sectionOf } from '$lib/groups';
	import GroupNameInput from './GroupNameInput.svelte';

	interface Props {
		bot: BotView;
		groups: GroupView[];
		/** Where the menu opens, in the window. It moves to stay inside the window. */
		at: { x: number; y: number };
		/** Called with a group's id, or `NO_GROUP`. */
		onchoose: (group: string) => void;
		/** Makes a group and puts the bot in it. Rejects with a `CommandError`. */
		oncreate: (name: string) => Promise<void>;
		/** Called when the menu closes without a choice. `refocus` is true when the keyboard closed it. */
		onclose: (refocus: boolean) => void;
	}

	let { bot, groups, at, onchoose, oncreate, onclose }: Props = $props();

	const EDGE = 8;

	let menu = $state<HTMLElement>();
	let place = $state({ x: 0, y: 0 });
	let placed = $state(false);
	let naming = $state(false);
	let newButton = $state<HTMLButtonElement>();

	const current = $derived(sectionOf(bot, groups));
	const choices = $derived([...groups.map((g) => ({ id: g.id, name: g.name })), { id: NO_GROUP, name: NO_GROUP_NAME }]);

	function items(): HTMLButtonElement[] {
		return [...(menu?.querySelectorAll<HTMLButtonElement>('button') ?? [])];
	}

	onMount(() => {
		const box = menu?.getBoundingClientRect();
		place = {
			x: Math.max(EDGE, Math.min(at.x, window.innerWidth - (box?.width ?? 0) - EDGE)),
			y: Math.max(EDGE, Math.min(at.y, window.innerHeight - (box?.height ?? 0) - EDGE))
		};
		placed = true;
		// Nothing in the menu takes the cursor until the menu is shown.
		tick().then(() => {
			// With no groups yet the only thing to do is name the first one.
			if (groups.length === 0) naming = true;
			else (items().find((b) => b.getAttribute('aria-checked') === 'true') ?? items()[0])?.focus();
		});
	});

	async function stopNaming() {
		if (groups.length === 0) return onclose(true);
		naming = false;
		await tick();
		newButton?.focus();
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			event.stopPropagation();
			onclose(true);
			return;
		}
		if (event.key === 'Tab') {
			onclose(false);
			return;
		}
		const all = items();
		const i = all.indexOf(document.activeElement as HTMLButtonElement);
		if (i < 0) return;
		const to: Record<string, number> = {
			ArrowDown: (i + 1) % all.length,
			ArrowUp: (i - 1 + all.length) % all.length,
			Home: 0,
			End: all.length - 1
		};
		if (event.key in to) {
			event.preventDefault();
			all[to[event.key]]?.focus();
		}
	}

	function onpointerdown(event: PointerEvent) {
		if (menu && event.target instanceof Node && !menu.contains(event.target)) onclose(false);
	}
</script>

<svelte:window {onpointerdown} onblur={() => onclose(false)} onresize={() => onclose(false)} />

<div
	bind:this={menu}
	class="menu"
	class:placed
	role="menu"
	tabindex="-1"
	aria-label="Move {bot.name} to a group"
	style:left="{place.x}px"
	style:top="{place.y}px"
	{onkeydown}
>
	<p class="title">{groups.length === 0 ? `Put ${bot.name} in a new group` : `Move ${bot.name} to`}</p>
	{#if groups.length > 0}
		{#each choices as choice (choice.id)}
			<button
				type="button"
				role="menuitemradio"
				aria-checked={choice.id === current}
				tabindex="-1"
				class:none={choice.id === NO_GROUP}
				onclick={() => onchoose(choice.id)}
			>
				<span class="tick" aria-hidden="true">{choice.id === current ? '✓' : ''}</span>
				<span class="label">{choice.name}</span>
			</button>
		{/each}
		<hr />
	{/if}
	{#if naming}
		<div class="naming">
			<GroupNameInput label="New group for {bot.name}" blurSaves={false} oncommit={oncreate} oncancel={stopNaming} />
		</div>
	{:else}
		<button bind:this={newButton} type="button" role="menuitem" tabindex="-1" onclick={() => (naming = true)}>
			<span class="tick" aria-hidden="true"></span>
			<span class="label">New group…</span>
		</button>
	{/if}
</div>

<style>
	/* Measured where it is drawn first, then shown in its place. */
	.menu {
		position: fixed;
		z-index: 20;
		display: flex;
		flex-direction: column;
		min-width: 190px;
		max-width: min(300px, calc(100vw - 16px));
		max-height: calc(100vh - 16px);
		overflow-y: auto;
		padding: 4px;
		border: 1px solid var(--control);
		border-radius: var(--radius-l);
		background: var(--panel);
		font-size: var(--text-s);
		visibility: hidden;
		outline: none;
	}

	.menu.placed {
		visibility: visible;
	}

	.title {
		padding: 4px 8px;
		color: var(--faint);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	button {
		display: flex;
		align-items: center;
		gap: 6px;
		min-height: var(--target);
		padding: 0 8px 0 6px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		text-align: left;
	}

	button:hover,
	button:focus-visible {
		background: var(--hover);
		color: var(--ink);
	}

	button[aria-checked='true'] {
		color: var(--ink);
		font-weight: 600;
	}

	.tick {
		flex: none;
		width: 12px;
		color: var(--moss);
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	hr {
		margin: 4px 0;
		border: 0;
		border-top: 1px solid var(--rule);
	}

	.naming {
		display: flex;
		padding: 2px 4px 4px;
	}
</style>
