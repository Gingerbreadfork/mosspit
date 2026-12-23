<script lang="ts">
	import { tick } from 'svelte';
	import type { BotView } from '$lib/core/index';
	import Critter from '$lib/critter/Critter.svelte';
	import { candidates, complete, pieces, spans, typing, type Typing } from '$lib/mentions';
	import { moodOf } from '$lib/types';

	interface Props {
		id: string;
		value: string;
		placeholder: string;
		/** The bots that can be tagged, in the order they are offered. None turns tagging off. */
		bots: BotView[];
		/** What is said beside a bot in the list, such as its group. */
		aside?: (bot: BotView) => string;
		/** The text box itself, for the cursor and its selection. */
		element?: HTMLTextAreaElement;
		oninput: (value: string) => void;
		/** Keys the list of bots didn't take. */
		onkeydown: (event: KeyboardEvent) => void;
		onpaste?: (event: ClipboardEvent) => void;
	}

	let { id, value, placeholder, bots, aside, element = $bindable(), oninput, onkeydown, onpaste }: Props = $props();

	/** The width of the list of bots. */
	const WIDTH = 300;

	let back = $state<HTMLDivElement>();
	let marker = $state<HTMLSpanElement>();
	let list = $state<HTMLDivElement>();
	/** The tag being typed, while the list is open for it. */
	let at = $state<Typing | null>(null);
	let active = $state(0);
	/** Where the "@" of a list closed with Escape is, so it stays closed until another is typed. */
	let closedAt = -1;
	let place = $state({ left: 0, bottom: 0 });
	/** Ends the drawn text, so a last empty line has its height as it does in the box. */
	const END = '\u200b';

	const tags = $derived(bots.length > 0 ? spans(value, bots) : []);
	const offered = $derived(at ? candidates(at.query, bots) : []);
	const open = $derived(at !== null && offered.length > 0);
	const chosen = $derived(offered[Math.min(active, offered.length - 1)]);

	// The text drawn behind the box: plain runs and tags, with a mark where the tag being typed starts.
	const drawn = $derived.by(() => {
		const out: { text: string; tag: boolean; mark: boolean }[] = [];
		const start = at?.start ?? -1;
		let offset = 0;
		for (const piece of bots.length > 0 ? pieces(value, bots) : [{ text: value }]) {
			const end = offset + piece.text.length;
			if (start > offset && start < end) {
				out.push({ text: piece.text.slice(0, start - offset), tag: false, mark: false });
				out.push({ text: piece.text.slice(start - offset), tag: false, mark: true });
			} else {
				out.push({ text: piece.text, tag: piece.bot !== undefined, mark: start === offset });
			}
			offset = end;
		}
		return out;
	});

	// The drawn text keeps the box's own width, which a scrollbar narrows.
	$effect(() => {
		void value;
		if (back && element) {
			back.style.width = `${element.clientWidth}px`;
			back.scrollTop = element.scrollTop;
		}
	});

	// The list opens above the "@" it is for, and stays inside the box's width.
	$effect(() => {
		if (!open || !marker || !element) return;
		const box = element.getBoundingClientRect();
		const mark = marker.getBoundingClientRect();
		place = {
			left: Math.max(0, Math.min(mark.left - box.left - 10, box.width - WIDTH)),
			bottom: box.bottom - mark.top + 14
		};
	});

	// The bots are new objects whenever any of them changes, so only another choice scrolls the list.
	const chosenId = $derived(chosen?.id);
	$effect(() => {
		void chosenId;
		list?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
	});

	/** Looks again at what is being typed, after the text or the cursor has changed. */
	function look() {
		const el = element;
		if (!el || bots.length === 0 || el.selectionStart !== el.selectionEnd) {
			at = null;
			return;
		}
		const found = typing(el.value, el.selectionStart);
		if (found?.start !== closedAt) closedAt = -1;
		const next = found && found.start !== closedAt ? found : null;
		if (next?.query !== at?.query || next?.start !== at?.start) active = 0;
		at = next;
	}

	function close() {
		closedAt = at?.start ?? -1;
		at = null;
	}

	/** Writes the bot's tag over what was typed, as typing would, so it can be undone. */
	function choose(bot: BotView) {
		const el = element;
		if (!el || !at) return;
		const next = complete(el.value, at, el.selectionStart, bot.name);
		const inserted = next.text.slice(at.start, next.caret);
		el.focus();
		el.setSelectionRange(at.start, el.selectionStart);
		at = null;
		document.execCommand('insertText', false, inserted);
	}

	/** Takes out the whole tag the cursor is just after. */
	function removeTagBefore(el: HTMLTextAreaElement): boolean {
		if (el.selectionStart !== el.selectionEnd) return false;
		const tag = tags.find((t) => t.end === el.selectionStart);
		if (!tag) return false;
		el.setSelectionRange(tag.start, tag.end);
		document.execCommand('delete');
		return true;
	}

	function onkey(event: KeyboardEvent) {
		if (open && !event.isComposing) {
			const move = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0;
			if (move !== 0) {
				event.preventDefault();
				active = (Math.min(active, offered.length - 1) + move + offered.length) % offered.length;
				return;
			}
			if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey && chosen) {
				event.preventDefault();
				choose(chosen);
				return;
			}
			if (event.key === 'Escape') {
				event.preventDefault();
				event.stopPropagation();
				close();
				return;
			}
		}
		if (event.key === 'Backspace' && !event.ctrlKey && !event.altKey && !event.metaKey && removeTagBefore(event.currentTarget as HTMLTextAreaElement)) {
			event.preventDefault();
			return;
		}
		onkeydown(event);
	}

	function ontyped(event: Event & { currentTarget: HTMLTextAreaElement }) {
		oninput(event.currentTarget.value);
		look();
	}

	// The cursor moves without the text changing, so the list follows it on the next tick.
	function onmoved() {
		tick().then(look);
	}
