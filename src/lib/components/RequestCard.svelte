<script lang="ts">
	import type { Answer, RequestView } from '$lib/core/index';
	import Critter from '$lib/critter/Critter.svelte';
	import {
		choiceLabel,
		COMMAND_ROWS,
		commandLines,
		extraChoices,
		isTextField,
		offersAlways,
		offersDeny,
		offersDenyAlways,
		offersOnce,
		scrollNote
	} from '$lib/request-keys';
	import { faces } from '$lib/ui.svelte';

	interface Props {
		botName: string;
		/** The seed of the bot's face, when it differs from the name. */
		look?: string;
		request: RequestView;
		/** The request the keys act on, drawn with the waiting border. */
		current?: boolean;
		onanswer: (answer: Answer) => void;
		/** Makes the bot's name a button. */
		onname?: () => void;
		/** Shown in place of the actions once an answer is on its way. */
		sent?: string;
		error?: string;
		/** Where the request comes from when it isn't the bot's own conversation, such as a schedule's name. */
		context?: string;
	}

	let { botName, look, request, current = true, onanswer, onname, sent = '', error = '', context = '' }: Props = $props();

	const id = $props.id();
	let typing = $state(false);
	let written = $state('');

	const approval = $derived(request.kind === 'approval');

	let commandBox = $state<HTMLElement>();
	// A long line can wrap past the box too, which only a measurement shows.
	let wrapsPast = $state(false);
	const scrolls = $derived(
		request.command !== null && (commandLines(request.command) > COMMAND_ROWS || wrapsPast)
	);

	$effect(() => {
		const box = commandBox;
		void request.command;
		if (!box || typeof ResizeObserver === 'undefined') return;
		const measure = () => (wrapsPast = box.scrollHeight > box.clientHeight + 1);
		const observer = new ResizeObserver(measure);
		observer.observe(box);
		measure();
		return () => observer.disconnect();
	});
	const once = $derived(offersOnce(request));
	const always = $derived(offersAlways(request));
	const deny = $derived(offersDeny(request));
	const denyAlways = $derived(offersDenyAlways(request));
	const extra = $derived(extraChoices(request));

	// The list of requests is replaced whenever one changes, so only another id clears the answer.
	const requestId = $derived(request.id);
	$effect(() => {
		void requestId;
		written = '';
	});

	function sendWritten(event: SubmitEvent) {
		event.preventDefault();
		const value = written.trim();
		if (value) onanswer({ type: 'text', value });
	}

	function onfocuschange() {
		typing = isTextField(document.activeElement);
	}
</script>

<svelte:window onfocusin={onfocuschange} onfocusout={onfocuschange} />

