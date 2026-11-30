<script lang="ts">
	import { tick } from 'svelte';
	import { app } from '$lib/app.svelte';
	import { NEW_GROUP, type BotDraft } from '$lib/editor.svelte';
	import { GROUP_NAME_LENGTH, NO_GROUP, NO_GROUP_NAME } from '$lib/groups';

	interface Props {
		draft: BotDraft;
		/** Called by Enter in the new group's name. */
		onsubmit: () => void;
	}

	let { draft, onsubmit }: Props = $props();

	let nameInput = $state<HTMLInputElement>();

	async function onchange() {
		if (draft.group !== NEW_GROUP) return;
		await tick();
		nameInput?.focus();
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && !event.isComposing && !event.ctrlKey) {
			event.preventDefault();
			onsubmit();
		}
	}
</script>

<section class="group" class:naming={draft.group === NEW_GROUP} aria-label="Group">
	<label class="field">
		<span>Group</span>
		<select bind:value={draft.group} {onchange}>
			<option value={NO_GROUP}>{NO_GROUP_NAME}</option>
			{#each app.groups as group (group.id)}
				<option value={group.id}>{group.name}</option>
			{/each}
			<option value={NEW_GROUP}>New group…</option>
		</select>
	</label>
	{#if draft.group === NEW_GROUP}
		<label class="field">
			<span>Its name</span>
			<input bind:this={nameInput} bind:value={draft.groupName} maxlength={GROUP_NAME_LENGTH} autocomplete="off" {onkeydown} />
		</label>
	{/if}
</section>

<style>
	.group {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 6px 12px;
	}

	.group.naming {
		grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
	}
</style>
