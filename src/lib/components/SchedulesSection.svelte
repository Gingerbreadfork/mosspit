<script lang="ts">
	import { app } from '$lib/app.svelte';
	import type { ScheduleView } from '$lib/core/index';
	import { rowFact, ruleLine, scheduleNeedsYou, schedulesAttention, storeSchedulesOpen } from '$lib/schedules';

	interface Props {
		schedules: ScheduleView[];
		/** The words in the rail's search box, which narrow the rows by name. */
		filter: string;
		/** The schedule on screen. */
		selectedId: string | null;
		onselect: (id: string) => void;
		onnew: () => void;
		/** Whether the section is open. The rail reads it to know what a search shows. */
		open: boolean;
	}

	let { schedules, filter, selectedId, onselect, onnew, open = $bindable() }: Props = $props();
	const rows = $state<Record<string, HTMLButtonElement>>({});

	// A schedule chosen from elsewhere, such as one just made, is brought into view.
	$effect(() => {
		if (selectedId) rows[selectedId]?.scrollIntoView({ block: 'nearest' });
	});

	const visible = $derived.by(() => {
		const q = filter.trim().toLowerCase();
		return q ? schedules.filter((s) => s.name.toLowerCase().includes(q)) : schedules;
	});
	const summary = $derived(schedulesAttention(schedules));
	const searching = $derived(filter.trim() !== '');
	// A search shows the schedules it finds, folded or not, and leaves the section out when it finds none.
	const hidden = $derived(searching && visible.length === 0);
	const showing = $derived(open || searching);

	function toggle() {
		open = !open;
		storeSchedulesOpen(open);
	}

	function startNew() {
		if (!open) toggle();
		onnew();
	}
</script>

{#if !hidden}
<section class="schedules" aria-label="Schedules">
	<div class="head">
		<button type="button" class="disclosure" aria-expanded={showing} onclick={toggle}>
			<span class="tri" aria-hidden="true">{showing ? '▾' : '▸'}</span>
			<span class="label">Schedules</span>
			{#if !showing}
				{#if schedules.length > 0}
					<span class="count">{schedules.length}</span>
				{/if}
				{#each summary as a (a.text)}
					<span class="attn {a.tone}">{a.text}</span>
				{/each}
			{/if}
		</button>
		{#if showing}
			<button type="button" class="act new" onclick={startNew} aria-label="New schedule">New</button>
		{/if}
	</div>

	{#if showing}
		{#if schedules.length === 0}
			<p class="line quiet">Nothing scheduled. A schedule sends a bot a message at set times.</p>
		{:else}
			<ul aria-label="Schedules">
				{#each visible as schedule (schedule.id)}
					{@const fact = rowFact(schedule, app.now, app.hour12)}
					{@const selected = schedule.id === selectedId}
					<li>
						<button
							bind:this={rows[schedule.id]}
							type="button"
							class="row"
							class:needs={scheduleNeedsYou(schedule)}
							class:selected
							aria-current={selected ? 'true' : undefined}
							onclick={() => onselect(schedule.id)}
						>
							<span class="title">{schedule.name}</span>
							<span class="when {fact.tone}">{fact.text}</span>
							<span class="rule">{ruleLine(schedule)}</span>
						</button>
					</li>
				{/each}
			</ul>
		{/if}
	{/if}
</section>
{/if}

<style>
	.schedules {
		margin-top: 10px;
		margin-right: 8px;
	}

	.head {
		display: flex;
		align-items: center;
		gap: 4px;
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
		color: var(--faint);
		font-size: var(--text-s);
		text-align: left;
		transition: background-color 120ms var(--ease);
	}

	.disclosure:hover {
		background: var(--hover);
	}

	.tri {
		width: 10px;
		flex: none;
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.count {
		color: var(--faint);
	}

	.attn {
		white-space: nowrap;
		font-weight: 600;
	}

	.attn.waiting,
	.when.waiting {
		color: var(--waiting);
	}

	.attn.live,
	.when.live {
		color: var(--live);
	}

	.attn.stuck,
	.when.stuck {
		color: var(--stuck);
	}

	.attn.done,
	.when.done {
		color: var(--ink);
	}

	.act {
		flex: none;
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--faint);
		font-size: var(--text-s);
		line-height: var(--line);
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.act:hover {
		background: var(--hover);
		color: var(--ink);
	}

	.new {
		min-height: var(--target);
	}

	/* The list reaches the rail's edge, so a selected row can open into the chat. */
	ul {
		list-style: none;
		padding: 0;
		margin-right: -8px;
	}

	li {
		padding-right: 8px;
	}

	/* Text only, at the height of a bot row: the name and when on top, the bot and rule under it. */
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		grid-template-areas:
			'title when'
			'rule rule';
		align-content: center;
		column-gap: 10px;
		row-gap: 1px;
		width: 100%;
		min-height: var(--list-row);
		padding: 6px 8px 6px 26px;
		border: 1px solid transparent;
		border-radius: var(--radius-m);
		text-align: left;
	}

	.row:hover {
		background: var(--hover);
	}

	.row:focus-visible {
		outline-offset: -2px;
	}

	.row.selected {
		width: calc(100% + 8px);
		padding-right: 17px;
		background: var(--surface);
		border-color: var(--rule);
		border-right: 0;
		border-radius: var(--radius-m) 0 0 var(--radius-m);
	}

	.title {
		grid-area: title;
		align-self: baseline;
	}

	.needs .title {
		font-weight: 600;
	}

	.selected .title {
		color: var(--ink-strong);
	}

	.when {
		grid-area: when;
		align-self: baseline;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.rule {
		grid-area: rule;
		color: var(--faint);
		font-size: var(--text-s);
	}

	.title,
	.when,
	.rule {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.line {
		display: flex;
		align-items: baseline;
		min-height: var(--row-s);
		padding: 3px 8px 3px 26px;
		font-size: var(--text-s);
	}

	.quiet {
		color: var(--faint);
	}
</style>
