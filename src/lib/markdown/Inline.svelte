<script lang="ts">
	import type { MarkedToken, Token } from 'marked';
	import { decodeEntities } from './blocks';
	import { openLink, safeHref } from './links';
	import Inline from './Inline.svelte';
	import TaggedText from './TaggedText.svelte';

	let { tokens }: { tokens: Token[] } = $props();
</script>

<!-- Every value from the reply is rendered as text, never as markup. -->
{#each (tokens as MarkedToken[]) as token}
	{#if token.type === 'text'}
		{#if token.tokens}<Inline tokens={token.tokens} />{:else}<TaggedText text={decodeEntities(token.text)} />{/if}
	{:else if token.type === 'escape'}
		{token.text}
	{:else if token.type === 'strong'}
		<strong><Inline tokens={token.tokens} /></strong>
	{:else if token.type === 'em'}
		<em><Inline tokens={token.tokens} /></em>
	{:else if token.type === 'del'}
		<del><Inline tokens={token.tokens} /></del>
	{:else if token.type === 'codespan'}
		<code>{token.text}</code>
	{:else if token.type === 'checkbox'}
		<input type="checkbox" checked={token.checked} disabled aria-label={token.checked ? 'Done' : 'Not done'} />
	{:else if token.type === 'br'}
		<br />
	{:else if token.type === 'link'}
		{@const href = safeHref(token.href)}
		{#if href}
			<a {href} title={href} target="_blank" rel="noopener noreferrer" onclick={(e) => openLink(e, href)}
				><Inline tokens={token.tokens} /></a
			>
		{:else}
			{token.raw}
		{/if}
	{:else if token.type === 'image'}
		<!-- Images are never loaded, since fetching one can leak what the reply contains. -->
		{@const href = safeHref(token.href)}
		{#if href}
			<a {href} title={href} target="_blank" rel="noopener noreferrer" onclick={(e) => openLink(e, href)}
				>{token.text || href}</a
			>
		{:else}
			{token.raw}
		{/if}
	{:else}
		{token.raw}
	{/if}
{/each}
