<script lang="ts">
	import { onMount, tick } from 'svelte';
	import {
		acpCheck,
		acpStatus,
		addBackend,
		app,
		claudeCheck,
		claudeStatus,
		codexCancelSignIn,
		codexCheck,
		codexSignIn,
		codexStatus,
		removeBackend,
		testBackend,
		updateBackend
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
	import {
		foundLine as claudeFoundLine,
		formState as claudeFormState,
		LOOKING as CLAUDE_LOOKING,
		NOT_FOUND as CLAUDE_NOT_FOUND,
		ONE_ONLY as CLAUDE_ONE_ONLY,
		rowLine as claudeRowLine,
		signedInLine as claudeSignedInLine,
		SIGNED_OUT as CLAUDE_SIGNED_OUT
	} from '$lib/claude';
	import {
		agentChoice,
		agentEntries,
		agentOf,
		COMMAND_HINT,
		COMMAND_PLACEHOLDER,
		commandLine,
		formState as agentFormState,
		foundLine as agentFoundLine,
		lookingLine,
		notFoundLine,
		OTHER,
		programOf,
		rowLine as agentRowLine,
		type KindChoice
	} from '$lib/agents';
	import { isUnencrypted } from '$lib/core/address';
	import { KIND_NAMES, kindName } from '$lib/core/capabilities';
	import type { AcpStatus, BackendKind, BackendView, ClaudeStatus, CodexStatus, CommandError, Probe } from '$lib/core/index';
	import { updates } from '$lib/updates.svelte';
	import CodeText from './CodeText.svelte';
	import Dialog from './Dialog.svelte';
	import NoteDialog from './NoteDialog.svelte';

	interface Props {
		onclose: () => void;
		/** Opens the dialog with the add form open and this kind chosen. */
		kind?: KindChoice;
	}

	let { onclose, kind: startKind }: Props = $props();

	const id = $props.id();

	/** The Kind list's choice: a kind, or one agent. */
	let choice = $state<KindChoice>('hermes');
	/** Whether the add form is open. It is always open while there are no backends. */
	let adding = $state(false);
	const showAdd = $derived(adding || app.backends.length === 0);
	let kindSelect = $state<HTMLSelectElement>();
	let addButton = $state<HTMLButtonElement>();
	const agentId = $derived(agentOf(choice));
	const kind = $derived<BackendKind>(agentId ? 'acp' : (choice as BackendKind));
	let label = $state('');
	let address = $state('');
	// The key lives only in this field. It is cleared on save and dropped with the dialog.
	let key = $state('');
	let busy = $state<'test' | 'save' | null>(null);
	let result = $state<{ ok: boolean; text: string } | null>(null);
	let removeErrors = $state<Record<string, string>>({});
	/** The backend whose Remove is asking to be pressed again. */
	let asking = $state<string | null>(null);

	/** The backend being changed in its own row. Only one is at a time. */
	let editing = $state<string | null>(null);
	let editLabel = $state('');
	let editAddress = $state('');
	// As with `key`, the new key lives only in this field.
	let editKey = $state('');
	let editForget = $state(false);
	let editBusy = $state<'test' | 'save' | null>(null);
	let editResult = $state<{ ok: boolean; text: string } | null>(null);
	let editName = $state<HTMLInputElement>();
	/** The backend whose note is being edited. */
	let noteFor = $state<string | null>(null);
	const noteBackend = $derived(app.backends.find((b) => b.id === noteFor));

	const placeholder = $derived(kind === 'hermes' ? 'http://192.168.1.20:8642' : 'http://host:port/v1');
	const plain = $derived((kind === 'hermes' || kind === 'open_ai') && isUnencrypted(address));

	/** Where Codex is, when the person says. Empty means where it usually is. */
	let codexPath = $state('');
	let status = $state<CodexStatus | null>(null);
	let checking = $state(false);
	let checkError = $state('');
	const codexState = $derived(formState(status, checking, checkError !== ''));
	const haveCodex = $derived(app.backends.some((b) => b.kind === 'codex'));
	const SIGN_IN_CHECK_MS = 2000;

	/** Where Claude Code is, when the person says. Empty means where it usually is. */
	let claudePath = $state('');
	let claude = $state<ClaudeStatus | null>(null);
	let claudeChecking = $state(false);
	let claudeError = $state('');
	const claudeState = $derived(claudeFormState(claude, claudeChecking, claudeError !== ''));
	const haveClaude = $derived(app.backends.some((b) => b.kind === 'claude_code'));

	const isOther = $derived(agentId === OTHER);
	/** The named agent chosen, when one is. */
	const named = $derived(isOther ? undefined : updates.agents.find((a) => a.id === agentId));
	const agentName = $derived(named?.name ?? (label.trim() || 'the agent'));
	/** Where the named agent is, when the person says. Empty means where it usually is. */
	let agentPath = $state('');
	/** Another agent's whole command line. */
	let command = $state('');
	let agentStatus = $state<AcpStatus | null>(null);
	let agentChecking = $state(false);
	let agentError = $state('');
	const agentState = $derived(agentFormState(agentStatus, agentChecking, agentError !== ''));
	const haveAgent = $derived(named !== undefined && app.backends.some((b) => b.kind === 'acp' && b.acp?.agent === named.id));
	/** The name the form filled in for an agent, which a change of kind takes back. */
	let autoLabel = '';

	const testBlocked = $derived.by(() => {
		if (named) return haveAgent || agentChecking;
		if (isOther) return agentChecking || !command.trim();
		if (kind === 'claude_code') return haveClaude || claudeChecking;
		return kind === 'codex' ? haveCodex || checking : !address.trim();
	});
	const saveBlocked = $derived.by(() => {
		if (named) return haveAgent || agentState === 'checking' || agentState === 'missing';
		if (isOther) return !command.trim();
		if (kind === 'claude_code') return haveClaude || claudeState === 'checking' || claudeState === 'missing';
		return kind === 'codex' && (haveCodex || codexState === 'checking' || codexState === 'missing');
	});
	const savePrimary = $derived.by(() => {
		if (kind === 'acp') return agentStatus !== null && agentState === 'found';
		if (kind === 'claude_code') return claudeState === 'signed_in';
		return kind !== 'codex' || codexState === 'signed_in';
	});

	// The rows show what Mosspit finds, read again each time the dialog opens.
	onMount(() => {
		if (startKind) {
			choice = startKind;
			adding = true;
			kindChanged();
		}
		for (const backend of app.backends) {
			if (backend.kind === 'codex') codexCheck(backend.id).catch(() => {});
			if (backend.kind === 'claude_code') claudeCheck(backend.id).catch(() => {});
			if (backend.kind === 'acp') acpCheck(backend.id).catch(() => {});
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

	async function checkClaude() {
		claudeChecking = true;
		claudeError = '';
		try {
			claude = await claudeStatus(claudePath.trim());
		} catch (error) {
			claudeError = (error as CommandError).message;
		} finally {
			claudeChecking = false;
		}
	}

	async function checkAgent() {
		const id = agentId;
		if (!id) return;
		agentChecking = true;
		agentError = '';
		try {
			const found = await acpStatus(id, isOther ? command.trim() : agentPath.trim(), label.trim() || agentName);
			if (agentId === id) agentStatus = found;
		} catch (error) {
			if (agentId === id) agentError = (error as CommandError).message;
		} finally {
			if (agentId === id) agentChecking = false;
		}
	}

	function kindChanged() {
		result = null;
		agentStatus = null;
		agentError = '';
		agentChecking = false;
		agentPath = '';
		if (autoLabel && label === autoLabel) label = '';
		autoLabel = '';
		if (named) {
			if (!label.trim()) label = autoLabel = named.name;
			if (!haveAgent) checkAgent();
			return;
		}
		if (kind === 'claude_code') {
			if (!label.trim()) label = 'Claude Code';
			if (!haveClaude && claude === null) checkClaude();
			return;
		}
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

	function connected(probe: Probe, of: BackendKind = kind): string {
		const version = probe.version ? ` ${probe.version}` : '';
		const n = probe.models.length;
		return `Connected. ${KIND_NAMES[of]}${version}, ${n} ${n === 1 ? 'model' : 'models'}.`;
	}

	async function test() {
		if (kind === 'acp') {
			busy = 'test';
			result = null;
			await checkAgent();
			busy = null;
			return;
		}
		if (kind === 'codex') {
			busy = 'test';
			result = null;
			await check();
			busy = null;
			return;
		}
		if (kind === 'claude_code') {
			busy = 'test';
			result = null;
			await checkClaude();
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
				kind === 'acp'
					? await addBackend(kind, label, isOther ? command.trim() : agentPath.trim(), null, agentId)
					: kind === 'codex'
						? await addBackend(kind, label, codexPath, null)
						: kind === 'claude_code'
							? await addBackend(kind, label, claudePath.trim(), null)
							: await addBackend(kind, label, address, key || null);
			key = '';
			label = '';
			address = '';
			command = '';
			agentStatus = null;
			autoLabel = '';
			result = { ok: true, text: `Added ${view.label}.` };
		} catch (error) {
			result = { ok: false, text: (error as CommandError).message };
		} finally {
			busy = null;
		}
	}

	async function remove(id: string) {
		if (asking !== id) {
			asking = id;
			return;
		}
		asking = null;
		delete removeErrors[id];
		try {
			await removeBackend(id);
		} catch (error) {
			removeErrors[id] = (error as CommandError).message;
		}
	}

	async function openAdd() {
		adding = true;
		await tick();
		kindSelect?.focus();
	}

	async function closeAdd() {
		adding = false;
		result = null;
		await tick();
		addButton?.focus();
	}

	const httpKind = (backend: BackendView) => backend.kind === 'hermes' || backend.kind === 'open_ai';

	/** What a row says about the note, when it differs from the default. */
	function noteDiffers(backend: BackendView): string | null {
		if (!backend.note_on || !backend.note.trim()) return 'Bots here are not told they are in Mosspit.';
		if (backend.note !== backend.note_default) return 'Bots here get your own note.';
		return null;
	}

	async function startEdit(backend: BackendView) {
		editing = backend.id;
		editLabel = backend.label;
		editAddress = backend.base_url;
		editKey = '';
		editForget = false;
		editResult = null;
		await tick();
		editName?.focus();
	}

	async function cancelEdit() {
		const was = editing;
		editing = null;
		editKey = '';
		editResult = null;
		await tick();
		if (was) document.getElementById(`${id}-edit-${was}`)?.focus();
	}

	/** Esc anywhere in the edit form closes the edit and leaves the dialog open. */
	function escCancels(form: HTMLFormElement) {
		const onkeydown = (event: KeyboardEvent) => {
			if (event.key !== 'Escape') return;
			event.preventDefault();
			event.stopPropagation();
			cancelEdit();
		};
		form.addEventListener('keydown', onkeydown);
		return () => form.removeEventListener('keydown', onkeydown);
	}

	async function testEdit(backend: BackendView) {
		editBusy = 'test';
		editResult = null;
		try {
			const probe = await testBackend(backend.kind, editAddress, editKey.trim() || null);
			editResult = { ok: true, text: connected(probe, backend.kind) };
		} catch (error) {
			editResult = { ok: false, text: (error as CommandError).message };
		} finally {
			editBusy = null;
		}
	}

	async function saveEdit(event: SubmitEvent, backend: BackendView) {
		event.preventDefault();
		editBusy = 'save';
		editResult = null;
		try {
			const http = httpKind(backend);
			await updateBackend(
				backend.id,
				editLabel,
				http ? editAddress : backend.base_url,
				http ? editKey.trim() || null : null,
				http && editForget
			);
			await cancelEdit();
		} catch (error) {
			editResult = { ok: false, text: (error as CommandError).message };
		} finally {
			editBusy = null;
		}
	}
</script>

<Dialog title="Backends" {onclose}>
	{#if app.backends.length > 0}
		{#if !showAdd}
			<div class="add">
				<button bind:this={addButton} type="button" class="btn" onclick={openAdd}>Add a backend</button>
			</div>
		{/if}
		<ul class="list">
			{#each app.backends as backend (backend.id)}
				{@const differs = noteDiffers(backend)}
				<li>
					<div class="line">
						<b class="name">{backend.label}</b>
						{#if kindName(backend) !== backend.label}
							<span class="kind">{kindName(backend)}</span>
						{/if}
						<span class="row-actions">
							<button
								type="button"
								class="btn quiet"
								id="{id}-edit-{backend.id}"
								aria-label="Edit {backend.label}"
								aria-expanded={editing === backend.id}
								disabled={editing === backend.id}
								onclick={() => startEdit(backend)}>Edit</button
							>
							<button
								type="button"
								class="btn quiet"
								class:asking={asking === backend.id}
								aria-label={asking === backend.id ? `Remove ${backend.label}?` : `Remove ${backend.label}`}
								onclick={() => remove(backend.id)}
								onblur={() => {
									if (asking === backend.id) asking = null;
								}}
								onkeydown={(event) => {
									if (event.key !== 'Escape' || asking !== backend.id) return;
									event.preventDefault();
									event.stopPropagation();
									asking = null;
								}}
							>
								{asking === backend.id ? 'Remove?' : 'Remove'}
							</button>
						</span>
					</div>
					{#if removeErrors[backend.id]}
						<p class="note refused" role="alert">{removeErrors[backend.id]}</p>
					{/if}
					{#if editing === backend.id}
						{@const http = httpKind(backend)}
						{@const keyStored = backend.has_key && !editForget}
						<form class="edit" onsubmit={(event) => saveEdit(event, backend)} {@attach escCancels}>
							<label class="field">
								<span>Name</span>
								<input bind:this={editName} bind:value={editLabel} required />
							</label>
							{#if http}
								<label class="field">
									<span>Address</span>
									<input
										bind:value={editAddress}
										required
										spellcheck="false"
										aria-describedby="{id}-same-server"
										oninput={() => (editResult = null)}
									/>
								</label>
								<p class="note" id="{id}-same-server">
									For the same server at a new address. To use a different server, add it as a backend and move the bots to it.
								</p>
								{#if isUnencrypted(editAddress)}
									<p class="note">This address is not encrypted. Anyone on that network can read the key.</p>
								{/if}
								<label class="field">
									<span>API key</span>
									<input
										bind:value={editKey}
										type="password"
										autocomplete="off"
										placeholder={backend.has_key ? 'Leave empty to keep the current key' : undefined}
										disabled={editForget}
										oninput={() => (editResult = null)}
									/>
								</label>
								{#if backend.has_key}
									<label class="check">
										<input type="checkbox" bind:checked={editForget} onchange={() => (editKey = '')} />
										<span>Remove the stored key</span>
									</label>
								{/if}
								{#if keyStored && !editKey.trim()}
									<p class="note">To test, type the key. The stored key is never shown here.</p>
								{/if}
							{/if}
							{#if editResult}
								<p class="result" class:failed={!editResult.ok} role={editResult.ok ? 'status' : 'alert'}>{editResult.text}</p>
							{/if}
							<div class="actions">
								<button type="button" class="btn" onclick={cancelEdit}>Cancel</button>
								{#if http}
									<button
										type="button"
										class="btn"
										disabled={editBusy !== null || !editAddress.trim() || (keyStored && !editKey.trim())}
										onclick={() => testEdit(backend)}
									>
										{editBusy === 'test' ? 'Testing…' : 'Test'}
									</button>
								{/if}
								<button type="submit" class="btn primary" disabled={editBusy !== null}
									>{editBusy === 'save' ? 'Saving…' : 'Save'}</button
								>
							</div>
						</form>
					{:else}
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
						{:else if backend.kind === 'claude_code'}
							{@const parts = usageParts(backend.claude?.usage ?? [])}
							{#if claudeRowLine(backend.claude)}
								<div class="line">
									<span class="told">{claudeRowLine(backend.claude)}</span>
								</div>
							{/if}
							{#if parts.length > 0}
								<p class="usage">
									{#each parts as part, i (part.text)}<span class:high={part.high}>{part.text}</span>{i < parts.length - 1 ? ', ' : ''}{/each}
								</p>
							{/if}
						{:else if backend.kind === 'acp'}
							<div class="line">
								<span class="told"><CodeText text={agentRowLine(backend.acp)} /></span>
							</div>
							{#if backend.acp?.command}
								<div class="line">
									<span class="mono address" title={commandLine(backend.acp.command)}>{commandLine(backend.acp.command)}</span>
								</div>
							{/if}
						{:else}
							<div class="line">
								<span class="mono address">{backend.base_url}</span>
							</div>
							{#if isUnencrypted(backend.base_url)}
								<div class="line">
									<span class="told">This address is not encrypted. Anyone on that network can read what is sent.</span>
								</div>
							{/if}
						{/if}
						<div class="line">
							{#if differs}
								<span class="told">{differs}</span>
							{/if}
							<button
								type="button"
								class="btn quiet told-btn"
								aria-label="What bots are told on {backend.label}"
								onclick={() => (noteFor = backend.id)}>What bots are told</button
							>
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	{:else}
		<p class="note empty">No backends yet.</p>
	{/if}

	{#if showAdd}
		<div class="add-head">
			<h3>Add a backend</h3>
			{#if app.backends.length > 0}
				<button type="button" class="btn quiet" onclick={closeAdd}>Cancel</button>
			{/if}
		</div>
		<form onsubmit={save}>
			<label class="field">
				<span>Kind</span>
				<select bind:this={kindSelect} bind:value={choice} onchange={kindChanged}>
					<option value="hermes">{KIND_NAMES.hermes}</option>
					<option value="open_ai">{KIND_NAMES.open_ai}</option>
					{#if updates.codex}
						<option value="codex">{KIND_NAMES.codex}</option>
						<option value="claude_code">{KIND_NAMES.claude_code}</option>
						{#each agentEntries(updates.agents) as agent (agent.id)}
							<option value={agentChoice(agent.id)}>{agent.name}</option>
						{/each}
					{/if}
				</select>
			</label>
			{#if !updates.codex}
				<p class="note">{NO_CODEX_HERE}</p>
			{/if}
			<label class="field">
				<span>Name</span>
				<input
					bind:value={label}
					required
					placeholder={kind === 'codex' ? 'ChatGPT' : kind === 'claude_code' ? 'Claude Code' : named ? named.name : isOther ? 'My agent' : 'Hermes on devbox'}
				/>
			</label>
			{#if named}
				<div class="codex" aria-live="polite">
					{#if haveAgent}
						<p>Mosspit already has a backend for {named.name}, and one is all it needs.</p>
					{:else if agentState === 'checking'}
						<p class="quiet">{lookingLine(named.name)}</p>
					{:else if agentState === 'failed'}
						<p class="failed" role="alert">{agentError}</p>
					{:else if agentState === 'missing'}
						<p>{notFoundLine(named.name)}</p>
					{:else if agentStatus && agentState === 'signed_out'}
						<p>{agentFoundLine(agentStatus, named.name)}</p>
						<p><CodeText text={agentStatus.sign_in} /></p>
					{:else if agentStatus && agentState === 'found'}
						<p>{agentFoundLine(agentStatus, named.name)}</p>
					{/if}
				</div>
				{#if !haveAgent && (agentState === 'missing' || agentPath !== '')}
					<label class="field">
						<span>Where {named.name} is</span>
						<input
							bind:value={agentPath}
							placeholder="/usr/local/bin/{programOf(named)}"
							spellcheck="false"
							onchange={checkAgent}
						/>
					</label>
				{/if}
			{:else if isOther}
				<label class="field">
					<span>Command</span>
					<input
						bind:value={command}
						required
						placeholder={COMMAND_PLACEHOLDER}
						spellcheck="false"
						autocomplete="off"
						aria-describedby="{id}-command-hint"
						oninput={() => {
							result = null;
							agentStatus = null;
							agentError = '';
						}}
					/>
				</label>
				<p class="note" id="{id}-command-hint">{COMMAND_HINT}</p>
				{#if agentChecking || agentStatus || agentError}
					<div class="codex" aria-live="polite">
						{#if agentState === 'checking'}
							<p class="quiet">{lookingLine(agentName)}</p>
						{:else if agentState === 'failed'}
							<p class="failed" role="alert">{agentError}</p>
						{:else if agentState === 'missing'}
							<p>Mosspit can't find that program. Check the command, then try again.</p>
						{:else if agentStatus && agentState === 'signed_out'}
							<p>{agentFoundLine(agentStatus, agentName)}</p>
							<p><CodeText text={agentStatus.sign_in} /></p>
						{:else if agentStatus && agentState === 'found'}
							<p>{agentFoundLine(agentStatus, agentName)}</p>
						{/if}
					</div>
				{/if}
			{:else if kind === 'codex'}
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
			{:else if kind === 'claude_code'}
				<div class="codex" aria-live="polite">
					{#if haveClaude}
						<p>{CLAUDE_ONE_ONLY}</p>
					{:else if claudeState === 'checking'}
						<p class="quiet">{CLAUDE_LOOKING}</p>
					{:else if claudeState === 'failed'}
						<p class="failed" role="alert">{claudeError}</p>
					{:else if claudeState === 'missing'}
						<p>{CLAUDE_NOT_FOUND}</p>
					{:else if claude && claudeState === 'signed_out'}
						<p><CodeText text={CLAUDE_SIGNED_OUT} /></p>
						<div>
							<button type="button" class="btn" onclick={checkClaude}>Check again</button>
						</div>
					{:else if claude && claudeState === 'signed_in'}
						<p>{claudeFoundLine(claude)} {claudeSignedInLine(claude)}</p>
					{/if}
				</div>
				{#if !haveClaude && (claudeState === 'missing' || claudePath !== '')}
					<label class="field">
						<span>Where Claude Code is</span>
						<input bind:value={claudePath} placeholder="/usr/local/bin/claude" spellcheck="false" onchange={checkClaude} />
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
				<button
					type="button"
					class="btn"
					disabled={busy !== null || testBlocked}
					onclick={test}
				>
					{busy === 'test' ? 'Testing…' : 'Test'}
				</button>
				<button
					type="submit"
					class="btn"
					class:primary={savePrimary}
					disabled={busy !== null || saveBlocked}
					>{busy === 'save' ? 'Saving…' : 'Save'}</button
				>
			</div>
		</form>
	{/if}
	{#snippet footer()}
		<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
	{/snippet}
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

	.name {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.row-actions {
		display: flex;
		gap: 6px;
		margin-left: auto;
		flex-shrink: 0;
	}

	.quiet {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.quiet.asking {
		color: var(--stuck);
	}

	.told-btn {
		margin-left: auto;
	}

	.refused {
		margin: 2px 0 4px;
	}

	.add {
		display: flex;
		justify-content: flex-end;
		margin-bottom: 8px;
	}

	.add-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		margin-bottom: 8px;
	}

	.add-head h3 {
		margin-bottom: 0;
	}

	.edit {
		margin: 6px 0 4px;
		padding: 10px;
		border: 1px solid var(--rule);
		border-radius: var(--radius-m);
		background: var(--surface);
	}

	.check {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		min-height: var(--target);
		width: fit-content;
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

	.address {
		color: var(--quiet);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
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
