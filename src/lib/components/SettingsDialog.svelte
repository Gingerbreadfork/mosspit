<script lang="ts">
	import { onMount } from 'svelte';
	import * as core from '$lib/core/api';
	import type { NotificationSettings } from '$lib/core/index';
	import { toError } from '$lib/errors';
	import { copyText } from '$lib/last-turn';
	import { notifications, sendTestNotification, setNotificationSettings } from '$lib/notifications.svelte';
	import { prefs, setShowPrices, setShowReasoning } from '$lib/prefs.svelte';
	import { REPORT_URL, openReportPage } from '$lib/problems';
	import { MOTION_CHOICES, type FaceMotion } from '$lib/motion';
	import { motion, setMotion } from '$lib/motion.svelte';
	import { loadRunningSettings, requestQuit, running, setKeepRunning, setStartAtLogin } from '$lib/running.svelte';
	import { THEME_CHOICES, type ThemeChoice } from '$lib/theme';
	import { setTheme, theme } from '$lib/theme.svelte';
	import { busyCount, busyWarning, canCheck, installable, statusSentence, waitsToRestart } from '$lib/update-rules';
	import {
		atRisk,
		cancelUpdate,
		checkNow,
		requestUpdate,
		setUpdateSettings,
		updateAnyway,
		updates,
		updateWhenIdle
	} from '$lib/updates.svelte';
	import { SHORTCUTS } from '$lib/shortcuts';
	import Dialog from './Dialog.svelte';

	interface Props {
		onclose: () => void;
		/** Opens the Prices dialog. */
		onprices: () => void;
	}

	let { onclose, onprices }: Props = $props();

	const id = $props.id();
	const busy = $derived(busyCount(atRisk()));
	const sentence = $derived(statusSentence(updates.state, Date.now(), updates.lastCheckedAt, busy));
	const offered = $derived(installable(updates.state));
	const note = $derived(updates.state.kind === 'available' ? updates.state.note : '');
	const confirming = $derived(updates.confirming && busy > 0);
	const sent = $derived(notifications.test === 'sent');

	const NOTIFICATION_OPTIONS: { key: keyof NotificationSettings; label: string; hint: string }[] = [
		{ key: 'needs_you', label: 'A bot is waiting on you', hint: 'It needs an approval or an answer before it can go on.' },
		{ key: 'finished', label: 'A bot finishes', hint: 'Its reply is ready.' },
		{ key: 'stuck', label: 'A bot gets stuck', hint: 'It hit an error and stopped.' }
	];

	// The login entry can change outside Mosspit, so it is read again each time.
	onMount(loadRunningSettings);

	let copied = $state<'idle' | 'copied' | 'failed'>('idle');
	let copyTimer: ReturnType<typeof setTimeout> | undefined;
	let problemError = $state('');

	$effect(() => () => clearTimeout(copyTimer));

	async function copyDetails() {
		problemError = '';
		let details: string;
		try {
			details = await core.problemDetails();
		} catch (error) {
			problemError = `The details couldn't be gathered: ${toError(error).message}`;
			return;
		}
		copied = (await copyText(details)) ? 'copied' : 'failed';
		clearTimeout(copyTimer);
		copyTimer = setTimeout(() => (copied = 'idle'), 1500);
	}

	async function openLogFolder() {
		problemError = '';
		try {
			await core.openLogFolder();
		} catch (error) {
			problemError = toError(error).message;
		}
	}

	async function reportProblem() {
		problemError = '';
		try {
			await openReportPage();
		} catch {
			problemError = `The page couldn't be opened. Go to ${REPORT_URL} in your browser.`;
		}
	}

	function close() {
		cancelUpdate();
		onclose();
	}
</script>

