<script lang="ts">
	import { codeParts } from '$lib/agents';

	/** A sentence whose backticked parts are shown as code. */
	let { text }: { text: string } = $props();
</script>

{#each codeParts(text) as part, i (i)}{#if part.code}<code>{part.text}</code>{:else}{part.text}{/if}{/each}
