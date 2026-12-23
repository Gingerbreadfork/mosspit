<script lang="ts">
	import { onDestroy, tick, untrack } from 'svelte';
	import { deleteBotQuestion } from '$lib/conversations';
	import type { BotView, CommandError, InterviewDraft } from '$lib/core/index';
	import type { Mood } from '$lib/critter/draw';
	import { BotDraft } from '$lib/editor.svelte';
	import { nameOr } from '$lib/identity';
	import { Interview } from '$lib/interview.svelte';
	import { resetTrial, runsOn, trial } from '$lib/trial.svelte';
	import { MOOD_FOR } from '$lib/types';
	import Dialog from './Dialog.svelte';
	import IdentityPane from './IdentityPane.svelte';
	import InterviewPane from './InterviewPane.svelte';
	import TrialPane from './TrialPane.svelte';

	interface Props {
		/** The bot to edit; leave out to create one. */
		bot?: BotView;
		/** The group a new bot starts in, when there is one. */
		group?: string | null;
		onclose: () => void;
		/** Deletes the bot being edited. Rejects with a `CommandError`. */
		ondelete?: () => Promise<void>;
	}

	let { bot, group = null, onclose, ondelete }: Props = $props();

	const TABS = ['Identity', 'Try it'] as const;
	type Tab = (typeof TABS)[number];

	const id = $props.id();
	// The editor works on the bot as it was when opened.
	const draft = new BotDraft(
		untrack(() => (bot ? $state.snapshot(bot) : undefined)),
		untrack(() => group)
	);
	const openedAs = untrack(() => bot?.name ?? '');

	let width = $state(window.innerWidth);
	let tab = $state<Tab>('Identity');
	const tabButtons = $state<Partial<Record<Tab, HTMLButtonElement>>>({});
	let pane = $state<ReturnType<typeof IdentityPane>>();
	let trialPane = $state<ReturnType<typeof TrialPane>>();
	let interview = $state<Interview | null>(null);
	let keepButton = $state<HTMLButtonElement>();
	let keepBotButton = $state<HTMLButtonElement>();
	let deleteBotButton = $state<HTMLButtonElement>();
	let saving = $state(false);
	let error = $state('');
	let confirming = $state(false);
	let confirmingDelete = $state(false);
	let deleting = $state(false);
	let focused = false;

	const creating = $derived(draft.mode === 'new');
	const title = $derived(creating ? 'New bot' : `Edit ${draft.saved?.name ?? openedAs}`);
	const tabbed = $derived(width < 900);
	const mood = $derived.by((): Mood => {
		if (interview?.busy) return 'thinking';
		const state = trial.row?.state;
		if (state === 'thinking' || state === 'tool' || state === 'waiting' || state === 'stop_unconfirmed') return MOOD_FOR[state];
		return trial.sending ? 'thinking' : 'happy';
	});

	// Creating starts in the name, ready to be replaced; editing starts at the end of the instructions.
	$effect(() => {
		if (focused || !draft.ready || !pane) return;
		focused = true;
		// An opened bot shows its name and look first, with the cursor ready in its instructions.
		tick().then(() => (draft.mode === 'new' ? pane?.focusName() : pane?.focusInstructions(false)));
	});

	// A trial runs on what was chosen when it opened, so a new choice starts it over.
	$effect(() => {
		const on = runsOn(
			draft.backendId,
			draft.handle,
			draft.sentModel,
			draft.hasPlace ? draft.codexSettings : null,
			draft.isAgent ? draft.agentSettings : null
		);
		if (trial.id && trial.on !== on) untrack(resetTrial);
	});

	onDestroy(() => {
		interview?.close();
		resetTrial();
	});

	function startInterview() {
		interview = new Interview(() => ({
			backend: draft.backendId,
			model: draft.needsModel ? draft.model : null,
			name: draft.name.trim(),
			role: draft.role,
			instructions: draft.instructions
		}));
		tab = 'Try it';
	}

	async function endInterview() {
		interview?.close();
		interview = null;
		await tick();
		trialPane?.focusComposer();
	}

	function useDraft(used: InterviewDraft) {
		draft.useInterviewDraft(used);
		resetTrial();
		endInterview();
	}

	async function save() {
		if (!draft.canSave || saving) return;
		saving = true;
		error = '';
		try {
			await draft.save();
			onclose();
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			saving = false;
		}
	}

	/** Closes, or asks first when there is unsaved work. While a question shows, it answers Keep. */
	function requestClose() {
		if (saving || deleting) return;
		if (confirmingDelete) {
			keepBot();
			return;
		}
		if (confirming) {
			confirming = false;
			return;
		}
		if (!draft.unsaved) {
			onclose();
			return;
		}
		confirming = true;
		tick().then(() => keepButton?.focus());
	}

	function askDelete() {
		confirming = false;
		confirmingDelete = true;
		tick().then(() => keepBotButton?.focus());
	}

	async function keepBot() {
		confirmingDelete = false;
		await tick();
		deleteBotButton?.focus();
	}

	async function deleteBot() {
		if (!ondelete || deleting) return;
		deleting = true;
		error = '';
		try {
			await ondelete();
			onclose();
		} catch (e) {
			error = (e as CommandError).message;
			confirmingDelete = false;
		} finally {
			deleting = false;
		}
	}

	async function duplicate() {
		draft.duplicate();
		interview?.close();
		interview = null;
		resetTrial();
		error = '';
		confirming = false;
		confirmingDelete = false;
		tab = 'Identity';
		await tick();
		pane?.focusName();
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && event.ctrlKey && !event.isComposing) {
			event.preventDefault();
			save();
		}
	}

	function ontabkeydown(event: KeyboardEvent) {
		if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight' && event.key !== 'Home' && event.key !== 'End') return;
		event.preventDefault();
		const to = event.key === 'Home' ? TABS[0] : event.key === 'End' ? TABS[1] : TABS[1 - TABS.indexOf(tab)];
		tab = to;
		tabButtons[to]?.focus();
	}
