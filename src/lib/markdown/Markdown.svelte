<script lang="ts">
	import Block from './Block.svelte';
	import { BlockSplitter, stripLeadingBlankLines } from './blocks';

	interface Props {
		text: string;
		/** True while the text is still growing. */
		streaming?: boolean;
	}

	let { text, streaming = false }: Props = $props();

	const splitter = new BlockSplitter();
	const blocks = $derived(splitter.update(stripLeadingBlankLines(text), streaming));
</script>

<div class="md">
	{#each blocks as block (block.id)}
		<Block token={block.token} open={block.open} />
	{/each}
</div>

<style>
	.md {
		font-size: var(--read);
		line-height: var(--line-read);
		overflow-wrap: anywhere;
		min-width: 0;

		--md-code-foreground: var(--ink);
		--md-code-token-keyword: #d09ad9;
		--md-code-token-string: #9fc98a;
		--md-code-token-string-expression: #9fc98a;
		--md-code-token-constant: #e2aa4e;
		--md-code-token-function: #76bdd0;
		--md-code-token-parameter: #e0c79a;
		--md-code-token-comment: #8c9692;
		--md-code-token-punctuation: #a9b2ae;
		--md-code-token-link: #76bdd0;
		--md-code-token-inserted: #9fc98a;
		--md-code-token-deleted: #ec8f7a;
		--md-code-token-changed: #e2aa4e;
	}

	/* Every colour keeps at least 4.5:1 contrast on --strip. */
	:global([data-theme='light']) .md {
		--md-code-token-keyword: #86399a;
		--md-code-token-string: #2f6529;
		--md-code-token-string-expression: #2f6529;
		--md-code-token-constant: #85540c;
		--md-code-token-function: #1a6570;
		--md-code-token-parameter: #6b4a12;
		--md-code-token-comment: #5c6762;
		--md-code-token-punctuation: #4a5450;
		--md-code-token-link: #1a6570;
		--md-code-token-inserted: #2f6529;
		--md-code-token-deleted: #a63a26;
		--md-code-token-changed: #85540c;
	}

	.md :global(* + :is(p, h1, h2, h3, h4, h5, h6, ul, ol, blockquote, hr, .code, .table)) {
		margin-top: 0.6em;
	}

	.md :global(:is(h1, h2, h3, h4, h5, h6)) {
		font-size: 1em;
		font-weight: 600;
		line-height: inherit;
	}

	.md :global(h1) {
		font-size: 1.35em;
		font-weight: 700;
	}

	.md :global(h2) {
		font-size: 1.2em;
	}

	.md :global(h3) {
		font-size: 1.07em;
	}

	/* A heading belongs to what follows it, so the wider gap is above. */
	.md :global(* + :is(h1, h2, h3)) {
		margin-top: 1.1em;
	}

	.md :global(:is(ul, ol)) {
		padding-left: 1.4em;
	}

	.md :global(li + li) {
		margin-top: 0.2em;
	}

	.md :global(li > :is(ul, ol)) {
		margin-top: 0.2em;
	}

	.md :global(li.task) {
		list-style: none;
	}

	.md :global(li.task input) {
		margin: 0 0.4em 0 -1.3em;
		vertical-align: -0.1em;
		accent-color: var(--quiet);
	}

	.md :global(li.task > p:first-child) {
		display: inline;
	}

	.md :global(blockquote) {
		border-left: 2px solid var(--rule);
		padding-left: 10px;
		color: var(--quiet);
	}

	.md :global(:not(pre) > code) {
		padding: 0.1em 0.3em;
		border-radius: 4px;
		background: var(--strip);
	}

	.md :global(a) {
		color: inherit;
		text-decoration: underline;
		text-underline-offset: 2px;
	}

	.md :global(hr) {
		border: 0;
		border-top: 1px solid var(--rule);
	}

	.md :global(.table) {
		overflow-x: auto;
	}

	.md :global(table) {
		border-collapse: collapse;
		overflow-wrap: normal;
	}

	.md :global(:is(th, td)) {
		border: 1px solid var(--rule);
		padding: 3px 8px;
		text-align: left;
		vertical-align: top;
	}

	.md :global(th) {
		font-weight: 600;
		background: var(--strip);
	}

	.md :global(:is(th, td).center) {
		text-align: center;
	}

	.md :global(:is(th, td).right) {
		text-align: right;
	}

	.md :global(.raw) {
		white-space: pre-wrap;
	}
</style>
