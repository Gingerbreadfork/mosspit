<script lang="ts">
	import { tick, type Snippet } from 'svelte';
	import {
		allRows,
		app,
		deleteGroup,
		newGroup,
		orderGroups,
		renameGroup,
		scheduleOf,
		sectionOf as hermesRowOf,
		setBotGroup,
		toError
	} from '$lib/app.svelte';
	import { fact, requestFact } from '$lib/core/fact';
	import type { BotView, GroupView, ScheduleView } from '$lib/core/index';
	import { alive, noteProgress } from '$lib/critter/alive.svelte';
	import Critter from '$lib/critter/Critter.svelte';
	import { stage } from '$lib/critter/smooth';
	import * as ticker from '$lib/critter/ticker';
	import { motion } from '$lib/motion.svelte';
	import GroupHead from './GroupHead.svelte';
	import GroupMenu from './GroupMenu.svelte';
	import GroupNameInput from './GroupNameInput.svelte';
	import HermesSection from './HermesSection.svelte';
	import SchedulesSection from './SchedulesSection.svelte';
	import { GROUPS, inGroup, moodOf } from '$lib/types';
	import { arrange, matches, moved, NO_GROUP, sectionOf, storedFolds, storeFolds, waitingLine } from '$lib/groups';
	import { filterRows, sectionRows } from '$lib/hermes';
	import { listing } from '$lib/hermes.svelte';
	import { storedSchedulesOpen } from '$lib/schedules';
	import { faces } from '$lib/ui.svelte';

	interface Props {
		bots: BotView[];
		/** The groups the person made, in their order. With none the list is laid out by state. */
		groups: GroupView[];
		selectedId: string | null;
		/** Shows a chat. With `toComposer` false the cursor stays in the list. */
		onselect: (id: string, toComposer?: boolean) => void;
		/** Puts the cursor in the message box of the chat on screen. */
		oncompose: () => void;
		onnew: () => void;
		/** Starts a new bot in a group. */
		onnewin: (group: string) => void;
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
		groups,
		selectedId,
		onselect,
		oncompose,
		onnew,
		onnewin,
		schedules,
		scheduleId,
		onselectschedule,
		onnewschedule,
		oninbox,
		foot
	}: Props = $props();

	/** Where a dragged bot is dropped to start a group of its own. */
	const NEW = '+new';
	/** How far the pointer travels before a press becomes a drag. */
	const DRAG_START = 6;
	/** How near the list's top or bottom a drag scrolls it, and by how much each time. */
	const EDGE = 36;
	const STEP = 12;

	type Drag =
		| { kind: 'bot'; id: string; name: string; from: string; over: string | null }
		| { kind: 'group'; id: string; name: string; to: number | null };

	let filter = $state('');
	let schedulesOpen = $state(storedSchedulesOpen());
	let folds = $state(storedFolds());
	let filterInput = $state<HTMLInputElement>();
	let list = $state<HTMLDivElement>();
	let blocks = $state<HTMLDivElement>();
	const rows = $state<Record<string, HTMLButtonElement>>({});
	/** The new group being named, and the bot that goes in it when one was dropped on it. */
	let naming = $state<{ bot: string | null } | null>(null);
	let menu = $state<{ id: string; x: number; y: number } | null>(null);
	let drag = $state<Drag | null>(null);
	let ghost = $state({ x: 0, y: 0 });
	let pressed: { kind: 'bot' | 'group'; id: string; name: string; x: number; y: number } | null = null;
	/** True from the start of a drag until the next press, so the click that ends it does nothing. */
	let dragged = false;
	let scrolling: ReturnType<typeof setInterval> | undefined;
	let scrollBy = 0;

	const searching = $derived(filter.trim() !== '');
	const grouped = $derived(groups.length > 0);
	const visible = $derived(bots.filter((b) => matches(b, groups, filter)));
	const menuBot = $derived(menu ? bots.find((b) => b.id === menu?.id) : undefined);

	/** What each waiting row is asked, by the row's id. The oldest request stands for the row. */
	const asked = $derived(new Map([...app.pending].reverse().map((p) => [p.bot, p.request])));

	/** Where a waiting row outside the bot list lives: its schedule, or its Hermes server and title. */
	function whereLine(row: BotView): string {
		const schedule = scheduleOf(row.id);
		if (schedule) return `Schedule · ${schedule.name}`;
		const label = hermesRowOf(row.id)?.section.label ?? '';
		return label && label !== row.name ? `${label} · ${row.title}` : row.title;
	}

	// A schedule's run or a Hermes conversation that waits is listed with the waiting bots.
	const elsewhere = $derived.by(() => {
		const own = new Set(bots.map((b) => b.id));
		const ids = [...new Set(app.pending.map((p) => p.bot))].filter((id) => !own.has(id));
		const all = allRows();
		const q = filter.trim().toLowerCase();
		return ids
			.map((id) => all.find((row) => row.id === id))
			.filter((row): row is BotView => row !== undefined)
			.filter((row) => !q || `${row.name} ${whereLine(row)}`.toLowerCase().includes(q));
	});

	const states = $derived(
		GROUPS.map((g) => ({
			label: g.label,
			waiting: g.label === GROUPS[0].label,
			bots: visible.filter((b) => inGroup(g.states, b.state))
		})).filter((g) => g.bots.length > 0 || (g.waiting && elsewhere.length > 0))
	);

	// While a bot is dragged out of a group there is always somewhere to drop it for none.
	const arranged = $derived(
		arrange(bots, groups, {
			filter,
			folded: folds,
			selectedId,
			keepNoGroup: drag?.kind === 'bot' && drag.from !== NO_GROUP
		})
	);
	const showWaiting = $derived(arranged.waiting.length > 0 || elsewhere.length > 0);
	const insertAt = $derived(drag?.kind === 'group' ? drag.to : null);

	// One line stands for the whole rail when a search finds nothing anywhere it looks.
	const nothingMatches = $derived.by(() => {
		const q = filter.trim().toLowerCase();
		if (!q || visible.length > 0) return false;
		if (schedules.some((s) => s.name.toLowerCase().includes(q))) return false;
		return !app.hermes.some((section) =>
			section.agents.some(
				(a) => filterRows(sectionRows(a.conversations, listing(section.backend, a.handle)?.items ?? []), filter).length > 0
			)
		);
	});

	const order = $derived(
		(grouped
			? [...arranged.waiting, ...elsewhere, ...arranged.sections.flatMap((s) => s.bots)]
			: states.flatMap((g) => (g.waiting ? [...g.bots, ...elsewhere] : g.bots))
		).map((b) => b.id)
	);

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

	// A heading's question or a name field moves the rows under it too.
	$effect(() => {
		if (!blocks) return;
		const watcher = new ResizeObserver(remeasure);
		watcher.observe(blocks);
		return () => watcher.disconnect();
	});

	function toggle(id: string) {
		if (searching || dragged) return;
		folds = folds.includes(id) ? folds.filter((x) => x !== id) : [...folds, id];
		storeFolds(folds);
	}

	function refused(error: unknown) {
		app.lastError = toError(error).message;
	}

	function put(bot: string, section: string): Promise<void> {
		return setBotGroup(bot, section === NO_GROUP ? null : section).then(() => {}, refused);
	}

	/** Makes the group being named, and puts in it the bot that was dropped to start it. */
	async function createGroup(name: string) {
		const group = await newGroup(name);
		const bot = naming?.bot;
		naming = null;
		if (bot) put(bot, group.id);
	}

	function shift(id: string, by: -1 | 1) {
		const ids = groups.map((g) => g.id);
		const from = ids.indexOf(id);
		const to = from + by;
		if (from < 0 || to < 0 || to >= ids.length) return;
		[ids[from], ids[to]] = [ids[to], ids[from]];
		orderGroups(ids).catch(refused);
	}

	function openMenu(bot: BotView, x?: number, y?: number) {
		const box = rows[bot.id]?.getBoundingClientRect();
		const inside = box && x !== undefined && y !== undefined && x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
		// Opened from the keyboard, the menu hangs from the row.
		menu = inside ? { id: bot.id, x: x!, y: y! } : { id: bot.id, x: (box?.left ?? 0) + 56, y: (box?.bottom ?? 0) - 8 };
	}

	function closeMenu(refocus: boolean) {
		const id = menu?.id;
		menu = null;
		if (refocus && id) rows[id]?.focus();
	}

	// The row is drawn again under its new group, so the cursor is put back on it afterwards.
	async function chooseGroup(bot: BotView, section: string) {
		closeMenu(true);
		if (section === sectionOf(bot, groups)) return;
		await put(bot.id, section);
		await tick();
		rows[bot.id]?.focus();
	}

	async function createGroupFor(bot: BotView, name: string) {
		const group = await newGroup(name);
		await setBotGroup(bot.id, group.id);
		menu = null;
		await tick();
		rows[bot.id]?.focus();
	}

	// A press on a row or a group's heading becomes a drag once the pointer has travelled.
	function press(event: PointerEvent, kind: 'bot' | 'group', id: string, name: string) {
		dragged = false;
		if (event.button !== 0 || event.pointerType === 'touch') return;
		if (kind === 'group' && searching) return;
		pressed = { kind, id, name, x: event.clientX, y: event.clientY };
	}

	function ondragmove(event: PointerEvent) {
		if (!pressed) return;
		if (!drag) {
			if (Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) < DRAG_START) return;
			const bot = bots.find((b) => b.id === pressed?.id);
			dragged = true;
			menu = null;
			drag =
				pressed.kind === 'bot'
					? { kind: 'bot', id: pressed.id, name: pressed.name, from: bot ? sectionOf(bot, groups) : NO_GROUP, over: null }
					: { kind: 'group', id: pressed.id, name: pressed.name, to: null };
		}
		ghost = { x: event.clientX, y: event.clientY };
		aim();
		scrollNear(event.clientY);
	}

	/** Works out what the pointer is over: a section for a bot, a place in the order for a group. */
	function aim() {
		if (!drag || !list) return;
		if (drag.kind === 'bot') {
			const under = document.elementFromPoint(ghost.x, ghost.y)?.closest<HTMLElement>('[data-drop]');
			const over = under && list.contains(under) ? (under.dataset.drop ?? null) : null;
			drag.over = over === drag.from ? null : over;
			return;
		}
		const heads = [...list.querySelectorAll<HTMLElement>('[data-group]')];
		const before = heads.findIndex((el) => {
			const box = el.getBoundingClientRect();
			return ghost.y < box.top + box.height / 2;
		});
		const to = before < 0 ? heads.length : before;
		const from = groups.findIndex((g) => g.id === drag?.id);
		drag.to = to === from || to === from + 1 ? null : to;
	}

	function scrollNear(y: number) {
		const box = list?.getBoundingClientRect();
		scrollBy = !box ? 0 : y < box.top + EDGE ? -STEP : y > box.bottom - EDGE ? STEP : 0;
		if (scrollBy === 0) {
			clearInterval(scrolling);
			scrolling = undefined;
			return;
		}
		scrolling ??= setInterval(() => {
			if (list) list.scrollTop += scrollBy;
			aim();
		}, 16);
	}

	function endDrag() {
		pressed = null;
		drag = null;
		clearInterval(scrolling);
		scrolling = undefined;
	}

	function ondragend() {
		const done = drag;
		endDrag();
		if (!done) return;
		if (done.kind === 'bot') {
			if (done.over === NEW) naming = { bot: done.id };
			else if (done.over !== null) put(done.id, done.over);
		} else if (done.to !== null) {
			orderGroups(moved(groups.map((g) => g.id), done.id, done.to)).catch(refused);
		}
	}

	function ondragkeydown(event: KeyboardEvent) {
		if (event.key !== 'Escape' || !drag) return;
		event.preventDefault();
		endDrag();
	}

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
		} else if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
			event.preventDefault();
			const bot = bots.find((b) => b.id === id);
			if (bot) openMenu(bot);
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

