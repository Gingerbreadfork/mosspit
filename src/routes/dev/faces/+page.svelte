<script lang="ts">
	import Critter from '$lib/critter/Critter.svelte';
	import type { Mood } from '$lib/critter/draw';
	import { stage } from '$lib/critter/smooth';
	import * as ticker from '$lib/critter/ticker';
	import { MOTION_CHOICES } from '$lib/motion';
	import { motion, setMotion } from '$lib/motion.svelte';

	// Every mood in a list like the bot list's, for watching how the faces move.
	const ROWS: { id: string; look: string; mood: Mood }[] = [
		{ id: 'f-idle', look: 'Wren', mood: 'idle' },
		{ id: 'f-thinking', look: '~moss~sprout~Sedge', mood: 'thinking' },
		{ id: 'f-working', look: '~pine~curl~Rowan', mood: 'working' },
		{ id: 'f-grinding', look: '~willow~leaf~Fern', mood: 'grinding' },
		{ id: 'f-pleased', look: '~heather~bud~Heath', mood: 'pleased' },
		{ id: 'f-needs', look: 'Reed', mood: 'needs' },
		{ id: 'f-done', look: '~bluebell~twin~Clover', mood: 'done' },
		{ id: 'f-happy', look: '~sage~cap~Sorrel', mood: 'happy' },
		{ id: 'f-error', look: '~birch~grass~Alder', mood: 'error' },
		{ id: 'f-unsure', look: 'Bramble', mood: 'unsure' }
	];

	let moods = $state(Object.fromEntries(ROWS.map((r) => [r.id, r.mood])) as Record<string, Mood>);

	function point(e: PointerEvent) {
		ticker.point(e.clientX, e.clientY);
		stage.point(e.clientX, e.clientY);
	}

	function leave() {
		ticker.leave();
		stage.leave();
	}

	function hover(id: string | null) {
		ticker.hover(id);
		stage.hover(id);
	}

	function toggleTheme() {
		const html = document.documentElement;
		html.dataset.theme = html.dataset.theme === 'light' ? 'dark' : 'light';
	}
</script>

<div class="page">
	<div class="bar">
		{#each MOTION_CHOICES as choice (choice.value)}
			<button type="button" aria-pressed={motion.choice === choice.value} onclick={() => setMotion(choice.value)}>{choice.label}</button>
		{/each}
		<button type="button" onclick={toggleTheme}>Theme</button>
	</div>
	<ul class="list" onpointermove={point} onpointerleave={leave}>
		{#each ROWS as row (row.id)}
			<li class="row" data-id={row.id} onpointerenter={() => hover(row.id)} onpointerleave={() => hover(null)}>
				<span class="face"><Critter name={row.look} mood={moods[row.id]} size={44} bot={row.id} lively /></span>
				<span class="small"><Critter name={row.look} mood={moods[row.id]} size={22} bot={row.id} /></span>
				<select bind:value={moods[row.id]} aria-label="Mood">
					{#each ROWS as m (m.id)}<option value={m.mood}>{m.mood}</option>{/each}
				</select>
			</li>
		{/each}
	</ul>
</div>

<style>
	.page {
		height: 100%;
		overflow-y: auto;
		background: var(--panel);
	}

	.bar {
		display: flex;
		gap: 8px;
		padding: 8px 20px;
		border-bottom: 1px solid var(--rule);
		font-size: var(--text-s);
	}

	.bar button {
		padding: 2px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
	}

	.bar button[aria-pressed='true'] {
		background: var(--hover);
	}

	.list {
		list-style: none;
		padding: 10px 8px;
		width: 280px;
	}

	.row {
		display: flex;
		align-items: center;
		gap: 12px;
		min-height: var(--list-row);
		padding: 6px 8px;
	}

	.row:hover {
		background: var(--hover);
	}

	.face {
		display: flex;
		width: var(--face-list);
		justify-content: center;
	}

	select {
		margin-left: auto;
		font: inherit;
		font-size: var(--text-s);
	}
</style>
