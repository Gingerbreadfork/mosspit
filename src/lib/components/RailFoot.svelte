<script lang="ts">
	import { todaySpend } from '$lib/core/cost';
	import type { SpendView } from '$lib/core/index';
	import { prefs } from '$lib/prefs.svelte';

	interface Props {
		/** Spend since local midnight, or null when it couldn't be read. */
		spend: SpendView | null;
		onprices: () => void;
		onbackends: () => void;
		onsettings: () => void;
		/** What the update line says, and its button when there is an update to start. */
		update: { text: string; action: string | null } | null;
		/** Starts the update, or opens Settings to show how it is going. */
		onupdate: () => void;
		/** Read out once when a new version is found. */
		announcement: string;
	}

	let { spend, onprices, onbackends, onsettings, update, onupdate, announcement }: Props = $props();

	const id = $props.id();

	const today = $derived(spend ? todaySpend(spend) : null);
</script>

<div class="foot">
	{#if update?.action}
		<div class="update">
			<span class="news" id="{id}-news">{update.text}</span>
			<button type="button" class="action" aria-describedby="{id}-news" onclick={onupdate}>{update.action}</button>
		</div>
	{:else if update}
		<button type="button" class="link news" title="Open Settings" onclick={onupdate}>{update.text}</button>
	{/if}
	<div class="line">
		<button type="button" class="link" onclick={onbackends}>Backends</button>
		<button type="button" class="link" onclick={onsettings}>Settings</button>
		{#if prefs.showPrices}
			<button type="button" class="link spend" title={today ? `${today.amount}${today.unpriced}` : undefined} onclick={onprices}>
				{#if today}
					<span class="amount">{today.amount}</span>{#if today.unpriced}<span class="clause">{today.unpriced}</span>{/if}
				{:else}
					Prices
				{/if}
			</button>
		{/if}
	</div>
	<p class="visually-hidden" role="status">{announcement}</p>
</div>

<style>
	/* Part of the rail: its own background, one rule above, and text that lines up with its headings. */
	.foot {
		container: foot / inline-size;
		display: flex;
		flex-direction: column;
		gap: 4px;
		padding: 7px 9px 8px 8px;
		border-top: 1px solid var(--rule);
		font-size: var(--text-s);
	}

	/* In a narrow rail the spend goes under the two links rather than off the edge. */
	.line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 2px;
		min-width: 0;
	}

	.link {
		flex: none;
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 8px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		text-align: left;
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.link:hover {
		background: var(--hover);
		color: var(--ink);
	}

	/* The amount stays whole; only the clause about unpriced turns gives way. */
	.spend {
		flex: 0 1 auto;
		min-width: 0;
		margin-left: auto;
	}

	.amount {
		flex: none;
	}

	.clause {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	@container foot (max-width: 320px) {
		.clause {
			display: none;
		}
	}

	.update {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: flex-end;
		gap: 4px 8px;
		padding-left: 8px;
	}

	.news {
		flex: 1 1 auto;
		color: var(--ink);
	}

	.link.news {
		align-self: stretch;
		white-space: normal;
	}

	/* A version to install is the one main action at the foot. */
	.action {
		flex: none;
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 10px;
		border: 1px solid var(--moss);
		border-radius: var(--radius-m);
		background: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
		white-space: nowrap;
	}

	.action:hover {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}

	/* At the rail's narrowest everything starts at the left edge, one under another. */
	@container foot (max-width: 240px) {
		.spend {
			margin-left: 0;
		}

		.update {
			justify-content: flex-start;
		}
	}
</style>
