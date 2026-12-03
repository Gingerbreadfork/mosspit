<script lang="ts">
	import { tick, untrack } from 'svelte';
	import { agentBackend, noScheduleLine } from '$lib/agents';
	import { app, deleteSchedule, editSchedule, newSchedule, schedulePreview } from '$lib/app.svelte';
	import type { CommandError, ScheduleView } from '$lib/core/index';
	import {
		blankDraft,
		deleteQuestion,
		draftOf,
		MAX_MINUTES,
		MESSAGE_LIMIT,
		MIN_MINUTES,
		NAME_LIMIT,
		nextRunLine,
		REPEAT_CHOICES,
		repeatOf,
		WEEK,
		whyNot
	} from '$lib/schedules';
	import Dialog from './Dialog.svelte';

	interface Props {
		/** The schedule to change. Without one the dialog makes a new schedule. */
		schedule?: ScheduleView;
		/** The bot a new schedule starts on. */
		bot?: string;
		onclose: () => void;
	}

	let { schedule, bot = '', onclose }: Props = $props();

	const id = $props.id();
	const startedAt = Date.now();
	let draft = $state(
		untrack(() => (schedule ? draftOf(schedule, startedAt) : blankDraft(bot || app.bots[0]?.id || '', startedAt)))
	);
	/** When the rule would first run, from the core. Undefined until it answers or while the rule is unfinished. */
	let nextDue = $state<number | null | undefined>(undefined);
	let saving = $state(false);
	let error = $state('');
	let asking = $state(false);
	let nameInput = $state<HTMLInputElement>();
	let keepButton = $state<HTMLButtonElement>();

	const botName = $derived(app.bots.find((b) => b.id === draft.bot)?.name ?? 'The bot');
	const rule = $derived(repeatOf(draft));
	// A schedule whose rule is left as it was keeps its next run, and a once that has run stays done.
	const sameRule = $derived(
		!!schedule && 'repeat' in rule && JSON.stringify(rule.repeat) === JSON.stringify(schedule.repeat)
	);
	const due = $derived(sameRule ? undefined : nextDue);
	const nextLine = $derived.by(() => {
		if (!sameRule) return nextRunLine(due, Date.now(), app.hour12);
		const next = schedule?.next_due_ms;
		return next ? nextRunLine(next, Date.now(), app.hour12) : '';
	});
	/** Why the chosen bot can't have a schedule, when its agent's terms forbid it. */
	const barred = $derived.by(() => {
		const agent = agentBackend({ backend: app.bots.find((b) => b.id === draft.bot)?.backend ?? '' }, app.backends);
		return agent && !agent.schedules ? noScheduleLine(agent.name) : null;
	});
	const reason = $derived(barred ?? whyNot(draft, due));
	const minuteOptions = Array.from({ length: 60 }, (_, i) => i);
	const hourOptions = Array.from({ length: 24 }, (_, i) => i + 1);

	$effect(() => {
		tick().then(() => nameInput?.focus());
	});

	// Asks the core when the rule would first run, shortly after the person stops changing it.
	let asked = 0;
	$effect(() => {
		const current = rule;
		if (!('repeat' in current)) {
			nextDue = undefined;
			return;
		}
		const ticket = ++asked;
		const timer = setTimeout(() => {
			schedulePreview(current.repeat).then(
				(preview) => {
					if (ticket === asked) nextDue = preview.next_due_ms;
				},
				() => {
					if (ticket === asked) nextDue = undefined;
				}
			);
		}, 120);
		return () => clearTimeout(timer);
	});

	function toggleDay(day: number) {
		draft.days = draft.days.includes(day) ? draft.days.filter((d) => d !== day) : [...draft.days, day];
	}

	async function save(event?: Event) {
		event?.preventDefault();
		if (saving || reason || !('repeat' in rule)) return;
		saving = true;
		error = '';
		const fields = {
			bot: draft.bot,
			name: draft.name.trim(),
			message: draft.message.trim(),
			repeat: rule.repeat,
			catchUp: draft.catchUp
		};
		try {
			if (schedule) await editSchedule(schedule.id, fields);
			else await newSchedule(fields);
			onclose();
		} catch (e) {
			error = (e as CommandError).message;
		} finally {
			saving = false;
		}
	}

	async function ask() {
		asking = true;
		await tick();
		keepButton?.focus();
	}

	async function remove() {
		if (!schedule) return;
		saving = true;
		error = '';
		try {
			await deleteSchedule(schedule.id);
			onclose();
		} catch (e) {
			error = (e as CommandError).message;
			asking = false;
		} finally {
			saving = false;
		}
	}

	function onmessagekeydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) save(event);
	}
</script>

