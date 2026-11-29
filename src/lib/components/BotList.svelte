<script lang="ts">
	import type { Snippet } from 'svelte';
	import { app } from '$lib/app.svelte';
	import { fact } from '$lib/core/fact';
	import type { BotView, ScheduleView } from '$lib/core/index';
	import { alive, noteProgress } from '$lib/critter/alive.svelte';
	import Critter from '$lib/critter/Critter.svelte';
	import { stage } from '$lib/critter/smooth';
	import * as ticker from '$lib/critter/ticker';
	import { motion } from '$lib/motion.svelte';
	import HermesSection from './HermesSection.svelte';
	import SchedulesSection from './SchedulesSection.svelte';
	import { GROUPS, inGroup, moodOf } from '$lib/types';
	import { filterRows, sectionRows } from '$lib/hermes';
	import { listing, sections } from '$lib/hermes.svelte';
	import { storedSchedulesOpen } from '$lib/schedules';
	import { faces } from '$lib/ui.svelte';

	interface Props {
		bots: BotView[];
		selectedId: string | null;
		/** Shows a chat. With `toComposer` false the cursor stays in the list. */
		onselect: (id: string, toComposer?: boolean) => void;
		/** Puts the cursor in the message box of the chat on screen. */
		oncompose: () => void;
		onnew: () => void;
		schedules: ScheduleView[];
		/** The schedule on screen. */
		scheduleId: string | null;
		onselectschedule: (id: string) => void;
		onnewschedule: () => void;
		/** Opens every request waiting on the person. */
		oninbox: () => void;
		/** What stays at the foot of the rail while the list scrolls. */
		foot: Snippet;
	}

	let {
		bots,
		selectedId,
		onselect,
		oncompose,
		onnew,
		schedules,
		scheduleId,
		onselectschedule,
		onnewschedule,
		oninbox,
		foot
	}: Props = $props();

	let filter = $state('');
	let schedulesOpen = $state(storedSchedulesOpen());
	let filterInput = $state<HTMLInputElement>();
	const rows = $state<Record<string, HTMLButtonElement>>({});

	const visible = $derived.by(() => {
		const q = filter.trim().toLowerCase();
		return q ? bots.filter((b) => `${b.name} ${b.role} ${b.title}`.toLowerCase().includes(q)) : bots;
	});

	// Requests can wait in sections and schedules too, so their heading shows while any request waits.
	const groups = $derived(
		GROUPS.map((g) => ({
			label: g.label,
			waiting: g.label === GROUPS[0].label,
			bots: visible.filter((b) => inGroup(g.states, b.state))
		})).filter((g) => g.bots.length > 0 || (g.waiting && !filter.trim() && app.pending.length > 0))
	);

	// One line stands for the whole rail when a search finds nothing anywhere it looks.
	const nothingMatches = $derived.by(() => {
		const q = filter.trim().toLowerCase();
		if (!q || visible.length > 0) return false;
		if (schedulesOpen && schedules.some((s) => s.name.toLowerCase().includes(q))) return false;
		return !app.hermes.some(
			(section) =>
				sections.open[section.backend] &&
				section.agents.some(
					(a) => filterRows(sectionRows(a.conversations, listing(section.backend, a.handle)?.items ?? []), filter).length > 0
				)
		);
	});

	const order = $derived(groups.flatMap((g) => g.bots.map((b) => b.id)));

	// One tab stop for the whole list: the selected row, or the first visible one.
	const tabStop = $derived(selectedId && order.includes(selectedId) ? selectedId : order[0]);

	// A bot is pleased for a moment when one of its tool calls has just worked.
	$effect(() => noteProgress(bots));

	// The face of the bot just chosen hops once, however it was chosen.
	let hopping = $state<string | null>(null);
	let chosen: string | null | undefined;

	function hop(id: string) {
		if (motion.choice === 'steps') hopping = id;
		else stage.hop(id);
	}

	$effect(() => {
		const id = selectedId;
		if (chosen !== undefined && id && id !== chosen) hop(id);
		chosen = id;
	});

	// The pointer goes to both ways of moving faces; the one not in use has no faces.
	function point(x: number, y: number) {
		ticker.point(x, y);
		stage.point(x, y);
	}

	function leave() {
		ticker.leave();
		stage.leave();
	}

	function hover(id: string | null) {
		ticker.hover(id);
		stage.hover(id);
	}

	function remeasure() {
		ticker.remeasure();
		stage.remeasure();
	}

	// The faces look toward the pointer while it is over the rail.
	function onpointermove(event: PointerEvent) {
		if (event.pointerType !== 'touch') point(event.clientX, event.clientY);
	}

	// The rows move when the list changes, so the faces are measured again.
	$effect(() => {
		void order;
		remeasure();
	});

	export function focusFilter() {
		filterInput?.focus();
		filterInput?.select();
	}

	// Moving through the list with the keys keeps the cursor in the list.
	function move(to: string | undefined) {
		if (!to) return;
		onselect(to, false);
		rows[to]?.focus();
	}

	function onrowkeydown(event: KeyboardEvent, id: string) {
		const i = order.indexOf(id);
		const keys: Record<string, string | undefined> = {
			ArrowDown: order[i + 1],
			ArrowUp: order[i - 1],
			Home: order[0],
			End: order.at(-1)
		};
		if (event.key in keys) {
			event.preventDefault();
			move(keys[event.key]);
		} else if (startsTyping(event)) {
			// The key is left alone, so the letter lands in the message box.
			oncompose();
		}
	}

	/** Whether a key press is the start of something typed, not a shortcut or a press of the row. */
	function startsTyping(event: KeyboardEvent): boolean {
		return event.key.length === 1 && event.key !== ' ' && !event.ctrlKey && !event.metaKey && !event.altKey;
	}

	function onfilterkeydown(event: KeyboardEvent) {
		if (event.key === 'ArrowDown') {
			event.preventDefault();
			move(order[0]);
		} else if (event.key === 'Enter') {
			// Enter goes to the first match, ready to type to it.
			event.preventDefault();
			if (order[0]) onselect(order[0]);
		} else if (event.key === 'Escape') {
			filter = '';
			if (selectedId) rows[selectedId]?.focus();
		}
	}
