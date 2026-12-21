import { describe, expect, it } from 'vitest';
import type { ThreadItem } from './core/index';
import { editingNote, lastMessage, lastReply, tryAgainWarning } from './last-turn';

const you = (id: string, text: string): ThreadItem => ({ kind: 'message', id, author: 'you', from: null, at_ms: 1, text, reasoning: '', attachments: [] });
const bot = (id: string, text: string, reasoning = ''): ThreadItem => ({ kind: 'message', id, author: 'bot', from: null, at_ms: 2, text, reasoning, attachments: [] });
const tools: ThreadItem = { kind: 'tools', id: 't', calls: [] };
const note: ThreadItem = { kind: 'note', id: 'n', at_ms: 3, tone: 'quiet', text: 'Stopped.' };

describe('lastMessage', () => {
	it('finds the person’s last message', () => {
		expect(lastMessage([you('1', 'a'), bot('2', 'b'), you('3', 'c'), bot('4', 'd')])?.id).toBe('3');
	});

	it('finds the message that started the turn, not one that joined it', () => {
		const items = [you('1', 'a'), bot('2', 'b'), you('3', 'c'), you('3-1', 'd'), bot('4', 'e')];
		expect(lastMessage(items, 1)?.id).toBe('1');
		expect(lastMessage(items, 9)?.id).toBe('3-1');
	});

	it('finds nothing in a conversation with no messages from the person', () => {
		expect(lastMessage([bot('1', 'hello')])).toBeUndefined();
		expect(lastMessage([])).toBeUndefined();
	});
});

describe('lastReply', () => {
	it('is the bot’s last message with text after the person’s last message', () => {
		const usage: ThreadItem = { kind: 'usage', id: 'u', at_ms: 5, input_tokens: 1, output_tokens: 1, reasoning_tokens: null, working_ms: null };
		const items = [you('1', 'a'), bot('2', 'first'), tools, bot('4', 'second'), usage];
		expect(lastReply(items)?.id).toBe('4');
	});

	it('skips a message that only reasoned', () => {
		expect(lastReply([you('1', 'a'), bot('2', 'answer'), tools, bot('4', '  ', 'thinking'), note])?.id).toBe('2');
	});

	it('is nothing when the last turn has no reply text', () => {
		expect(lastReply([you('1', 'a'), bot('2', 'old'), you('3', 'b'), note])).toBeUndefined();
		expect(lastReply([you('1', 'a')])).toBeUndefined();
	});
});

describe('words', () => {
	it('counts tools in the warning before trying again', () => {
		expect(tryAgainWarning('Fern', 2)).toBe("Fern ran 2 tools in this reply. Trying again won't undo what they did.");
		expect(tryAgainWarning('Fern', 1)).toBe("Fern ran 1 tool in this reply. Trying again won't undo what it did.");
	});

	it('adds that tools stay done to the editing note only when there were any', () => {
		expect(editingNote('Fern', 0)).toBe("Editing your last message. Sending replaces it and Fern's reply.");
		expect(editingNote('Fern', 3)).toBe(
			"Editing your last message. Sending replaces it and Fern's reply. What its tools did stays done."
		);
	});
});
