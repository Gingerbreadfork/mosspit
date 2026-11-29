<script lang="ts">
	import { tick, untrack } from 'svelte';
	import {
		addHermesBot,
		app,
		newHermesConversation,
		openRemote,
		removeHermesBot,
		removeHermesConversation
	} from '$lib/app.svelte';
	import type { CommandError, HermesAgentView, HermesSectionView } from '$lib/core/index';
	import {
		attention,
		fieldAfterRefusal,
		filterRows,
		firstRows,
		keyToSend,
		needsYou,
		ownLine,
		sectionRows,
		SHOWN_AT_FIRST,
		sourceName,
		stateWord,
		whenActive,
		type SectionRow
	} from '$lib/hermes';
	import { listing, refresh, sections, setOpen } from '$lib/hermes.svelte';

	interface Props {
		section: HermesSectionView;
		/** The words in the rail's search box, which narrow an open section's rows by title. */
		filter: string;
		selectedId: string | null;
		onselect: (id: string) => void;
	}

	let { section, filter, selectedId, onselect }: Props = $props();

	/** The row or Hermes bot whose Remove is asking to be confirmed. */
	let asking = $state<string | null>(null);
	/** A refusal, shown under the row or Hermes bot it is about, or at the top for the section. */
	let problem = $state<{ at: string; text: string } | null>(null);
	/** The open add form. `fixed` names the Hermes bot whose key is being changed. */
	let form = $state<{ fixed: string | null } | null>(null);
	let handle = $state('');
	let key = $state('');
	let addError = $state('');
	let addBusy = $state(false);
	let handleInput = $state<HTMLInputElement>();
	let keyInput = $state<HTMLInputElement>();
	let addButton = $state<HTMLButtonElement>();
	let formElement = $state<HTMLFormElement>();
	let root = $state<HTMLElement>();

	const open = $derived(sections.open[section.backend] ?? false);
	const hasBots = $derived(section.agents.length > 1);
	const own = $derived(section.agents.flatMap((a) => a.conversations.map((c) => c.row)));
	const summary = $derived(attention(own));
	const count = $derived.by(() => {
		const lists = section.agents.map((a) => listing(section.backend, a.handle)?.items);
		return lists.some((items) => items) ? lists.reduce((n, items) => n + (items?.length ?? 0), 0) : null;
	});

	// Each agent's list is fetched when it is first seen, so a closed section can count it.
	$effect(() => {
		for (const agent of section.agents) {
			if (!untrack(() => listing(section.backend, agent.handle))) refresh(section.backend, agent.handle);
		}
	});

	function refreshAll() {
		for (const agent of section.agents) refresh(section.backend, agent.handle);
	}

	function toggle() {
		setOpen(section.backend, !open);
		if (!open) refreshAll();
	}

	function onfocus() {
		if (open) refreshAll();
	}

	function rowsOf(agent: HermesAgentView): SectionRow[] {
		const remote = listing(section.backend, agent.handle)?.items ?? [];
		return filterRows(sectionRows(agent.conversations, remote), filter);
	}

	const searching = $derived(filter.trim() !== '');

	/** Whether the search leaves anything of this agent's to show. */
	function shows(agent: HermesAgentView): boolean {
		return !searching || rowsOf(agent).length > 0;
	}

	// While searching, an open section with no matching row is left out altogether.
	const hidden = $derived(searching && open && !section.agents.some(shows));

	function isSelected(agent: HermesAgentView, row: SectionRow): boolean {
		if (row.kind === 'own') return row.id === selectedId;
		const r = app.remote;
		return !!r && r.backend === section.backend && r.handle === agent.handle && r.conversation.id === row.id;
	}

	function choose(agent: HermesAgentView, row: SectionRow) {
		asking = null;
		problem = null;
		if (row.kind === 'own') onselect(row.id);
		else openRemote(section.backend, agent.handle, row.view, { name: agent.name, look: agent.look });
	}

	async function startNew(agent: HermesAgentView) {
		problem = null;
		if (!open) setOpen(section.backend, true);
		try {
			await newHermesConversation(section.backend, agent.handle);
			await tick();
			document.getElementById('composer')?.focus();
		} catch (e) {
			problem = { at: 'section', text: (e as CommandError).message };
		}
	}

	async function remove(agent: HermesAgentView, id: string) {
		problem = null;
		asking = null;
		try {
			await removeHermesConversation(id);
			refresh(section.backend, agent.handle);
		} catch (e) {
			problem = { at: id, text: (e as CommandError).message };
		}
	}

	async function dropBot(agent: HermesAgentView) {
		problem = null;
		asking = null;
		try {
			await removeHermesBot(section.backend, agent.handle);
		} catch (e) {
			problem = { at: `bot:${agent.handle}`, text: (e as CommandError).message };
		}
	}

	/** Asks before removing, with the cursor on Keep. */
	async function ask(what: string) {
		asking = what;
		problem = null;
		await tick();
		root?.querySelector<HTMLElement>('[data-keep]')?.focus();
	}

	/** Opens the form to add a Hermes bot, or with `fixed` to change that bot's key. */
	async function startAdding(fixed: string | null = null) {
		form = { fixed };
		handle = fixed ?? '';
		key = '';
		addError = '';
		asking = null;
		await tick();
		(fixed === null ? handleInput : keyInput)?.focus();
	}

	/** Closes the form. Unless told not to, it puts the cursor back where the form was opened from. */
	async function stopAdding(refocus = true) {
		const fixed = form?.fixed ?? null;
		form = null;
		handle = '';
		key = '';
		addError = '';
		if (!refocus) return;
		await tick();
		if (fixed === null) addButton?.focus();
		else root?.querySelector<HTMLElement>(`[data-key="${CSS.escape(fixed)}"]`)?.focus();
	}

	// Moving on to anything outside the form closes it, and that thing still gets the click.
	function onelsewhere(event: Event) {
		if (!form || addBusy) return;
		if (event.target instanceof Node && formElement?.contains(event.target)) return;
		stopAdding(false);
	}

	async function add(event: SubmitEvent) {
		event.preventDefault();
		if (addBusy || !form) return;
		const fixed = form.fixed;
		addBusy = true;
		addError = '';
		try {
			await addHermesBot(section.backend, fixed ?? handle, keyToSend(key));
			await stopAdding();
		} catch (e) {
			const error = e as CommandError;
			addError = error.message;
			await tick();
			(fieldAfterRefusal(error.code, fixed !== null) === 'key' ? keyInput : handleInput)?.focus();
		} finally {
			addBusy = false;
		}
	}

	function onhandlekeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			stopAdding();
		}
	}