</script>

<nav class="rail" aria-label="Bots" {onpointermove} onpointerleave={leave}>
	<div class="list" onscroll={remeasure}>
		<div class="top">
			<label class="field">
				<span class="visually-hidden">Find</span>
				<input bind:this={filterInput} bind:value={filter} placeholder="Find" onkeydown={onfilterkeydown} />
				<kbd>Ctrl+K</kbd>
			</label>
			<button class="new" type="button" onclick={onnew}>New <kbd>Ctrl+N</kbd></button>
		</div>

		{#each groups as group (group.label)}
			<section aria-label={group.label}>
				<h2>
					{#if group.waiting && app.pending.length > 0}
						<button
							type="button"
							class="inbox"
							title="Show every request waiting on you"
							aria-label={app.pending.length === 1
								? 'Show the request waiting on you'
								: `Show all ${app.pending.length} requests waiting on you`}
							onclick={oninbox}>{group.label}</button
						>
					{:else}
						<span>{group.label}</span>
					{/if}
					{#if group.bots.length > 0}<span>{group.bots.length}</span>{/if}
				</h2>
				<ul>
					{#each group.bots as bot (bot.id)}
						{@const f = fact(bot, app.now)}
						{@const mood = moodOf(bot, bot.id in alive.cheers)}
						<li>
							<button
								bind:this={rows[bot.id]}
								type="button"
								class="row"
								class:selected={bot.id === selectedId}
								tabindex={bot.id === tabStop ? 0 : -1}
								aria-current={bot.id === selectedId ? 'true' : undefined}
								onclick={() => {
									// A newly chosen bot hops when the choice lands; the chosen one hops now.
									if (motion.choice === 'steps' || bot.id === selectedId) hop(bot.id);
									onselect(bot.id);
								}}
								onkeydown={(e) => onrowkeydown(e, bot.id)}
								onpointerenter={(e) => {
									if (e.pointerType !== 'touch') hover(bot.id);
								}}
								onpointerleave={() => hover(null)}
							>
								<span
									class="face"
									class:hop={bot.id === hopping}
									onanimationend={(e) => {
										// The face's own parts animate too; only the hop's end counts.
										if (e.target === e.currentTarget && hopping === bot.id) hopping = null;
									}}
								>
									<Critter
										name={bot.look}
										{mood}
										size={faces().list}
										bot={bot.id}
										lively
									/>
								</span>
								<span class="name">{bot.name}</span>
								<span class="fact {f.tone}"
									><span class="word">{f.text}</span>{#if f.time}<span class="time">{f.time}</span>{/if}</span
								>
								<span class="task">{bot.role || bot.title || 'No messages yet'}</span>
							</button>
						</li>
					{/each}
				</ul>
			</section>
		{/each}
		{#if nothingMatches}
			<p class="none">Nothing matches "{filter.trim()}".</p>
		{/if}

		<SchedulesSection
			bind:open={schedulesOpen}
			{schedules}
			{filter}
			selectedId={scheduleId}
			onselect={onselectschedule}
			onnew={onnewschedule}
		/>

		{#each app.hermes as section (section.backend)}
			<HermesSection {section} {filter} {selectedId} {onselect} />
		{/each}
	</div>
	{@render foot()}
</nav>

<style>
	/* The edge is an inset shadow so the selected row's background can cover it. */
	.rail {
		display: flex;
		flex-direction: column;
		min-height: 0;
		background: var(--panel);
		box-shadow: inset -1px 0 var(--rule);
	}

	.list {
		flex: 1;
		min-height: 0;
		padding: 10px 0 10px 8px;
		overflow-y: auto;
		overflow-x: hidden;
	}

	.top,
	h2,
	.none {
		margin-right: 8px;
	}

	.top {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: 6px;
		margin-bottom: 8px;
	}

	.field {
		display: flex;
		align-items: center;
		gap: 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		padding: 0 8px;
		min-height: var(--target);
		color: var(--faint);
	}

	.field:focus-within {
		border-color: var(--live);
	}

	input {
		flex: 1;
		min-width: 0;
		border: 0;
		background: none;
		color: var(--ink);
		font: inherit;
		outline: none;
	}

	input::placeholder {
		color: var(--faint);
	}

	.new {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		padding: 0 10px;
		min-height: var(--target);
	}

	h2 {
		display: flex;
		justify-content: space-between;
		font-size: var(--text-s);
		font-weight: 400;
		color: var(--faint);
		padding: 10px 8px 3px;
	}

	/* Pressing the heading opens the dialog of the same name, so it reads as a link. */
	.inbox {
		padding: 0;
		font-size: inherit;
		text-align: left;
		text-decoration: underline;
		text-decoration-color: var(--control);
		text-underline-offset: 2px;
	}

	.inbox:hover {
		color: var(--ink);
		text-decoration-color: currentColor;
	}

	ul {
		list-style: none;
		padding: 0;
	}

	/* Two lines per bot: name and status on top, the task underneath, beside a large face. */
	.row {
		display: grid;
		/* The name keeps its full width and the fact takes what is left. */
		grid-template-columns: var(--face-list) minmax(0, max-content) minmax(0, 1fr);
		grid-template-areas:
			'face name fact'
			'face task task';
		align-content: center;
		column-gap: 10px;
		row-gap: 1px;
		width: calc(100% - 8px);
		min-height: var(--list-row);
		padding: 6px 8px;
		border: 1px solid transparent;
		border-radius: var(--radius-m);
		text-align: left;
	}

	.face {
		grid-area: face;
		display: flex;
		align-items: center;
		justify-content: center;
		transform-origin: 50% 90%;
	}

	.face.hop {
		animation: hop 440ms var(--ease);
	}

	/* A squash, a small jump and a soft landing, like a ball of moss would. */
	@keyframes hop {
		0% {
			transform: translateY(0) scale(1, 1);
		}
		22% {
			transform: translateY(0) scale(1.1, 0.88);
		}
		52% {
			transform: translateY(-5px) scale(0.95, 1.07);
		}
		80% {
			transform: translateY(0) scale(1.04, 0.96);
		}
		100% {
			transform: translateY(0) scale(1, 1);
		}
	}

	.name {
		grid-area: name;
		align-self: baseline;
	}

	/* The words give way before the time beside them does. */
	.fact {
		grid-area: fact;
		align-self: baseline;
		display: flex;
		justify-content: flex-end;
		gap: 0.35em;
		min-width: 0;
	}

	.word {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.time {
		flex: none;
	}

	.task {
		grid-area: task;
	}

	.row:hover {
		background: var(--hover);
	}

	.row:focus-visible {
		outline-offset: -2px;
	}

	/* The selected row opens into the chat beside it, like a tab. */
	/* The row grows by the 8px gap and loses its 1px right border, so the extra padding keeps the text still. */
	.row.selected {
		width: 100%;
		padding-right: 17px;
		background: var(--surface);
		border-color: var(--rule);
		border-right: 0;
		border-radius: var(--radius-m) 0 0 var(--radius-m);
	}

	.name,
	.task,
	.fact {
		white-space: nowrap;
	}

	.name,
	.task {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.name {
		font-weight: 600;
	}

	.selected .name {
		color: var(--ink-strong);
	}

	.task {
		color: var(--faint);
		font-size: var(--text-s);
	}

	.fact {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.fact.waiting {
		color: var(--waiting);
	}

	.fact.stuck {
		color: var(--stuck);
	}

	.none {
		padding: 12px 8px;
		color: var(--faint);
	}
</style>
