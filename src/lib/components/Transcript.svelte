<script lang="ts">
	import { tick, untrack, type Snippet } from 'svelte';
	import AttachmentList from '$lib/attach/AttachmentList.svelte';
	import { clockTime, shorten } from '$lib/core/fact';
	import type { Attachment, BotView, ThreadItem, WaitingView } from '$lib/core/index';
	import Critter from '$lib/critter/Critter.svelte';
	import { copyText, lastReply } from '$lib/last-turn';
	import Markdown from '$lib/markdown/Markdown.svelte';
	import TaggedText from '$lib/markdown/TaggedText.svelte';
	import { provideTags } from '$lib/markdown/tags';
	import { prefs } from '$lib/prefs.svelte';
	import { earlierStart, pages, sameRows, windowStart } from '$lib/transcript-window';
	import ToolCalls from './ToolCalls.svelte';
	import '$lib/styles/conversation.css';

	interface Props {
		items: ThreadItem[];
		/** The name shown on the bot's messages. */
		name: string;
		/** The conversation's accessible name. */
		label: string;
		/** True while the bot is still writing its last message. */
		working: boolean;
		/** Changes when another conversation is shown, which pins the view to the bottom again. */
		session: string;
		/** The waiting request's id; a new one below the transcript scrolls it back to the bottom. */
		requestId?: string | null;
		/** The id of the item from which the rest is drawn faded, as about to be replaced. */
		fadeFrom?: string | null;
		/** Your messages that have not reached the conversation yet, drawn under everything else. */
		waiting?: WaitingView[];
		/** Removes a held message. */
		onremove?: (id: string) => void;
		/** Opens an attachment in the viewer. */
		onopen?: (attachment: Attachment) => void;
		/** The bots whose tags are marked in the text. */
		bots?: BotView[];
		/** Shows another bot's conversation, from its tag or from a message passed to or from it. */
		onopenbot?: (bot: string) => void;
		empty?: Snippet;
		/** Drawn under the last item. */
		after?: Snippet;
	}

	let {
		items,
		name,
		label,
		working,
		session,
		requestId = null,
		fadeFrom = null,
		waiting = [],
		onremove,
		onopen,
		bots = [],
		onopenbot,
		empty,
		after
	}: Props = $props();

	provideTags({ bots: () => bots, open: (bot) => onopenbot?.(bot) });

	/** Whether a bot named in the conversation is still there to open. */
	const known = (bot: string) => onopenbot !== undefined && bots.some((b) => b.id === bot);

	const NONE = new Set<string>();

	let scroller = $state<HTMLElement>();
	let pinned = true;
	/** How far above the newest item the reader is before the way back is offered. */
	const AWAY = 160;
	let away = $state(false);
	/** True when something arrived while the reader was away from the newest item. */
	let unseen = $state(false);
	/** The message whose Copy label shows how the last copy went. */
	let copied = $state<{ id: string; ok: boolean } | null>(null);
	let copyTimer: ReturnType<typeof setTimeout> | undefined;

	const last = $derived(items.at(-1));

	/**
	 * Where drawing started for the conversation on screen, and where its live region starts.
	 * Rows added above that are drawn outside the region, so they are not announced as new.
	 */
	let kept = $state<{ session: string; start: number; live: number } | null>(null);
	const start = $derived(windowStart(items.length, kept?.session === session ? kept.start : null));
	const liveFrom = $derived(kept?.session === session ? Math.max(start, kept.live) : start);
	const recent = $derived(items.slice(liveFrom));

	type Page = { from: number; rows: ThreadItem[] };
	let drawnPages: Page[] = [];
	/** The rows above the live region, in pages that stay the same objects while their rows do. */
	const earlier = $derived.by(() => {
		const before = new Map(drawnPages.map((page) => [page.from, page]));
		const next = pages(start, liveFrom).map(({ from, to }): Page => {
			const page = before.get(from);
			const rows = items.slice(from, to);
			return page && sameRows(page.rows, rows) ? page : { from, rows };
		});
		if (!sameRows(next, drawnPages)) drawnPages = next;
		return drawnPages;
	});
	let growing = false;

	let settled: ResizeObserver | undefined;

	/**
	 * Once a row or page has been laid out, the browser remembers its size and may skip drawing
	 * it while it is off screen.
	 */
	function remember(block: HTMLElement) {
		settled ??= new ResizeObserver((entries) => {
			for (const { target } of entries) {
				settled?.unobserve(target);
				// A frame later, so its size has been recorded first.
				requestAnimationFrame(() => ((target as HTMLElement).style.contentVisibility = 'auto'));
			}
		});
		settled.observe(block);
		return () => settled?.unobserve(block);
	}

	$effect(() => () => settled?.disconnect());

	const fadeIndex = $derived(fadeFrom === null ? -1 : items.findIndex((item) => item.id === fadeFrom));
	const fadedIds = $derived(fadeIndex === -1 ? NONE : new Set(items.slice(fadeIndex).map((item) => item.id)));
	const faded = (item: ThreadItem) => fadedIds.has(item.id);

	$effect(() => () => clearTimeout(copyTimer));

	async function copy(item: Extract<ThreadItem, { kind: 'message' }>) {
		const ok = await copyText(item.text);
		copied = { id: item.id, ok };
		clearTimeout(copyTimer);
		copyTimer = setTimeout(() => (copied = null), 1500);
	}

	function copyLabel(id: string): string {
		if (copied?.id !== id) return 'Copy';
		return copied.ok ? 'Copied' : 'Copy failed';
	}

	/** Copies the bot's last reply and shows it on that reply's label. False when there is none. */
	export function copyLastReply(): boolean {
		const reply = lastReply(items);
		if (!reply) return false;
		copy(reply);
		return true;
	}

	/** What a waiting message is called when it has no words of its own. */
	function waitingLabel(message: WaitingView): string {
		return message.text.trim() || message.attachments.map((a) => a.name).join(', ');
	}

	function usageText(item: Extract<ThreadItem, { kind: 'usage' }>): string {
		const parts = (
			[
				[item.input_tokens, 'in'],
				[item.output_tokens, 'out'],
				[item.reasoning_tokens, 'reasoning']
			] as const
		).filter(([n]) => n !== null);
		const counts = parts
			.map(([n, label], i) => `${(n as number).toLocaleString()} ${i === 0 ? 'tokens ' : ''}${label}`)
			.join(', ');
		const speed = tokensPerSecond(item);
		return speed && counts ? `${counts} · ${speed}` : counts;
	}

	/** Output tokens over the time the model worked on the turn. */
	function tokensPerSecond(item: Extract<ThreadItem, { kind: 'usage' }>): string {
		if (!item.output_tokens || !item.working_ms) return '';
		const rate = item.output_tokens / (item.working_ms / 1000);
		return `${rate < 10 ? rate.toFixed(1) : Math.round(rate).toLocaleString()} tokens/s`;
	}

	/** A finished bot message with only reasoning, while reasoning is hidden, has nothing to show. */
	function hidden(item: ThreadItem): boolean {
		if (item.kind !== 'message' || item.author !== 'bot') return false;
		if (item.text.trim() || item.attachments.length > 0) return false;
		return !(item.id === last?.id && working) && !(item.reasoning && prefs.showReasoning);
	}

	/** Keeps the newest reasoning in view while it streams into a box of fixed height. */
	function tail(text: string) {
		return (box: HTMLElement) => {
			void text;
			box.scrollTop = box.scrollHeight;
			box.classList.toggle('clipped', box.scrollHeight > box.clientHeight);
		};
	}

	// Where the last follow left the reader.
	let followedTo = 0;

	// Follow the newest item unless the reader has scrolled up.
	function onscroll() {
		if (!scroller) return;
		const below = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
		pinned = below < 24;
		away = below > AWAY;
		if (!away) unseen = false;
		if (pinned) followedTo = scroller.scrollTop;
		if (nearTop()) showEarlier();
	}

	/** Goes to the newest item and follows it again. */
	export function toLatest() {
		const el = scroller;
		if (!el) return;
		el.scrollTop = el.scrollHeight;
		followedTo = el.scrollTop;
		pinned = true;
		away = false;
		unseen = false;
	}

	// Goes to the newest item, unless the reader has moved up since the last time. Their
	// position is read now, since the scroll event that would say so may not have arrived yet.
	function follow() {
		const el = scroller;
		if (!el || !pinned) return;
		const below = el.scrollHeight - el.scrollTop - el.clientHeight;
		if (below >= 24 && el.scrollTop < followedTo - 24) {
			pinned = false;
			return;
		}
		el.scrollTop = el.scrollHeight;
		followedTo = el.scrollTop;
	}

	function nearTop(): boolean {
		return !!scroller && start > 0 && scroller.scrollTop < scroller.clientHeight * 2;
	}

	/** Draws the next earlier rows, keeping what the reader sees where it is. */
	async function showEarlier() {
		const el = scroller;
		if (!el || growing || !kept || kept.session !== session || start === 0) return;
		growing = true;
		const fromBottom = el.scrollHeight - el.scrollTop;
		kept = { ...kept, start: earlierStart(start) };
		await tick();
		el.scrollTop = el.scrollHeight - fromBottom;
		growing = false;
	}

	$effect(() => {
		if (items.length > 0 && kept?.session !== session) kept = { session, start, live: start };
	});

	// `session` is read from a row that is replaced often. This changes only when the conversation does.
	const conversation = $derived(session);

	$effect(() => {
		void conversation;
		pinned = true;
		followedTo = 0;
		away = false;
		unseen = false;
	});

	$effect(() => {
		void items.length;
		void waiting.length;
		void requestId;
		void conversation;
		// Streamed text grows the last message without adding an item.
		if (last?.kind === 'message') void (last.text.length + last.reasoning.length);
		if (untrack(() => away)) unseen = true;
		follow();
	});

	// Rows that leave room above the reader bring earlier ones in.
	$effect(() => {
		void start;
		void items.length;
		if (nearTop()) untrack(showEarlier);
	});

	// The box shrinks when something appears under it. A reader at the newest item stays there.
	$effect(() => {
		const el = scroller;
		if (!el) return;
		const observer = new ResizeObserver(follow);
		observer.observe(el);
		// The content grows too when a row appears under the last item.
		if (el.firstElementChild) observer.observe(el.firstElementChild);
		return () => observer.disconnect();
	});
