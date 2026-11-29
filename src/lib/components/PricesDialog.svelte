<script lang="ts">
	import { app, deletePrice, setPrice } from '$lib/app.svelte';
	import { BILLING_NAMES } from '$lib/core/cost';
	import type { Billing, CommandError, PriceView } from '$lib/core/index';
	import Dialog from './Dialog.svelte';

	interface Props {
		/** A model to fill in, such as one with no price yet. */
		model?: string;
		onclose: () => void;
	}

	let { model: initialModel = '', onclose }: Props = $props();

	const id = $props.id();
	// The prop only seeds the field; the user edits it from there.
	// svelte-ignore state_referenced_locally
	let model = $state(initialModel);
	let billing = $state<Billing>('metered');
	let input = $state('');
	let output = $state('');
	let cached = $state('');
	let busy = $state(false);
	let result = $state<{ ok: boolean; text: string } | null>(null);
	let removeErrors = $state<Record<string, string>>({});

	function changeBilling() {
		result = null;
		if (billing === 'local') {
			input ||= '0';
			output ||= '0';
		}
	}

	function amounts(price: PriceView): string {
		const cachedPart = price.cached_input_text ? `, cached ${price.cached_input_text}` : '';
		return `in ${price.input_text}${cachedPart}, out ${price.output_text} per million tokens`;
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		result = null;
		const charged = billing !== 'subscription';
		try {
			await setPrice(
				model,
				charged ? input : '0',
				charged ? output : '0',
				charged && cached.trim() ? cached : null,
				billing
			);
			result = { ok: true, text: `Saved the price for ${model.trim()}.` };
			model = '';
			input = '';
			output = '';
			cached = '';
			billing = 'metered';
		} catch (error) {
			result = { ok: false, text: (error as CommandError).message };
		} finally {
			busy = false;
		}
	}

	async function remove(name: string) {
		delete removeErrors[name];
		try {
			await deletePrice(name);
		} catch (error) {
			removeErrors[name] = (error as CommandError).message;
		}
	}
</script>

<Dialog title="Prices" {onclose}>
	{#if app.prices.length > 0}
		<ul class="list">
			{#each app.prices as price (price.model)}
				<li>
					<div class="line">
						<b class="mono model">{price.model}</b>
						<button type="button" class="btn remove" onclick={() => remove(price.model)}>Remove</button>
					</div>
					{#if price.price.billing !== 'subscription'}
						<div class="amounts">{amounts(price)}</div>
					{/if}
					<div class="kind">{BILLING_NAMES[price.price.billing]}</div>
					{#if removeErrors[price.model]}
						<p class="note" role="alert">{removeErrors[price.model]}</p>
					{/if}
				</li>
			{/each}
		</ul>
	{:else}
		<p class="note empty">No prices yet. Turns on a model with no price show as "no price set".</p>
	{/if}

	<h3>Set a price</h3>
	<form onsubmit={save}>
		<label class="field">
			<span>Model</span>
			<input bind:value={model} required spellcheck="false" placeholder="claude-sonnet-4-*" aria-describedby="{id}-hint" />
		</label>
		<p class="note" id="{id}-hint">End with * to match every model that starts the same way.</p>
		<label class="field">
			<span>Billing</span>
			<select bind:value={billing} onchange={changeBilling}>
				<option value="metered">{BILLING_NAMES.metered}</option>
				<option value="subscription">{BILLING_NAMES.subscription}</option>
				<option value="local">{BILLING_NAMES.local}</option>
			</select>
		</label>
		{#if billing !== 'subscription'}
			<div class="pair">
				<label class="field">
					<span>Input price</span>
					<input bind:value={input} required inputmode="decimal" aria-describedby="{id}-unit" />
				</label>
				<label class="field">
					<span>Output price</span>
					<input bind:value={output} required inputmode="decimal" aria-describedby="{id}-unit" />
				</label>
			</div>
			<label class="field">
				<span>Cached input price, optional</span>
				<input bind:value={cached} inputmode="decimal" aria-describedby="{id}-unit" />
			</label>
			<p class="note" id="{id}-unit">Dollars per million tokens.</p>
		{/if}

		{#if result}
			<p class="result" class:failed={!result.ok} role="status">{result.text}</p>
		{/if}

		<div class="actions">
			<button type="button" class="btn" onclick={onclose}>Close <kbd>Esc</kbd></button>
			<button type="submit" class="btn primary" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
		</div>
	</form>
</Dialog>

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

	.model {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.amounts {
		font-variant-numeric: tabular-nums;
	}

	.kind {
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.remove {
		margin-left: auto;
		color: var(--quiet);
		font-size: var(--text-s);
	}

	.empty {
		margin-bottom: 14px;
	}

	h3 {
		font-size: var(--text);
		font-weight: 600;
		margin-bottom: 8px;
	}

	.pair {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 10px;
	}

	.pair input,
	.field input[inputmode='decimal'] {
		font-variant-numeric: tabular-nums;
	}

	.result {
		color: var(--ink);
	}

	.result.failed {
		color: var(--stuck);
	}
</style>
