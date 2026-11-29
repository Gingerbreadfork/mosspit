<script lang="ts">
	import { onMount } from 'svelte';
	import {
		addBackend,
		app,
		codexCancelSignIn,
		codexCheck,
		codexSignIn,
		codexStatus,
		removeBackend,
		testBackend
	} from '$lib/app.svelte';
	import {
		foundLine,
		formState,
		NO_CODEX_HERE,
		NOT_FOUND,
		rowLine,
		signedInLine,
		usageParts,
		WAITING
	} from '$lib/codex';
	import { isUnencrypted } from '$lib/core/address';
	import { KIND_NAMES } from '$lib/core/capabilities';
	import type { BackendKind, CodexStatus, CommandError, Probe } from '$lib/core/index';
	import { noteLine } from '$lib/note';
	import { updates } from '$lib/updates.svelte';
	import Dialog from './Dialog.svelte';
	import NoteDialog from './NoteDialog.svelte';

	let { onclose }: { onclose: () => void } = $props();

	let kind = $state<BackendKind>('hermes');
	let label = $state('');
	let address = $state('');
	// The key lives only in this field. It is cleared on save and dropped with the dialog.
	let key = $state('');
	let busy = $state<'test' | 'save' | null>(null);
	let result = $state<{ ok: boolean; text: string } | null>(null);
	let removeErrors = $state<Record<string, string>>({});
	/** The backend whose note is being edited. */
	let noteFor = $state<string | null>(null);
	const noteBackend = $derived(app.backends.find((b) => b.id === noteFor));

	const placeholder = $derived(kind === 'hermes' ? 'http://192.168.1.20:8642' : 'http://host:port/v1');
	const plain = $derived(kind !== 'codex' && isUnencrypted(address));

	/** Where Codex is, when the person says. Empty means where it usually is. */
	let codexPath = $state('');
	let status = $state<CodexStatus | null>(null);
	let checking = $state(false);
	let checkError = $state('');
	const codexState = $derived(formState(status, checking, checkError !== ''));
	const haveCodex = $derived(app.backends.some((b) => b.kind === 'codex'));
	const SIGN_IN_CHECK_MS = 2000;

	// The rows show the plan and usage, read again each time the dialog opens.
	onMount(() => {
		for (const backend of app.backends) {
			if (backend.kind === 'codex') codexCheck(backend.id).catch(() => {});
		}
	});

	// While a sign-in waits on the browser, Mosspit looks again every few seconds.
	$effect(() => {
		if (codexState !== 'signing_in') return;
		const path = codexPath;
		const timer = setInterval(async () => {
			try {
				status = await codexStatus(path);
			} catch {
				// The next look tries again.
			}
		}, SIGN_IN_CHECK_MS);
		return () => clearInterval(timer);
	});

	async function check() {
		checking = true;
		checkError = '';
		try {
			status = await codexStatus(codexPath);
		} catch (error) {
			checkError = (error as CommandError).message;
		} finally {
			checking = false;
		}
	}

	function kindChanged() {
		result = null;
		if (kind !== 'codex') return;
		if (!label.trim()) label = 'ChatGPT';
		if (!haveCodex && status === null) check();
	}

	async function signIn() {
		checkError = '';
		try {
			await codexSignIn(codexPath);
			status = status ? { ...status, signing_in: true } : status;
		} catch (error) {
			checkError = (error as CommandError).message;
		}
	}

	async function cancelSignIn() {
		try {
			await codexCancelSignIn(codexPath);
		} finally {
			await check();
		}
	}

	function connected(probe: Probe): string {
		const version = probe.version ? ` ${probe.version}` : '';
		const n = probe.models.length;
		return `Connected. ${KIND_NAMES[kind]}${version}, ${n} ${n === 1 ? 'model' : 'models'}.`;
	}

	async function test() {
		if (kind === 'codex') {
			busy = 'test';
			result = null;
			await check();
			busy = null;
			return;
		}
		busy = 'test';
		result = null;
		try {
			result = { ok: true, text: connected(await testBackend(kind, address, key || null)) };
		} catch (error) {
			result = { ok: false, text: (error as CommandError).message };
		} finally {
			busy = null;
		}
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = 'save';
		result = null;
		try {
			const view =
				kind === 'codex' ? await addBackend(kind, label, codexPath, null) : await addBackend(kind, label, address, key || null);
			key = '';
			label = '';
			address = '';
			result = { ok: true, text: `Added ${view.label}.` };
		} catch (error) {
			result = { ok: false, text: (error as CommandError).message };
		} finally {
			busy = null;
		}
	}

	async function remove(id: string) {
		delete removeErrors[id];
		try {
			await removeBackend(id);
		} catch (error) {
			removeErrors[id] = (error as CommandError).message;
		}
	}
</script>

