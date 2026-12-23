<script lang="ts">
	import { tick, untrack } from 'svelte';
	import {
		app,
		attachFiles,
		copiedAsFiles,
		discardAttachment,
		draftTarget,
		filesRead,
		removeAttachment,
		type AttachTarget
	} from '$lib/app.svelte';
	import AttachmentTray from '$lib/attach/AttachmentTray.svelte';
	import AttachmentViewer from '$lib/attach/AttachmentViewer.svelte';
	import DropZone from '$lib/attach/DropZone.svelte';
	import { carriesFiles, namesCopiedFiles, pasteTakesFiles } from '$lib/attach/intake';
	import { isBusy, type NewConversation } from '$lib/conversations';
	import type { Answer, Attachment, AttachmentId, BotView, RunState, ScheduleView, SessionId } from '$lib/core/index';
	import { NO_LAST_TURN, type ThreadState } from '$lib/core/patches';
	import { alive } from '$lib/critter/alive.svelte';
	import Critter from '$lib/critter/Critter.svelte';
	import { copyText, editingNote, lastMessage, lastReply, tryAgainWarning } from '$lib/last-turn';
	import { workingHint } from '$lib/composer';
	import { groupName, sectionOf } from '$lib/groups';
	import { listed, tagged } from '$lib/mentions';
	import { ruleInLine } from '$lib/schedules';
	import { moodOf } from '$lib/types';
	import { faces } from '$lib/ui.svelte';
	import EffortMenu from './EffortMenu.svelte';
	import MentionField from './MentionField.svelte';
	import ModelMenu from './ModelMenu.svelte';
	import RequestDock from './RequestDock.svelte';
	import Transcript from './Transcript.svelte';

	/** A conversation held elsewhere, shown read-only until it is continued here. */
	interface ReadOnly {
		/** Where it came from, as said in a sentence, such as "from the command line". */
		from: string;
		loaded: boolean;
		/** Why it couldn't be read or continued. */
		error: string;
		continuing: boolean;
		oncontinue: () => void;
		onretry: () => void;
	}

	/** A schedule on screen: its newest or chosen run's conversation, or none before any run. */
	interface Scheduled {
		view: ScheduleView;
		/** False before the schedule has run, when there is no conversation to show. */
		hasRun: boolean;
		/** The one line that says where things stand. */
		standing: string;
		onrunnow: () => void;
		onpause: () => void;
	}

	interface Props {
		bot: BotView;
		/** A bot's conversation, a Hermes section conversation, a schedule's run, or one held elsewhere. */
		kind?: 'bot' | 'section' | 'remote' | 'schedule';
		scheduled?: Scheduled | null;
		/** Where the conversation came from, shown after its title. */
		context?: string;
		readonly?: ReadOnly | null;
		thread: ThreadState | undefined;
		inspectorOpen: boolean;
		/** A rejected command, shown on one line above the composer. */
		error: string;
		canStop: boolean;
		/** Whether a new conversation can be started, and why not. */
		next: NewConversation;
		onanswer: (answer: Answer) => void;
		onsend: (text: string) => void;
		/** Removes a message held for the next turn. */
		onremove: (id: string) => void;
		/**
		 * Takes back the last turn and sends it again, or `text` with `attachments` in its place.
		 * False when refused.
		 */
		onredo: (text: string | null, attachments?: AttachmentId[] | null) => Promise<boolean>;
		ondraft: (text: string) => void;
		onstop: () => void;
		onedit: () => void;
		onnew: () => void;
		/** Shows another bot's conversation. */
		onopenbot?: (bot: string) => void;
		ontoggleinspector: () => void;
		/** The header's height in px, for whatever is laid out beside it. */
		headHeight?: number;
	}

	let {
		bot,
		kind = 'bot',
		scheduled = null,
		context = '',
		readonly = null,
		thread,
		inspectorOpen,
		error,
		canStop,
		next,
		onanswer,
		onsend,
		onremove,
		onredo,
		ondraft,
		onstop,
		onedit,
		onnew,
		onopenbot,
		ontoggleinspector,
		headHeight = $bindable(0)
	}: Props = $props();

	let composer = $state<HTMLTextAreaElement>();
	let dock = $state<ReturnType<typeof RequestDock>>();
	let transcript = $state<ReturnType<typeof Transcript>>();
	let tryAgainButton = $state<HTMLButtonElement>();
	let confirmButton = $state<HTMLButtonElement>();

	/**
	 * The last message being changed in the composer, with the attachments it will send. Those
	 * added while editing are kept apart until the edit is sent. The saved draft is left alone.
	 */
	let editing = $state<{
		session: SessionId;
		text: string;
		attachments: Attachment[];
		added: AttachmentId[];
	} | null>(null);
	let viewing = $state<Attachment | null>(null);
	let picker = $state<HTMLInputElement>();
	/** True while files are dragged over the window. */
	let dragging = $state(false);
	let dragDepth = 0;
	/** True while the row asks before trying again a reply whose tools did something. */
	let confirming = $state(false);
	let rowCopy = $state<'copied' | 'failed' | null>(null);
	let rowCopyTimer: ReturnType<typeof setTimeout> | undefined;

	const items = $derived(thread?.items ?? []);
	const request = $derived(thread?.request ?? null);
	const draft = $derived(thread?.draft ?? '');
	const attachments = $derived(thread?.attachments ?? []);
	const tray = $derived(editing ? editing.attachments : attachments);
	const reading = $derived(app.reading[bot.conversation] ?? []);
	const lastTurn = $derived(thread?.lastTurn ?? NO_LAST_TURN);
	const mine = $derived(lastMessage(items, lastTurn.start));
	const reply = $derived(lastReply(items));
	const showRow = $derived(
		!!thread?.loaded && !isBusy(bot.state) && !!mine && !editing && (!!reply || lastTurn.try_again || lastTurn.edit)
	);

	// The row is a new object whenever any bot changes. Its conversation differs only when another is shown.
	const conversation = $derived(bot.conversation);

	// Another conversation on screen ends editing and the question before trying again.
	$effect(() => {
		void conversation;
		untrack(endEditing);
		confirming = false;
	});

	// So does the core saying the last turn can't be changed now, such as when a turn starts.
	$effect(() => {
		if (!lastTurn.edit) untrack(endEditing);
		if (!lastTurn.try_again) confirming = false;
	});

	$effect(() => () => clearTimeout(rowCopyTimer));

	// The composer grows with its text between its CSS minimum and maximum, so messages put
	// back ahead of a draft leave the draft in view.
	$effect(() => {
		void (editing ? editing.text : draft);
		const el = composer;
		if (!el) return;
		el.style.height = 'auto';
		el.style.height = `${el.scrollHeight}px`;
	});

	const stateLabel: Record<RunState, string> = {
		idle: 'Resting',
		thinking: 'Thinking',
		tool: 'Running a tool',
		waiting: 'Waiting on you',
		done: 'Done',
		error: 'Stuck',
		stop_unconfirmed: 'Stop not confirmed'
	};

	const active = $derived(bot.state === 'thinking' || bot.state === 'tool' || bot.state === 'waiting');

	// A message sent while the bot works is held for the next turn when the backend can't take
	// it now, when it carries an image, or behind one already held.
	const held = $derived(
		active &&
			!bot.stopping &&
			!editing &&
			(!bot.steers || attachments.some((a) => a.kind === 'image') || (thread?.waiting ?? []).some((w) => w.state === 'held'))
	);

	/** The bot whose conversation this is. A schedule's run is its schedule's bot's. */
	const self = $derived(scheduled ? scheduled.view.bot : bot.id);
	// The bots that can be tagged: every other one, those in this bot's group first. A Hermes
	// section's conversation has no bot of its own, so nothing can be passed on from it.
	const taggable = $derived.by(() => {
		if (kind !== 'bot' && kind !== 'schedule') return [];
		const own = app.bots.find((b) => b.id === self);
		const others = app.bots.filter((b) => b.id !== self);
		const near = (b: BotView) => own !== undefined && own.group !== null && b.group === own.group;
		return [...others.filter(near), ...others.filter((b) => !near(b))];
	});
	const tags = $derived(tagged(editing ? editing.text : draft, taggable));
	const passHint = $derived.by(() => {
		const names = tags.map((id) => taggable.find((b) => b.id === id)?.name ?? '');
		return names.length > 0 ? `${bot.name} can pass its reply to ${listed(names)}.` : '';
	});

	// One line says what becomes of a message sent now: while the bot works, when it is read,
	// and otherwise who it may be passed to.
	const hint = $derived(!editing && active && !bot.stopping ? workingHint(bot.name, held, !!request) : passHint);

	const sendWord = $derived(editing ? 'Send edit' : held ? 'Queue' : 'Send');
	const canSend = $derived(
		editing ? editing.text.trim().length > 0 || editing.attachments.length > 0 : draft.trim().length > 0 || attachments.length > 0 || reading.length > 0
	);

	const emptyText = $derived.by(() => {
		if (readonly) return readonly.loaded ? 'This conversation has no messages.' : 'Loading…';
		if (scheduled && !scheduled.hasRun) return `${scheduled.view.name} hasn't run yet.`;
		switch (bot.state) {
			case 'error':
				return bot.detail ? `${bot.name} is stuck: ${bot.detail}` : `${bot.name} is stuck.`;
			case 'stop_unconfirmed':
				return `${bot.name} was asked to stop, but the backend hasn't confirmed it.`;
			case 'waiting':
				return `${bot.name} is waiting on you.`;
			case 'thinking':
			case 'tool':
				return `${bot.name} is working.`;
			case 'done':
				return `${bot.name} finished. Send a message to continue.`;
			case 'idle':
				return `${bot.name} is resting. Send a message to start.`;
		}
	});

	export function focusComposer() {
		composer?.focus();
	}

	/** Opens the system file picker for files to attach. */
	export function pickFiles() {
		picker?.click();
	}

	/** Where files go now: the message being edited, or the draft. */
	function target(): AttachTarget | undefined {
		const edit = editing;
		if (!edit) return draftTarget();
		return {
			to: 'edit',
			list: () => edit.attachments,
			add: (attachment) => {
				// An edit that ended meanwhile doesn't want it.
				if (editing !== edit) return discardAttachment(edit.session, attachment.id);
				edit.attachments.push(attachment);
				edit.added.push(attachment.id);
			}
		};
	}

	function intake(files: File[]) {
		const where = target();
		if (where) attachFiles(files, where);
	}

	function onpicked(event: Event & { currentTarget: HTMLInputElement }) {
		const files = Array.from(event.currentTarget.files ?? []);
		// Cleared so the same file can be picked again.
		event.currentTarget.value = '';
		composer?.focus();
		intake(files);
	}

	function onpaste(event: ClipboardEvent) {
		const data = event.clipboardData;
		if (!data) return;
		let files = Array.from(data.files);
		if (files.length === 0) {
			files = Array.from(data.items)
				.filter((item) => item.kind === 'file')
				.map((item) => item.getAsFile())
				.filter((file): file is File => file !== null);
		}
		if (pasteTakesFiles(Array.from(data.types), files.length)) {
			event.preventDefault();
			intake(files);
			return;
		}
		if (files.length > 0) return;
		const text = data.getData('text/plain');
		// A clipboard with no text at all may still hold copied files only the shell can see.
		if (!text || namesCopiedFiles(data.getData('text/uri-list'), text)) {
			event.preventDefault();
			pasteCopied(text);
		}
	}

	// Files copied in a file manager arrive here as their paths. The shell reads the files
	// themselves, and when the clipboard holds none the text is pasted as it would have been.
	async function pasteCopied(text: string) {
		const files = await copiedAsFiles().catch(() => []);
		if (files.length > 0) {
			intake(files);
		} else if (text && composer) {
			composer.focus();
			document.execCommand('insertText', false, text);
		}
	}

	function removeFromTray(attachment: Attachment) {
		app.lastError = '';
		if (!editing) {
			removeAttachment(attachment.id);
			return;
		}
		editing.attachments = editing.attachments.filter((a) => a.id !== attachment.id);
		if (editing.added.includes(attachment.id)) {
			editing.added = editing.added.filter((id) => id !== attachment.id);
			discardAttachment(editing.session, attachment.id);
		}
	}

	// A file drag anywhere in the window shows the drop zone. Entering and leaving each element
	// both fire, so a count says when the drag has left the window.
	function ondragenter(event: DragEvent) {
		if (readonly || !carriesFiles(event.dataTransfer?.types) || document.querySelector('dialog[open]')) return;
		dragDepth += 1;
		dragging = true;
	}

	function ondragleave() {
		if (!dragging) return;
		dragDepth -= 1;
		if (dragDepth <= 0) stopDragging();
	}

	function stopDragging() {
		dragDepth = 0;
		dragging = false;
	}

	function ondropped(files: File[]) {
		stopDragging();
		intake(files);
	}

	/** Puts the cursor where the waiting request can be answered, or in the composer when none waits. */
	export function focusRequest() {
		if (dock) dock.focus();
		else composer?.focus();
	}

	/** Copies the bot's last reply. False when there is none. */
	export function copyLastReply(): boolean {
		return transcript?.copyLastReply() ?? false;
	}

	async function copyReply() {
		if (!reply) return;
		rowCopy = (await copyText(reply.text)) ? 'copied' : 'failed';
		clearTimeout(rowCopyTimer);
		rowCopyTimer = setTimeout(() => (rowCopy = null), 1500);
	}

	/** Takes back the last turn and shows the reader what replaces it. A refusal leaves them where they are. */
	async function redo(text: string | null, attachments: AttachmentId[] | null = null): Promise<boolean> {
		const from = conversation;
		const done = await onredo(text, attachments);
		if (done && conversation === from) transcript?.toLatest();
		return done;
	}

	async function tryAgain() {
		if (lastTurn.tools > 0) {
			confirming = true;
			await tick();
			confirmButton?.focus();
			return;
		}
		await redo(null);
	}

	async function confirmTryAgain() {
		confirming = false;
		await redo(null);
		composer?.focus();
	}

	async function cancelTryAgain() {
		confirming = false;
		await tick();
		tryAgainButton?.focus();
	}

	function onconfirmkeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			cancelTryAgain();
		}
	}

	async function startEditing() {
		if (!mine || !lastTurn.edit) return;
		editing = { session: bot.conversation, text: mine.text, attachments: [...mine.attachments], added: [] };
		confirming = false;
		await tick();
		if (!composer) return;
		composer.focus();
		composer.setSelectionRange(composer.value.length, composer.value.length);
	}

	/** Ends editing and lets go of the attachments added to it. */
	function endEditing() {
		const edit = editing;
		if (!edit) return;
		editing = null;
		for (const id of edit.added) discardAttachment(edit.session, id);
	}

	function stopEditing() {
		endEditing();
		composer?.focus();
	}

	async function sendEdit() {
		const edit = editing;
		if (!edit) return;
		// Files still being read join the edit before it is sent.
		await filesRead();
		const text = edit.text.trim();
		if (editing !== edit || (!text && edit.attachments.length === 0)) return;
		if (await redo(text, edit.attachments.map((a) => a.id))) {
			if (editing === edit) editing = null;
		}
	}

	function oninput(value: string) {
		if (!editing) {
			ondraft(value);
			return;
		}
		editing.text = value;
		app.lastError = '';
	}

	// A press anywhere in the box that isn't on a control puts the cursor in the text.
	function onboxmousedown(event: MouseEvent) {
		const target = event.target as Element;
		if (event.button !== 0 || target === composer || target.closest('button, input, select, a, [role="dialog"], [role="menu"]')) return;
		event.preventDefault();
		composer?.focus();
	}

	function remove(id: string) {
		onremove(id);
		// The button goes with the message, so the cursor goes back to the composer.
		composer?.focus();
	}

	async function answer(choice: Answer) {
		onanswer(choice);
		await tick();
		composer?.focus();
	}

	/** Sends what is in the message box, as Enter does. */
	function submit() {
		if (editing) {
			sendEdit();
			return;
		}
		const text = draft.trim();
		if (!text && attachments.length === 0 && reading.length === 0) return;
		onsend(text);
		// Whoever had scrolled up is brought to what they sent.
		transcript?.toLatest();
	}

	function oncomposerkeydown(event: KeyboardEvent) {
		const plain = !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey;
		if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
			event.preventDefault();
			submit();
		} else if (event.key === 'Escape' && editing) {
			event.preventDefault();
			stopEditing();
		} else if (event.key === 'Escape') {
			composer?.blur();
			dock?.focus();
		} else if (event.key === 'ArrowUp' && plain && !editing && !draft && tray.length === 0 && lastTurn.edit) {
			event.preventDefault();
			startEditing();
		}
	}
