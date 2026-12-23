<script lang="ts">
	import { onMount, tick } from 'svelte';
	import {
		answer,
		app,
		canStop,
		continueRemote,
		deleteBot,
		newConversation,
		newHermesConversation,
		openRemote,
		openRun,
		runNow,
		sectionOf,
		selectSchedule,
		selectedSchedule,
		setPaused,
		type RemoteOpen,
		redo,
		removeWaiting,
		select,
		selectedBot,
		send,
		setDraft,
		setPrice,
		showOlderRuns,
		start,
		stop
	} from '$lib/app.svelte';
	import BackendsDialog from '$lib/components/BackendsDialog.svelte';
	import BotEditor from '$lib/components/BotEditor.svelte';
	import Critter from '$lib/critter/Critter.svelte';
	import BotList from '$lib/components/BotList.svelte';
	import InboxDialog from '$lib/components/InboxDialog.svelte';
	import Inspector from '$lib/components/Inspector.svelte';
	import PricesDialog from '$lib/components/PricesDialog.svelte';
	import ScheduleDialog from '$lib/components/ScheduleDialog.svelte';
	import QuitDialog from '$lib/components/QuitDialog.svelte';
	import Resizer from '$lib/components/Resizer.svelte';
	import SettingsDialog from '$lib/components/SettingsDialog.svelte';
	import RailFoot from '$lib/components/RailFoot.svelte';
	import Thread from '$lib/components/Thread.svelte';
	import { carriesFiles } from '$lib/attach/intake';
	import { isEmptyConversation, newConversation as newConversationRule } from '$lib/conversations';
	import type { BotId, BotView, CommandError, NoticeKind, ScheduleView } from '$lib/core/index';
	import { NO_LAST_TURN, type ThreadState } from '$lib/core/patches';
	import { fromSource, sourceName } from '$lib/hermes';
	import { loadNotificationSettings, startNotifications } from '$lib/notifications.svelte';
	import { standing } from '$lib/schedules';
	import { isTextField } from '$lib/request-keys';
	import { loadRunningSettings, requestQuit, running } from '$lib/running.svelte';
	import { busyCount, updateLine } from '$lib/update-rules';
	import { startTheme } from '$lib/theme.svelte';
	import { watchWindowErrors } from '$lib/problems';
	import { atRisk, requestUpdate, startUpdates, updates } from '$lib/updates.svelte';

	const NARROW = 1124;
	const CHAT_MIN = 560;
	const RAIL = { home: 284, min: 200, max: 440, key: 'mosspit.rail-width' };
	const INSPECTOR = { home: 300, min: 280, max: 520, key: 'mosspit.inspector-width' };

	// A saved width outside the limits is brought back inside them.
	function stored(pane: { key: string; home: number; min: number; max: number }): number {
		const v = Number(localStorage.getItem(pane.key));
		return Number.isFinite(v) && v > 0 ? Math.min(pane.max, Math.max(pane.min, v)) : pane.home;
	}

	let width = $state(1360);
	let headHeight = $state(0);
	let inspectorChoice = $state<boolean | undefined>(undefined);
	let botList = $state<ReturnType<typeof BotList>>();
	let threadView = $state<ReturnType<typeof Thread>>();
	let railWidth = $state(stored(RAIL));
	let inspectorWidth = $state(stored(INSPECTOR));
	let dialog = $state<'backends' | 'new' | 'edit' | 'prices' | 'settings' | 'inbox' | 'schedule' | null>(null);
	/** What the schedule dialog opens on: a schedule to change, or the bot a new one starts on. */
	let scheduleFor = $state<{ schedule: ScheduleView | null; bot: string }>({ schedule: null, bot: '' });
	/** The group a new bot starts in, when there is one. */
	let newIn = $state<string | null>(null);
	/** The model the Prices dialog opens with. */
	let priceModel = $state('');
	/** The ways to connect a first backend, as the empty window offers them. */
	const WAYS = [
		{ kind: 'open_ai', name: 'A model server', what: 'Ollama, LM Studio or any OpenAI-compatible address' },
		{ kind: 'hermes', name: 'Hermes Agent', what: 'On this computer or another one you can reach' },
		{ kind: 'codex', name: 'A subscription you already have', what: 'ChatGPT, Claude Code and other command-line agents' }
	] as const;
	/** The kind of backend the Backends dialog opens its form on, when one was chosen first. */
	let backendKind = $state<(typeof WAYS)[number]['kind'] | undefined>(undefined);

	const selected = $derived(selectedBot());
	const section = $derived(selected ? sectionOf(selected.id) : undefined);
	const schedule = $derived(selectedSchedule());
	const remoteRow = $derived(app.remote ? remoteBot(app.remote) : undefined);
	const unrun = $derived(schedule && !selected ? scheduleBot(schedule) : undefined);
	/**
	 * The row the conversation pane draws: the selected bot, section conversation or run, one
	 * held elsewhere, or a schedule that hasn't run yet.
	 */
	const shown = $derived(selected ?? remoteRow ?? unrun);
	const kind = $derived(schedule ? 'schedule' : !selected ? 'remote' : section ? 'section' : 'bot');
	const origin = $derived(
		app.remote && !selected
			? sourceName(app.remote.conversation.source)
			: section?.view.continued_from
				? `Continued ${fromSource(section.view.continued_from)}`
				: ''
	);
	const empty = $derived(
		selected ? isEmptyConversation(selected.title, app.threads.get(selected.conversation)?.items.length ?? 0) : true
	);
	// Section conversations are independent, so one at work never stops another from starting.
	const next = $derived(
		section ? { enabled: !empty, reason: null } : newConversationRule(selected?.name ?? '', selected?.state ?? 'idle', empty)
	);
	const narrow = $derived(width < NARROW);
	// The inspector follows the window width until the user chooses.
	const inspectorOpen = $derived((inspectorChoice ?? !narrow) && shown !== undefined);
	// Neither sidebar may squeeze the chat below its minimum.
	const docked = $derived(inspectorOpen && !narrow);
	const railMax = $derived(Math.max(RAIL.min, Math.min(RAIL.max, width - CHAT_MIN - (docked ? inspectorWidth : 0))));
	const inspectorMax = $derived(Math.max(INSPECTOR.min, Math.min(INSPECTOR.max, width - CHAT_MIN - railWidth)));

	onMount(() => {
		start().then(() => {
			startUpdates();
			loadNotificationSettings();
			loadRunningSettings();
		});
		const stopNotifications = startNotifications(openFromNotification);
		const stopTheme = startTheme();
		const stopWatching = watchWindowErrors();
		return () => {
			stopNotifications();
			stopTheme();
			stopWatching();
		};
	});

	/** The row a conversation held elsewhere is drawn with: its agent's name and face, at rest. */
	function remoteBot(open: RemoteOpen): BotView {
		const label = app.backends.find((b) => b.id === open.backend)?.label ?? '';
		return {
			id: `remote:${open.backend}/${open.handle}/${open.conversation.id}`,
			conversation: `remote:${open.backend}/${open.handle}/${open.conversation.id}`,
			conversations: 1,
			name: open.name,
			title: open.conversation.title,
			state: 'idle',
			state_since_ms: open.conversation.last_active_ms,
			detail: null,
			stopping: false,
			strained: false,
			worked: 0,
			density: 'desk',
			backend: open.backend,
			backend_label: label,
			model: null,
			role: '',
			group: null,
			look: open.look,
			steers: true,
			codex: null,
			agent: null,
			effort: '',
			handle: open.handle,
			unmovable: null
		};
	}

	/** The row a schedule is drawn with before its first run: its bot's name and face, at rest. */
	function scheduleBot(view: ScheduleView): BotView {
		const bot = app.bots.find((b) => b.id === view.bot);
		return {
			id: `schedule:${view.id}`,
			conversation: `schedule:${view.id}`,
			conversations: 0,
			name: view.bot_name,
			title: view.name,
			state: 'idle',
			state_since_ms: view.created_at_ms,
			detail: null,
			stopping: false,
			strained: false,
			worked: 0,
			density: 'desk',
			backend: bot?.backend ?? '',
			backend_label: bot?.backend_label ?? '',
			model: bot?.model ?? null,
			role: '',
			group: null,
			look: view.look,
			steers: true,
			codex: bot?.codex ?? null,
			agent: bot?.agent ?? null,
			effort: bot?.effort ?? '',
			handle: bot?.handle ?? '',
			unmovable: null
		};
	}

	function remoteThread(open: RemoteOpen): ThreadState {
		return {
			items: open.items,
			request: null,
			draft: '',
			attachments: [],
			loaded: true,
			lastSeq: 0,
			lastTurn: NO_LAST_TURN,
			waiting: [],
			waitingRev: 0
		};
	}

	/**
	 * Shows a chat. Unless told to leave the cursor where it is, it goes to the message box, so
	 * the person can flick between chats and start typing in any of them.
	 */
	async function choose(id: string, toComposer = true) {
		const shown = select(id);
		if (!toComposer) return shown;
		// At once for the chat already drawn, and again once a different pane has been drawn.
		compose();
		await shown;
		await tick();
		compose();
	}

	/** Shows a schedule's latest run, with the cursor in its message box. */
	async function chooseSchedule(id: string) {
		await selectSchedule(id);
		await tick();
		compose();
	}

	function compose() {
		if (!document.querySelector('dialog[open]')) threadView?.focusComposer();
	}

	/** Continues the conversation held elsewhere and puts the cursor in the copy's composer. */
	async function continueHere() {
		if (!(await continueRemote())) return;
		await tick();
		threadView?.focusComposer();
	}

	function retryRemote() {
		const open = app.remote;
		if (open) openRemote(open.backend, open.handle, open.conversation, { name: open.name, look: open.look });
	}

	/** Shows the bot a notification was about, ready to answer when it is waiting. */
	async function openFromNotification(bot: BotId, kind: NoticeKind) {
		await select(bot);
		await tick();
		if (kind === 'needs_you' && !dialog) threadView?.focusRequest();
	}

	/** Starts the update, or opens Settings to ask first when bots are busy. */
	function update() {
		const kind = updates.state.kind;
		if ((kind === 'available' || kind === 'failed') && requestUpdate()) return;
		dialog = 'settings';
	}

	/** Shows the next request waiting on the person, after the one on screen, ready to answer. */
	async function nextWaiting() {
		const ids = [...new Set(app.pending.map((p) => p.bot))];
		if (ids.length === 0) return;
		const to = ids[(ids.indexOf(app.selectedId ?? '') + 1) % ids.length];
		if (to !== app.selectedId) await select(to);
		await tick();
		threadView?.focusRequest();
	}

	function resizeRail(w: number) {
		railWidth = w;
		localStorage.setItem(RAIL.key, String(w));
	}

	function resizeInspector(w: number) {
		inspectorWidth = w;
		localStorage.setItem(INSPECTOR.key, String(w));
	}

	/** Opens the schedule dialog on a schedule, or for a new one starting on the bot on screen. */
	function openSchedule(view: ScheduleView | null, bot = '') {
		const onScreen = schedule?.bot ?? (kind === 'bot' ? selected?.id : undefined) ?? '';
		scheduleFor = { schedule: view, bot: bot || onScreen };
		dialog = 'schedule';
	}

	/**
	 * Opens the New bot dialog, or the Backends dialog when there is nothing to put a bot on. Unless
	 * told which group, the bot starts in the group of the bot on screen.
	 */
	function openNew(group?: string) {
		newIn = group ?? (kind === 'bot' ? (selected?.group ?? null) : null);
		if (app.backends.length > 0) dialog = 'new';
		else openBackends();
	}

	/** Opens the Backends dialog, on the form for one kind when given. */
	function openBackends(kind?: typeof backendKind) {
		backendKind = kind;
		dialog = 'backends';
	}

	function openPrices(model = '') {
		priceModel = model;
		dialog = 'prices';
	}

	/** Starts a new conversation and puts the cursor in its composer. Rejects with a `CommandError`. */
	async function startConversation() {
		if (section) await newHermesConversation(section.section.backend, section.handle);
		else await newConversation();
		await tick();
		threadView?.focusComposer();
	}

	/** Starts a new conversation from the header or the keyboard, showing any error above the composer. */
	function startFromThread() {
		if (!selected || !next.enabled || kind === 'schedule') return;
		startConversation().catch((error) => (app.lastError = (error as CommandError).message));
	}

	// A file dropped outside the drop zone does nothing, so the window never opens it instead.
	function ondragover(e: DragEvent) {
		if (e.defaultPrevented || !carriesFiles(e.dataTransfer?.types)) return;
		e.preventDefault();
		if (e.dataTransfer) e.dataTransfer.dropEffect = 'none';
	}

	function ondrop(e: DragEvent) {
		if (carriesFiles(e.dataTransfer?.types)) e.preventDefault();
	}

	/** True for anything inside the inspector. */
	function inInspector(target: EventTarget | null): boolean {
		return target instanceof Element && target.closest('.insp') !== null;
	}

	// Laid over the chat, the inspector closes on a press in the conversation under it.
	function onpointerdown(e: PointerEvent) {
		if (!narrow || !inspectorOpen || dialog) return;
		const target = e.target instanceof Element ? e.target : null;
		if (target?.closest('.main') && !target.closest('.head')) inspectorChoice = false;
	}

	function onkeydown(e: KeyboardEvent) {
		// Esc closes the inspector laid over the chat, unless a field or menu wants the key.
		if (e.key === 'Escape' && narrow && inspectorOpen && !dialog && !e.defaultPrevented) {
			const target = e.target instanceof Element ? e.target : null;
			if (inInspector(target) || !isTextField(target)) {
				e.preventDefault();
				inspectorChoice = false;
				return;
			}
		}
		if (!e.ctrlKey || e.altKey || e.metaKey) return;
		const key = e.key.toLowerCase();
		// Quitting works from anywhere in the window, dialogs included.
		if (key === 'q' && !e.shiftKey && running.canQuit) {
			e.preventDefault();
			void requestQuit();
			return;
		}
		if (dialog) return;
		if (key === 'k') {
			e.preventDefault();
			botList?.focusFilter();
		} else if (key === 'j' && !e.shiftKey) {
			e.preventDefault();
			void nextWaiting();
		} else if (key === 's' && e.shiftKey) {
			e.preventDefault();
			stop();
		} else if (key === 'c' && e.shiftKey && shown) {
			e.preventDefault();
			if (!threadView?.copyLastReply()) app.lastError = `${shown.name} has no reply to copy yet.`;
		} else if (key === 'o' && !e.shiftKey && selected) {
			e.preventDefault();
			threadView?.pickFiles();
		} else if (key === 'i' && shown) {
			e.preventDefault();
			inspectorChoice = !inspectorOpen;
		} else if (key === 'n' && !e.shiftKey) {
			e.preventDefault();
			openNew();
		} else if (key === 'n' && selected) {
			const target = e.target instanceof Element ? e.target : null;
			if (isTextField(target) && target?.id !== 'composer') return;
			e.preventDefault();
			startFromThread();
		}
	}
