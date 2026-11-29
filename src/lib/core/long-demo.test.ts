import { describe, expect, it } from 'vitest';
import { longConversation, longTurns, seeded } from './long-demo';

const END = new Date(2026, 10, 28, 9, 0).getTime();

describe('longConversation', () => {
	it('is the same every time for the same seed', () => {
		expect(longConversation(60, END)).toEqual(longConversation(60, END));
		expect(longConversation(60, END, 2)).not.toEqual(longConversation(60, END, 1));
	});

	it('has one message from you and one usage line per turn', () => {
		const items = longConversation(120, END);
		const yours = items.filter((i) => i.kind === 'message' && i.author === 'you');
		expect(yours).toHaveLength(120);
		expect(items.filter((i) => i.kind === 'usage')).toHaveLength(120);
		expect(new Set(items.map((i) => i.id)).size).toBe(items.length);
	});

	it('mixes code, tool calls, reasoning and images', () => {
		const items = longConversation(300, END);
		const replies = items.filter((i) => i.kind === 'message' && i.author === 'bot' && i.id.endsWith('r'));
		const withCode = replies.filter((i) => i.kind === 'message' && i.text.includes('```'));
		expect(withCode).toHaveLength(60);
		expect(items.filter((i) => i.kind === 'tools')).toHaveLength(50);
		expect(items.some((i) => i.kind === 'message' && i.reasoning)).toBe(true);
		expect(items.some((i) => i.kind === 'message' && i.attachments.length > 0)).toBe(true);
		expect(replies.some((i) => i.kind === 'message' && i.text.includes('| --- |'))).toBe(true);
	});

	it('gives code blocks about thirty lines', () => {
		for (const item of longConversation(50, END)) {
			if (item.kind !== 'message') continue;
			const block = item.text.match(/```\w+\n([\s\S]*?)\n```/);
			if (block) expect(block[1].split('\n').length).toBeGreaterThanOrEqual(25);
		}
	});

	it('ends at the time given, oldest first', () => {
		const items = longConversation(40, END);
		const times = items.flatMap((i) => (i.kind === 'tools' ? [] : [i.at_ms]));
		expect(times).toEqual([...times].sort((a, b) => a - b));
		expect(Math.max(...times)).toBeLessThan(END);
	});
});

describe('seeded', () => {
	it('repeats for a seed and stays in range', () => {
		const a = seeded(7);
		const b = seeded(7);
		for (let i = 0; i < 100; i++) {
			const x = a();
			expect(x).toBe(b());
			expect(x).toBeGreaterThanOrEqual(0);
			expect(x).toBeLessThan(1);
		}
	});
});

describe('longTurns', () => {
	it('reads a positive whole number from the address', () => {
		expect(longTurns('?long=1000')).toBe(1000);
		expect(longTurns('?hermes=unreachable&long=3')).toBe(3);
		expect(longTurns('')).toBe(0);
		expect(longTurns('?long=abc')).toBe(0);
		expect(longTurns('?long=-4')).toBe(0);
		expect(longTurns('?long=2.5')).toBe(0);
	});
});
