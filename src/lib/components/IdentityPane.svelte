<script lang="ts">
	import { tick } from 'svelte';
	import { app } from '$lib/app.svelte';
	import Critter from '$lib/critter/Critter.svelte';
	import type { Mood } from '$lib/critter/draw';
	import type { BotDraft } from '$lib/editor.svelte';
	import { EXAMPLES, INSTRUCTIONS_LENGTH, instructionsStatus, NAME_LENGTH, nameOr, ROLE_LENGTH } from '$lib/identity';
	import AgentPlace from './AgentPlace.svelte';
	import ChatPlace from './ChatPlace.svelte';
	import ClaudePlace from './ClaudePlace.svelte';
	import CodexPlace from './CodexPlace.svelte';
	import GroupField from './GroupField.svelte';
	import LookChooser from './LookChooser.svelte';
	import RunsOn from './RunsOn.svelte';
	import SentPreview from './SentPreview.svelte';

	interface Props {
		draft: BotDraft;
		/** The big face's mood, which follows a running trial. */
		mood: Mood;
		/** Whether "What … is sent" is open. */
		sentOpen?: boolean;
		/** Called by Enter in the Name or Role field. */
		onsubmit: () => void;
		/** True while an interview is under way, which hides the button that starts one. */
		interviewing: boolean;
		oninterview: () => void;
	}

	let { draft, mood, sentOpen = $bindable(false), onsubmit, interviewing, oninterview }: Props = $props();

	const id = $props.id();
	let choosing = $state(false);
	let nameInput = $state<HTMLInputElement>();
	let instructionsInput = $state<HTMLTextAreaElement>();

	const status = $derived(instructionsStatus(draft.instructions));
	const showExamples = $derived(draft.example || (draft.role === '' && draft.instructions === ''));

	export function focusName() {
		nameInput?.focus();
		nameInput?.select();
	}

	/** Puts the cursor at the end of the instructions. With `reveal` false the pane stays where it is. */
	export function focusInstructions(reveal = true) {
		const el = instructionsInput;
		if (!el) return;
		el.focus({ preventScroll: !reveal });
		el.setSelectionRange(el.value.length, el.value.length);
		el.scrollTop = el.scrollHeight;
	}

	// The textarea grows with its text between its CSS minimum and maximum.
	$effect(() => {
		void draft.instructions;
		const el = instructionsInput;
		if (!el) return;
		el.style.height = 'auto';
		el.style.height = `${el.scrollHeight + 2}px`;
	});

	function onfieldkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.isComposing && !event.ctrlKey) {
			event.preventDefault();
			onsubmit();
		}
	}

	async function useExample(label: string) {
		draft.applyExample(label);
		await tick();
		focusInstructions();
	}
</script>

<div class="pane">
	<div class="who">
		<div class="face">
			<Critter name={draft.face} {mood} size={64} label="{nameOr(draft.name)}'s face" />
			<button type="button" class="quiet-btn" aria-expanded={choosing} onclick={() => (choosing = !choosing)}>
				{choosing ? 'Hide looks' : 'Change look'}
			</button>
		</div>
		<!-- Name over role, as the bot list and the thread header show them. -->
		<div class="card">
			<label class="field name">
				<span>Name</span>
				<input bind:this={nameInput} bind:value={draft.name} required maxlength={NAME_LENGTH} onkeydown={onfieldkeydown} />
			</label>
			<div class="field">
				<label for="{id}-role">Role</label>
				<input
					id="{id}-role"
					bind:value={draft.role}
					maxlength={ROLE_LENGTH}
					placeholder="Reviews pull requests"
					aria-describedby="{id}-role-hint"
					oninput={() => draft.edited()}
					onkeydown={onfieldkeydown}
				/>
			</div>
		</div>
	</div>
	<p class="note hint" id="{id}-role-hint">The role shows under {nameOr(draft.name)}'s name and tells it what it is for.</p>
	{#if choosing}
		<LookChooser {draft} />
	{/if}

	{#if app.groups.length > 0}
		<GroupField {draft} {onsubmit} />
	{/if}
	<RunsOn {draft} />
	{#if draft.isCodex}
		<CodexPlace {draft} />
	{:else if draft.isClaude}
		<ClaudePlace {draft} />
	{:else if draft.isAgent}
		<AgentPlace {draft} />
	{:else if draft.isChat}
		<ChatPlace {draft} />
	{/if}

	<div class="field">
		<div class="label-row">
			<label for="{id}-instructions">Instructions</label>
			{#if !interviewing}
				<button type="button" class="quiet-btn" disabled={!draft.sendable} onclick={oninterview}
					>Draft with an interview</button
				>
			{/if}
		</div>
		<textarea
			id="{id}-instructions"
			bind:this={instructionsInput}
			bind:value={draft.instructions}
			maxlength={INSTRUCTIONS_LENGTH}
			placeholder="How should {nameOr(draft.name)} work and answer?"
			aria-describedby="{id}-instructions-status"
			oninput={() => draft.edited()}
		></textarea>
		<p class="note" class:near={status.nearLimit} id="{id}-instructions-status">{status.text}</p>
	</div>

	{#if draft.replaced}
		<div class="examples">
			<button type="button" class="quiet-btn" onclick={() => draft.putBack()}>Put back what was there</button>
		</div>
	{:else if showExamples}
		<div class="examples">
			{#if draft.example}
				<button type="button" class="quiet-btn" onclick={() => draft.clearExample()}>Clear the example</button>
			{:else}
				<p class="note">Or start from an example</p>
				<div class="choices">
					{#each EXAMPLES as example (example.label)}
						<button type="button" class="btn" onclick={() => useExample(example.label)}>{example.label}</button>
					{/each}
				</div>
			{/if}
		</div>
	{/if}

	<SentPreview {draft} bind:open={sentOpen} />
</div>

<style>
	.pane {
		display: flex;
		flex-direction: column;
		gap: 14px;
		padding: 16px 18px 20px;
	}

	.field > label,
	.label-row label {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	/* Keeps its height when the button is hidden, so the field does not move. */
	.label-row {
		min-height: var(--target);
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
	}

	.who {
		display: grid;
		grid-template-columns: minmax(84px, max-content) minmax(0, 1fr);
		gap: 14px;
		align-items: start;
	}

	.card {
		display: flex;
		flex-direction: column;
		gap: 8px;
		min-width: 0;
	}

	/* The hint belongs to the card above it. */
	.hint {
		margin-top: -8px;
	}

	.face {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 6px;
	}

	.name input {
		min-height: calc(var(--target) + 10px);
		font-size: calc(var(--text) + 3px);
		font-weight: 600;
	}

	textarea {
		min-height: calc(8 * 1.5em + 14px);
		max-height: calc(16 * 1.5em + 14px);
		padding: 6px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
		line-height: 1.5;
		resize: none;
		overflow-y: auto;
	}

	textarea:focus-visible {
		outline-offset: 0;
	}

	input::placeholder,
	textarea::placeholder {
		color: var(--faint);
	}

	.note.near {
		color: var(--waiting);
	}

	.examples {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 6px;
		margin-top: -4px;
	}

	.choices {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 6px;
		align-self: stretch;
	}

	.choices .btn {
		justify-content: flex-start;
	}

	.quiet-btn {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.quiet-btn:hover:not(:disabled) {
		background: var(--hover);
	}

	.quiet-btn:disabled {
		opacity: 0.5;
	}
</style>