<Dialog title={schedule ? schedule.name : 'New schedule'} {onclose}>
	<form onsubmit={save}>
		<label class="field">
			<span>Bot</span>
			<select bind:value={draft.bot}>
				{#each app.bots as b (b.id)}
					<option value={b.id}>{b.name}</option>
				{/each}
			</select>
		</label>
		{#if barred}
			<p class="note" role="status">{barred}</p>
		{/if}
		<label class="field">
			<span>Name</span>
			<input bind:this={nameInput} bind:value={draft.name} maxlength={NAME_LIMIT} placeholder="Morning build check" />
		</label>
		<label class="field">
			<span>Message</span>
			<textarea
				bind:value={draft.message}
				rows="4"
				maxlength={MESSAGE_LIMIT}
				aria-describedby="{id}-message"
				onkeydown={onmessagekeydown}
			></textarea>
			<span class="hint" id="{id}-message">What {botName} is sent each time.</span>
		</label>

		<div class="repeat">
			<label class="field">
				<span>Repeats</span>
				<select bind:value={draft.choice}>
					{#each REPEAT_CHOICES as choice (choice.value)}
						<option value={choice.value}>{choice.label}</option>
					{/each}
				</select>
			</label>

			{#if draft.choice === 'days'}
				<div class="days" role="group" aria-label="Days">
					{#each WEEK as day (day.day)}
						<button
							type="button"
							class="day"
							aria-pressed={draft.days.includes(day.day)}
							aria-label={day.name}
							onclick={() => toggleDay(day.day)}>{day.short}</button
						>
					{/each}
				</div>
			{/if}

			{#if draft.choice === 'once'}
				<div class="pair">
					<label class="field">
						<span>Date</span>
						<input type="date" bind:value={draft.date} />
					</label>
					<label class="field">
						<span>Time</span>
						<input type="time" bind:value={draft.time} />
					</label>
				</div>
			{:else if draft.choice === 'hours'}
				<p class="inline">
					<label for="{id}-hours">Every</label>
					<select id="{id}-hours" bind:value={draft.everyHours}>
						{#each hourOptions as n (n)}
							<option value={n}>{n}</option>
						{/each}
					</select>
					<span>{draft.everyHours === 1 ? 'hour' : 'hours'}, at</span>
					<select id="{id}-minute" aria-label="Minutes past the hour" bind:value={draft.minutePast}>
						{#each minuteOptions as n (n)}
							<option value={n}>{String(n).padStart(2, '0')}</option>
						{/each}
					</select>
					<span>minutes past</span>
				</p>
			{:else if draft.choice === 'minutes'}
				<p class="inline">
					<label for="{id}-minutes">Every</label>
					<input
						id="{id}-minutes"
						class="number"
						type="number"
						min={MIN_MINUTES}
						max={MAX_MINUTES}
						step="1"
						bind:value={draft.everyMinutes}
						aria-describedby="{id}-shortest"
					/>
					<span>minutes</span>
				</p>
				<p class="hint" id="{id}-shortest">The shortest is {MIN_MINUTES} minutes.</p>
			{:else}
				<label class="field time">
					<span>Time</span>
					<input type="time" bind:value={draft.time} />
				</label>
			{/if}

			<p class="next" aria-live="polite">{nextLine}</p>
		</div>

		<fieldset>
			<legend>If Mosspit isn't running at the time</legend>
			<label class="choice">
				<input type="radio" name="{id}-catch-up" value="run_late" bind:group={draft.catchUp} />
				Run it when Mosspit next opens
			</label>
			<label class="choice">
				<input type="radio" name="{id}-catch-up" value="skip" bind:group={draft.catchUp} />
				Skip that run
			</label>
		</fieldset>

		<p class="note">Schedules run while Mosspit is running on this computer.</p>

		{#if asking && schedule}
			<div class="ask" role="group" aria-label="Delete schedule">
				<span>{deleteQuestion(schedule.name, schedule.runs)}</span>
				<button type="button" class="btn danger" disabled={saving} onclick={remove}>Delete</button>
				<button type="button" class="btn" bind:this={keepButton} onclick={() => (asking = false)}>Keep</button>
			</div>
		{/if}

		<div class="actions">
			{#if schedule && !asking}
				<button type="button" class="btn delete" onclick={ask}>Delete schedule</button>
			{/if}
			<span class="why" role="status">{error || (barred ? '' : reason) || ''}</span>
			<button type="button" class="btn" onclick={onclose}>Cancel <kbd>Esc</kbd></button>
			<button type="submit" class="btn primary" disabled={saving || reason !== null}>
				{saving ? 'Saving…' : schedule ? 'Save' : 'Create'}
			</button>
		</div>
	</form>
</Dialog>

<style>
	textarea {
		min-height: calc(4 * var(--line) + 12px);
		max-height: calc(12 * var(--line));
		padding: 6px 8px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		background: var(--surface);
		color: var(--ink);
		font: inherit;
		resize: vertical;
	}

	.hint {
		color: var(--faint);
		font-size: var(--text-s);
	}

	.repeat {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}

	.days {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
	}

	.day {
		min-width: 44px;
		min-height: var(--target);
		padding: 0 6px;
		border: 1px solid var(--control);
		border-radius: var(--radius-m);
		color: var(--quiet);
		font-size: var(--text-s);
		transition: background-color 120ms var(--ease);
	}

	.day:hover {
		background: var(--hover);
	}

	.day[aria-pressed='true'] {
		border-color: var(--moss);
		background: var(--moss);
		color: var(--on-moss);
		font-weight: 600;
	}

	.pair {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 8px;
	}

	.time {
		max-width: 50%;
	}

	.inline {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		color: var(--quiet);
	}

	.number {
		width: 6em;
	}

	.next {
		min-height: var(--line);
		color: var(--ink);
	}

	fieldset {
		display: flex;
		flex-direction: column;
		gap: 4px;
		border: 0;
		padding: 0;
		margin: 0;
	}

	legend {
		margin-bottom: 4px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.choice {
		display: flex;
		align-items: center;
		gap: 8px;
	}

	.choice input {
		min-height: 0;
		margin: 0;
		accent-color: var(--quiet);
	}

	.ask {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		color: var(--ink);
	}

	.ask span {
		flex: 1;
		min-width: 0;
	}

	.why {
		flex: 1;
		min-width: 0;
		color: var(--quiet);
		font-size: var(--text-s);
		text-align: right;
	}

	.delete {
		color: var(--quiet);
	}

	.btn:disabled {
		opacity: 0.5;
	}
</style>