<div class="card" class:current class:typing>
	<div class="top">
		<Critter name={look ?? botName} mood="needs" size={faces().large} />
		<p>
			{#if onname}
				<button type="button" class="name" title="Go to {botName}" onclick={onname}>{botName}</button>
			{:else}
				<b>{botName}</b>
			{/if}
			{request.summary}
			{#if context}<span class="context">{context}</span>{/if}
		</p>
	</div>
	{#if request.command}
		<!-- The core writes hidden characters out, so what shows is what would run. A box that
		     scrolls takes focus, so it can be scrolled from the keyboard. -->
		<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
		<pre
			class="command"
			bind:this={commandBox}
			tabindex={scrolls ? 0 : undefined}
			aria-describedby={scrolls ? `${id}-lines` : undefined}>{request.command}</pre>
		{#if scrolls}
			<p class="lines" id="{id}-lines">{scrollNote(request.command)}</p>
		{/if}
	{/if}
	{#if request.flagged && !sent}
		<p class="flagged">The backend marked this command as risky. Read it before you allow it.</p>
	{/if}
	{#if sent}
		<p class="sent" role="status">{sent}</p>
	{:else}
		<div class="choices">
			{#if approval}
				<!-- The answers that allow run from the narrowest to the widest, and refusing stands apart. -->
				{#if once}
					<button type="button" class:primary={current && !request.flagged} onclick={() => onanswer({ type: 'allow_once' })}>
						Allow once {#if current}<kbd>Y</kbd>{/if}
					</button>
				{/if}
				{#each extra as choice (choice)}
					<button type="button" onclick={() => onanswer({ type: 'text', value: choice })}>{choiceLabel(choice)}</button>
				{/each}
				{#if always}
					<button type="button" onclick={() => onanswer({ type: 'allow_always' })}>
						Always allow {#if current}<kbd>Shift+Y</kbd>{/if}
					</button>
				{/if}
				{#if deny}
					<button type="button" class="refuse" onclick={() => onanswer({ type: 'deny' })}>
						Deny {#if current}<kbd>N</kbd>{/if}
					</button>
				{/if}
				{#if denyAlways}
					<button type="button" class:refuse={!deny} onclick={() => onanswer({ type: 'text', value: 'deny_always' })}
						>{choiceLabel('deny_always')}</button
					>
				{/if}
			{:else}
				{#each request.choices as choice (choice)}
					<button type="button" onclick={() => onanswer({ type: 'text', value: choice })}>{choice}</button>
				{/each}
				<form class="written" onsubmit={sendWritten}>
					<label class="visually-hidden" for="{id}-answer">Your answer to {botName}</label>
					<input
						id="{id}-answer"
						bind:value={written}
						placeholder={request.choices.length > 0 ? 'Or write your own answer' : 'Write your answer'}
						autocomplete="off"
					/>
					<button type="submit" class:primary={request.choices.length === 0} disabled={!written.trim()}>Send answer</button>
				</form>
				<button type="button" onclick={() => onanswer({ type: 'deny' })}>Skip</button>
			{/if}
		</div>
	{/if}
	{#if error}
		<p class="error" role="alert">{error}</p>
	{/if}
</div>

<style>
	.card {
		border: 1px solid var(--control);
		border-radius: var(--radius-l);
		background: var(--panel);
	}

	.card.current {
		border-color: var(--waiting);
		background: var(--waiting-fill);
	}

	.top {
		display: grid;
		grid-template-columns: var(--face-large) 1fr;
		gap: 10px;
		align-items: center;
		padding: 10px 12px 8px;
	}

	.context {
		display: block;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.name {
		padding: 0;
		font-weight: 700;
		text-decoration: underline;
		text-decoration-color: var(--control);
		text-underline-offset: 3px;
	}

	.name:hover {
		text-decoration-color: currentColor;
	}

	.command {
		margin: 0 12px;
		padding: 4px 10px;
		border: 1px solid var(--waiting-rule);
		border-radius: var(--radius-m);
		/* Eight lines, padding and border, which COMMAND_ROWS repeats. */
		line-height: var(--line);
		max-height: calc(var(--line) * 8 + 10px);
		overflow: auto;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.lines {
		margin: 4px 12px 0;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.flagged {
		margin: 6px 12px 0;
		color: var(--stuck);
		font-size: var(--text-s);
	}

	.card:not(.current) .command {
		border-color: var(--rule);
	}

	.choices {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		padding: 10px 12px;
	}

	.choices button {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		padding: 0 10px;
		font-weight: 600;
		border: 1px solid var(--control-dock);
		border-radius: var(--radius-m);
		transition: background-color 120ms var(--ease);
	}

	.card:not(.current) .choices button:not(.primary),
	.card:not(.current) .written input {
		border-color: var(--control);
	}

	.choices button:hover:not(:disabled) {
		background: color-mix(in srgb, var(--waiting) 12%, transparent);
	}

	.choices button:disabled {
		opacity: 0.5;
	}

	/* Beats the dialog's own form layout when the card sits in the inbox. */
	.choices .written {
		display: flex;
		flex-direction: row;
		flex: 1 1 260px;
		gap: 6px;
		min-width: 0;
	}

	.written input {
		flex: 1;
		min-width: 0;
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control-dock);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
	}

	.choices button:active {
		translate: 0 1px;
	}

	.choices .refuse {
		margin-left: 10px;
	}

	.choices .primary {
		background: var(--moss);
		border-color: var(--moss);
		color: var(--on-moss);
	}

	.choices .primary:hover:not(:disabled) {
		background: color-mix(in srgb, var(--moss) 88%, white);
	}

	.sent,
	.error {
		padding: 10px 12px;
		color: var(--quiet);
	}

	.error {
		padding-top: 0;
		color: var(--ink);
	}

	/* While a text field has focus the letter keys type, so the key hints step back. */
	.typing kbd {
		opacity: 0.35;
	}
</style>
