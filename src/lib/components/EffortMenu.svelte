<script lang="ts">
	import { tick } from 'svelte';
	import { app, setEffort } from '$lib/app.svelte';
	import type { BotId, BotView } from '$lib/core/index';
	import { effortControl, effortName, NEXT_MESSAGE, saysDefault } from '$lib/effort';
	import { askNames, modelsOf, optionsOf } from '$lib/model-names.svelte';

	interface Props {
		bot: BotView;
		/** Called when the menu closes from the keyboard or with a choice, to put the cursor back in the text. */
		onclosed?: () => void;
	}

	let { bot, onclosed }: Props = $props();

	const id = $props.id();
	/** The bot whose menu is open, so another bot on screen finds it closed. */
	let openFor = $state<BotId | null>(null);
	/** A choice being saved, shown until the core has it. */
	let saving = $state.raw<{ bot: BotId; value: string } | null>(null);
	/** The menu's left edge, which puts the levels' words over the control's. */
	let left = $state(0);
	let wrap = $state<HTMLElement>();
	let button = $state<HTMLButtonElement>();
	let items = $state<HTMLButtonElement[]>([]);

	const home = $derived(app.backends.find((b) => b.id === bot.backend));
	$effect(() => askNames(home));
	const chosen = $derived(saving?.bot === bot.id ? saving.value : null);
	const control = $derived(effortControl(home?.kind, bot, { models: modelsOf(home), options: optionsOf(home) }, chosen));
	const working = $derived(bot.state === 'thinking' || bot.state === 'tool' || bot.state === 'waiting');
	const open = $derived(openFor === bot.id);

	async function toggle() {
		if (open) return close(true);
		// The control's word sits past its padding and the brain, the menu's past its border and padding.
		left = (button?.offsetLeft ?? 0) + 12;
		openFor = bot.id;
		await tick();
		const at = control?.choices.findIndex((c) => c.value === control.current) ?? 0;
		items[Math.max(at, 0)]?.focus();
	}

	function close(refocus: boolean) {
		openFor = null;
		if (refocus) onclosed?.();
	}

	async function choose(value: string) {
		close(true);
		if (!control || value === control.current) return;
		const choice = { bot: bot.id, value };
		saving = choice;
		await setEffort(choice.bot, value);
		if (saving === choice) saving = null;
	}

	function onitemkeydown(event: KeyboardEvent, index: number) {
		const count = items.length;
		const to: Record<string, number> = {
			ArrowDown: (index + 1) % count,
			ArrowUp: (index - 1 + count) % count,
			Home: 0,
			End: count - 1
		};
		if (event.key in to) {
			event.preventDefault();
			items[to[event.key]]?.focus();
		} else if (event.key === 'Tab') {
			close(false);
		}
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key !== 'Escape' || !open) return;
		event.preventDefault();
		event.stopPropagation();
		close(true);
	}

	function onpointerdown(event: PointerEvent) {
		if (open && wrap && event.target instanceof Node && !wrap.contains(event.target)) close(false);
	}
</script>

<svelte:window {onpointerdown} />

{#if control}
	<!-- Esc closes the menu from the control or from anything in it. -->
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div class="wrap" bind:this={wrap} {onkeydown}>
		<button
			type="button"
			class="effort"
			bind:this={button}
			aria-haspopup="menu"
			aria-expanded={open}
			aria-controls="{id}-menu"
			aria-label={effortName(control)}
			title="Thinking effort"
			onclick={toggle}
		>
			<svg class="brain" viewBox="0 0 14 14" aria-hidden="true">
				<path
					d="M7 2.2C5.6 1.4 3.2 2 3 4C1.7 4.8 1.6 7 2.6 7.8C1.8 9.4 3.2 11.6 5 11.2C5.8 12 7 11.8 7 11.8C7 11.8 8.2 12 9 11.2C10.8 11.6 12.2 9.4 11.4 7.8C12.4 7 12.3 4.8 11 4C10.8 2 8.4 1.4 7 2.2V11.8M3 4C4 4.2 4.6 4.8 4.6 5.6M11 4C10 4.2 9.4 4.8 9.4 5.6M2.6 7.8C3.5 7.7 4.3 8.1 4.5 8.9M11.4 7.8C10.5 7.7 9.7 8.1 9.5 8.9"
				/>
			</svg>
			{control.label}
		</button>
		{#if open}
			<div class="menu" id="{id}-menu" role="menu" aria-label="Thinking effort" style:left="{left}px">
				{#each control.choices as choice, i (choice.value)}
					<button
						type="button"
						role="menuitemradio"
						aria-checked={choice.value === control.current}
						tabindex="-1"
						bind:this={items[i]}
						onclick={() => choose(choice.value)}
						onkeydown={(event) => onitemkeydown(event, i)}
					>
						{choice.name}{#if saysDefault(choice)}<span class="default">default</span>{/if}
					</button>
				{/each}
				{#if working}
					<p class="next">{NEXT_MESSAGE}</p>
				{/if}
			</div>
		{/if}
	</div>
{/if}

<style>
	/* It keeps its room in a narrow box. The menu is placed against the message box. */
	.wrap {
		flex: none;
		display: flex;
		align-items: center;
	}

	.effort {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		min-height: var(--target);
		padding: 0 6px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.effort:hover,
	.effort[aria-expanded='true'] {
		background: var(--hover);
		color: var(--ink);
	}

	/* Drawn to the chevron's stroke, ends and joins. */
	.brain {
		flex: none;
		width: 14px;
		height: 14px;
		fill: none;
		stroke: currentColor;
		stroke-width: 1.4;
		stroke-linecap: round;
		stroke-linejoin: round;
	}

	/* Opens above the message box, over the conversation, so nothing below it moves. */
	.menu {
		position: absolute;
		bottom: calc(100% + 6px);
		z-index: 5;
		display: flex;
		flex-direction: column;
		min-width: 150px;
		max-width: calc(100vw - 32px);
		padding: 4px;
		border: 1px solid var(--control);
		border-radius: var(--radius-l);
		background: var(--panel);
		font-size: var(--text-s);
		cursor: auto;
	}

	[role='menuitemradio'] {
		display: flex;
		align-items: center;
		gap: 12px;
		min-height: var(--target);
		padding: 0 8px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		text-align: left;
		white-space: nowrap;
	}

	[role='menuitemradio']:hover,
	[role='menuitemradio']:focus-visible {
		background: var(--hover);
		color: var(--ink);
	}

	[role='menuitemradio'][aria-checked='true'] {
		color: var(--ink);
		font-weight: 600;
	}

	.default {
		margin-left: auto;
		color: var(--faint);
		font-weight: 400;
	}

	.next {
		padding: 4px 8px 2px;
		color: var(--faint);
	}
</style>