</script>

{#snippet passedBy(sender: { bot: string; name: string; look: string }, atMs: number)}
	<span class="by">
		<Critter name={sender.look} mood="idle" size={18} />
		<span>
			{#if known(sender.bot)}
				<button type="button" class="open" onclick={() => onopenbot?.(sender.bot)}><b>{sender.name}</b></button>
			{:else}
				<b>{sender.name}</b>
			{/if}
			passed this on {clockTime(atMs)}
		</span>
	</span>
{/snippet}

{#snippet row(item: ThreadItem, skippable: boolean)}
	{#if (item.kind !== 'usage' || usageText(item)) && !hidden(item)}
		<div class="row" {@attach skippable && remember}>
			{#if item.kind === 'message'}
				{@const sender = item.from}
				{@const author = sender ? sender.name : item.author === 'you' ? 'You' : name}
				{@const live = item.id === last?.id && working}
				{@const thought = item.author === 'bot' && !item.text.trim() && item.attachments.length === 0}
				<article class:you={item.author === 'you'} class:faded={faded(item)}>
					{#if !thought || live}
						<div class="who">
							{#if sender}
								{@render passedBy(sender, item.at_ms)}
							{:else}
								<span><b>{author}</b> {clockTime(item.at_ms)}</span>
							{/if}
							{#if item.text.trim()}
								<button
									type="button"
									class="copy"
									class:shown={copied?.id === item.id}
									onclick={() => copy(item)}
									aria-live="polite"
								>
									{copyLabel(item.id)}{#if copied?.id !== item.id}<span class="visually-hidden"
											>{` ${sender ? `${sender.name}'s` : item.author === 'you' ? 'your' : `${name}'s`} message from ${clockTime(item.at_ms)}`}</span
										>{/if}
								</button>
							{/if}
						</div>
					{/if}
					{#if item.author === 'bot' && item.reasoning && prefs.showReasoning}
						{@const thinking = live && !item.text.trim()}
						<details class="reasoning" class:thinking open={thinking}>
							<summary>{thinking ? 'Thinking' : 'Reasoning'}</summary>
							<p {@attach thinking && tail(item.reasoning)}>{item.reasoning}</p>
						</details>
					{/if}
					{#if item.text.trim() && item.author === 'bot'}
						<Markdown text={item.text} streaming={item.id === last?.id && working} />
					{:else if item.text.trim() && sender}
						<Markdown text={item.text} />
					{:else if item.text.trim()}
						<p class="text"><TaggedText text={item.text.trimStart()} /></p>
					{/if}
					{#if item.attachments.length > 0}
						<AttachmentList attachments={item.attachments} {onopen} />
					{/if}
				</article>
			{:else if item.kind === 'tools'}
				<div class="fade" class:faded={faded(item)}>
					<ToolCalls calls={item.calls} />
				</div>
			{:else if item.kind === 'usage'}
				{@const text = usageText(item)}
				{#if text}
					<p class="usage fade" class:faded={faded(item)}>{text}</p>
				{/if}
			{:else if item.kind === 'passed'}
				<p class="event fade passed" class:faded={faded(item)}>
					<span class="time">{clockTime(item.at_ms)}</span>
					<Critter name={item.to.look} mood="idle" size={16} />
					<span>
						Passed to
						{#if known(item.to.bot)}
							<button type="button" class="open" onclick={() => onopenbot?.(item.to.bot)}>{item.to.name}</button>{item.held
								? ', who reads it after what it is doing now.'
								: '.'}
						{:else}
							{item.to.name}.
						{/if}
					</span>
				</p>
			{:else}
				<p class="event fade {item.tone}" class:faded={faded(item)}>
					<span class="time">{clockTime(item.at_ms)}</span>
					{item.text}
				</p>
			{/if}
		</div>
	{/if}
{/snippet}

<div class="frame">
	<div class="conversation" bind:this={scroller} {onscroll}>
		<div class="thread">
			{#if earlier.length > 0}
				<div class="list">
					{#each earlier as page (page.from)}
						<div class="page" {@attach remember}>
							{#each page.rows as item (item.id)}
								{@render row(item, false)}
							{/each}
						</div>
					{/each}
				</div>
			{/if}
			<div class="log" role="log" aria-label={label}>
				{#if recent.length > 0}
					<div class="list">
						{#each recent as item (item.id)}
							{@render row(item, true)}
						{/each}
					</div>
				{:else if items.length === 0}
					{@render empty?.()}
				{/if}
				{#each waiting as message (message.id)}
					<article class="you pending">
						<div class="who">
							{#if message.from}
								{@render passedBy(message.from, message.at_ms)}
							{:else}
								<span><b>You</b> {clockTime(message.at_ms)}</span>
							{/if}
						</div>
						{#if message.text.trim() && message.from}
							<div class="said"><Markdown text={message.text} /></div>
						{:else if message.text.trim()}
							<p class="text"><TaggedText text={message.text.trimStart()} /></p>
						{/if}
						{#if message.attachments.length > 0}
							<div class="attached">
								<AttachmentList attachments={message.attachments} {onopen} />
							</div>
						{/if}
						<p class="status">
							{#if message.state === 'held'}
								Sent when {name} finishes.
								{#if onremove}
									<button type="button" class="remove" onclick={() => onremove(message.id)}>
										Remove<span class="visually-hidden">{`: ${shorten(waitingLabel(message), 60)}`}</span>
									</button>
								{/if}
							{:else if requestId}
								{name} reads this after you answer its request.
							{:else}
								{name} reads this after its current step.
							{/if}
						</p>
					</article>
				{/each}
				{#if items.length > 0}
					{@render after?.()}
				{/if}
			</div>
		</div>
	</div>
	{#if away}
		<button type="button" class="latest" onclick={toLatest}>{unseen ? 'New below' : 'Latest'} <span aria-hidden="true">↓</span></button>
	{/if}
</div>

<style>
	.frame {
		position: relative;
		flex: 1;
		min-height: 0;
		display: flex;
		flex-direction: column;
	}

	/* The way back to the newest item, over the foot of the conversation. */
	.latest {
		position: absolute;
		bottom: 10px;
		left: 50%;
		translate: -50% 0;
		min-height: var(--target);
		padding: 0 12px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--panel);
		font-size: var(--text-s);
	}

	.latest:hover {
		background: var(--hover);
	}

	.log {
		display: flex;
		flex-direction: column;
		gap: inherit;
	}

	/* Rows are plain blocks, earlier ones in pages, so many rows stay cheap. The 4px padding
	   keeps focus rings inside paint containment. */
	.page,
	.row {
		padding: 4px;
		margin: -4px;
		contain-intrinsic-size: auto 120px;
	}

	.page + .page,
	.row + .row {
		margin-top: 10px;
	}

	.who {
		display: flex;
		align-items: baseline;
		gap: 8px;
	}

	.who > span {
		min-width: 0;
	}

	/* Always laid out, so showing it moves nothing. */
	.copy {
		flex: none;
		margin-left: auto;
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--faint);
		font-size: var(--text-s);
		line-height: inherit;
		opacity: 0;
		transition:
			opacity 120ms var(--ease),
			background-color 120ms var(--ease);
	}

	article:hover .copy,
	article:focus-within .copy,
	.copy.shown {
		opacity: 1;
	}

	.copy:hover {
		background: var(--hover);
		color: var(--ink);
	}

	article,
	.fade {
		transition: opacity 120ms var(--ease);
	}

	.faded {
		opacity: 0.45;
	}

	.reasoning {
		margin: 2px 0 4px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.reasoning summary {
		cursor: pointer;
		width: fit-content;
		color: var(--faint);
	}

	.reasoning p {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		border-left: 2px solid var(--rule);
		padding-left: 10px;
		margin-top: 2px;
		max-height: 24em;
		overflow-y: auto;
	}

	/* While the model thinks only its latest lines show, so a long thought stays small. */
	.reasoning.thinking p {
		max-height: 7.5em;
		overflow: hidden;
	}

	.reasoning.thinking p:global(.clipped) {
		mask-image: linear-gradient(to bottom, transparent, black 3em);
	}

	.usage {
		font-size: var(--text-s);
		color: var(--faint);
	}

	/* Not in the conversation yet, so drawn lighter than a message that is. */
	.pending .who,
	.pending .text,
	.pending .said,
	.pending .attached {
		opacity: 0.6;
	}

	.status {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 2px 6px;
		color: var(--faint);
		font-size: var(--text-s);
	}

	/* The label lines up with the line's text, as the row under a reply does. */
	.remove {
		margin-left: -6px;
		padding: 0 6px;
		border-radius: var(--radius-s);
		color: var(--quiet);
		font-size: var(--text-s);
		line-height: inherit;
		transition: background-color 120ms var(--ease);
	}

	.remove:hover {
		background: var(--hover);
		color: var(--ink);
	}

	.event.ok {
		color: var(--moss);
	}

	/* A message passed to or from another bot shows that bot's face beside the words. */
	.by,
	.event.passed {
		display: flex;
		align-items: center;
		gap: 6px;
	}

	.event.passed .time {
		margin-right: 0;
	}

	/* Another bot's name opens its conversation. */
	.open {
		padding: 0;
		font: inherit;
		color: var(--ink);
		text-decoration: underline;
		text-decoration-color: var(--control);
		text-underline-offset: 2px;
	}

	.open:hover {
		text-decoration-color: currentColor;
	}

	/* In a message's heading the name is already set apart, so the line shows only under the pointer. */
	.by .open:not(:hover) {
		text-decoration: none;
	}

	.event.waiting {
		color: var(--waiting);
	}
</style>
