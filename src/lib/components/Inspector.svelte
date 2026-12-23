<script lang="ts">
	import { tick } from 'svelte';
	import { getIdentity } from '$lib/app.svelte';
	import { isUnencrypted } from '$lib/core/address';
	import { commandLine, noScheduleLine, unpricedLine } from '$lib/agents';
	import { ACCESS_CHOICES, folderLabel } from '$lib/codex';
	import { capabilitySentences, kindName } from '$lib/core/capabilities';
	import { costWords, needsPrice, spendText, tokenCount, turnTime, unpricedModel } from '$lib/core/cost';
	import { prefs } from '$lib/prefs.svelte';
	import type {
		BackendView,
		BotView,
		CommandError,
		IdentityView,
		RequestLogView,
		RunView,
		ScheduleView,
		SpendView,
		TurnUsageView
	} from '$lib/core/index';
	import { endingTone, endingWords, lateWords, newestLine, runTime, whenWords, ruleInLine } from '$lib/schedules';
	import Critter from '$lib/critter/Critter.svelte';
	import { faces } from '$lib/ui.svelte';
	import Abilities from './Abilities.svelte';
	import ConversationHistory from './ConversationHistory.svelte';

	/** The schedule on screen, with its runs. */
	interface Scheduled {
		view: ScheduleView;
		runs: RunView[];
		/** How many runs there have been, which can be more than are listed. */
		count: number;
		total: SpendView | null;
		loaded: boolean;
		error: string;
		/** The conversation on screen, when a run's is. */
		shown: string | null;
		hour12: boolean;
		onopenrun: (run: RunView) => void;
		/** Lists more runs, going further back. */
		onolder: () => Promise<void>;
		onedit: () => void;
	}

	interface Props {
		bot: BotView;
		/** A bot's conversation, a Hermes section conversation, a schedule's run, or one held elsewhere. */
		kind?: 'bot' | 'section' | 'remote' | 'schedule';
		scheduled?: Scheduled | null;
		/** A bot's schedules, listed on its About tab. */
		schedules?: ScheduleView[];
		onopenschedule?: (id: string) => void;
		onnewschedule?: () => void;
		/** Where a Hermes conversation came from, in plain words. */
		origin?: string;
		backend: BackendView | undefined;
		/** The bot's turns, newest first. */
		turns: TurnUsageView[];
		total: SpendView | null;
		/** The bot's spend across all its conversations. */
		allTotal: SpendView | null;
		/** Why the turns couldn't be loaded. */
		error: string;
		/** The bot's requests, newest first. */
		requests: RequestLogView[];
		requestsError: string;
		/** Counts saved edits, so the About tab reloads the identity after one. */
		edits: number;
		/** Whether the open conversation has nothing in it yet. */
		empty: boolean;
		/** Opens the bot editor. */
		onedit: () => void;
		/** Opens the Prices dialog with a model filled in. */
		onsetprice: (model: string) => void;
		/** Records that a model runs on the person's own hardware, at no price per token. */
		onownhardware: (model: string) => Promise<void>;
	}

	let {
		bot,
		kind = 'bot',
		scheduled = null,
		schedules = [],
		onopenschedule,
		onnewschedule,
		origin = '',
		backend,
		turns,
		total,
		allTotal,
		error,
		requests,
		requestsError,
		edits,
		empty,
		onedit,
		onsetprice,
		onownhardware
	}: Props = $props();

	type Tab = 'Runs' | 'History' | 'Cost' | 'Requests' | 'About';

	/** A bot on a Claude Code account that pays per token has no plan to cover its turns. */
	const claudePlan = $derived(
		backend?.kind === 'claude_code' && turns.length > 0 && turns.every((turn) => turn.cost.type === 'subscription')
	);
	/** A bot on a ChatGPT subscription or a Claude plan, whose turns the plan covers. */
	const onPlan = $derived(backend?.kind === 'codex' || claudePlan);
	const planName = $derived(backend?.kind === 'codex' ? 'ChatGPT' : 'Claude');
	/** The agent a bot runs on, whose own plan or billing covers the turns it reports no price for. */
	const agent = $derived(backend?.kind === 'acp' ? backend.acp : null);
	const agentName = $derived(agent?.name || 'The agent');
	const agentUnpriced = $derived(agent !== null && turns.some((turn) => turn.cost.type === 'subscription'));
	// A Hermes conversation has no history of its own to switch between, and one held elsewhere
	// has nothing kept here yet. A schedule lists its runs, and before any run has nothing else.
	const tabs = $derived.by<readonly Tab[]>(() => {
		if (kind === 'schedule') return scheduled?.shown ? ['Runs', 'Cost', 'Requests', 'About'] : ['Runs', 'About'];
		if (kind === 'bot') return ['History', 'Cost', 'Requests', 'About'];
		return kind === 'section' ? ['Cost', 'Requests', 'About'] : ['About'];
	});

	let chosen = $state<Tab>('History');
	const tab = $derived(tabs.includes(chosen) ? chosen : tabs[0]);
	// With prices hidden the first tab only lists token counts.
	const tabLabel = (t: Tab) => (t === 'Cost' && !prefs.showPrices ? 'Usage' : t);
	const buttons = $state<Partial<Record<Tab, HTMLButtonElement>>>({});

	const unpriced = $derived(unpricedModel(turns));
	let saving = $state(false);
	let priceError = $state('');

	async function ownHardware(model: string) {
		saving = true;
		priceError = '';
		try {
			await onownhardware(model);
		} catch (error) {
			priceError = error instanceof Error ? error.message : String(error);
		} finally {
			saving = false;
		}
	}

	let identity = $state<IdentityView | null>(null);
	/** The bot `identity` belongs to. */
	let identityFor = $state('');
	let identityError = $state('');
	let showAll = $state(false);
	let clamped = $state(false);
	let instructionsText = $state<HTMLElement>();

	// Loads the identity while the About tab shows, and again after the bot is edited.
	$effect(() => {
		if (tab !== 'About' || kind !== 'bot') return;
		const id = bot.id;
		void edits;
		let current = true;
		getIdentity(id).then(
			(view) => {
				if (!current) return;
				identity = view;
				identityFor = id;
				identityError = '';
			},
			(e) => {
				if (current) identityError = (e as CommandError).message;
			}
		);
		return () => {
			current = false;
		};
	});

	// The row is a new object whenever any bot changes, so only another id folds the instructions.
	const botId = $derived(bot.id);
	$effect(() => {
		void botId;
		showAll = false;
	});

	// "Show all" is offered only when the clamp hides something.
	$effect(() => {
		void shown?.instructions;
		const el = instructionsText;
		if (!el || showAll) return;
		tick().then(() => (clamped = el.scrollHeight > el.clientHeight + 1));
	});

	const shown = $derived(identityFor === bot.id ? identity : null);
	const showBotTotal = $derived(prefs.showPrices && bot.conversations > 1);

	let runList = $state<HTMLUListElement>();

	/** Lists more runs. They push the button down, so the focus goes to the first of them. */
	async function showOlder() {
		const listed = scheduled?.runs.length ?? 0;
		await scheduled?.onolder();
		await tick();
		runList?.querySelector<HTMLElement>(`li:nth-child(n + ${listed + 1}) button`)?.focus({ preventScroll: true });
	}

	function onkeydown(event: KeyboardEvent) {
		const i = tabs.indexOf(tab);
		const moves: Record<string, Tab | undefined> = {
			ArrowRight: tabs[(i + 1) % tabs.length],
			ArrowLeft: tabs[(i - 1 + tabs.length) % tabs.length],
			Home: tabs[0],
			End: tabs[tabs.length - 1]
		};
		const to = moves[event.key];
		if (to) {
			event.preventDefault();
			chosen = to;
			buttons[to]?.focus();
		}
	}