</script>

<svelte:window bind:innerWidth={width} />

<Dialog {title} large {onclose} onrequestclose={requestClose}>
	<!-- Ctrl+Enter saves from anywhere inside; the fields keep their own keys. -->
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div class="editor" {onkeydown}>
		{#if tabbed}
			<div class="tabs" role="tablist" aria-label="Editor views" tabindex="-1" onkeydown={ontabkeydown}>
				{#each TABS as t (t)}
					<button
						bind:this={tabButtons[t]}
						type="button"
						role="tab"
						id="{id}-tab-{t}"
						aria-controls="{id}-panel-{t}"
						aria-selected={tab === t}
						tabindex={tab === t ? 0 : -1}
						class:on={tab === t}
						onclick={() => (tab = t)}>{t === 'Try it' && interview ? 'Interview' : t}</button
					>
				{/each}
			</div>
		{/if}
		<div class="body" class:tabbed>
			<div
				class="left"
				id="{id}-panel-Identity"
				role={tabbed ? 'tabpanel' : undefined}
				aria-labelledby={tabbed ? `${id}-tab-Identity` : undefined}
				hidden={tabbed && tab !== 'Identity'}
			>
				{#if draft.ready}
					<IdentityPane
						bind:this={pane}
						{draft}
						{mood}
						onsubmit={save}
						interviewing={interview !== null}
						oninterview={startInterview}
					/>
				{/if}
			</div>
			<div
				class="right"
				id="{id}-panel-Try it"
				role={tabbed ? 'tabpanel' : undefined}
				aria-labelledby={tabbed ? `${id}-tab-Try it` : undefined}
				hidden={tabbed && tab !== 'Try it'}
			>
				<!-- The trial stays underneath an interview and comes back as it was. -->
				<div class="slot" hidden={interview !== null}>
					<TrialPane bind:this={trialPane} {draft} />
				</div>
				{#if interview}
					<InterviewPane {draft} {interview} onuse={useDraft} onend={endInterview} />
				{/if}
			</div>
		</div>
		<footer>
			<div class="start">
				{#if !creating}
					<button type="button" class="btn" onclick={duplicate}>Duplicate</button>
					{#if ondelete}
						<button bind:this={deleteBotButton} type="button" class="btn quiet" onclick={askDelete}>Delete bot</button>
					{/if}
				{/if}
				{#if error || draft.loadError}
					<p class="note" role="alert">{error || draft.loadError}</p>
				{:else if !creating && draft.changed}
					<p class="note">Changes apply from {nameOr(draft.name)}'s next message.</p>
				{/if}
			</div>
			<div class="end">
				{#if confirmingDelete && bot}
					<p>{deleteBotQuestion(draft.saved?.name ?? openedAs, bot.conversations)}</p>
					<button bind:this={keepBotButton} type="button" class="btn" disabled={deleting} onclick={keepBot}>
						Keep
					</button>
					<button type="button" class="btn danger" disabled={deleting} onclick={deleteBot}>Delete</button>
				{:else if confirming}
					<p>Discard your changes?</p>
					<button bind:this={keepButton} type="button" class="btn" onclick={() => (confirming = false)}>Keep editing</button>
					<button type="button" class="btn danger" onclick={onclose}>Discard</button>
				{:else}
					<button type="button" class="btn" onclick={requestClose}>Cancel <kbd>Esc</kbd></button>
					<button type="button" class="btn primary" disabled={!draft.canSave || saving} onclick={save}>
						{#if creating}{saving ? 'Creating…' : 'Create'}{:else}{saving ? 'Saving…' : 'Save'}{/if}
					</button>
				{/if}
			</div>
		</footer>
	</div>
</Dialog>

<style>
	.editor {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0;
	}

	.body {
		flex: 1;
		min-height: 0;
		display: grid;
		grid-template-columns: 440px minmax(0, 1fr);
	}

	.body.tabbed {
		grid-template-columns: minmax(0, 1fr);
	}

	.left {
		min-height: 0;
		overflow-y: auto;
		border-right: 1px solid var(--rule);
	}

	.tabbed .left {
		border-right: 0;
	}

	.right {
		min-width: 0;
		min-height: 0;
	}

	.slot {
		height: 100%;
	}

	.left[hidden],
	.right[hidden],
	.slot[hidden] {
		display: none;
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
	}

	.tabs button:hover {
		color: var(--ink);
	}

	.tabs button:focus-visible {
		outline-offset: -2px;
	}

	.tabs button.on {
		color: var(--ink);
		background: var(--panel);
		border-color: var(--rule);
		margin-bottom: -1px;
		padding-bottom: 7px;
	}

	footer {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		padding: 10px 18px;
		border-top: 1px solid var(--rule);
	}

	.start,
	.end {
		display: flex;
		align-items: center;
		gap: 10px;
		min-width: 0;
	}

	.end {
		flex: none;
		gap: 6px;
	}

	.end p {
		margin-right: 4px;
	}

	.btn.quiet {
		color: var(--quiet);
	}
</style>