<Dialog title="Settings" onclose={close}>
	<section aria-labelledby="{id}-appearance">
		<h3 id="{id}-appearance">Appearance</h3>
		<label class="field">
			<span>Theme</span>
			<select
				value={theme.choice}
				onchange={(e) => setTheme(e.currentTarget.value as ThemeChoice)}
			>
				{#each THEME_CHOICES as choice (choice.value)}
					<option value={choice.value}>{choice.label}</option>
				{/each}
			</select>
		</label>
		<fieldset class="choices">
			<legend>Faces</legend>
			{#each MOTION_CHOICES as choice (choice.value)}
				<div class="option">
					<label class="check">
						<input
							type="radio"
							name="{id}-motion"
							value={choice.value}
							checked={motion.choice === choice.value}
							aria-describedby="{id}-motion-{choice.value}"
							onchange={(e) => setMotion(e.currentTarget.value as FaceMotion)}
						/>
						<span>{choice.label}</span>
					</label>
					<p class="note" id="{id}-motion-{choice.value}">{choice.hint}</p>
				</div>
			{/each}
		</fieldset>
	</section>

	<section aria-labelledby="{id}-conversation">
		<h3 id="{id}-conversation">Conversation</h3>
		<div class="option">
			<label class="check">
				<input
					type="checkbox"
					checked={prefs.showReasoning}
					aria-describedby="{id}-reasoning-hint"
					onchange={(e) => setShowReasoning(e.currentTarget.checked)}
				/>
				<span>Show reasoning</span>
			</label>
			<p class="note" id="{id}-reasoning-hint">
				Shows a model's reasoning above its reply, folded until you open it. Reasoning tokens are counted
				either way.
			</p>
		</div>
	</section>

	<section aria-labelledby="{id}-notifications">
		<h3 id="{id}-notifications">Notifications</h3>
		{#if notifications.loaded && !notifications.supported}
			<p class="note">Notifications aren't available on this system yet.</p>
		{:else}
			<p class="note">Mosspit tells you when a bot needs you while you're in another window.</p>
			{#each NOTIFICATION_OPTIONS as option (option.key)}
				<div class="option">
					<label class="check">
						<input
							type="checkbox"
							checked={notifications.settings[option.key]}
							aria-describedby="{id}-{option.key}-hint"
							onchange={(e) => setNotificationSettings({ [option.key]: e.currentTarget.checked })}
						/>
						<span>{option.label}</span>
					</label>
					<p class="note" id="{id}-{option.key}-hint">{option.hint}</p>
				</div>
			{/each}
			{#if notifications.settingsError}
				<p class="warning" role="alert">{notifications.settingsError}</p>
			{/if}
			<div class="actions">
				<button
					type="button"
					class="btn test"
					disabled={notifications.test === 'sending'}
					onclick={sendTestNotification}
				>
					<span class:hidden={sent}>Send a test notification</span>
					<span class:hidden={!sent}>Sent</span>
				</button>
				<span class="visually-hidden" role="status">{sent ? 'Test notification sent.' : ''}</span>
			</div>
			{#if notifications.testError}
				<p class="warning" role="alert">{notifications.testError}</p>
			{/if}
		{/if}
	</section>

	{#if running.switches || running.canQuit}
		<section aria-labelledby="{id}-running">
			<h3 id="{id}-running">Running</h3>
			{#if !running.switches}
				<p class="note">These are managed by the system for an app installed this way.</p>
			{:else}
				<div class="option">
					<label class="check">
						<input
							type="checkbox"
							checked={running.keepRunning}
							aria-describedby="{id}-keep-hint"
							onchange={(e) => setKeepRunning(e.currentTarget.checked)}
						/>
						<span>Keep Mosspit running when its window is closed</span>
					</label>
					<p class="note" id="{id}-keep-hint">
						Bots keep working and schedules keep running. Open Mosspit again from your apps to see the
						window.
					</p>
				</div>
				<div class="option">
					<label class="check">
						<input
							type="checkbox"
							checked={running.startAtLogin}
							disabled={running.changing}
							aria-describedby="{id}-login-hint"
							onchange={(e) => setStartAtLogin(e.currentTarget.checked)}
						/>
						<span>Start Mosspit when I log in</span>
					</label>
					<p class="note" id="{id}-login-hint">
						It starts without a window when it is set to keep running, and with one otherwise.
					</p>
				</div>
			{/if}
			{#if running.settingsError}
				<p class="warning" role="alert">{running.settingsError}</p>
			{/if}
			{#if running.canQuit}
				<div class="actions">
					<button type="button" class="btn" onclick={requestQuit}>Quit Mosspit <kbd>Ctrl+Q</kbd></button>
				</div>
			{/if}
		</section>
	{/if}

	<section aria-labelledby="{id}-cost">
		<h3 id="{id}-cost">Cost</h3>
		<div class="option">
			<label class="check">
				<input
					type="checkbox"
					checked={prefs.showPrices}
					aria-describedby="{id}-prices-hint"
					onchange={(e) => setShowPrices(e.currentTarget.checked)}
				/>
				<span>Show prices</span>
			</label>
			<p class="note" id="{id}-prices-hint">
				Shows what each turn cost and today's spend, worked out from prices you set. Token counts show
				either way.
			</p>
		</div>
		{#if prefs.showPrices}
			<div class="actions">
				<button type="button" class="btn" onclick={onprices}>Set prices</button>
			</div>
		{/if}
	</section>

	<section aria-labelledby="{id}-updates">
		<h3 id="{id}-updates">Updates</h3>
		{#if !updates.selfUpdates}
			<p class="note">Updates come from the app store Mosspit was installed from.</p>
		{:else}
			<p class="state" role="status">{sentence}</p>
			{#if note}
				<p class="note">{note}</p>
			{/if}

			{#if confirming}
				<p class="warning" role="alert">{busyWarning(busy)}</p>
				<div class="actions">
					<button type="button" class="btn" onclick={cancelUpdate}>Cancel</button>
					<button type="button" class="btn" onclick={updateAnyway}>Update anyway</button>
					<button type="button" class="btn primary" onclick={updateWhenIdle}>Wait until they finish</button>
				</div>
			{:else}
				<div class="actions">
					{#if canCheck(updates.state)}
						<button type="button" class="btn" onclick={() => checkNow()}>Check now</button>
					{/if}
					{#if offered}
						<button type="button" class="btn primary" onclick={() => requestUpdate()}>
							Install {offered} and restart
						</button>
					{:else if waitsToRestart(updates.state)}
						<button type="button" class="btn primary" onclick={() => requestUpdate()}>Restart now</button>
					{/if}
				</div>
			{/if}

			<div class="option">
				<label class="check">
					<input
						type="checkbox"
						checked={updates.settings.check}
						aria-describedby="{id}-check-hint"
						onchange={(e) => setUpdateSettings({ check: e.currentTarget.checked })}
					/>
					<span>Check for updates</span>
				</label>
				<p class="note" id="{id}-check-hint">
					Looks at the releases on GitHub when Mosspit starts and every six hours. Nothing about you or
					your bots is sent.
				</p>
			</div>
			<div class="option">
				<label class="check">
					<input
						type="checkbox"
						checked={updates.settings.install}
						aria-describedby="{id}-install-hint"
						onchange={(e) => setUpdateSettings({ install: e.currentTarget.checked })}
					/>
					<span>Install updates automatically</span>
				</label>
				<p class="note" id="{id}-install-hint">
					Downloads a new version as soon as it is found, then restarts when no bot would lose its turn.
				</p>
			</div>
			{#if updates.settingsError}
				<p class="warning" role="alert">{updates.settingsError}</p>
			{/if}
		{/if}
	</section>

	<section aria-labelledby="{id}-keys">
		<h3 id="{id}-keys">Keyboard</h3>
		<dl class="keys">
			{#each SHORTCUTS as shortcut (shortcut.keys)}
				<dt>{shortcut.keys}</dt>
				<dd>{shortcut.does}</dd>
			{/each}
		</dl>
	</section>

	<section aria-labelledby="{id}-problems">
		<h3 id="{id}-problems">Problems</h3>
		<p class="note">
			If something goes wrong, these details help find out why. They never include your messages, files, keys or
			server addresses.
		</p>
		<div class="actions">
			<button type="button" class="btn copy" onclick={copyDetails}>
				<span class:hidden={copied !== 'idle'}>Copy details</span>
				<span class:hidden={copied !== 'copied'}>Copied</span>
				<span class:hidden={copied !== 'failed'}>Copy failed</span>
			</button>
			<button type="button" class="btn" onclick={openLogFolder}>Open the log folder</button>
			<button type="button" class="btn" onclick={reportProblem}>Report a problem</button>
		</div>
		<span class="visually-hidden" role="status">
			{copied === 'copied' ? 'Details copied.' : copied === 'failed' ? 'The details could not be copied.' : ''}
		</span>
		{#if problemError}
			<p class="warning" role="alert">{problemError}</p>
		{/if}
	</section>

	{#snippet footer()}
		{#if updates.version}
			<p class="version">Mosspit {updates.version}</p>
		{/if}
		<button type="button" class="btn" onclick={close}>Close <kbd>Esc</kbd></button>
	{/snippet}
</Dialog>

<style>
	.version,
	.state {
		font-variant-numeric: tabular-nums;
	}

	.version {
		color: var(--quiet);
		font-size: var(--text-s);
		margin-right: auto;
	}

	section {
		display: flex;
		flex-direction: column;
		gap: 8px;
		margin-bottom: 14px;
	}

	section + section {
		padding-top: 12px;
		border-top: 1px solid var(--rule);
	}

	.field select {
		width: fit-content;
	}

	h3 {
		font-size: var(--text);
		font-weight: 600;
	}

	.keys {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		gap: 4px 16px;
		font-size: var(--text-s);
	}

	.keys dt {
		color: var(--quiet);
		white-space: nowrap;
	}

	section .actions:empty {
		display: none;
	}

	.warning {
		color: var(--ink);
	}

	.option {
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.check {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		width: fit-content;
	}

	.choices {
		display: flex;
		flex-direction: column;
		gap: 2px;
		border: 0;
		margin: 4px 0 0;
		padding: 0;
	}

	/* Reads as the label of a field, like Theme above it. */
	.choices legend {
		padding: 0;
		margin-bottom: 2px;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	/* The dialog styles text inputs; a checkbox keeps its own size. */
	.check input {
		width: 16px;
		height: 16px;
		min-height: 0;
		margin: 0;
		padding: 0;
		accent-color: var(--quiet);
	}

	.option .note {
		padding-left: 24px;
	}

	/* The labels share one cell so the button keeps its width when it says "Sent" or "Copied". */
	.actions .test,
	.actions .copy {
		display: inline-grid;
	}

	.test > span,
	.copy > span {
		grid-area: 1 / 1;
	}

	.test > .hidden,
	.copy > .hidden {
		visibility: hidden;
	}
</style>