</script>

{#snippet runLine(run: RunView, late: string | null, hour12: boolean)}
	<span class="line">
		<span class="when">{runTime(run.at_ms, Date.now(), hour12)}{run.manual ? ', run by hand' : ''}</span>
		{#if run.spend && prefs.showPrices && run.spend.known > 0}
			<span class="when">{run.spend.known_text}</span>
		{/if}
	</span>
	<span class="ending {endingTone(run)}">{endingWords(run)}</span>
	{#if late}
		<span class="quiet small">{late}</span>
	{/if}
{/snippet}

{#snippet abilities()}
	<!-- An agent's tools are its own, so there is nothing of Mosspit's to list. -->
	{#if backend && backend.kind !== 'acp'}
		{#key `${backend.id}/${bot.handle}`}
			<Abilities name={bot.name} backend={backend.id} handle={bot.handle} chat={backend.kind !== 'hermes'} />
		{/key}
	{/if}
{/snippet}

<aside class="insp" aria-label="Inspector">
	<div class="tabs" role="tablist" aria-label="Inspector views" tabindex="-1" {onkeydown}>
		{#each tabs as t (t)}
			<button
				bind:this={buttons[t]}
				type="button"
				role="tab"
				id="insp-tab-{t}"
				aria-controls="insp-panel"
				aria-selected={tab === t}
				tabindex={tab === t ? 0 : -1}
				class:on={tab === t}
				onclick={() => (chosen = t)}>{tabLabel(t)}</button
			>
		{/each}
	</div>
	<div class="body" role="tabpanel" id="insp-panel" aria-labelledby="insp-tab-{tab}">
		{#if tab === 'Runs' && scheduled}
			{#if scheduled.error}
				<p class="note" role="alert">{scheduled.error}</p>
			{:else if scheduled.loaded && scheduled.runs.length === 0}
				<p class="empty">
					{scheduled.view.next_due_ms === null
						? 'No runs yet.'
						: `No runs yet. The first is ${whenWords(scheduled.view.next_due_ms, Date.now(), scheduled.hour12)}.`}
				</p>
			{:else}
				<ul class="runs" bind:this={runList}>
					{#each scheduled.runs as run (run.id)}
						{@const late = lateWords(run, scheduled.hour12)}
						{@const opened = run.row !== null && run.row.id === scheduled.shown}
						<li class:opened>
							{#if run.row}
								<button
									type="button"
									class="run"
									aria-current={opened ? 'true' : undefined}
									onclick={() => scheduled.onopenrun(run)}
								>
									{@render runLine(run, late, scheduled.hour12)}
								</button>
							{:else}
								<div class="run">{@render runLine(run, late, scheduled.hour12)}</div>
							{/if}
						</li>
					{/each}
				</ul>
				{#if scheduled.count > scheduled.runs.length}
					<div class="older">
						<p class="note">{newestLine(scheduled.runs.length, scheduled.count)}</p>
						<button type="button" class="btn" onclick={showOlder}>Show older</button>
					</div>
				{/if}
				{#if scheduled.total && prefs.showPrices && (scheduled.total.known > 0 || scheduled.total.unknown_turns > 0)}
					<p class="total foot">{spendText('All runs', scheduled.total)}</p>
				{/if}
			{/if}
		{:else if tab === 'History'}
			<ConversationHistory {bot} {empty} />
		{:else if tab === 'Cost'}
			{#if error}
				<p class="note" role="alert">{error}</p>
			{:else if turns.length === 0}
				<p class="empty">No turns yet.</p>
				{#if showBotTotal && allTotal}
					<p class="total all">{spendText('All conversations', allTotal)}</p>
				{/if}
			{:else}
				{#if onPlan}
					<p class="total">Included in your {planName} plan.</p>
				{:else if agent}
					{#if total && prefs.showPrices && total.known > 0}
						<p class="total" class:paired={showBotTotal && allTotal !== null}>{spendText('Total', total)}</p>
					{/if}
				{:else if total && prefs.showPrices}
					<p class="total" class:paired={showBotTotal && allTotal !== null}>{spendText('Total', total)}</p>
				{/if}
				{#if showBotTotal && allTotal && !onPlan}
					<p class="total all">{spendText('All conversations', allTotal)}</p>
				{/if}
				{#if agentUnpriced}
					<p class="total all note">{unpricedLine(agentName)}</p>
				{/if}
				{#if unpriced !== undefined && prefs.showPrices}
					<div class="missing">
						<p>No price is set for {unpriced ?? "this bot's model"}.</p>
						<div class="choices">
							<button type="button" class="btn" onclick={() => onsetprice(unpriced ?? '')}>Set a price</button>
							{#if unpriced}
								<button type="button" class="btn" disabled={saving} onclick={() => ownHardware(unpriced)}>
									It runs on my own hardware
								</button>
							{/if}
						</div>
						{#if priceError}
							<p class="note" role="alert">{priceError}</p>
						{/if}
					</div>
				{/if}
				<table class="turns">
					<thead>
						<tr>
							<th scope="col" class="time">Time</th>
							<th scope="col" class="num">In</th>
							<th scope="col" class="num">Out</th>
							{#if prefs.showPrices && !onPlan}
								<th scope="col" class="num">Cost</th>
							{/if}
						</tr>
					</thead>
					<tbody>
						{#each turns as turn, i (i)}
							<tr>
								<td class="time">{turnTime(turn.at_ms, Date.now())}</td>
								<td class="num">{tokenCount(turn.usage.input_tokens)}</td>
								<td class="num">{tokenCount(turn.usage.output_tokens)}</td>
								{#if prefs.showPrices && !onPlan}
									<td class="num cost" class:faint={needsPrice(turn)}>{costWords(turn)}</td>
								{/if}
							</tr>
						{/each}
					</tbody>
				</table>
			{/if}
		{:else if tab === 'Requests'}
			{#if requestsError}
				<p class="note" role="alert">{requestsError}</p>
			{:else if requests.length === 0}
				<p class="empty">
					{kind === 'bot' ? 'This bot has not asked for anything yet.' : `${bot.name} has not asked for anything here yet.`}
				</p>
			{:else}
				<ul class="requests">
					{#each requests as entry (entry.id)}
						<li>
							<span class="line">
								<span class="when">{turnTime(entry.asked_at_ms, Date.now())}</span>
								<span class="result" class:waiting={entry.waiting}>{entry.result_text}</span>
							</span>
							<span>{bot.name} {entry.summary}</span>
							{#if entry.command}
								<span class="mono command" title={entry.command}>{entry.command}</span>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		{:else if kind === 'schedule' && scheduled}
			<section class="card" aria-label="Schedule">
				<div class="who">
					<Critter name={scheduled.view.look} mood="happy" size={faces().large} />
					<div class="names">
						<p class="name">{scheduled.view.name}</p>
						<p class="quiet">{scheduled.view.bot_name}, {ruleInLine(scheduled.view.rule_text)}</p>
					</div>
				</div>
				<h3>Message</h3>
				<p class="instructions" class:clamp={!showAll} bind:this={instructionsText}>{scheduled.view.message}</p>
				{#if clamped || showAll}
					<button type="button" class="more" aria-expanded={showAll} onclick={() => (showAll = !showAll)}>
						{showAll ? 'Show less' : 'Show all'}
					</button>
				{/if}
				<button type="button" class="btn edit" onclick={scheduled.onedit}>Edit</button>
			</section>
			<dl class="about">
				<dt>If Mosspit isn't running at the time</dt>
				<dd>{scheduled.view.catch_up === 'run_late' ? 'It runs when Mosspit next opens' : 'That run is skipped'}</dd>
				{#if scheduled.view.pause_reason}
					<dt>Why it paused</dt>
					<dd>{scheduled.view.pause_reason}</dd>
				{/if}
				<dt>Runs</dt>
				<dd>{scheduled.view.runs === 0 ? 'None yet' : scheduled.view.runs}</dd>
			</dl>
			{@render abilities()}
		{:else if kind !== 'bot'}
			<section class="card" aria-label="Hermes agent">
				<div class="who">
					<Critter name={bot.look} mood="happy" size={faces().large} />
					<div class="names">
						<p class="name">{bot.name}</p>
						<p class="quiet">{bot.handle ? `A Hermes bot on ${bot.backend_label}` : "The server's own agent"}</p>
					</div>
				</div>
				<p class="quiet">Mosspit sends no role or instructions here, so {bot.name} answers as it is set up on the server.</p>
				{#if origin}
					<h3>Where it came from</h3>
					<p>{origin}</p>
				{/if}
			</section>
			<dl class="about">
				<dt>Server</dt>
				<dd>
					{#if backend}
						<span>{backend.label}</span>
						<span class="line">
							<span class="mono address">{backend.base_url}</span>
							{#if isUnencrypted(backend.base_url)}
								<span class="tag">not encrypted</span>
							{/if}
						</span>
					{:else}
						<span>{bot.backend_label || 'Not found'}</span>
					{/if}
				</dd>
				{#if bot.handle}
					<dt>Handle</dt>
					<dd class="mono">{bot.handle}</dd>
				{/if}
			</dl>
			{@render abilities()}
		{:else}
			<section class="card" aria-label="Identity">
				<div class="who">
					<Critter name={bot.look} mood="happy" size={faces().large} />
					<div class="names">
						<p class="name">{bot.name}</p>
						{#if bot.role}
							<p>{bot.role}</p>
						{:else}
							<p class="quiet">No role yet.</p>
						{/if}
					</div>
				</div>
				<h3>Instructions</h3>
				{#if identityError && !shown}
					<p class="note" role="alert">{identityError}</p>
				{:else if shown?.instructions}
					<p class="instructions" class:clamp={!showAll} bind:this={instructionsText}>{shown.instructions}</p>
					{#if clamped || showAll}
						<button type="button" class="more" aria-expanded={showAll} onclick={() => (showAll = !showAll)}>
							{showAll ? 'Show less' : 'Show all'}
						</button>
					{/if}
				{:else if shown}
					<p class="quiet">
						{backend?.kind === 'hermes'
							? `No instructions. ${bot.name} runs as Hermes's own agent.`
							: 'No instructions yet.'}
					</p>
				{/if}
				<button type="button" class="btn edit" onclick={onedit}>Edit</button>
			</section>
			<section class="card" aria-label="Schedules">
				<h3>Schedules</h3>
				{#if agent && !agent.schedules}
					<p class="quiet">{noScheduleLine(agent.name)}</p>
				{:else if schedules.length === 0}
					<p class="quiet">None. A schedule sends {bot.name} a message at set times.</p>
				{:else}
					<ul class="links">
						{#each schedules as s (s.id)}
							<li>
								<button type="button" class="link" onclick={() => onopenschedule?.(s.id)}>{s.name}</button>
								<span class="quiet">{s.paused ? 'Paused' : s.rule_text}</span>
							</li>
						{/each}
					</ul>
				{/if}
				{#if !agent || agent.schedules}
					<button type="button" class="btn" onclick={() => onnewschedule?.()}>New schedule</button>
				{/if}
			</section>
			<dl class="about">
				<dt>Backend</dt>
				<dd>
					{#if backend}
						<span>{backend.label}</span>
						{#if kindName(backend) !== backend.label}
							<span class="quiet">{kindName(backend)}</span>
						{/if}
						{#if backend.kind === 'acp'}
							{#if backend.acp?.command}
								<span class="line">
									<span class="mono address">{commandLine(backend.acp.command)}</span>
								</span>
							{/if}
						{:else if backend.kind !== 'codex' && backend.kind !== 'claude_code'}
							<span class="line">
								<span class="mono address">{backend.base_url}</span>
								{#if isUnencrypted(backend.base_url)}
									<span class="tag">not encrypted</span>
								{/if}
							</span>
						{/if}
					{:else}
						<span>{bot.backend_label || 'Not found'}</span>
					{/if}
				</dd>
				<dt>Model</dt>
				<dd>{bot.model ?? "The backend's own choice"}</dd>
				{#if bot.agent}
					<dt>Folder</dt>
					<dd class:mono={bot.agent.folder !== ''}>{folderLabel(bot.agent.folder)}</dd>
				{/if}
				{#if bot.codex}
					<dt>Folder</dt>
					<dd class:mono={bot.codex.folder !== ""}>{folderLabel(bot.codex.folder)}</dd>
					<dt>In its folder it may</dt>
					<dd>{ACCESS_CHOICES.find((choice) => choice.value === bot.codex?.access)?.label}</dd>
				{/if}
				<dt>How it runs</dt>
				<dd>
					{#if backend?.capabilities}
						<ul class="caps">
							{#each capabilitySentences(backend.capabilities, backend.kind, agentName) as sentence (sentence)}
								<li>{sentence}</li>
							{/each}
						</ul>
					{:else}
						<span class="quiet">Mosspit hasn't checked this backend yet.</span>
					{/if}
				</dd>
			</dl>
			{@render abilities()}
		{/if}
	</div>
</aside>

<style>
	.insp {
		display: flex;
		flex-direction: column;
		background: var(--panel);
		border-left: 1px solid var(--rule);
		min-height: 0;
		min-width: 0;
	}

	.tabs {
		display: flex;
		gap: 2px;
		padding: 8px 8px 0;
		background: var(--strip);
		border-bottom: 1px solid var(--rule);
	}

	.tabs button {
		padding: 5px 10px 6px;
		color: var(--quiet);
		border: 1px solid transparent;
		border-bottom: 0;
		border-radius: var(--radius-m) var(--radius-m) 0 0;
		white-space: nowrap;
		transition: color 120ms var(--ease);
	}

	.tabs button:hover {
		color: var(--ink);
	}

	.tabs button:focus-visible {
		outline-offset: -2px;
	}

	/* The open tab joins its panel, the same way the selected bot joins the chat. */
	.tabs button.on {
		color: var(--ink);
		background: var(--panel);
		border-color: var(--rule);
		margin-bottom: -1px;
		padding-bottom: 7px;
	}

	.body {
		padding: 12px 14px;
		overflow-y: auto;
		min-height: 0;
	}

	.empty,
	.quiet {
		color: var(--faint);
	}

	.note {
		color: var(--quiet);
	}

	.total {
		font-weight: 600;
		font-variant-numeric: tabular-nums;
		margin-bottom: 10px;
	}

	.total.paired {
		margin-bottom: 0;
	}

	.total.all {
		font-weight: 400;
	}

	.empty + .total.all {
		margin-top: 6px;
	}

	.missing,
	.older {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 6px;
		margin-bottom: 12px;
	}

	.older {
		margin-top: 10px;
	}

	.choices {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}

	.btn:disabled {
		opacity: 0.5;
	}

	.btn {
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 10px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		transition: background-color 120ms var(--ease);
	}

	.btn:hover {
		background: var(--hover);
	}

	.turns {
		width: 100%;
		border-collapse: collapse;
		font-variant-numeric: tabular-nums;
	}

	.turns th {
		color: var(--quiet);
		font-size: var(--text-s);
		font-weight: 400;
		padding: 0 0 4px;
		border-bottom: 1px solid var(--rule);
	}

	.turns td {
		padding: 5px 0;
		vertical-align: top;
		border-bottom: 1px solid var(--rule);
	}

	.turns th + th,
	.turns td + td {
		padding-left: 10px;
	}

	.time {
		text-align: left;
		white-space: nowrap;
	}

	.num {
		text-align: right;
		white-space: nowrap;
	}

	.num.cost {
		white-space: normal;
	}

	.faint {
		color: var(--quiet);
	}

	.requests {
		list-style: none;
		padding: 0;
	}

	.requests li {
		display: flex;
		flex-direction: column;
		gap: 2px;
		padding: 6px 0;
		border-bottom: 1px solid var(--rule);
		min-width: 0;
	}

	.requests li:first-child {
		padding-top: 0;
	}

	.requests .line {
		justify-content: space-between;
		flex-wrap: nowrap;
	}

	.when {
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.result {
		font-weight: 600;
		text-align: right;
	}

	.result.waiting {
		color: var(--waiting);
	}

	.command {
		color: var(--quiet);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.card {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 6px;
		margin-bottom: 16px;
		padding-bottom: 14px;
		border-bottom: 1px solid var(--rule);
	}

	.who {
		display: flex;
		align-items: center;
		gap: 10px;
		min-width: 0;
		margin-bottom: 8px;
	}

	.names {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.name {
		font-weight: 600;
	}

	.card h3 {
		color: var(--quiet);
		font-size: var(--text-s);
		font-weight: 400;
	}

	.instructions {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.instructions.clamp {
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 6;
		line-clamp: 6;
		overflow: hidden;
	}

	.more {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.more:hover {
		background: var(--hover);
	}

	.edit {
		margin-top: 6px;
	}

	.about {
		display: flex;
		flex-direction: column;
	}

	.about dt {
		color: var(--quiet);
		font-size: var(--text-s);
		margin-bottom: 2px;
	}

	.about dd {
		display: flex;
		flex-direction: column;
		gap: 2px;
		margin: 0 0 14px;
		min-width: 0;
	}

	.line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 8px;
		min-width: 0;
	}

	.address {
		color: var(--quiet);
		overflow-wrap: anywhere;
	}

	.tag {
		flex: none;
		color: var(--faint);
		font-size: var(--text-s);
		border: 1px solid var(--rule);
		border-radius: var(--radius-s);
		padding: 0 5px;
		line-height: 18px;
	}

	.runs {
		list-style: none;
		padding: 0;
	}

	.runs li {
		border-bottom: 1px solid var(--rule);
	}

	.run {
		display: flex;
		flex-direction: column;
		gap: 2px;
		width: 100%;
		min-width: 0;
		padding: 6px 4px;
		border-radius: var(--radius-s);
		text-align: left;
		transition: background-color 120ms var(--ease);
	}

	button.run:hover {
		background: var(--hover);
	}

	.runs li.opened .run {
		background: var(--surface);
	}

	.run .line {
		justify-content: space-between;
		flex-wrap: nowrap;
	}

	.ending {
		overflow-wrap: anywhere;
	}

	.ending.waiting {
		color: var(--waiting);
		font-weight: 600;
	}

	.ending.live {
		color: var(--live);
	}

	.ending.stuck {
		color: var(--stuck);
	}

	.small {
		font-size: var(--text-s);
	}

	.foot {
		margin: 10px 0 0;
		font-weight: 400;
	}

	.links {
		list-style: none;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 4px;
		align-self: stretch;
	}

	.links li {
		display: flex;
		flex-direction: column;
	}

	.link {
		align-self: flex-start;
		padding: 0;
		color: var(--ink);
		text-align: left;
		text-decoration: underline;
		text-decoration-color: var(--control);
		text-underline-offset: 2px;
	}

	.link:hover {
		text-decoration-color: currentColor;
	}

	.caps {
		list-style: none;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
</style>
