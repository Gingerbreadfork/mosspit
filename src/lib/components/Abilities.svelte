<script lang="ts">
	import { abilitiesState, findSkills, FIND_FROM, groupSkills, toolsCount } from '$lib/abilities';
	import { abilitiesOf, readAbilities, wantAbilities } from '$lib/abilities.svelte';
	import type { ToolsetView } from '$lib/core/index';

	interface Props {
		/** The name the agent goes by here. */
		name: string;
		backend: string;
		/** The Hermes bot it runs on, empty for the server's own agent. */
		handle: string;
		/** True for a bot on a chat backend, which has no tools to read. */
		chat: boolean;
	}

	let { name, backend, handle, chat }: Props = $props();

	let toolsOpen = $state(false);
	let skillsOpen = $state(false);
	let query = $state('');

	$effect(() => {
		if (!chat) wantAbilities(backend, handle);
	});

	const entry = $derived(abilitiesOf(backend, handle));
	const status = $derived(abilitiesState(entry));
	const view = $derived(entry?.view ?? null);
	const on = $derived(view?.toolsets.filter((t) => t.enabled) ?? []);
	const off = $derived(view?.toolsets.filter((t) => !t.enabled) ?? []);
	const found = $derived(findSkills(view?.skills ?? [], query));
	const groups = $derived(groupSkills(found));
	const heading = $derived(`What ${name} can use`);
</script>

{#snippet toolset(set: ToolsetView)}
	<li>
		<span class="set">
			{set.label}{#if !set.enabled && !set.configured}<span class="setup">needs setting up</span>{/if}
		</span>
		{#if set.tools.length > 0}
			<span class="mono tools">{set.tools.join(', ')}</span>
		{/if}
	</li>
{/snippet}

<section class="abilities" aria-label={heading}>
	<div class="head">
		<h3>{heading}</h3>
		{#if !chat && status !== 'loading'}
			<button
				type="button"
				class="act"
				disabled={status === 'refreshing'}
				onclick={() => readAbilities(backend, handle)}>{status === 'refreshing' ? 'Refreshing…' : 'Refresh'}</button
			>
		{/if}
	</div>

	{#if chat}
		<p class="quiet">{name} has no tools. Mosspit gives none to bots on this kind of backend.</p>
	{:else if status === 'loading'}
		<p class="quiet">Loading…</p>
	{:else if status === 'failed'}
		<p class="note" role="alert">{entry?.error}</p>
	{:else if view}
		{#if entry?.error}
			<p class="note" role="alert">{entry.error}</p>
		{/if}
		{#if view.toolsets_error}
			<p class="note">{view.toolsets_error}</p>
		{:else}
			<button type="button" class="disclosure" aria-expanded={toolsOpen} onclick={() => (toolsOpen = !toolsOpen)}>
				<span class="tri" aria-hidden="true">{toolsOpen ? '▾' : '▸'}</span>
				<span class="label">Tools</span>
				<span class="count">{toolsCount(view.toolsets)}</span>
			</button>
			{#if toolsOpen}
				<div class="part">
					{#if on.length > 0}
						<ul class="sets" aria-label="Tools that are on">
							{#each on as set (set.name)}
								{@render toolset(set)}
							{/each}
						</ul>
					{/if}
					{#if off.length > 0}
						<h4>Off on this server</h4>
						<ul class="sets off" aria-label="Off on this server">
							{#each off as set (set.name)}
								{@render toolset(set)}
							{/each}
						</ul>
					{/if}
				</div>
			{/if}
		{/if}

		{#if view.skills_error}
			<p class="note">{view.skills_error}</p>
		{:else if view.skills.length === 0}
			<p class="note">No skills are installed.</p>
		{:else}
			<button type="button" class="disclosure" aria-expanded={skillsOpen} onclick={() => (skillsOpen = !skillsOpen)}>
				<span class="tri" aria-hidden="true">{skillsOpen ? '▾' : '▸'}</span>
				<span class="label">Skills</span>
				<span class="count">{view.skills.length}</span>
			</button>
			{#if skillsOpen}
				<div class="part">
					{#if view.skills.length > FIND_FROM}
						<input class="find" type="search" placeholder="Find a skill" aria-label="Find a skill" bind:value={query} />
					{/if}
					{#if groups.length === 0}
						<p class="quiet">No skill matches "{query.trim()}".</p>
					{/if}
					{#each groups as group (group.title)}
						<h4>{group.title}</h4>
						<ul class="skills" aria-label={group.title}>
							{#each group.skills as skill (skill.name)}
								<li>
									<span class="skill">{skill.name}</span>
									{#if skill.description}
										<span class="desc">{skill.description}</span>
									{/if}
								</li>
							{/each}
						</ul>
					{/each}
				</div>
			{/if}
		{/if}

		<p class="quiet mcp">
			MCP servers are set up on Hermes, which doesn't list them. Their tools appear in a conversation as "MCP tool" when
			{name} uses one.
		</p>
	{/if}
</section>

<style>
	.abilities {
		display: flex;
		flex-direction: column;
		gap: 4px;
		margin-top: 2px;
		padding-top: 14px;
		border-top: 1px solid var(--rule);
	}

	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		min-height: var(--target);
	}

	h3 {
		color: var(--quiet);
		font-size: var(--text-s);
		font-weight: 400;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.act {
		flex: none;
		min-height: var(--target);
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--faint);
		font-size: var(--text-s);
		white-space: nowrap;
		transition: background-color 120ms var(--ease);
	}

	.act:hover:not(:disabled) {
		background: var(--hover);
		color: var(--ink);
	}

	/* The rail's section heading, set flush with the text around it. */
	.disclosure {
		display: flex;
		align-items: baseline;
		gap: 8px;
		min-width: 0;
		min-height: var(--target);
		margin: 0 -8px;
		padding: 0 8px;
		border-radius: var(--radius-m);
		color: var(--faint);
		font-size: var(--text-s);
		text-align: left;
		transition: background-color 120ms var(--ease);
	}

	.disclosure:hover {
		background: var(--hover);
	}

	.tri {
		width: 10px;
		flex: none;
	}

	.label {
		color: var(--ink);
	}

	.count {
		color: var(--faint);
	}

	.part {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 2px 0 10px 18px;
		min-width: 0;
	}

	h4 {
		margin-top: 6px;
		color: var(--quiet);
		font-size: var(--text-s);
		font-weight: 400;
	}

	.sets,
	.skills {
		list-style: none;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 8px;
		min-width: 0;
	}

	.sets li,
	.skills li {
		display: flex;
		flex-direction: column;
		gap: 1px;
		min-width: 0;
	}

	.tools {
		color: var(--quiet);
		font-size: var(--text-s);
		overflow-wrap: anywhere;
	}

	.off .set,
	.off .tools {
		color: var(--faint);
	}

	.setup {
		display: inline-block;
		margin-left: 8px;
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.skill {
		font-weight: 600;
		overflow-wrap: anywhere;
	}

	.desc {
		color: var(--quiet);
		overflow-wrap: anywhere;
	}

	.find {
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
		font-size: var(--text-s);
		min-width: 0;
	}

	.find::placeholder {
		color: var(--faint);
	}

	.quiet {
		color: var(--faint);
	}

	.note {
		color: var(--quiet);
	}

	.mcp {
		margin-top: 4px;
		font-size: var(--text-s);
	}
</style>
