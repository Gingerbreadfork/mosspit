<script lang="ts">
	import { isUnencrypted } from '$lib/core/address';
	import { todaySpend } from '$lib/core/cost';
	import { prefs } from '$lib/prefs.svelte';
	import type { BackendView, BotView, RunState, SpendView } from '$lib/core/index';
	import { inGroup } from '$lib/types';

	interface Props {
		bots: BotView[];
		/** The selected bot's backend, if any. */
		backend: BackendView | undefined;
		/** Selects the first bot in one of these states. */
		onjump: (states: readonly RunState[]) => void;
		onbackends: () => void;
		/** Spend since local midnight, or null when it couldn't be read. */
		spend: SpendView | null;
		onprices: () => void;
		/** Opens the inbox of waiting requests. */
		oninbox: () => void;
		onsettings: () => void;
		/** What the update button says, or null when there is no update to show. */
		update: string | null;
		onupdate: () => void;
		/** Read out once when a new version is found. */
		announcement: string;
	}

	let { bots, backend, onjump, onbackends, spend, onprices, oninbox, onsettings, update, onupdate, announcement }: Props =
		$props();

	const counters = $derived(
		(
			[
				{ word: 'waiting', tone: 'waiting', states: ['waiting'] },
				{ word: 'working', tone: 'live', states: ['thinking', 'tool'] },
				{ word: 'stuck', tone: 'stuck', states: ['error', 'stop_unconfirmed'] },
				{ word: 'resting', tone: 'rest', states: ['done', 'idle'] }
			] as const
		).map((c) => ({ ...c, n: bots.filter((b) => inGroup(c.states, b.state)).length }))
	);
</script>

<footer class="status" role="status">
	{#if backend}
		<span class="item backend" title={backend.label} style:--name-floor="{Math.min(backend.label.length, 8) * 0.8}ch">
			<span class="dot rest"></span><span class="label">{backend.label}</span>
			{#if isUnencrypted(backend.base_url)}
				<span class="tag">not encrypted</span>
			{/if}
		</span>
	{:else}
		<span class="item"><span class="dot off"></span>No backend connected</span>
	{/if}
	<span class="counters">
		{#each counters as c (c.word)}
			{#if c.word === 'waiting'}
				{#if c.n > 0}
					<button type="button" class="item counter" title="Show every request waiting on you" onclick={oninbox}>
						<span class="dot {c.tone}"></span><b>{c.n}</b>{c.word}
					</button>
				{:else}
					<span class="item counter zero"><span class="dot {c.tone}"></span><b>{c.n}</b>{c.word}</span>
				{/if}
			{:else}
				<button
					type="button"
					class="item counter"
					class:zero={c.n === 0}
					disabled={c.n === 0}
					title={c.n ? `Go to the first bot that is ${c.word}` : undefined}
					onclick={() => onjump(c.states)}
				>
					<span class="dot {c.tone}"></span><b>{c.n}</b>{c.word}
				</button>
			{/if}
		{/each}
	</span>
	<span class="end">
		{#if prefs.showPrices}
			{@const today = spend ? todaySpend(spend) : null}
			<button
				type="button"
				class="item control spend"
				class:crowded={Boolean(update)}
				title={today ? today.amount + today.unpriced : undefined}
				onclick={onprices}
			>
				{#if today}
					<span class="amount">{today.amount}</span>{#if today.unpriced}<span class="clip">{today.unpriced}</span>{/if}
				{:else}
					Prices
				{/if}
			</button>
		{/if}
		<button type="button" class="item control" onclick={onbackends}>Backends</button>
		{#if update}
			<button type="button" class="item control" onclick={onupdate}>{update}</button>
		{/if}
		<button type="button" class="item control" onclick={onsettings}>Settings</button>
	</span>
	<span class="visually-hidden">{announcement}</span>
</footer>

<style>
	.status {
		display: flex;
		align-items: center;
		gap: 20px;
		min-width: 0;
		min-height: 26px;
		padding: 0 12px;
		border-top: 1px solid var(--rule);
		background: var(--chrome);
		color: var(--quiet);
		font-size: var(--text-s);
	}

	/* The backend's name gives way first, down to its first few letters. */
	.item.backend {
		flex: 0 10000 auto;
		display: inline-grid;
		grid-auto-flow: column;
		grid-template-columns: auto minmax(var(--name-floor, 0), max-content);
	}

	.label {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.tag {
		color: var(--faint);
		border: 1px solid var(--rule);
		border-radius: var(--radius-s);
		padding: 0 5px;
		line-height: 18px;
	}

	.end {
		display: flex;
		gap: 6px;
		min-width: 0;
		margin-left: auto;
		font-variant-numeric: tabular-nums;
	}

	/* Of the day's spend only the clause about unpriced turns gives way; the amount stays whole. */
	.item.spend {
		display: inline-grid;
		grid-template-columns: auto minmax(0, max-content);
		gap: 0;
	}

	.clip {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* Beside an update there is no room for the clause in a narrow window, so it goes whole. */
	@media (max-width: 1040px) {
		.crowded .clip {
			display: none;
		}
	}

	.control {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-s);
		transition: background-color 120ms var(--ease);
	}

	.control:hover {
		background: var(--hover);
	}

	.counters {
		display: flex;
		gap: 4px;
	}

	.item {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		white-space: nowrap;
	}

	.counter {
		min-height: var(--target);
		padding: 0 6px;
		border-radius: var(--radius-s);
		transition: background-color 120ms var(--ease);
	}

	.counter:hover:not(:disabled) {
		background: var(--hover);
	}

	.counter b {
		font-weight: 600;
		color: var(--ink);
		margin-right: -2px;
	}

	/* A zero count steps back rather than disappearing, so the bar never jumps. */
	.counter.zero,
	.counter:disabled {
		opacity: 1;
		color: var(--faint);
	}

	.counter.zero b {
		color: var(--faint);
	}

	.dot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		flex: none;
	}

	.dot.waiting {
		background: var(--waiting);
	}

	.dot.live {
		background: var(--live);
	}

	.dot.stuck {
		background: var(--stuck);
	}

	.dot.rest {
		background: var(--quiet);
	}

	.dot.off {
		background: transparent;
		box-shadow: inset 0 0 0 1.5px var(--faint);
	}

	.zero .dot {
		opacity: 0.4;
	}
</style>
