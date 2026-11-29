import { describe, expect, it } from 'vitest';
import { capabilitySentences, kindName } from './capabilities';
import {
	costWords,
	needsPrice,
	nextMidnight,
	spendText,
	startOfDay,
	todaySpend,
	tokenCount,
	turnTime,
	unpricedModel
} from './cost';
import type { Cost, SpendView, TurnUsageView, Usage } from './index';

const counted: Usage = { input_tokens: 12123, output_tokens: 917, reasoning_tokens: null, cached_input_tokens: null };
const silent: Usage = { input_tokens: null, output_tokens: null, reasoning_tokens: null, cached_input_tokens: null };

function turn(cost: Cost, over: Partial<TurnUsageView> = {}): TurnUsageView {
	return { at_ms: 0, model: 'm', usage: counted, cost, amount_text: cost.type === 'known' ? '$0.07' : null, ...over };
}

const spend = (over: Partial<SpendView> = {}): SpendView => ({
	known: 1_120_000,
	known_text: '$1.12',
	unknown_turns: 0,
	subscription_turns: 0,
	...over
});

describe('tokenCount', () => {
	it('groups thousands and marks a missing count', () => {
		expect(tokenCount(0)).toBe('0');
		expect(tokenCount(917)).toBe('917');
		expect(tokenCount(12123)).toBe('12,123');
		expect(tokenCount(1234567)).toBe('1,234,567');
		expect(tokenCount(null)).toBe('–');
	});
});

describe('costWords', () => {
	it('names each kind of cost', () => {
		expect(costWords(turn({ type: 'known', micros: 70_000, billing: 'metered' }))).toBe('$0.07');
		expect(costWords(turn({ type: 'known', micros: 0, billing: 'local' }, { amount_text: '$0.00' }))).toBe(
			'$0.00, own hardware'
		);
		expect(costWords(turn({ type: 'subscription' }))).toBe('covered by a subscription');
		expect(costWords(turn({ type: 'unknown' }))).toBe('no price set');
	});

	it('does not blame the price when the backend sent no token counts', () => {
		const t = turn({ type: 'unknown' }, { usage: silent });
		expect(costWords(t)).toBe('no token counts');
		expect(needsPrice(t)).toBe(false);
	});
});

describe('unpricedModel', () => {
	it('finds the newest turn that needs a price', () => {
		const turns = [
			turn({ type: 'known', micros: 1, billing: 'metered' }, { model: 'a' }),
			turn({ type: 'unknown' }, { model: 'b', usage: silent }),
			turn({ type: 'unknown' }, { model: 'c' }),
			turn({ type: 'unknown' }, { model: 'd' })
		];
		expect(unpricedModel(turns)).toBe('c');
		expect(unpricedModel(turns.slice(0, 2))).toBeUndefined();
		expect(unpricedModel([turn({ type: 'unknown' }, { model: null })])).toBeNull();
	});
});

describe('todaySpend', () => {
	it('puts the amount first and the unpriced turns after it', () => {
		expect(todaySpend(spend())).toEqual({ amount: '$1.12 today', unpriced: '' });
		expect(todaySpend(spend({ unknown_turns: 1 }))).toEqual({ amount: '$1.12 today', unpriced: ', 1 turn with no price' });
		expect(todaySpend(spend({ unknown_turns: 2 }))).toEqual({ amount: '$1.12 today', unpriced: ', 2 turns with no price' });
	});
});

describe('spendText', () => {
	it('adds the turns with no price', () => {
		expect(spendText('Today', spend())).toBe('Today $1.12');
		expect(spendText('Today', spend({ unknown_turns: 1 }))).toBe('Today $1.12, 1 turn with no price');
		expect(spendText('Today', spend({ unknown_turns: 2 }))).toBe('Today $1.12, 2 turns with no price');
		expect(spendText('Total', spend({ known: 0, known_text: '$0.00' }))).toBe('Total $0.00');
	});
});

describe('days', () => {
	it('finds local midnight on either side', () => {
		const at = new Date(2026, 10, 28, 15, 42, 7).getTime();
		expect(startOfDay(at)).toBe(new Date(2026, 10, 28).getTime());
		expect(nextMidnight(at)).toBe(new Date(2026, 10, 29).getTime());
		expect(startOfDay(startOfDay(at))).toBe(startOfDay(at));
	});

	it('dates turns from other days', () => {
		const now = new Date(2026, 10, 28, 15, 42).getTime();
		expect(turnTime(new Date(2026, 10, 28, 0, 5).getTime(), now)).toBe('00:05');
		expect(turnTime(new Date(2026, 10, 27, 23, 59).getTime(), now)).toBe('27 Nov 23:59');
	});
});

describe('capabilitySentences', () => {
	it('gives one sentence per capability', () => {
		expect(
			capabilitySentences({
				tools: 'none',
				approvals: 'none',
				stop: 'drop_stream',
				replay: 'none',
				sessions: 'client',
				usage: 'tokens'
			})
		).toEqual([
			'This backend only chats. It has no tools.',
			'It never asks for approval.',
			'Stop closes the connection. The backend is not told.',
			'After a dropped connection the reply so far is kept and marked.',
			'Mosspit keeps the conversation on this device.',
			'It reports token counts. Money is worked out from your prices.'
		]);
	});
});

describe('capabilitySentences for a ChatGPT backend', () => {
	it('says commands run here and the plan covers usage', () => {
		const sentences = capabilitySentences(
			{
				tools: 'on_this_computer',
				approvals: 'while_attached',
				stop: 'endpoint',
				replay: 'none',
				sessions: 'server',
				usage: 'tokens'
			},
			'codex'
		);
		expect(sentences[0]).toBe("Commands run on this computer, inside Codex's own sandbox.");
		expect(sentences[5]).toBe('It reports token counts, which your ChatGPT plan covers.');
	});
});

describe('capabilitySentences for an agent backend', () => {
	it('says the agent decides when to ask, and what it reports', () => {
		const sentences = capabilitySentences(
			{
				tools: 'on_this_computer',
				approvals: 'while_attached',
				stop: 'endpoint',
				replay: 'none',
				sessions: 'server',
				usage: 'tokens'
			},
			'acp',
			'opencode'
		);
		expect(sentences[0]).toBe('Commands run on this computer.');
		expect(sentences[1]).toBe(
			'opencode decides for itself when to ask first, from its own settings, and Mosspit shows you every request it makes.'
		);
		expect(sentences[5]).toBe('It reports token counts, and a price when opencode reports one.');
	});

	it('goes by the agent’s name', () => {
		expect(kindName({ kind: 'acp', acp: null })).toBe('Command-line agent');
		expect(kindName({ kind: 'codex', acp: null })).toBe('ChatGPT subscription');
	});
});

describe('capabilitySentences for a Claude Code backend', () => {
	it('says commands run here, that the person’s own settings apply, and what it reports', () => {
		const sentences = capabilitySentences(
			{
				tools: 'on_this_computer',
				approvals: 'while_attached',
				stop: 'endpoint',
				replay: 'none',
				sessions: 'server',
				usage: 'tokens'
			},
			'claude_code'
		);
		expect(sentences[0]).toBe('Commands run on this computer.');
		expect(sentences[1]).toContain('your own Claude Code settings');
		expect(sentences.join(' ')).not.toContain('sandbox');
		expect(sentences[5]).toBe('It reports token counts, and a price when you pay per token.');
		expect(kindName({ kind: 'claude_code', acp: null })).toBe('Claude Code');
	});
});
