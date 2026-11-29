<script lang="ts">
	import { onMount } from 'svelte';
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
	import type { AcpStatus, BackendKind, ClaudeStatus, CodexStatus, CommandError, Probe } from '$lib/core/index';
	import { noteLine } from '$lib/note';
	import { updates } from '$lib/updates.svelte';
	import CodeText from './CodeText.svelte';
	import Dialog from './Dialog.svelte';
	import NoteDialog from './NoteDialog.svelte';

	let { onclose }: { onclose: () => void } = $props();

	const id = $props.id();

	/** The Kind list's choice: a kind, or one agent. */
	let choice = $state<KindChoice>('hermes');
	const agentId = $derived(agentOf(choice));
	const kind = $derived<BackendKind>(agentId ? 'acp' : (choice as BackendKind));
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

	function connected(probe: Probe): string {
		const version = probe.version ? ` ${probe.version}` : '';
		const n = probe.models.length;
		return `Connected. ${KIND_NAMES[kind]}${version}, ${n} ${n === 1 ? 'model' : 'models'}.`;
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
						{#if kindName(backend) !== backend.label}
							<span class="kind">{kindName(backend)}</span>
						{/if}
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
			<select bind:value={choice} onchange={kindChanged}>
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
			<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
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
