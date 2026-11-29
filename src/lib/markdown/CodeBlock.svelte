<script lang="ts">
	import { isLoaded, languageId, LineHighlighter, loadLanguage } from './highlight';
	import { quiet } from './quiet';

	interface Props {
		code: string;
		lang: string | undefined;
		/** Still streaming: only complete lines are highlighted. */
		open: boolean;
	}

	let { code, lang, open }: Props = $props();

	const label = $derived((lang ?? '').trim().split(/\s/)[0] || 'text');
	let block = $state<HTMLElement>();
	/**
	 * Whether the block is coloured. One being written is coloured as it arrives, others once
	 * they near the screen.
	 */
	let wanted = $state(false);
	const id = $derived(wanted ? languageId(lang) : null);
	let loadedId = $state<string | null>(null);
	const highlighter = $derived(id && (loadedId === id || isLoaded(id)) ? new LineHighlighter(id) : null);
	const view = $derived(highlighter?.update(code, !open));

	let copied = $state(false);
	let failed = $state(false);
	let timer: ReturnType<typeof setTimeout> | undefined;

	$effect(() => {
		if (open) wanted = true;
	});

	// Colouring waits for the reader to pause, so it does not hold up scrolling or typing.
	$effect(() => {
		const el = block;
		if (wanted || !el || !languageId(lang)) return;
		let cancel: (() => void) | undefined;
		const watcher = new IntersectionObserver(
			([entry]) => {
				if (!entry?.isIntersecting || cancel) return;
				watcher.disconnect();
				cancel = quiet().add(() => (wanted = true));
			},
			// The transcript's own scroller, so blocks just outside its view count as near.
			{ root: el.closest('.conversation'), rootMargin: '600px 0px' }
		);
		watcher.observe(el);
		return () => {
			watcher.disconnect();
			cancel?.();
		};
	});

	$effect(() => {
		const want = id;
		if (!want || isLoaded(want)) return;
		loadLanguage(want).then((ok) => {
			if (ok) loadedId = want;
		});
	});

	$effect(() => () => clearTimeout(timer));

	// Shiki uses -1 for a token with no font style.
	function has(style: number | undefined, bit: number): boolean {
		return style !== undefined && style > 0 && (style & bit) !== 0;
	}

	async function copy() {
		try {
			await navigator.clipboard.writeText(code);
			copied = true;
			failed = false;
		} catch {
			failed = true;
		}
		clearTimeout(timer);
		timer = setTimeout(() => (copied = failed = false), 1500);
	}
</script>

<div class="code" bind:this={block}>
	<div class="head">
		<span class="lang">{label}</span>
		<button type="button" class="copy" onclick={copy} aria-live="polite">
			{copied ? 'Copied' : failed ? 'Copy failed' : 'Copy'}
		</button>
	</div>
	<pre><code
			>{#if view}{#each view.lines as line, i}{#each line as token}<span
							style:color={token.color}
							class:i={has(token.fontStyle, 1)}
							class:b={has(token.fontStyle, 2)}>{token.content}</span
						>{/each}{#if i < view.lines.length - 1 || view.broken}{'\n'}{/if}{/each}{view.rest}{:else}{code}{/if}</code
		></pre>
</div>

<style>
	.code {
		border: 1px solid var(--rule);
		border-radius: 6px;
		background: var(--strip);
		overflow: hidden;
	}

	.head {
		display: flex;
		align-items: center;
		gap: 8px;
		min-height: 28px;
		padding: 0 4px 0 10px;
		border-bottom: 1px solid var(--rule);
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.lang {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.copy {
		flex: none;
		min-height: 22px;
		padding: 0 8px;
		border-radius: var(--radius-s);
		color: var(--quiet);
		transition: background-color 120ms var(--ease);
	}

	.copy:hover {
		background: var(--rule);
		color: var(--ink);
	}

	pre {
		margin: 0;
		padding: 8px 10px;
		overflow-x: auto;
		white-space: pre;
		font-family: var(--font-mono);
		font-size: var(--code);
		line-height: 1.5;
		color: var(--md-code-foreground);
		tab-size: 4;
	}

	code {
		font: inherit;
	}

	.i {
		font-style: italic;
	}

	.b {
		font-weight: 600;
	}
</style>
