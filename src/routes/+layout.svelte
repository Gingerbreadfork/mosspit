<script lang="ts">
	import '@fontsource/atkinson-hyperlegible-next/400.css';
	import '@fontsource/atkinson-hyperlegible-next/600.css';
	import '@fontsource/atkinson-hyperlegible-next/700.css';
	import '@fontsource/atkinson-hyperlegible-mono/400.css';
	import '@fontsource/atkinson-hyperlegible-mono/500.css';
	import '$lib/styles/tokens.css';
	import '$lib/styles/base.css';
	import { pauseWhenHidden } from '$lib/critter/alive.svelte';

	let { children } = $props();

	$effect(pauseWhenHidden);
</script>

{@render children()}
