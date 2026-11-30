<script lang="ts">
	import { pieces } from '../mentions';
	import { useTags } from './tags';

	let { text }: { text: string } = $props();

	const tags = useTags();
	const bots = $derived(tags?.bots() ?? []);
	const runs = $derived(bots.length > 0 && text.includes('@') ? pieces(text, bots) : [{ text }]);
</script>

<!-- Kept on one line, since the text around it may keep its spaces. -->
{#each runs as run, i (i)}{#if run.bot !== undefined}{@const id = run.bot}{@const role = bots.find((b) => b.id === id)?.role}{#if tags?.open}<button type="button" class="tag" title={role || undefined} onclick={() => tags.open?.(id)}>{run.text}</button>{:else}<span class="tag" title={role || undefined}>{run.text}</span>{/if}{:else}{run.text}{/if}{/each}

<style>
	/* A bot's tag, marked as it is in the message box. */
	.tag {
		padding: 0 2px;
		border-radius: var(--radius-s);
		background: var(--tag);
		color: var(--tag-ink);
		font: inherit;
		line-height: inherit;
	}

	button.tag:hover {
		text-decoration: underline;
	}
</style>