</script>

<svelte:window {ondragenter} {ondragleave} ondrop={stopDragging} ondragend={stopDragging} />

<main class="main">
	<header class="head" bind:offsetHeight={headHeight}>
		<div class="inner">
			<Critter name={bot.look} mood={moodOf(bot, bot.id in alive.cheers)} size={faces().row} bot={bot.id} />
			{#if scheduled}
				{@const rule = ruleInLine(scheduled.view.rule_text)}
				<h1 class="scheduled">
					<b>{scheduled.view.name}</b>
					<span class="rest" title="{scheduled.view.bot_name}, {rule}"
						><span class="task">{scheduled.view.bot_name}</span><span class="from">, {rule}</span></span
					>
				</h1>
				<span class="state s-{scheduled.hasRun ? bot.state : 'idle'}"
					>{scheduled.hasRun ? (bot.stopping && active ? 'Stopping' : stateLabel[bot.state]) : ''}</span
				>
				<button type="button" class="tool" onclick={scheduled.onrunnow}>Run now</button>
				{#if !scheduled.view.done}
					<button type="button" class="tool" onclick={scheduled.onpause}>{scheduled.view.paused ? 'Resume' : 'Pause'}</button>
				{/if}
			{:else}
				{@const task = bot.role || bot.title}
				<h1>
					<b>{bot.name}</b>
					<span class="rest" title={context ? `${task}, ${context}` : task}
						><span class="task">{task}</span>{#if context}<span class="from">, {context}</span>{/if}</span
					>
				</h1>
			{/if}
			{#if kind === 'schedule'}
				<!-- The schedule's own buttons stand in for New conversation. -->
			{:else if kind === 'remote'}
				<span class="state"></span>
			{:else}
				<span class="state s-{bot.state}">{bot.stopping && active ? 'Stopping' : stateLabel[bot.state]}</span>
				<button type="button" class="tool" disabled={!next.enabled} title={next.reason ?? 'Ctrl+Shift+N'} onclick={onnew}>
					New conversation <kbd>Ctrl+Shift+N</kbd>
				</button>
			{/if}
			<button type="button" class="tool" aria-pressed={inspectorOpen} title="Ctrl+I" onclick={ontoggleinspector}>
				Inspector <kbd>Ctrl+I</kbd>
			</button>
			{#if kind === 'bot' || kind === 'schedule'}
				<button type="button" class="tool" onclick={onedit}>Edit</button>
			{/if}
		</div>
	</header>
	{#if scheduled}
		<p class="standing"><span class="inner">{scheduled.standing}</span></p>
	{/if}

	<Transcript
		bind:this={transcript}
		{items}
		name={bot.name}
		label="Conversation with {bot.name}"
		working={bot.state === 'thinking' || bot.state === 'tool'}
		session={bot.conversation}
		requestId={request?.id ?? null}
		fadeFrom={editing && mine ? mine.id : null}
		waiting={thread?.waiting ?? []}
		onremove={remove}
		onopen={(attachment) => (viewing = attachment)}
		bots={app.bots}
		{onopenbot}
	>
		{#snippet after()}
			{#if showRow}
				{#if confirming}
					<div class="last-turn" role="group" aria-label="Try again">
						<span class="warning">{tryAgainWarning(bot.name, lastTurn.tools)}</span>
						<button
							type="button"
							class="act"
							bind:this={confirmButton}
							onclick={confirmTryAgain}
							onkeydown={onconfirmkeydown}>Try again</button
						>
						<button type="button" class="act" onclick={cancelTryAgain} onkeydown={onconfirmkeydown}>Cancel</button>
					</div>
				{:else}
					<div class="last-turn" role="group" aria-label="Last reply">
						{#if reply}
							<button type="button" class="act" onclick={copyReply} aria-live="polite">
								{rowCopy === 'copied' ? 'Copied' : rowCopy === 'failed' ? 'Copy failed' : 'Copy'}
							</button>
						{/if}
						{#if lastTurn.try_again}
							<button type="button" class="act" class:lead={bot.state === 'error'} bind:this={tryAgainButton} onclick={tryAgain}
								>Try again</button
							>
						{/if}
						{#if lastTurn.edit}
							<button type="button" class="act" onclick={startEditing}>Edit message</button>
						{/if}
					</div>
				{/if}
			{/if}
		{/snippet}
		{#snippet empty()}
			{#if thread?.loaded || (scheduled && !scheduled.hasRun)}
				<div class="empty">
					<Critter name={bot.look} mood={moodOf(bot, bot.id in alive.cheers)} size={faces().large} />
					<p>{emptyText}</p>
				</div>
			{/if}
		{/snippet}
	</Transcript>

	<div class="bottom">
		{#if request}
			<!-- Two conversations' requests can have the same id, and an answer typed for one is not for the other. -->
			{#key conversation}
				<RequestDock bind:this={dock} botName={bot.name} look={bot.look} {request} onanswer={answer} />
			{/key}
		{/if}
		{#if error && !readonly}
			<p class="error" role="alert">{error}</p>
		{/if}
		{#if readonly}
			{#if readonly.error && readonly.loaded}
				<p class="error" role="alert">{readonly.error}</p>
			{/if}
			<div class="readonly">
				{#if readonly.error && !readonly.loaded}
					<p role="alert">{readonly.error}</p>
					<button type="button" class="tool" onclick={readonly.onretry}>Try again</button>
				{:else}
					<p>
						This conversation is {readonly.from}. Continue it in Mosspit to carry on here. The original stays
						where it is.
					</p>
					<button
						type="button"
						class="action"
						disabled={readonly.continuing || !readonly.loaded}
						onclick={readonly.oncontinue}>{readonly.continuing ? 'Continuing…' : 'Continue in Mosspit'}</button
					>
				{/if}
			</div>
		{:else if scheduled && !scheduled.hasRun}
			<!-- Nothing to reply to before any run. -->
		{:else}
		<!-- svelte-ignore a11y_no_static_element_interactions -->
		<div class="composer" onmousedown={onboxmousedown}>
			{#if editing}
				<div class="note">
					<p>{editingNote(bot.name, lastTurn.tools)}</p>
					<button type="button" class="ctl" onclick={stopEditing}>Cancel <kbd>Esc</kbd></button>
				</div>
			{/if}
			<AttachmentTray
				attachments={tray}
				{reading}
				onremove={removeFromTray}
				onopen={(attachment) => (viewing = attachment)}
				onempty={() => composer?.focus()}
			/>
			<label class="visually-hidden" for="composer">Message {bot.name}</label>
			<MentionField
				id="composer"
				bind:element={composer}
				value={editing ? editing.text : draft}
				placeholder="Message {bot.name}"
				bots={taggable}
				aside={(other) => groupName(sectionOf(other, app.groups), app.groups)}
				{oninput}
				onkeydown={oncomposerkeydown}
				{onpaste}
			/>
			<div class="row" class:busy={canStop}>
				<button type="button" class="ctl" title="Ctrl+O" onclick={pickFiles}>Attach</button>
				<input
					class="visually-hidden"
					type="file"
					multiple
					tabindex="-1"
					aria-hidden="true"
					bind:this={picker}
					onchange={onpicked}
				/>
				<ModelMenu {bot} onedit={kind === 'bot' ? onedit : undefined} onchanged={() => composer?.focus()} />
				{#if kind === 'bot'}
					<EffortMenu {bot} onclosed={() => composer?.focus()} />
				{/if}
				<span class="hint">{hint}</span>
				{#if canStop}
					<button type="button" class="ctl stop" title="Ctrl+Shift+S" onclick={onstop}>Stop <kbd>Ctrl+Shift+S</kbd></button>
				{/if}
				<button
					type="button"
					class="send"
					disabled={!canSend}
					title="Enter sends, Shift+Enter adds a line"
					onclick={() => {
						submit();
						composer?.focus();
					}}>{sendWord}</button
				>
			</div>
		</div>
		{/if}
	</div>
	{#if dragging}
		<DropZone look={bot.look} name={bot.name} ondrop={ondropped} />
	{/if}
</main>

{#if viewing}
	<AttachmentViewer attachment={viewing} onclose={() => (viewing = null)} />
{/if}

<style>
	.main {
		position: relative;
		display: flex;
		flex-direction: column;
		min-width: 0;
		min-height: 0;
	}

	.inner,
	.bottom {
		width: 100%;
		max-width: 760px;
		margin-inline: auto;
		padding-inline: 20px;
	}

	.head {
		border-bottom: 1px solid var(--rule);
		container: head / inline-size;
	}

	.inner {
		display: flex;
		align-items: center;
		gap: 10px;
		min-height: 42px;
	}

	/* The name keeps its room; the role or rule after it is what gets cut. */
	h1 {
		display: flex;
		align-items: baseline;
		gap: 0.3em;
		min-width: 0;
		font-size: var(--text-l);
		font-weight: 600;
		white-space: nowrap;
	}

	h1 b {
		flex: none;
	}

	h1 .rest {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* A narrow header keeps its buttons' names and drops their key hints, which stay in their titles. */
	@container head (max-width: 820px) {
		.tool kbd {
			display: none;
		}
	}

	/* In the narrowest window a schedule's bot and rule go on a line of their own under its name. */
	@container head (max-width: 700px) {
		h1.scheduled {
			flex-wrap: wrap;
			row-gap: 0;
			padding-block: 4px;
		}

		h1.scheduled .rest {
			flex-basis: 100%;
		}
	}

	h1 .task {
		font-size: var(--text);
		font-weight: 400;
		color: var(--quiet);
	}

	h1 .from {
		font-size: var(--text);
		font-weight: 400;
		color: var(--faint);
	}

	.standing {
		border-bottom: 1px solid var(--rule);
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.standing .inner {
		display: block;
		min-height: 0;
		padding-block: 5px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.readonly {
		display: flex;
		align-items: center;
		gap: 16px;
		padding: 12px 14px;
		border: 1px solid var(--control);
		border-radius: var(--radius-l);
		background: var(--panel);
		color: var(--quiet);
	}

	.readonly p {
		flex: 1;
		min-width: 0;
	}

	.action {
		flex: none;
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 12px;
		border: 1px solid var(--moss);
		border-radius: var(--radius-m);
		background: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
		white-space: nowrap;
	}

	.action:hover:not(:disabled) {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}

	.action:disabled {
		opacity: 0.6;
	}

	.state {
		flex: none;
		margin-left: auto;
		white-space: nowrap;
		font-size: var(--text-s);
		font-weight: 600;
		color: var(--quiet);
	}

	.state.s-waiting {
		color: var(--waiting);
	}

	.state.s-thinking,
	.state.s-tool {
		color: var(--live);
	}

	.state.s-error,
	.state.s-stop_unconfirmed {
		color: var(--stuck);
	}

	.tool {
		flex: none;
		display: inline-flex;
		align-items: center;
		gap: 6px;
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.tool:hover:not(:disabled) {
		background: var(--hover);
	}

	.tool[aria-pressed='true'] {
		color: var(--ink);
	}

	/* The text of each button lines up with the message text above. */
	.last-turn {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 2px;
		margin: -8px 0 0 -6px;
		color: var(--faint);
		font-size: var(--text-s);
	}

	.act {
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--faint);
		font-size: var(--text-s);
		line-height: var(--line);
		transition: background-color 120ms var(--ease);
	}

	.act:hover {
		background: var(--hover);
		color: var(--ink);
	}

	/* After an error, trying again is the way on, so it is drawn as a button. */
	.act.lead {
		min-height: var(--target);
		padding: 0 10px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--ink);
	}

	.last-turn:has(.lead) {
		gap: 6px;
		margin-left: 0;
	}

	.warning {
		padding: 0 6px;
		color: var(--quiet);
	}

	.warning ~ .act {
		color: var(--quiet);
	}

	.empty {
		display: flex;
		align-items: center;
		gap: 12px;
		color: var(--quiet);
	}

	.bottom {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding-bottom: 14px;
	}

	.error {
		margin-bottom: -4px;
		color: var(--stuck);
		font-size: var(--text-s);
		overflow-wrap: anywhere;
	}

	/* The message box. Its controls' text lines up with the text typed above them. */
	.composer {
		position: relative;
		display: flex;
		flex-direction: column;
		padding: 10px 10px 10px 14px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-l);
		background: var(--panel);
		cursor: text;
		container: box / inline-size;
	}

	.composer:focus-within {
		border-color: var(--control);
	}

	.row {
		display: flex;
		gap: 4px;
		align-items: center;
		margin: 8px 0 0 -6px;
		font-size: var(--text-s);
		cursor: default;
	}

	.ctl {
		flex: none;
		display: inline-flex;
		align-items: center;
		gap: 6px;
		min-height: var(--target);
		padding: 0 6px;
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.ctl:hover {
		background: var(--hover);
		color: var(--ink);
	}

	/* What becomes of a message sent now. It keeps to the right, and the chip gives way before it. */
	.hint {
		flex: 0 1 auto;
		min-width: 0;
		margin-left: auto;
		padding-inline: 6px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		color: var(--faint);
	}

	.stop {
		margin-right: 4px;
		border: 1px solid var(--control);
		color: var(--ink);
	}

	.send {
		flex: none;
		display: inline-flex;
		align-items: center;
		min-height: var(--target);
		padding: 0 12px;
		border: 1px solid var(--moss);
		border-radius: var(--radius-m);
		background: var(--moss);
		color: var(--on-moss);
		font-size: var(--text-s);
		font-weight: 600;
		white-space: nowrap;
	}

	.send:hover:not(:disabled) {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}

	/* With nothing to send it keeps its place and shape and gives up its colour. */
	.send:disabled {
		border-color: var(--rule);
		background: none;
		color: var(--faint);
		opacity: 1;
	}

	/* While Stop shows in a narrow box, the chip drops its backend and Stop its key, which stays in its title. */
	@container box (max-width: 620px) {
		.busy :global(.on),
		.stop kbd {
			display: none;
		}
	}

	/* Beside Stop and the thinking effort the chip drops its backend, and the line gives way before the model. */
	.busy:has(:global(.effort)) :global(.on) {
		display: none;
	}

	.busy:has(:global(.effort)) :global(.wrap) {
		flex-shrink: 1;
	}

	.busy:has(:global(.effort)) .hint {
		flex-shrink: 1000000;
	}

	/* Editing an earlier message heads the box it is edited in. */
	.note {
		display: flex;
		align-items: center;
		gap: 10px;
		margin: -4px -6px 8px 0;
		padding-bottom: 6px;
		border-bottom: 1px solid var(--rule);
		color: var(--quiet);
		font-size: var(--text-s);
		cursor: default;
	}

	.note p {
		flex: 1;
		min-width: 0;
	}
</style>
