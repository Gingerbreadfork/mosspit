<script lang="ts">
	import { tick } from 'svelte';
	import { deleteConversation, listConversations, openConversation } from '$lib/app.svelte';
	import { busyNote, isBusy, row } from '$lib/conversations';
	import type { BotView, CommandError, ConversationView, SessionId } from '$lib/core/index';

	interface Props {
		bot: BotView;
		/** Whether the open conversation has nothing in it yet. */
		empty: boolean;
	}

	let { bot, empty }: Props = $props();

	let list = $state<ConversationView[]>([]);
	/** The bot `list` belongs to. */
	let listFor = $state('');
	let error = $state('');
	/** The conversation whose Delete is asking to be pressed again. */
	let asking = $state<SessionId | null>(null);
	let deleting = $state(false);
	/** The row to focus once the list reloads after a delete. */
	let refocus: number | null = null;
	const rowButtons = $state<HTMLButtonElement[]>([]);

	const busy = $derived(isBusy(bot.state));
	const note = $derived(busyNote(bot.name, bot.state));
	// The open conversation's title and state come from the bot, which is always current.
	const shown = $derived(
		listFor === bot.id
			? list.map((c) => (c.current ? { ...c, title: bot.title, state: bot.state } : c))
			: []
	);
	const onlyEmpty = $derived(shown.length === 1 && shown[0].current && empty);

	// The row is a new object whenever any bot changes, so only another id takes the question away.
	const botId = $derived(bot.id);
	$effect(() => {
		void botId;
		asking = null;
	});

	// Reloads when the bot, its open conversation or its count changes, and as turns start and end.
	// What went wrong before one of those no longer holds after it.
	const standing = $derived(`${bot.conversation} ${bot.conversations} ${bot.state}`);
	$effect(() => {
		const id = botId;
		void standing;
		error = '';
		let current = true;
		listConversations(id).then(
			async (views) => {
				if (!current) return;
				list = views;
				listFor = id;
				if (refocus === null) return;
				const at = refocus;
				refocus = null;
				await tick();
				rowButtons.slice(0, views.length)[Math.min(at, views.length - 1)]?.focus();
			},
			(e) => {
				if (current) error = (e as CommandError).message;
			}
		);
		return () => {
			current = false;
		};
	});

	async function open(conversation: ConversationView) {
		error = '';
		try {
			await openConversation(conversation.id);
			// Ready to carry the conversation on.
			await tick();
			document.getElementById('composer')?.focus();
		} catch (e) {
			error = (e as CommandError).message;
		}
	}

	async function remove(conversation: ConversationView, index: number) {
		if (asking !== conversation.id) {
			asking = conversation.id;
			return;
		}
		error = '';
		deleting = true;
		try {
			refocus = index;
			await deleteConversation(conversation.id);
		} catch (e) {
			refocus = null;
			error = (e as CommandError).message;
		} finally {
			deleting = false;
			asking = null;
		}
	}
</script>

<div class="history">
	{#if note}
		<p class="quiet">{note}</p>
	{/if}
	{#if error}
		<p class="note" role="alert">{error}</p>
	{/if}
	{#if onlyEmpty}
		<p class="quiet">{bot.name} has no earlier conversations.</p>
	{:else if shown.length > 0}
		<ul aria-label="Conversations">
			{#each shown as conversation, i (conversation.id)}
				{@const r = row(conversation, Date.now())}
				<li>
					<button
						bind:this={rowButtons[i]}
						type="button"
						class="open"
						class:selected={conversation.current}
						disabled={busy && !conversation.current}
						aria-current={conversation.current ? 'true' : undefined}
						onclick={() => open(conversation)}
					>
						<span class="title" class:current={conversation.current} class:untitled={r.untitled}>{r.title}</span>
						<span class="line">
							<span>{r.time}</span>
							{#if r.state}
								<span class="s-{r.state.tone}">{r.state.text}</span>
							{/if}
						</span>
					</button>
					<button
						type="button"
						class="delete"
						class:asking={asking === conversation.id}
						disabled={!r.deletable || deleting}
						aria-label={asking === conversation.id ? `Delete ${r.title}?` : `Delete ${r.title}`}
						onclick={() => remove(conversation, i)}
						onblur={() => {
							if (asking === conversation.id) asking = null;
						}}
					>
						{asking === conversation.id ? 'Delete?' : 'Delete'}
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</div>

<style>
	.history {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 8px;
	}

	.quiet {
		color: var(--faint);
	}

	.note {
		color: var(--quiet);
	}

	ul {
		align-self: stretch;
		list-style: none;
		padding: 0;
		border-top: 1px solid var(--rule);
	}

	li {
		position: relative;
		border-bottom: 1px solid var(--rule);
	}

	.open {
		display: flex;
		flex-direction: column;
		gap: 2px;
		width: 100%;
		padding: 7px 6px;
		text-align: left;
		border: 1px solid transparent;
		border-radius: var(--radius-m);
		transition: background-color 120ms var(--ease);
	}

	/* The open conversation is marked as the selected row in the rail is. */
	.open.selected {
		background: var(--surface);
		border-color: var(--rule);
	}

	.open:hover:not(:disabled) {
		background: var(--hover);
	}

	.open:focus-visible {
		outline-offset: -2px;
	}

	/* Leaves room on the first line for the row's Delete button. */
	.title {
		margin-right: 68px;
		overflow-wrap: anywhere;
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		overflow: hidden;
	}

	.title.current {
		font-weight: 600;
	}

	.title.untitled {
		color: var(--faint);
	}

	.line {
		display: flex;
		gap: 8px;
		width: 100%;
		color: var(--quiet);
		font-size: var(--text-s);
		white-space: nowrap;
	}

	.s-live {
		color: var(--live);
	}

	.s-waiting {
		color: var(--waiting);
	}

	.s-stuck {
		color: var(--stuck);
	}

	.delete {
		position: absolute;
		top: 5px;
		right: 4px;
		min-height: var(--target);
		padding: 0 8px;
		border: 1px solid transparent;
		border-radius: var(--radius-m);
		color: var(--faint);
		font-size: var(--text-s);
		white-space: nowrap;
		background: var(--panel);
		transition: background-color 120ms var(--ease);
	}

	/* The border shows once the control is being used, so a column of them stays quiet. */
	.delete:hover:not(:disabled),
	.delete:focus-visible,
	.delete.asking {
		border-color: var(--control);
		color: var(--ink);
	}

	.delete.asking {
		color: var(--stuck);
	}

	/* With a pointer, a row shows its Delete only while the pointer or the focus is on it. */
	@media (hover: hover) {
		li:not(:hover) .delete:not(:focus-visible, .asking) {
			opacity: 0;
		}
	}

	.delete:hover:not(:disabled) {
		background: var(--hover);
	}

	.delete:disabled {
		opacity: 0.5;
	}
</style>