</script>

<svelte:window bind:innerWidth={width} {onkeydown} {onpointerdown} {ondragover} {ondrop} />

<div
	class="cols"
	class:narrow
	class:with-inspector={inspectorOpen}
	style:--rail="{Math.min(railWidth, railMax)}px"
	style:--inspector="{Math.min(inspectorWidth, inspectorMax)}px"
	style:--head="{headHeight}px"
>
	<BotList
		bind:this={botList}
		bots={app.bots}
		selectedId={app.selectedId}
		groups={app.groups}
		onselect={choose}
		oncompose={compose}
		onnew={() => openNew()}
		onnewin={openNew}
		schedules={app.schedules}
		scheduleId={app.scheduleId}
		onselectschedule={chooseSchedule}
		onnewschedule={() => openSchedule(null)}
		oninbox={() => (dialog = 'inbox')}
	>
		{#snippet foot()}
			<RailFoot
				spend={app.spend}
				onprices={() => openPrices()}
				onbackends={() => openBackends()}
				onsettings={() => (dialog = 'settings')}
				update={updateLine(updates.state, busyCount(atRisk()))}
				onupdate={update}
				announcement={updates.announcement}
			/>
		{/snippet}
	</BotList>
	{#if shown}
		<Thread
			bind:this={threadView}
			bind:headHeight
			bot={shown}
			{kind}
			scheduled={schedule
				? {
						view: schedule,
						hasRun: !!selected,
						standing: standing(schedule, app.now, app.hour12),
						onrunnow: () => runNow(schedule.id),
						onpause: () => setPaused(schedule.id, !schedule.paused)
					}
				: null}
			context={origin}
			readonly={app.remote && !selected
				? {
						from: fromSource(app.remote.conversation.source),
						loaded: app.remote.loaded,
						error: app.remote.error,
						continuing: app.remote.continuing,
						oncontinue: continueHere,
						onretry: retryRemote
					}
				: null}
			thread={selected ? app.threads.get(selected.conversation) : app.remote ? remoteThread(app.remote) : undefined}
			{inspectorOpen}
			error={app.lastError}
			canStop={canStop(selected)}
			{next}
			onanswer={answer}
			onsend={send}
			onremove={removeWaiting}
			onredo={redo}
			ondraft={setDraft}
			onstop={stop}
			onedit={() => (schedule ? openSchedule(schedule) : (dialog = 'edit'))}
			onnew={startFromThread}
			onopenbot={(id) => choose(id)}
			ontoggleinspector={() => (inspectorChoice = !inspectorOpen)}
		/>
	{:else}
		<main class="blank">
			{#if !app.ready}
				<p class="quiet">Loading…</p>
			{:else if app.lastError}
				<p>{app.lastError}</p>
			{:else if app.backends.length === 0}
				<div class="welcome">
					<Critter name="Moss" mood="happy" size={64} />
					<h1>Welcome to Mosspit</h1>
					<p>
						Mosspit keeps your AI bots in one window. Each has its own name, role and conversations, and the list shows
						which of them needs you.
					</p>
					<p class="quiet">A bot runs on a backend, the model or agent that does its thinking. Connect one to start.</p>
					<ul>
						{#each WAYS as way (way.kind)}
							<li>
								<button type="button" class="way" onclick={() => openBackends(way.kind)}>
									<b>{way.name}</b>
									<span>{way.what}</span>
								</button>
							</li>
						{/each}
					</ul>
				</div>
			{:else}
				<p>No bots yet.</p>
				<button type="button" class="action" onclick={() => openNew()}>New bot <kbd>Ctrl+N</kbd></button>
			{/if}
		</main>
	{/if}
	{#if inspectorOpen && shown}
		<Inspector
			bot={shown}
			{kind}
			scheduled={schedule
				? {
						view: schedule,
						runs: app.runs.schedule === schedule.id ? app.runs.runs : [],
						count: app.runs.schedule === schedule.id ? app.runs.count : 0,
						total: app.runs.schedule === schedule.id ? app.runs.total : null,
						loaded: app.runs.schedule === schedule.id && app.runs.loaded,
						error: app.runs.schedule === schedule.id ? app.runs.error : '',
						shown: selected?.id ?? null,
						hour12: app.hour12,
						onopenrun: openRun,
						onolder: showOlderRuns,
						onedit: () => openSchedule(schedule)
					}
				: null}
			schedules={kind === 'bot' ? app.schedules.filter((s) => s.bot === shown.id) : []}
			onopenschedule={selectSchedule}
			onnewschedule={() => openSchedule(null, shown.id)}
			{origin}
			backend={app.backends.find((b) => b.id === shown.backend)}
			turns={app.usage.session === shown.conversation ? app.usage.turns : []}
			total={app.usage.session === shown.conversation ? app.usage.total : null}
			allTotal={app.botSpend.bot === shown.id ? app.botSpend.spend : null}
			error={app.usage.session === shown.conversation ? app.usage.error : ''}
			requests={app.requestLog.session === shown.conversation ? app.requestLog.entries : []}
			requestsError={app.requestLog.session === shown.conversation ? app.requestLog.error : ''}
			edits={app.edits}
			{empty}
			onedit={() => (dialog = 'edit')}
			onsetprice={openPrices}
			onownhardware={(model) => setPrice(model, '0', '0', null, 'local')}
		/>
	{/if}
	<Resizer
		side="left"
		label="Resize bot list"
		at="var(--rail)"
		width={Math.min(railWidth, railMax)}
		min={RAIL.min}
		max={railMax}
		home={RAIL.home}
		onresize={resizeRail}
	/>
	{#if inspectorOpen}
		<Resizer
			side="right"
			label="Resize inspector"
			at="calc(100% - var(--inspector))"
			width={Math.min(inspectorWidth, inspectorMax)}
			min={INSPECTOR.min}
			max={inspectorMax}
			home={INSPECTOR.home}
			onresize={resizeInspector}
		/>
	{/if}
</div>

{#if dialog === 'backends'}
	<BackendsDialog kind={backendKind} onclose={() => (dialog = null)} />
{:else if dialog === 'new'}
	<BotEditor group={newIn} onclose={() => (dialog = null)} />
{:else if dialog === 'edit' && selected && kind === 'bot'}
	<BotEditor bot={selected} onclose={() => (dialog = null)} ondelete={() => deleteBot(selected.id)} />
{:else if dialog === 'prices'}
	<PricesDialog model={priceModel} onclose={() => (dialog = null)} />
{:else if dialog === 'settings'}
	<SettingsDialog onclose={() => (dialog = null)} onprices={() => openPrices()} />
{:else if dialog === 'inbox'}
	<InboxDialog onclose={() => (dialog = null)} />
{:else if dialog === 'schedule'}
	<ScheduleDialog schedule={scheduleFor.schedule ?? undefined} bot={scheduleFor.bot} onclose={() => (dialog = null)} />
{/if}

{#if running.question !== null || running.quitError}
	<QuitDialog />
{/if}

<style>
	.cols {
		position: relative;
		display: grid;
		grid-template-columns: var(--rail) minmax(0, 1fr);
		height: 100vh;
	}

	.cols.with-inspector {
		grid-template-columns: var(--rail) minmax(0, 1fr) var(--inspector);
	}

	/* On narrow windows the inspector opens over the chat instead of squeezing it. */
	.cols.narrow {
		grid-template-columns: var(--rail) minmax(0, 1fr);
	}

	/* It starts under the header, so the button that opened it stays in reach. */
	.cols.narrow > :global(.insp) {
		position: absolute;
		top: var(--head);
		right: 0;
		bottom: 0;
		width: var(--inspector);
	}

	.blank {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 12px;
		padding: 20px;
		text-align: center;
	}

	.quiet {
		color: var(--faint);
	}

	.welcome {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 10px;
		max-width: 440px;
	}

	.welcome h1 {
		font-size: var(--text-l);
		font-weight: 600;
	}

	.welcome ul {
		list-style: none;
		padding: 0;
		width: 100%;
		margin-top: 6px;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	.way {
		display: flex;
		flex-direction: column;
		gap: 1px;
		width: 100%;
		padding: 8px 12px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		text-align: left;
	}

	.way:hover {
		background: var(--hover);
	}

	.way b {
		font-weight: 600;
	}

	.way span {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.action {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		padding: 0 12px;
		border: 1px solid var(--moss);
		border-radius: var(--radius-m);
		background: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
	}

	.action:hover {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}
</style>
