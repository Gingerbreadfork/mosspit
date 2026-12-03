<script lang="ts">
	import { onMount, tick, untrack } from 'svelte';
	import { allRows, answerRequest, app, scheduleOf, select } from '$lib/app.svelte';
	import type { Answer, CommandError, PendingView } from '$lib/core/index';
	import { answerForKey, ARM_MS, isTextField, moveForKey } from '$lib/request-keys';
	import Dialog from './Dialog.svelte';
	import RequestCard from './RequestCard.svelte';

	interface Props {
		onclose: () => void;
	}

	let { onclose }: Props = $props();

	const keyOf = (p: PendingView) => `${p.session}/${p.request.id}`;

	let list = $state<HTMLElement>();
	/** The requests in the order shown. New ones join the end and nothing moves. */
	let order = $state<string[]>([]);
	let current = $state<string | null>(null);
	/** Requests answered here that the core hasn't closed yet. */
	let sent = $state<Record<string, true>>({});
	let errors = $state<Record<string, string>>({});
	const cards = $state<Record<string, HTMLElement>>({});
	let armedAt = 0;

	const byKey = $derived(new Map(app.pending.map((p) => [keyOf(p), p])));
	const shown = $derived(order.map((k) => byKey.get(k)).filter((p): p is PendingView => p !== undefined));
	const open = $derived(order.filter((k) => byKey.has(k) && !sent[k]));

	function arm() {
		armedAt = performance.now() + ARM_MS;
	}

	/** The next open request after `index` in `keys`, else the nearest one before it. */
	function nextOpen(keys: string[], index: number, isOpen: (k: string) => boolean): string | null {
		for (let i = index + 1; i < keys.length; i++) if (isOpen(keys[i])) return keys[i];
		for (let i = index - 1; i >= 0; i--) if (isOpen(keys[i])) return keys[i];
		return null;
	}

	// Follows the core's list without moving what is already shown.
	$effect.pre(() => {
		const pending = app.pending.map(keyOf);
		untrack(() => follow(pending));
	});

	function follow(pending: string[]) {
		const before = order;
		const kept = before.filter((k) => pending.includes(k));
		const added = pending.filter((k) => !before.includes(k));
		const next = [...kept, ...added];
		const isOpen = (k: string) => next.includes(k) && !sent[k];
		let chosen = current;
		if (chosen === null || !isOpen(chosen)) {
			const at = chosen === null ? -1 : before.indexOf(chosen);
			chosen = nextOpen(before.length ? before : next, at, isOpen) ?? next.find(isOpen) ?? null;
		}
		order = next;
		if (chosen !== current) {
			current = chosen;
			arm();
		}
		for (const k of Object.keys(sent)) if (!next.includes(k)) delete sent[k];
	}

	onMount(() => {
		arm();
		// After the dialog has opened, so its own focus doesn't land on a button that Enter would press.
		tick().then(() => list?.focus({ preventScroll: true }));
	});

	$effect(() => {
		if (current) cards[current]?.scrollIntoView({ block: 'nearest' });
	});

	async function answer(entry: PendingView, choice: Answer) {
		const key = keyOf(entry);
		if (sent[key]) return;
		sent[key] = true;
		delete errors[key];
		if (current === key || current === null) {
			current = nextOpen(order, order.indexOf(key), (k) => byKey.has(k) && !sent[k]);
		}
		arm();
		if (!isTextField(document.activeElement)) list?.focus();
		try {
			await answerRequest(entry.session, entry.request.id, choice);
		} catch (error) {
			delete sent[key];
			errors[key] = (error as CommandError).message;
			current ??= key;
		}
	}

	function goTo(entry: PendingView) {
		select(entry.bot);
		onclose();
	}

	function onkeydown(event: KeyboardEvent) {
		const target = event.target as Element | null;
		if (!list?.closest('dialog')?.open || isTextField(target)) return;
		const at = current ? open.indexOf(current) : -1;
		const moved = moveForKey(event, at, open.length);
		if (moved !== null) {
			event.preventDefault();
			current = open[moved];
			return;
		}
		const entry = current ? byKey.get(current) : undefined;
		if (!entry || performance.now() < armedAt) return;
		const choice = answerForKey(event, entry.request);
		if (choice) {
			event.preventDefault();
			answer(entry, choice);
		}
	}
</script>

<svelte:window {onkeydown} />

<Dialog title="Waiting on you" wide {onclose}>
	<div class="inbox" bind:this={list} tabindex="-1" aria-label="Requests waiting on you">
		{#if shown.length === 0}
			<p class="empty" role="status">Nothing is waiting.</p>
		{:else}
			<p class="note">
				The keys shown on the outlined request answer it. <kbd>Up</kbd> and <kbd>Down</kbd>, or <kbd>K</kbd> and
				<kbd>J</kbd>, move between requests.
			</p>
			<ul>
				{#each shown as entry (keyOf(entry))}
					{@const key = keyOf(entry)}
					<li bind:this={cards[key]} aria-current={current === key ? 'true' : undefined}>
						<RequestCard
							botName={entry.bot_name}
							look={allRows().find((b) => b.id === entry.bot)?.look}
							context={scheduleOf(entry.bot)?.name}
							request={entry.request}
							current={current === key}
							onanswer={(choice) => answer(entry, choice)}
							onname={() => goTo(entry)}
							sent={sent[key] ? 'Answer sent.' : ''}
							error={errors[key] ?? ''}
						/>
					</li>
				{/each}
			</ul>
		{/if}
	</div>
	{#snippet footer()}
		<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
	{/snippet}
</Dialog>

<style>
	.inbox {
		display: flex;
		flex-direction: column;
		gap: 10px;
		border-radius: var(--radius-m);
	}

	/* The current request has a doubled border, so it doesn't rely on colour alone. */
	li[aria-current] :global(.card) {
		box-shadow: inset 0 0 0 1px var(--waiting);
	}

	/* Focus shows on the request the keys act on. */
	.inbox:focus-visible {
		outline: none;
	}

	.inbox:focus-visible li[aria-current] {
		outline: 2px solid var(--live);
		outline-offset: 2px;
		border-radius: var(--radius-l);
	}

	ul {
		list-style: none;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 8px;
	}

	.empty {
		color: var(--quiet);
		padding: 8px 0;
	}
</style>
