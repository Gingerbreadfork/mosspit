<script lang="ts">
	import { addBackend, app, removeBackend, testBackend } from '$lib/app.svelte';
	import { isUnencrypted } from '$lib/core/address';
	import { KIND_NAMES } from '$lib/core/capabilities';
	import type { BackendKind, CommandError, Probe } from '$lib/core/index';
	import { noteLine } from '$lib/note';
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
	const plain = $derived(isUnencrypted(address));

	function connected(probe: Probe): string {
		const version = probe.version ? ` ${probe.version}` : '';
		const n = probe.models.length;
		return `Connected. ${KIND_NAMES[kind]}${version}, ${n} ${n === 1 ? 'model' : 'models'}.`;
	}

	async function test() {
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
			const view = await addBackend(kind, label, address, key || null);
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
					<div class="line">
						<span class="mono address">{backend.base_url}</span>
						{#if isUnencrypted(backend.base_url)}
							<span class="tag">not encrypted</span>
						{/if}
					</div>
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
			<select bind:value={kind} onchange={() => (result = null)}>
				<option value="hermes">{KIND_NAMES.hermes}</option>
				<option value="open_ai">{KIND_NAMES.open_ai}</option>
			</select>
		</label>
		<label class="field">
			<span>Name</span>
			<input bind:value={label} required placeholder="Hermes on devbox" />
		</label>
		<label class="field">
			<span>Address</span>
			<input bind:value={address} required {placeholder} spellcheck="false" oninput={() => (result = null)} />
		</label>
		<label class="field">
			<span>API key</span>
			<input bind:value={key} type="password" autocomplete="off" />
		</label>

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
			<button type="button" class="btn" disabled={busy !== null || !address.trim()} onclick={test}>
				{busy === 'test' ? 'Testing…' : 'Test'}
			</button>
			<button type="submit" class="btn primary" disabled={busy !== null}>{busy === 'save' ? 'Saving…' : 'Save'}</button>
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

	.result.failed {
		color: var(--stuck);
	}
</style>