</script>

<div class="field">
	<!-- Kept on one line: any space written here would be drawn and push the text out of line. -->
	<div class="back" class:shown={tags.length > 0} bind:this={back} aria-hidden="true">{#each drawn as run, i (i)}{#if run.mark}<span bind:this={marker}></span>{/if}{#if run.tag}<mark>{run.text}</mark>{:else}{run.text}{/if}{/each}{END}</div>
	<textarea
		{id}
		bind:this={element}
		class:tagged={tags.length > 0}
		{value}
		rows="1"
		{placeholder}
		aria-autocomplete={bots.length > 0 ? 'list' : undefined}
		aria-controls={open ? `${id}-bots` : undefined}
		aria-activedescendant={open && chosen ? `${id}-bot-${chosen.id}` : undefined}
		oninput={ontyped}
		onkeydown={onkey}
		onkeyup={onmoved}
		onclick={onmoved}
		onblur={() => (at = null)}
		onscroll={(e) => {
			if (back) back.scrollTop = e.currentTarget.scrollTop;
		}}
		{onpaste}
	></textarea>
	{#if open}
		<!-- A press in the list must not take the cursor out of the text. -->
		<div
			bind:this={list}
			class="bots"
			id="{id}-bots"
			role="listbox"
			tabindex="-1"
			aria-label="Tag a bot"
			style:left="{place.left}px"
			style:bottom="{place.bottom}px"
			style:width="{WIDTH}px"
			onmousedown={(e) => e.preventDefault()}
		>
			{#each offered as bot (bot.id)}
				{@const on = bot.id === chosen?.id}
				<!-- svelte-ignore a11y_click_events_have_key_events -->
				<div
					class="bot"
					class:on
					id="{id}-bot-{bot.id}"
					role="option"
					tabindex="-1"
					aria-selected={on}
					onclick={() => choose(bot)}
					onpointermove={() => (active = offered.indexOf(bot))}
				>
					<Critter name={bot.look} mood={moodOf(bot)} size={22} />
					<span class="name">{bot.name}</span>
					<span class="role">{bot.role || bot.title}</span>
					{#if aside?.(bot)}
						<span class="aside">{aside(bot)}</span>
					{/if}
					{#if on}
						<kbd>Enter</kbd>
					{/if}
				</div>
			{/each}
		</div>
	{/if}
</div>

<style>
	.field {
		position: relative;
	}

	textarea,
	.back {
		font-size: var(--read);
		line-height: var(--line-read);
		white-space: pre-wrap;
		overflow-wrap: break-word;
	}

	textarea {
		position: relative;
		display: block;
		width: 100%;
		min-height: var(--line-read);
		max-height: calc(10 * var(--line-read));
		padding: 0;
		overflow-y: auto;
		resize: none;
		border: 0;
		background: none;
		color: var(--ink);
		font-family: inherit;
		outline: none;
	}

	textarea::placeholder {
		color: var(--faint);
	}

	/* With a tag in it the text is drawn behind the box, where a tag can be marked, and the
	   box keeps only its cursor and selection. */
	textarea.tagged {
		color: transparent;
		caret-color: var(--ink);
	}

	.back {
		position: absolute;
		inset: 0 auto 0 0;
		overflow: hidden;
		color: var(--ink);
		visibility: hidden;
		pointer-events: none;
	}

	.back.shown {
		visibility: visible;
	}

	/* A tag keeps the width of its letters, so the text behind lines up with the cursor. */
	mark {
		border-radius: var(--radius-s);
		background: var(--tag);
		box-shadow: 0 0 0 1px var(--tag);
		color: var(--tag-ink);
	}

	/* Opens above the text, over the conversation, so nothing below it moves. */
	.bots {
		position: absolute;
		z-index: 6;
		max-height: calc(6 * (var(--target) + 10px) + 8px);
		overflow-y: auto;
		padding: 4px;
		border: 1px solid var(--control);
		border-radius: var(--radius-l);
		background: var(--panel);
		font-size: var(--text-s);
		cursor: default;
	}

	.bot {
		display: flex;
		align-items: center;
		gap: 8px;
		min-height: calc(var(--target) + 10px);
		padding: 0 8px;
		border-radius: var(--radius-m);
		white-space: nowrap;
	}

	.bot.on {
		background: var(--hover);
	}

	.name {
		flex: none;
		color: var(--ink);
		font-size: var(--text);
		font-weight: 600;
	}

	.role {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		color: var(--faint);
	}

	.aside {
		flex: none;
		color: var(--faint);
	}

	kbd {
		flex: none;
	}
</style>