</script>

<svelte:window {onfocus} onpointerdown={onelsewhere} onfocusin={onelsewhere} />

{#snippet keyForm(fixed: string | null)}
	<form
		class="add"
		bind:this={formElement}
		onsubmit={add}
		aria-label={fixed === null ? 'Add a Hermes bot' : `Change ${fixed}'s key`}
	>
		{#if fixed === null}
			<label for="handle-{section.backend}">Its handle on this server</label>
			<div class="field">
				<input
					id="handle-{section.backend}"
					bind:this={handleInput}
					bind:value={handle}
					autocomplete="off"
					spellcheck="false"
					placeholder="researcher"
					onkeydown={onhandlekeydown}
					oninput={() => (addError = '')}
				/>
			</div>
		{/if}
		<label for="key-{section.backend}">Its API key</label>
		<div class="field">
			<input
				id="key-{section.backend}"
				type="password"
				bind:this={keyInput}
				bind:value={key}
				autocomplete="off"
				spellcheck="false"
				onkeydown={onhandlekeydown}
				oninput={() => (addError = '')}
			/>
		</div>
		<p class="hint">Leave empty if it uses the server's key.</p>
		<div class="buttons">
			<button type="submit" class="act" disabled={addBusy || (fixed === null && !handle.trim())}
				>{addBusy ? 'Checking…' : fixed === null ? 'Add' : 'Save key'}</button
			>
			<button type="button" class="act" onclick={() => stopAdding()}>Cancel</button>
		</div>
		{#if addError}
			<p class="problem" role="alert">{addError}</p>
		{/if}
	</form>
{/snippet}

{#snippet rows(agent: HermesAgentView)}
	{@const all = rowsOf(agent)}
	{@const list = listing(section.backend, agent.handle)}
	{@const key = `${section.backend}/${agent.handle}`}
	{@const { shown, hidden } = firstRows(all, sections.showAll[key] ?? false)}
	{#if shown.length > 0}
		<ul class:scrolls={(sections.showAll[key] ?? false) && all.length > SHOWN_AT_FIRST} aria-label="{agent.name} conversations">
			{#each shown as row (row.kind + row.id)}
				{@const selected = isSelected(agent, row)}
				<li class:own={row.kind === 'own'}>
					<button
						type="button"
						class="row"
						class:needs={row.kind === 'own' && needsYou(row.view.row.state)}
						class:selected
						aria-current={selected ? 'true' : undefined}
						onclick={() => choose(agent, row)}
					>
						<span class="title" class:untitled={!row.title}>{row.title || 'New conversation'}</span>
						{#if row.kind === 'own'}
							{@const state = stateWord(row.view.row.state)}
							{#if state}
								<span class="when {state.tone}">{state.text}</span>
							{:else}
								<span class="when" class:unread={row.view.row.state === 'done'}>
									{row.view.row.state === 'done' ? 'done' : whenActive(row.activeMs, app.now)}
								</span>
							{/if}
							<span class="from">{ownLine(row.view.continued_from)}</span>
						{:else}
							<span class="when">{whenActive(row.activeMs, app.now)}</span>
							<span class="from">{sourceName(row.view.source)}</span>
						{/if}
					</button>
					{#if problem?.at === row.id}
						<p class="said" role="alert">{problem.text}</p>
					{/if}
					{#if row.kind === 'own'}
						{#if asking === row.id}
							<div class="ask" role="group" aria-label="Remove {row.title || 'New conversation'}">
								<span>Remove from Mosspit?</span>
								<button type="button" class="act" onclick={() => remove(agent, row.id)}>Remove</button>
								<button type="button" class="act" data-keep onclick={() => (asking = null)}>Keep</button>
							</div>
						{:else}
							<button
								type="button"
								class="remove act"
								aria-label="Remove {row.title || 'New conversation'}"
								onclick={() => ask(row.id)}>Remove</button
							>
						{/if}
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
	{#if hidden > 0}
		<button type="button" class="line act" onclick={() => (sections.showAll[key] = true)}>Show all {all.length}</button>
	{/if}
	{#if list?.error}
		<p class="line problem">
			<span class="clip" title={list.error}>{list.unreachable ? "Couldn't reach the server." : list.error}</span>
			<button type="button" class="act" onclick={() => refresh(section.backend, agent.handle)}>Try again</button>
		</p>
	{:else if list?.loading && list.items === null}
		<p class="line quiet">Loading…</p>
	{:else if shown.length === 0 && list?.items && !searching}
		<p class="line quiet">No conversations yet.</p>
	{/if}
{/snippet}

{#if !hidden}
<section class="hermes" aria-label={section.label} bind:this={root}>
	<div class="head">
		<button type="button" class="disclosure" aria-expanded={open} onclick={toggle}>
			<span class="tri" aria-hidden="true">{open ? '▾' : '▸'}</span>
			<span class="label">{section.label}</span>
			{#if !open}
				{#if count !== null}
					<span class="count">{count}</span>
				{/if}
				{#each summary as a (a.text)}
					<span class="attn {a.tone}">{a.text}</span>
				{/each}
			{/if}
		</button>
		{#if open}
			<button type="button" class="act new" onclick={() => startNew(section.agents[0])} aria-label="New conversation with {section.label}"
				>New</button
			>
		{/if}
	</div>

	{#if open}
		<div class="body">
			{#if problem?.at === 'section'}
				<p class="said" role="alert">{problem.text}</p>
			{/if}
			{#each section.agents.filter(shows) as agent (agent.handle)}
				{#if agent.handle && hasBots}
					{@const n = listing(section.backend, agent.handle)?.items?.length}
					<div class="agent">
						<span class="name">{agent.name}</span>
						{#if n !== undefined}<span class="count">{n}</span>{/if}
						<span class="gap"></span>
						<span class="actions">
							<span class="agent-more">
								<button
									type="button"
									class="act"
									data-key={agent.handle}
									aria-label="Change {agent.name}'s key"
									onclick={() => startAdding(agent.handle)}>Key</button
								>
								<button
									type="button"
									class="act"
									aria-label="Remove {agent.name} from Mosspit"
									onclick={() => ask(`bot:${agent.handle}`)}>Remove</button
								>
							</span>
							<button type="button" class="act" onclick={() => startNew(agent)} aria-label="New conversation with {agent.name}"
								>New</button
							>
						</span>
					</div>
					{#if asking === `bot:${agent.handle}`}
						<p class="ask agent-ask" role="group" aria-label="Remove {agent.name} from Mosspit">
							<span>Remove {agent.name} from Mosspit? The server keeps it.</span>
							<button type="button" class="act" onclick={() => dropBot(agent)}>Remove</button>
							<button type="button" class="act" data-keep onclick={() => (asking = null)}>Keep</button>
						</p>
					{/if}
					{#if form?.fixed === agent.handle}
						{@render keyForm(agent.handle)}
					{/if}
					{#if problem?.at === `bot:${agent.handle}`}
						<p class="said agent-said" role="alert">{problem.text}</p>
					{/if}
				{/if}
				{@render rows(agent)}
			{/each}

			{#if form?.fixed === null}
				{@render keyForm(null)}
			{:else if !searching}
				<button bind:this={addButton} type="button" class="line act" onclick={() => startAdding()}>Add a Hermes bot</button>
			{/if}
		</div>
	{/if}
</section>
{/if}

<style>
	.hermes {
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
		font-size: var(--text-s);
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
	.when.unread {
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

	.act:hover:not(:disabled) {
		background: var(--hover);
		color: var(--ink);
	}

	.act:disabled {
		opacity: 0.5;
	}

	.new {
		min-height: var(--target);
	}

	.body {
		display: flex;
		flex-direction: column;
	}

	/* The Hermes bot's name, count and New on one line. Key and Remove cover the end of the
	   name while the heading is hovered or focused, so nothing moves when they show. */
	.agent {
		display: flex;
		align-items: baseline;
		gap: 8px;
		padding: 10px 2px 3px 26px;
		color: var(--faint);
		font-size: var(--text-s);
	}

	.actions {
		position: relative;
		display: flex;
		flex: none;
	}

	.agent-more {
		position: absolute;
		right: 100%;
		display: flex;
		background: var(--panel);
		opacity: 0;
		pointer-events: none;
	}

	.agent:hover .agent-more,
	.agent-more:focus-within {
		opacity: 1;
		pointer-events: auto;
	}

	.agent-ask {
		padding: 0 8px 4px 20px;
	}

	.agent-ask > span {
		padding: 0 6px;
	}

	.agent .name {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		color: var(--quiet);
	}

	.gap {
		flex: 1;
	}

	/* The list reaches the rail's edge, so a selected row can open into the chat even while it scrolls. */
	ul {
		list-style: none;
		padding: 0;
		margin-right: -8px;
	}

	ul.scrolls {
		max-height: calc(var(--list-row) * 8);
		overflow-x: hidden;
		overflow-y: auto;
	}

	li {
		position: relative;
		padding-right: 8px;
	}

	/* Text only, at the height of a bot row: the title and when on top, where it came from under it. */
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		grid-template-areas:
			'title when'
			'from from';
		align-content: center;
		column-gap: 10px;
		row-gap: 1px;
		width: 100%;
		min-height: var(--list-row);
		padding: 6px 8px 6px 26px;
		border: 1px solid transparent;
		border-radius: var(--radius-m);
		text-align: left;
		transition: background-color 120ms var(--ease);
	}

	.row:hover {
		background: var(--hover);
	}

	.row:focus-visible {
		outline-offset: -2px;
	}

	/* As with a bot, the selected row opens into the chat beside it. */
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

	.title.untitled {
		color: var(--quiet);
	}

	.when {
		grid-area: when;
		align-self: baseline;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.from {
		grid-area: from;
		color: var(--faint);
		font-size: var(--text-s);
	}

	/* Room for Remove is kept, so it never moves the text when it shows. */
	.own .from {
		padding-right: 64px;
	}

	.title,
	.when,
	.from {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* Shown on hover and to the keyboard, without taking or giving up room. */
	.remove {
		position: absolute;
		right: 14px;
		bottom: 7px;
		opacity: 0;
	}

	li:hover .remove,
	.remove:focus-visible {
		opacity: 1;
	}

	.ask {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 2px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	li > .ask {
		padding: 2px 8px 6px 20px;
	}

	li > .ask > span {
		padding: 0 6px;
	}

	.line {
		align-self: stretch;
		display: flex;
		align-items: baseline;
		gap: 4px;
		min-height: var(--row-s);
		padding: 3px 8px 3px 26px;
		font-size: var(--text-s);
		text-align: left;
	}

	button.line {
		padding-left: 20px;
		margin-left: 6px;
		align-self: flex-start;
	}

	.quiet {
		color: var(--faint);
	}

	.said {
		padding: 2px 8px 6px 26px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.agent-said {
		padding-top: 0;
	}

	.problem {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.clip {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.add {
		display: flex;
		flex-direction: column;
		gap: 4px;
		padding: 6px 8px 6px 26px;
		font-size: var(--text-s);
		color: var(--quiet);
	}

	.hint {
		color: var(--faint);
	}

	.buttons {
		display: flex;
		gap: 2px;
		margin-left: -6px;
	}

	.field {
		display: flex;
		align-items: center;
		gap: 2px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		padding: 0 2px 0 8px;
		min-height: var(--target);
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
</style>
