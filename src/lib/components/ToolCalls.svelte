<script lang="ts">
	import { app } from '$lib/app.svelte';
	import { elapsed } from '$lib/core/fact';
	import type { ToolCallView } from '$lib/core/index';
	import { toolRow } from '$lib/tool-row';

	let { calls }: { calls: ToolCallView[] } = $props();

	let toggled = $state<Record<string, boolean>>({});

	// A failed call starts open so its output is visible without a click.
	const isOpen = (call: ToolCallView) => toggled[call.id] ?? call.status === 'failed';

	const mark = { ok: '✓', failed: '✕', running: '●' } as const;
	const statusText = { ok: 'Succeeded', failed: 'Failed', running: 'Running' } as const;

	function duration(call: ToolCallView): string {
		if (call.finished_at_ms === null) return elapsed(call.started_at_ms, app.now);
		return `${(Math.max(0, call.finished_at_ms - call.started_at_ms) / 1000).toFixed(1)} s`;
	}

	const command = (call: ToolCallView) => toolRow(call.name, call.input);
</script>

<div class="calls" role="list" aria-label="Tool calls">
	{#each calls as call (call.id)}
		<div role="listitem">
			{#if call.output}
				<button
					type="button"
					class="call {call.status} expandable"
					aria-expanded={isOpen(call)}
					onclick={() => (toggled[call.id] = !isOpen(call))}
				>
					<span class="chev" aria-hidden="true">{isOpen(call) ? '▾' : '▸'}</span>
					{@render cells(call)}
				</button>
				{#if isOpen(call)}
					<pre class="detail">{call.output}</pre>
				{/if}
			{:else}
				<div class="call {call.status}">
					<span></span>
					{@render cells(call)}
				</div>
			{/if}
		</div>
	{/each}
</div>

{#snippet cells(call: ToolCallView)}
	<span class="mark" aria-hidden="true">{mark[call.status]}</span>
	<span class="visually-hidden">{statusText[call.status]}:</span>
	<span class="cmd" title={command(call)}>{command(call)}</span>
	<span class="result" title={call.summary}>{call.summary}</span>
	<span class="num">{duration(call)}</span>
{/snippet}

<style>
	.calls {
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
		overflow: hidden;
	}

	[role='listitem'] + [role='listitem'] {
		border-top: 1px solid var(--rule);
	}

	.call {
		display: grid;
		grid-template-columns: 14px 14px minmax(0, 1fr) minmax(0, 140px) 58px;
		gap: 10px;
		align-items: center;
		width: 100%;
		min-height: var(--row-s);
		padding: 0 10px;
		font-size: var(--text-s);
		text-align: left;
	}

	.expandable {
		transition: background-color 120ms var(--ease);
	}

	.expandable:hover {
		background: var(--hover);
	}

	.expandable:focus-visible {
		outline-offset: -2px;
	}

	.chev {
		color: var(--faint);
	}

	.cmd,
	.result {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.cmd {
		font-family: var(--font-mono);
		font-size: var(--code);
	}

	.num {
		text-align: right;
		color: var(--quiet);
	}

	.ok .mark,
	.ok .result {
		color: var(--moss);
	}

	.failed .mark,
	.failed .result {
		color: var(--stuck);
	}

	.running .mark,
	.running .result {
		color: var(--live);
	}

	/* Indented to start under the command column. */
	.detail {
		border-top: 1px solid var(--rule);
		background: var(--strip);
		padding: 6px 10px 8px 58px;
		color: var(--quiet);
		white-space: pre-wrap;
	}
</style>
