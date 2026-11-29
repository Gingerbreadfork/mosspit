import { describe, expect, it } from 'vitest';
import { workingHint } from './composer';

describe('the message box', () => {
	it('says what becomes of a message sent while the bot works', () => {
		expect(workingHint('Wren', true, false)).toBe('Sent when Wren finishes.');
		expect(workingHint('Wren', true, true)).toBe('Sent when Wren finishes.');
		expect(workingHint('Reed', false, true)).toBe('Reed reads it after you answer.');
		expect(workingHint('Sedge', false, false)).toBe('Sedge reads it after this step.');
	});
});
