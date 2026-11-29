<script lang="ts">
	import Critter from '$lib/critter/Critter.svelte';
	import { faces } from '$lib/ui.svelte';

	interface Props {
		/** The bot's look and name. */
		look: string;
		name: string;
		ondrop: (files: File[]) => void;
	}

	let { look, name, ondrop }: Props = $props();

	function ondragover(event: DragEvent) {
		event.preventDefault();
		if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
	}

	function dropped(event: DragEvent) {
		event.preventDefault();
		ondrop(Array.from(event.dataTransfer?.files ?? []));
	}
</script>

<div class="zone" role="region" aria-label="Drop to attach" {ondragover} ondrop={dropped}>
	<div class="frame">
		<Critter name={look} mood="happy" size={faces().large * 2} />
		<p class="lead">Drop to attach</p>
		<p class="sub">{name} can read images and text files.</p>
	</div>
</div>

<style>
	.zone {
		position: absolute;
		inset: 0;
		z-index: 5;
		display: flex;
		padding: 12px;
		background: var(--surface);
	}

	.frame {
		flex: 1;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 6px;
		border: 1px solid var(--live);
		border-radius: var(--radius-l);
		pointer-events: none;
	}

	.lead {
		margin-top: 6px;
		font-size: var(--text-l);
		font-weight: 600;
	}

	.sub {
		color: var(--quiet);
	}
</style>
