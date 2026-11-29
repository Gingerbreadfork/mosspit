<script lang="ts">
	import { tick } from 'svelte';
	import type { Answer, RequestView } from '$lib/core/index';
	import { answerForKey, ARM_MS, isTextField } from '$lib/request-keys';
	import RequestCard from './RequestCard.svelte';

	interface Props {
		botName: string;
		/** The seed of the bot's face. */
		look?: string;
		request: RequestView;
		onanswer: (answer: Answer) => void;
	}

	let { botName, look, request, onanswer }: Props = $props();

	let dock = $state<HTMLElement>();
	let armedAt = 0;

	// A new request ignores keys briefly, and takes focus unless a text field has it.
	$effect(() => {
		void request.id;
		armedAt = performance.now() + ARM_MS;
		if (!isTextField(document.activeElement)) tick().then(() => dock?.focus());
	});

	export function focus() {
		dock?.focus();
	}

	function onkeydown(event: KeyboardEvent) {
		if (performance.now() < armedAt) return;
		if (isTextField(event.target as Element | null)) return;
		// An open dialog, such as the inbox, owns the keys unless this dock is inside it.
		const dialog = document.querySelector('dialog[open]');
		if (dialog && !dialog.contains(dock ?? null)) return;
		const answer = answerForKey(event, request);
		if (answer) {
			event.preventDefault();
			onanswer(answer);
		}
	}
</script>

<svelte:window {onkeydown} />

<section bind:this={dock} class="dock" tabindex="-1" aria-label="Request from {botName}">
	<RequestCard {botName} {look} {request} {onanswer} />
</section>

<style>
	.dock {
		border-radius: var(--radius-l);
	}

	.dock:focus-visible {
		outline-offset: 2px;
	}
</style>
