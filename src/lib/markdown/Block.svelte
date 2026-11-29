<script lang="ts">
	import type { MarkedToken, Token } from 'marked';
	import { isFenceStart, visibleCode } from './blocks';
	import Block from './Block.svelte';
	import CodeBlock from './CodeBlock.svelte';
	import Inline from './Inline.svelte';

	interface Props {
		token: Token;
		/** The last block of a reply that is still streaming. */
		open?: boolean;
	}

	let { token: input, open = false }: Props = $props();
	const token = $derived(input as MarkedToken);
</script>

{#if token.type === 'paragraph'}
	{#if !(open && isFenceStart(token.text))}
		<p><Inline tokens={token.tokens} /></p>
	{/if}
{:else if token.type === 'heading'}
	<svelte:element this={`h${Math.min(Math.max(token.depth, 1), 6)}`}><Inline tokens={token.tokens} /></svelte:element>
{:else if token.type === 'code'}
	<!-- Until the fence line is complete its language may be cut short. -->
	<CodeBlock code={visibleCode(token, open)} lang={open && !token.raw.includes('\n') ? '' : token.lang} {open} />
{:else if token.type === 'blockquote'}
	<blockquote>
		{#each token.tokens as child}<Block token={child} />{/each}
	</blockquote>
{:else if token.type === 'list'}
	{@const start = token.ordered && typeof token.start === 'number' && token.start !== 1 ? token.start : undefined}
	<svelte:element this={token.ordered ? 'ol' : 'ul'} {start}>
		{#each token.items as item}
			<li class:task={item.task}>
				{#each item.tokens as child}<Block token={child} />{/each}
			</li>
		{/each}
	</svelte:element>
{:else if token.type === 'table'}
	<div class="table">
		<table>
			<thead>
				<tr>
					{#each token.header as cell}
						<th class:center={cell.align === 'center'} class:right={cell.align === 'right'}
							><Inline tokens={cell.tokens} /></th
						>
					{/each}
				</tr>
			</thead>
			<tbody>
				{#each token.rows as row}
					<tr>
						{#each row as cell}
							<td class:center={cell.align === 'center'} class:right={cell.align === 'right'}
								><Inline tokens={cell.tokens} /></td
							>
						{/each}
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{:else if token.type === 'hr'}
	<hr />
{:else if token.type === 'checkbox'}
	<input type="checkbox" checked={token.checked} disabled aria-label={token.checked ? 'Done' : 'Not done'} />
{:else if token.type === 'text'}
	{#if token.tokens}<Inline tokens={token.tokens} />{:else}{token.text}{/if}
{:else if token.type === 'html'}
	<!-- Raw HTML is shown as the text it is. -->
	<p class="raw">{token.text}</p>
{:else if token.type === 'space' || token.type === 'def'}
	<!-- Nothing to show. -->
{:else}
	<p class="raw">{token.raw}</p>
{/if}
