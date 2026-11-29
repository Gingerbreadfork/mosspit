<script lang="ts">
	import { effortLabel } from '$lib/codex';
	import type { BotDraft } from '$lib/editor.svelte';
	import { CHAT_EFFORTS, CHAT_EFFORT_HINT, SERVER_DEFAULT } from '$lib/effort';

	let { draft }: { draft: BotDraft } = $props();

	const id = $props.id();
</script>

<section class="place" aria-label="How it thinks">
	<label class="field">
		<span>Thinking effort</span>
		<select bind:value={draft.effort} aria-describedby="{id}-hint">
			<option value="">{SERVER_DEFAULT}</option>
			{#each CHAT_EFFORTS as effort (effort)}
				<option value={effort}>{effortLabel(effort)}</option>
			{/each}
		</select>
	</label>
	<p class="note" id="{id}-hint">{CHAT_EFFORT_HINT}</p>
</section>

<style>
	.place {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.field > span {
		color: var(--quiet);
		font-size: var(--text-s);
	}
</style>
