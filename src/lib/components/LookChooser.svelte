<script lang="ts">
	import Critter from '$lib/critter/Critter.svelte';
	import { COLOUR_NAMES, COLOURS, formatLook, parseLook, TOP_NAMES, TOPS } from '$lib/critter/look';
	import type { BotDraft } from '$lib/editor.svelte';
	import { freshSeeds } from '$lib/identity';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();
	const parts = $derived(parseLook(draft.face));

	// The picked option is drawn from the look itself, so it always matches the big ball.
	const rows = $derived([
		{
			label: 'Colour',
			picked: COLOUR_NAMES[parts.colour],
			options: COLOURS.map((colour) => ({
				name: COLOUR_NAMES[colour],
				picked: colour === parts.colour,
				look: colour === parts.colour ? draft.face : formatLook(colour, parts.top, parts.seed)
			}))
		},
		{
			label: 'Top',
			picked: TOP_NAMES[parts.top],
			options: TOPS.map((top) => ({
				name: TOP_NAMES[top],
				picked: top === parts.top,
				look: top === parts.top ? draft.face : formatLook(parts.colour, top, parts.seed)
			}))
		}
	]);

	function pick(look: string) {
		if (look !== draft.face) draft.pickLook(look);
	}

	function shuffle() {
		draft.pickLook(formatLook(parts.colour, parts.top, freshSeeds(1, [parts.seed])[0]));
	}

	function onkeydown(event: KeyboardEvent & { currentTarget: HTMLButtonElement }, look: string) {
		const row = [...(event.currentTarget.parentElement?.children ?? [])] as HTMLButtonElement[];
		const i = row.indexOf(event.currentTarget);
		const last = row.length - 1;
		const moves: Record<string, number> = {
			ArrowRight: i === last ? 0 : i + 1,
			ArrowDown: i === last ? 0 : i + 1,
			ArrowLeft: i === 0 ? last : i - 1,
			ArrowUp: i === 0 ? last : i - 1,
			Home: 0,
			End: last
		};
		if (event.key in moves) {
			event.preventDefault();
			row[moves[event.key]]?.focus();
		} else if (event.key === ' ' || event.key === 'Enter') {
			event.preventDefault();
			pick(look);
		}
	}
</script>

<div class="chooser">
	{#each rows as row, r (row.label)}
		<div class="part">
			<p class="label"><span id="{id}-{r}">{row.label}</span> <span class="picked-name">{row.picked}</span></p>
			<div class="options" role="radiogroup" aria-labelledby="{id}-{r}">
				{#each row.options as option (option.name)}
					<button
						type="button"
						role="radio"
						aria-checked={option.picked}
						aria-label={option.name}
						title={option.name}
						tabindex={option.picked ? 0 : -1}
						class:picked={option.picked}
						onclick={() => pick(option.look)}
						onkeydown={(e) => onkeydown(e, option.look)}
					>
						<Critter name={option.look} mood="happy" size={44} />
					</button>
				{/each}
			</div>
		</div>
	{/each}
	<button type="button" class="shuffle" onclick={shuffle}>Shuffle</button>
</div>

<style>
	.chooser {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 10px;
	}

	.label {
		display: flex;
		gap: 8px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.picked-name {
		color: var(--ink);
	}

	.options {
		display: flex;
		flex-wrap: wrap;
		gap: 2px;
		margin-top: 2px;
	}

	/* The ball sits at the bottom so its top stays inside the outline. */
	.options button {
		display: flex;
		align-items: flex-end;
		justify-content: center;
		width: 46px;
		height: 58px;
		padding-bottom: 1px;
		border: 2px solid transparent;
		border-radius: var(--radius-l);
		transition: background-color 120ms var(--ease);
	}

	/* The focus ring fills the gap between options and leaves the picked outline showing. */
	.options button:focus-visible {
		outline-offset: 0;
	}

	.options button:hover {
		background: var(--hover);
	}

	.options button.picked {
		border-color: var(--ink);
	}

	.shuffle {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		transition: background-color 120ms var(--ease);
	}

	.shuffle:hover {
		background: var(--hover);
	}
</style>
