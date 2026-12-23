<script lang="ts">
	import { tick } from 'svelte';
	import type { Answer } from '$lib/core/index';
	import type { BotDraft } from '$lib/editor.svelte';
	import { nameOr, trialDraftMoved } from '$lib/identity';
	import { answerTrial, resetTrial, sendTrial, stopTrial, trial, trialRunning } from '$lib/trial.svelte';
	import RequestDock from './RequestDock.svelte';
	import Transcript from './Transcript.svelte';
	import '$lib/styles/side-pane.css';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();
	let text = $state('');
	let composer = $state<HTMLTextAreaElement>();
	let transcript = $state<ReturnType<typeof Transcript>>();

	const name = $derived(nameOr(draft.name));
	const items = $derived(trial.thread?.items ?? []);
	const request = $derived(trial.thread?.request ?? null);
	const running = $derived(trialRunning());
	const stopping = $derived(trial.row?.stopping ?? false);
	const why = $derived(draft.sendable ? '' : !draft.backend ? 'Connect a backend first.' : 'Choose a model first.');
	const moved = $derived(items.length > 0 && trialDraftMoved(trial.last, draft));

	/** First questions that show a role at work without the person having to think of one. */
	const QUESTIONS = [
		'Who are you and what do you do?',
		'How would you start on a task I give you?',
		'What would you check before calling something done?'
	];

	async function send() {
		const message = text.trim();
		if (!message || running || why) return;
		text = '';
		transcript?.toLatest();
		const model = draft.sentModel;
		const codex = draft.hasPlace ? { ...draft.codexSettings } : null;
		const agent = draft.isAgent ? { folder: draft.folder, options: { ...draft.agentSettings.options } } : null;
		const ok = await sendTrial(
			draft.backendId,
			draft.handle,
			model,
			{ name: draft.name, role: draft.role, instructions: draft.instructions, codex, agent },
			message
		);
		if (!ok && !text) text = message;
	}

	function ask(question: string) {
		text = question;
		send();
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.isComposing) {
			event.preventDefault();
			send();
		}
	}

	async function answer(choice: Answer) {
		await answerTrial(choice);
		await tick();
		composer?.focus();
	}

	export function focusComposer() {
		composer?.focus();
	}

	function startOver() {
		resetTrial();
		composer?.focus();
	}
</script>

<section class="side-pane" aria-labelledby="{id}-title">
	<div class="intro">
		<h3 id="{id}-title">Try it</h3>
		<p class="note">
			A scratch conversation that uses what is written on the left. Nothing here is saved to {name}'s conversation.
			{#if draft.backend?.kind === 'hermes'}It is a real Hermes run, so its tools can act.{/if}
		</p>
	</div>

	{#if items.length === 0}
		<div class="start">
			<p class="note">Try asking</p>
			{#each QUESTIONS as question (question)}
				<button type="button" class="ask" disabled={!!why || running || trial.sending} onclick={() => ask(question)}>
					{question}
				</button>
			{/each}
		</div>
	{:else}
		<Transcript
			bind:this={transcript}
			{items}
			{name}
			label="Trial conversation with {name}"
			working={trial.row?.state === 'thinking' || trial.row?.state === 'tool'}
			session={trial.id ?? ''}
			requestId={request?.id ?? null}
		/>
	{/if}

	<div class="bottom">
		{#if request}
			<RequestDock botName={name} look={draft.face} {request} onanswer={answer} />
		{/if}
		{#if trial.error}
			<p class="error" role="alert">{trial.error}</p>
		{/if}
		<div class="composer" class:disabled={!!why}>
			<label class="visually-hidden" for="{id}-message">Message to try</label>
			<textarea
				id="{id}-message"
				bind:this={composer}
				bind:value={text}
				rows="2"
				placeholder="Ask {name} something"
				disabled={!!why}
				{onkeydown}
			></textarea>
			{#if running}
				<button type="button" class="act" disabled={stopping || trial.sending} onclick={stopTrial}>Stop</button>
			{:else}
				<button type="button" class="act" disabled={!!why || !text.trim()} onclick={send}>Send</button>
			{/if}
		</div>
		{#if moved}
			<p class="note">Earlier replies stay in this conversation and can pull the next ones their way. Start over for a clean try.</p>
		{/if}
		<div class="row">
			<button type="button" class="quiet-btn" disabled={items.length === 0 || running} onclick={startOver}>Start over</button>
			{#if why}
				<p class="note">{why}</p>
			{/if}
		</div>
	</div>
</section>

<style>
	/* Sits just above the composer, where the first message would be typed. */
	.start {
		flex: 1;
		display: flex;
		flex-direction: column;
		justify-content: flex-end;
		align-items: flex-start;
		gap: 6px;
		min-height: 0;
		padding: 0 20px 12px;
	}

	.error {
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
</style>