<Dialog title="Backends" {onclose}>
	{#if app.backends.length > 0}
		<ul class="list">
			{#each app.backends as backend (backend.id)}
				<li>
					<div class="line">
						<b>{backend.label}</b>
						<span class="kind">{KIND_NAMES[backend.kind]}</span>
						<button type="button" class="btn remove" onclick={() => remove(backend.id)}>Remove</button>
					</div>
					{#if backend.kind === 'codex'}
						{@const parts = usageParts(backend.codex?.usage ?? [])}
						<div class="line">
							<span class="told">{rowLine(backend.codex)}</span>
						</div>
						{#if parts.length > 0}
							<p class="usage">
								{#each parts as part, i (part.text)}<span class:high={part.high}>{part.text}</span>{i < parts.length - 1 ? ', ' : ''}{/each}
							</p>
						{/if}
					{:else}
						<div class="line">
							<span class="mono address">{backend.base_url}</span>
							{#if isUnencrypted(backend.base_url)}
								<span class="tag">not encrypted</span>
							{/if}
						</div>
					{/if}
					<div class="line">
						<span class="told">{noteLine(backend)}</span>
						<button type="button" class="btn told-btn" onclick={() => (noteFor = backend.id)}>What bots are told</button>
					</div>
					{#if removeErrors[backend.id]}
						<p class="note" role="alert">{removeErrors[backend.id]}</p>
					{/if}
				</li>
			{/each}
		</ul>
	{:else}
		<p class="note empty">No backends yet.</p>
	{/if}

	<h3>Add a backend</h3>
	<form onsubmit={save}>
		<label class="field">
			<span>Kind</span>
			<select bind:value={kind} onchange={kindChanged}>
				<option value="hermes">{KIND_NAMES.hermes}</option>
				<option value="open_ai">{KIND_NAMES.open_ai}</option>
				{#if updates.codex}
					<option value="codex">{KIND_NAMES.codex}</option>
				{/if}
			</select>
		</label>
		{#if !updates.codex}
			<p class="note">{NO_CODEX_HERE}</p>
		{/if}
		<label class="field">
			<span>Name</span>
			<input bind:value={label} required placeholder={kind === 'codex' ? 'ChatGPT' : 'Hermes on devbox'} />
		</label>
		{#if kind === 'codex'}
			<div class="codex" aria-live="polite">
				{#if haveCodex}
					<p>Mosspit already has a ChatGPT backend, and one is all it needs.</p>
				{:else if codexState === 'checking'}
					<p class="quiet">Looking for Codex…</p>
				{:else if codexState === 'failed'}
					<p class="failed" role="alert">{checkError}</p>
				{:else if codexState === 'missing'}
					<p>{NOT_FOUND}</p>
				{:else if status && codexState === 'signed_out'}
					<p>{foundLine(status)}</p>
					<div>
						<button type="button" class="btn primary" onclick={signIn}>Sign in with ChatGPT</button>
					</div>
				{:else if codexState === 'signing_in'}
					<p>{WAITING}</p>
					<div>
						<button type="button" class="btn" onclick={cancelSignIn}>Cancel</button>
					</div>
				{:else if status && codexState === 'signed_in'}
					<p>{foundLine(status)} {signedInLine(status)}</p>
				{/if}
			</div>
			{#if !haveCodex && (codexState === 'missing' || codexPath !== '')}
				<label class="field">
					<span>Where Codex is</span>
					<input bind:value={codexPath} placeholder="/opt/codex/bin/codex" spellcheck="false" onchange={check} />
				</label>
			{/if}
		{:else}
			<label class="field">
				<span>Address</span>
				<input bind:value={address} required {placeholder} spellcheck="false" oninput={() => (result = null)} />
			</label>
			<label class="field">
				<span>API key</span>
				<input bind:value={key} type="password" autocomplete="off" />
			</label>
		{/if}

		{#if plain}
			<p class="note">This address is not encrypted. Anyone on that network can read the key.</p>
		{/if}
		{#if kind === 'hermes'}
			<div class="note help">
				<p>The Hermes API server is off by default.</p>
				<p>On the machine that runs Hermes, set <code>API_SERVER_ENABLED=true</code> and an <code>API_SERVER_KEY</code> of at least 16 characters.</p>
				<p>To reach it from another device, set <code>API_SERVER_HOST</code> to that machine's address.</p>
			</div>
		{/if}

		{#if result}
			<p class="result" class:failed={!result.ok} role="status">{result.text}</p>
		{/if}

		<div class="actions">
			<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
			<button
				type="button"
				class="btn"
				disabled={busy !== null || (kind === 'codex' ? haveCodex || checking : !address.trim())}
				onclick={test}
			>
				{busy === 'test' ? 'Testing…' : 'Test'}
			</button>
			<button
				type="submit"
				class="btn"
				class:primary={kind !== 'codex' || codexState === 'signed_in'}
				disabled={busy !== null || (kind === 'codex' && (haveCodex || codexState === 'checking' || codexState === 'missing'))}
				>{busy === 'save' ? 'Saving…' : 'Save'}</button
			>
		</div>
	</form>
</Dialog>

{#if noteBackend}
	<NoteDialog backend={noteBackend} onclose={() => (noteFor = null)} />
{/if}

<style>
	.list {
		list-style: none;
		padding: 0;
		margin-bottom: 14px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
	}

	.list li {
		display: flex;
		flex-direction: column;
		gap: 2px;
		padding: 8px 10px;
	}

	.list li + li {
		border-top: 1px solid var(--rule);
	}

	.line {
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}

	.kind {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.told {
		color: var(--quiet);
		font-size: var(--text-s);
		min-width: 0;
	}

	.remove,
	.told-btn {
		margin-left: auto;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.address {
		color: var(--quiet);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.tag {
		flex: none;
		color: var(--faint);
		font-size: var(--text-s);
		border: 1px solid var(--rule);
		border-radius: var(--radius-s);
		padding: 0 5px;
		line-height: 18px;
	}

	.empty {
		margin-bottom: 14px;
	}

	h3 {
		font-size: var(--text);
		font-weight: 600;
		margin-bottom: 8px;
	}

	.help {
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.result {
		color: var(--ink);
	}

	.usage {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.usage .high {
		color: var(--waiting);
	}

	.codex {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	.codex .quiet {
		color: var(--quiet);
	}

	.codex .failed {
		color: var(--stuck);
	}

	.result.failed {
		color: var(--stuck);
	}
</style>