<svelte:window
	onpointermove={ondragmove}
	onpointerup={ondragend}
	onpointercancel={endDrag}
	onblur={endDrag}
	onkeydown={ondragkeydown}
/>

{#snippet factOf(row: BotView)}
	{@const f = fact(row, app.now)}
	{@const ask = row.state === 'waiting' ? requestFact(asked.get(row.id)) : null}
	<span class="fact {f.tone}"
		><span class="word" class:code={ask?.code}>{ask?.text ?? f.text}</span>{#if f.time}<span class="time">{f.time}</span
			>{/if}</span
	>
{/snippet}

{#snippet rowsOf(shown: BotView[], apart: boolean)}
	<ul>
		{#each shown as bot (bot.id)}
			{@const mood = moodOf(bot, bot.id in alive.cheers)}
			<li>
				<button
					bind:this={rows[bot.id]}
					type="button"
					class="row"
					class:selected={bot.id === selectedId}
					class:lifted={drag?.kind === 'bot' && drag.id === bot.id}
					tabindex={bot.id === tabStop ? 0 : -1}
					aria-current={bot.id === selectedId ? 'true' : undefined}
					onclick={() => {
						if (dragged) return;
						// A newly chosen bot hops when the choice lands; the chosen one hops now.
						if (motion.choice === 'steps' || bot.id === selectedId) hop(bot.id);
						onselect(bot.id);
					}}
					onkeydown={(e) => onrowkeydown(e, bot.id)}
					onpointerdown={(e) => press(e, 'bot', bot.id, bot.name)}
					oncontextmenu={(e) => {
						e.preventDefault();
						openMenu(bot, e.clientX, e.clientY);
					}}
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
						<Critter name={bot.look} {mood} size={faces().list} bot={bot.id} lively />
					</span>
					<span class="name">{bot.name}</span>
					{@render factOf(bot)}
					<span class="task">{(apart ? waitingLine(bot, groups) : bot.role || bot.title) || 'No messages yet'}</span>
				</button>
			</li>
		{/each}
	</ul>
{/snippet}

{#snippet rowsElsewhere()}
	<ul>
		{#each elsewhere as row (row.id)}
			<li>
				<button
					bind:this={rows[row.id]}
					type="button"
					class="row"
					class:selected={row.id === selectedId}
					tabindex={row.id === tabStop ? 0 : -1}
					aria-current={row.id === selectedId ? 'true' : undefined}
					onclick={() => onselect(row.id)}
					onkeydown={(e) => onrowkeydown(e, row.id)}
				>
					<span class="face"><Critter name={row.look} mood={moodOf(row, false)} size={faces().list} /></span>
					<span class="name">{row.name}</span>
					{@render factOf(row)}
					<span class="task">{whereLine(row)}</span>
				</button>
			</li>
		{/each}
	</ul>
{/snippet}

{#snippet stateBlock(label: string, waiting: boolean, shown: BotView[])}
	<section aria-label={label}>
		<h2>
			{#if waiting && app.pending.length > 0}
				<button
					type="button"
					class="inbox"
					title="Show every request waiting on you. Ctrl+J goes to the next one."
					aria-label={app.pending.length === 1
						? 'Show the request waiting on you'
						: `Show all ${app.pending.length} requests waiting on you`}
					onclick={oninbox}>{label}</button
				>
			{:else}
				<span>{label}</span>
			{/if}
			{#if waiting}
				{#if app.pending.length > 0}<span>{app.pending.length}</span>{/if}
			{:else if shown.length > 0}
				<span>{shown.length}</span>
			{/if}
		</h2>
		{@render rowsOf(shown, waiting && grouped)}
		{#if waiting && elsewhere.length > 0}
			{@render rowsElsewhere()}
		{/if}
	</section>
{/snippet}

<nav class="rail" class:dragging={drag !== null} aria-label="Bots" {onpointermove} onpointerleave={leave}>
	<div class="list" bind:this={list} onscroll={remeasure}>
		<div class="top">
			<label class="field">
				<span class="visually-hidden">Find</span>
				<input bind:this={filterInput} bind:value={filter} placeholder="Find" onkeydown={onfilterkeydown} />
				<kbd>Ctrl+K</kbd>
			</label>
			<button class="new" type="button" onclick={onnew}>New <kbd>Ctrl+N</kbd></button>
		</div>

		<div bind:this={blocks}>
			{#if grouped}
				{#if showWaiting}
					{@render stateBlock(GROUPS[0].label, true, arranged.waiting)}
				{/if}
				{#each arranged.sections as section, i (section.id)}
					{@const own = section.id !== NO_GROUP}
					<section
						class="group"
						class:over={drag?.kind === 'bot' && drag.over === section.id}
						class:lifted={drag?.kind === 'group' && drag.id === section.id}
						class:before={insertAt === i}
						class:after={insertAt === groups.length && i === groups.length - 1}
						data-drop={section.id}
						data-group={own ? section.id : undefined}
						aria-label={section.name}
					>
						<GroupHead
							{section}
							{own}
							dragging={drag !== null}
							ontoggle={() => toggle(section.id)}
							onnew={() => onnewin(section.id)}
							onrename={async (name) => void (await renameGroup(section.id, name))}
							ondelete={() => deleteGroup(section.id)}
							onshift={(by) => shift(section.id, by)}
							ongrab={(e) => press(e, 'group', section.id, section.name)}
						/>
						{#if section.bots.length > 0}
							{@render rowsOf(section.bots, false)}
						{:else if own && section.total === 0 && !section.folded}
							<p class="hint">No bots here yet. Drag one in.</p>
						{:else if own && !section.folded && section.waiting === section.total}
							<p class="hint">
								{section.total === 1 ? 'Its bot is waiting, above.' : section.total === 2 ? 'Both are waiting, above.' : `All ${section.total} are waiting, above.`}
							</p>
						{/if}
					</section>
				{/each}
			{:else}
				{#each states as state (state.label)}
					{@render stateBlock(state.label, state.waiting, state.bots)}
				{/each}
			{/if}
			{#if nothingMatches}
				<p class="none">Nothing matches "{filter.trim()}".</p>
			{/if}

			{#if !searching && bots.length > 0}
				<div class="more" class:naming={naming !== null} class:over={drag?.kind === 'bot' && drag.over === NEW} data-drop={NEW}>
					{#if naming}
						<GroupNameInput label="New group" oncommit={createGroup} oncancel={() => (naming = null)} />
					{:else}
						<button type="button" class="add" onclick={() => (naming = { bot: null })}>New group</button>
					{/if}
				</div>
			{/if}
		</div>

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

{#if menu && menuBot}
	<GroupMenu
		bot={menuBot}
		{groups}
		at={menu}
		onchoose={(section) => chooseGroup(menuBot, section)}
		oncreate={(name) => createGroupFor(menuBot, name)}
		onclose={closeMenu}
	/>
{/if}

{#if drag}
	<div class="ghost" aria-hidden="true" style:transform="translate({ghost.x + 14}px, {ghost.y + 12}px)">{drag.name}</div>
{/if}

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
		/* The name keeps its width up to a share of the row, and the fact takes what is left. */
		grid-template-columns: var(--face-list) fit-content(50%) minmax(0, 1fr);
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

	.word.code {
		font-family: var(--font-mono);
		font-size: var(--code);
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

	/* A group is a heading you can fold with its bots under it. */
	.group {
		position: relative;
		margin-top: 8px;
		border-radius: var(--radius-m) 0 0 var(--radius-m);
	}

	.hint {
		margin-right: 8px;
		padding: 2px 8px 6px 26px;
		color: var(--faint);
		font-size: var(--text-s);
	}

	/* Where a dragged bot would land: a frame around the whole group, clear of the rail's edge. */
	.group.over::after,
	.more.over::after {
		content: '';
		position: absolute;
		inset: -3px 8px -3px 0;
		border: 1px solid var(--live);
		border-radius: var(--radius-m);
		background: color-mix(in srgb, var(--live) 8%, transparent);
		pointer-events: none;
	}

	.more.over::after {
		inset: 0;
	}

	/* Where a dragged group would land. */
	.group.before::before,
	.group.after::after {
		content: '';
		position: absolute;
		left: 0;
		right: 8px;
		height: 2px;
		border-radius: 1px;
		background: var(--live);
	}

	.group.before::before {
		top: -5px;
	}

	.group.after::after {
		bottom: -5px;
	}

	.lifted {
		opacity: 0.45;
	}

	.more {
		position: relative;
		display: flex;
		margin: 8px 8px 0 0;
		border-radius: var(--radius-m);
	}

	/* The name field starts where the headings' names do. */
	.more.naming {
		padding-left: 19px;
	}

	.add {
		flex: 1;
		min-height: var(--target);
		padding: 0 8px 0 26px;
		border-radius: var(--radius-m);
		color: var(--faint);
		font-size: var(--text-s);
		text-align: left;
	}

	.add:hover {
		background: var(--hover);
		color: var(--ink);
	}

	.rail.dragging {
		user-select: none;
		cursor: grabbing;
	}

	.rail.dragging :global(button) {
		cursor: grabbing;
	}

	/* Only the frame says where a drop would land, so nothing under the pointer lights up. */
	.rail.dragging .row:not(.selected):hover,
	.rail.dragging :global(.disclosure:hover) {
		background: none;
	}

	/* The name of what is dragged, beside the pointer. It never takes the pointer itself. */
	.ghost {
		position: fixed;
		top: 0;
		left: 0;
		z-index: 30;
		max-width: 220px;
		padding: 2px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--panel);
		color: var(--ink);
		font-size: var(--text-s);
		font-weight: 600;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
		pointer-events: none;
		will-change: transform;
	}
</style>
