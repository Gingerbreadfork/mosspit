<script lang="ts">
	import { flushSync } from 'svelte';
	import Markdown from '$lib/markdown/Markdown.svelte';
	import { SAMPLE } from './sample';

	const LENGTH = 20_000;
	const APPENDS = 200;

	let text = $state(SAMPLE);
	let streaming = $state(false);
	let timing = $state('');
	let view = $state<HTMLElement>();

	function frame(): Promise<void> {
		return new Promise((resolve) => requestAnimationFrame(() => resolve()));
	}

	function mean(values: number[]): string {
		return (values.reduce((a, b) => a + b, 0) / values.length).toFixed(2);
	}

	/** Replays a 20,000 character reply in 200 appends, one per frame, timing each update of the DOM. */
	async function stream() {
		const full = SAMPLE.repeat(Math.ceil(LENGTH / SAMPLE.length)).slice(0, LENGTH);
		const step = LENGTH / APPENDS;
		const times: number[] = [];
		text = '';
		streaming = true;
		flushSync();
		let firstBlock: Element | null | undefined;
		for (let i = 1; i <= APPENDS; i++) {
			const start = performance.now();
			text = full.slice(0, i * step);
			flushSync();
			times.push(performance.now() - start);
			if (i === 2) firstBlock = view?.querySelector('.md')?.firstElementChild;
			await frame();
		}
		streaming = false;
		flushSync();
		const kept = firstBlock !== null && firstBlock === view?.querySelector('.md')?.firstElementChild;
		timing =
			`${APPENDS} appends to ${LENGTH.toLocaleString()} characters: ` +
			`total ${times.reduce((a, b) => a + b, 0).toFixed(1)} ms, mean ${mean(times)} ms, ` +
			`first 20 ${mean(times.slice(0, 20))} ms, last 20 ${mean(times.slice(-20))} ms, ` +
			`max ${Math.max(...times).toFixed(2)} ms. First block kept its element: ${kept ? 'yes' : 'no'}.`;
	}

	function toggleTheme() {
		const html = document.documentElement;
		html.dataset.theme = html.dataset.theme === 'light' ? 'dark' : 'light';
	}
</script>

<div class="page">
	<div class="bar">
		<button type="button" onclick={stream} disabled={streaming}>Stream it</button>
		<button type="button" onclick={() => (text = SAMPLE)} disabled={streaming}>Reset</button>
		<button type="button" onclick={toggleTheme}>Theme</button>
		<output>{streaming ? 'Streaming…' : timing}</output>
	</div>
	<div class="view" bind:this={view}>
		<Markdown {text} {streaming} />
	</div>
</div>

<style>
	.page {
		height: 100%;
		overflow-y: auto;
	}

	.bar {
		position: sticky;
		top: 0;
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 8px 20px;
		border-bottom: 1px solid var(--rule);
		background: var(--surface);
		font-size: var(--text-s);
		color: var(--quiet);
	}

	.bar button {
		padding: 2px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
	}

	.view {
		max-width: 820px;
		margin-inline: auto;
		padding: 16px 20px 40px;
	}
</style>
