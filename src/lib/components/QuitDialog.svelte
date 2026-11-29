<script lang="ts">
	import { cancelQuit, quitAnyway, running } from '$lib/running.svelte';
	import Dialog from './Dialog.svelte';
</script>

<Dialog title="Quit Mosspit" onclose={cancelQuit}>
	{#if running.question}
		<p>{running.question}</p>
		<div class="actions">
			<button type="button" class="btn" onclick={cancelQuit}>Keep running <kbd>Esc</kbd></button>
			<button type="button" class="btn primary" onclick={quitAnyway}>Quit</button>
		</div>
	{:else}
		<p role="alert">{running.quitError}</p>
		<div class="actions">
			<button type="button" class="btn" onclick={cancelQuit}>Close <kbd>Esc</kbd></button>
		</div>
	{/if}
</Dialog>
