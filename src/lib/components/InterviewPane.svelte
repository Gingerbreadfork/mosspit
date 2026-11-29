<script lang="ts">
	import { tick } from 'svelte';
	import { clockTime } from '$lib/core/fact';
	import type { InterviewDraft } from '$lib/core/index';
	import type { BotDraft } from '$lib/editor.svelte';
	import { nameOr } from '$lib/identity';
	import { currentQuestion, placeholder, progress, replacesWork, wordsLine, workingText } from '$lib/interview';
	import type { Interview } from '$lib/interview.svelte';
	import '$lib/styles/conversation.css';
	import '$lib/styles/side-pane.css';

	interface Props {
		draft: BotDraft;
		interview: Interview;
		/** Puts the draft into the editor and ends the interview. */
		onuse: (draft: InterviewDraft) => void;
		/** Ends the interview without changing anything. */
		onend: () => void;
	}

	let { draft, interview, onuse, onend }: Props = $props();

	const id = $props.id();
	let composer = $state<HTMLTextAreaElement>();
	let scroller = $state<HTMLElement>();
	let draftLine = $state<HTMLElement>();

	const name = $derived(nameOr(draft.name));
	const now = $derived(interview.state);
	const step = $derived(now.step.kind);
	const question = $derived(currentQuestion(now));
	const working = $derived(workingText(now));
	const replacing = $derived(now.draft !== null && replacesWork(draft, now.draft));
	const typing = $derived(step === 'goal' || step === 'question');

	// Each new question, and the goal step, puts the cursor in the composer.
	$effect(() => {
		if (!typing) return;
		void now.index;
		void now.answers.length;
		tick().then(() => composer?.focus());
	});

	// Keeps the newest line in view, including when the bottom area changes height.
	// A long draft is shown from its start rather than its end.
	$effect(() => {
		void now.lines.length;
		void working;
		const el = scroller;
		if (!el) return;
		const follow = () => {
			const end = el.scrollHeight - el.clientHeight;
			if (!draftLine || now.lines.at(-1)?.kind !== 'draft') return void (el.scrollTop = end);
			const top = draftLine.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop;
			el.scrollTop = Math.min(end, top - 16);
		};
		follow();
		const observer = new ResizeObserver(follow);
		observer.observe(el);
		return () => observer.disconnect();
	});

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.isComposing) {
			event.preventDefault();
			interview.send();
		}
	}
</script>

<section class="side-pane" aria-labelledby="{id}-title">
	<div class="intro">
		<div class="head">
			<h3 id="{id}-title">Interview</h3>
			<button type="button" class="quiet-btn" onclick={onend}>Back to Try it</button>
		</div>
		<p class="note">
			{name} asks a few questions, then drafts its own role and instructions. Nothing on the left changes until you use the draft.
		</p>
	</div>

	<div class="conversation" bind:this={scroller}>
		<div class="thread" role="log" aria-label="Interview with {name}">
			{#each now.lines as line (line.id)}
				{#if line.kind === 'bot'}
					<article>
						<div class="who"><b>{name}</b> {clockTime(line.at)}</div>
						<p class="text">{line.text}</p>
					</article>
				{:else if line.kind === 'you'}
					<article class="you">
						<div class="who"><b>You</b> {clockTime(line.at)}</div>
						{#if line.text}
							<p class="text">{line.text}</p>
						{:else}
							<p class="text skipped">Skipped</p>
						{/if}
					</article>
				{:else if line.kind === 'error'}
					<p class="event stuck"><span class="time">{clockTime(line.at)}</span> {line.text}</p>
				{:else}
					<article bind:this={draftLine}>
						<div class="who"><b>{name}</b> {clockTime(line.at)}</div>
						<div class="draft">
							<div>
								<p class="label">Role</p>
								<p class="text">{line.draft.role}</p>
							</div>
							<div>
								<p class="label">Instructions</p>
								<p class="text">{line.draft.instructions}</p>
							</div>
							<p class="label">{wordsLine(line.draft.instructions)}</p>
						</div>
					</article>
				{/if}
			{/each}
			{#if working}
				<p class="event">{working}</p>
			{/if}
		</div>
	</div>

	<div class="bottom">
		{#if question}
			<p class="note">{progress(now)}</p>
			{#if question.choices.length > 0}
				<div class="choices" role="group" aria-label={question.question}>
					{#each question.choices as choice, i (i)}
						<button type="button" class="ask" onclick={() => interview.choose(choice)}>{choice}</button>
					{/each}
				</div>
			{/if}
		{/if}

		{#if typing || interview.busy}
			<div class="composer">
				<label class="visually-hidden" for="{id}-text">{step === 'goal' ? `What you want ${name} to do` : 'Your answer'}</label>
				<textarea
					id="{id}-text"
					bind:this={composer}
					bind:value={interview.text}
					rows="2"
					placeholder={placeholder(now, name)}
					disabled={interview.busy}
					{onkeydown}
				></textarea>
				{#if interview.busy}
					<button type="button" class="act" onclick={() => interview.stop()}>Stop</button>
				{:else}
					<button type="button" class="act" disabled={!interview.text.trim()} onclick={() => interview.send()}>Send</button>
				{/if}
			</div>
		{/if}

		{#if question}
			<div class="row">
				<button type="button" class="quiet-btn" onclick={() => interview.skip()}>Skip</button>
			</div>
		{:else if step === 'draft' && now.draft}
			{@const used = now.draft}
			{#if replacing}
				<p class="note">Using it replaces the role and instructions on the left. You can put them back until you edit them.</p>
			{/if}
			<div class="row">
				<button type="button" class="btn" onclick={() => onuse(used)}>Use this draft</button>
				<button type="button" class="btn" onclick={() => interview.askMore()}>Ask me more</button>
				<button type="button" class="btn" onclick={onend}>Discard</button>
			</div>
		{:else if step === 'failed'}
			<div class="row">
				<button type="button" class="btn" onclick={() => interview.retry()}>Try again</button>
				<button type="button" class="btn" onclick={onend}>Back to Try it</button>
			</div>
		{/if}
	</div>
</section>

<style>
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
	}

	.skipped {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.choices {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 6px;
	}

	.draft {
		display: flex;
		flex-direction: column;
		gap: 10px;
		margin-top: 4px;
		padding: 10px 12px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-l);
	}

	.label {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.row {
		flex-wrap: wrap;
	}
</style>
