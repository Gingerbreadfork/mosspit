import { describe, expect, it } from 'vitest';
import { NOTE_LENGTH, noteDraft, noteLine, TOO_LONG } from './note';

const DEFAULT = 'You are running in Mosspit.\n\n- Today is {date} where the person is.';
const untouched = { note_on: true, note: DEFAULT, note_default: DEFAULT };

describe('noteLine', () => {
	it('says what bots on the backend are told', () => {
		expect(noteLine(untouched)).toBe('Bots here are told they are running in Mosspit.');
		expect(noteLine({ ...untouched, note: 'Mine.' })).toBe('Bots here are told your own note about Mosspit.');
		expect(noteLine({ ...untouched, note_on: false })).toBe('Bots here are told nothing about Mosspit.');
		expect(noteLine({ ...untouched, note_on: false, note: 'Mine.' })).toBe('Bots here are told nothing about Mosspit.');
	});

	it('counts an empty note as nothing', () => {
		expect(noteLine({ ...untouched, note: ' \n ' })).toBe('Bots here are told nothing about Mosspit.');
	});
});

describe('noteDraft', () => {
	it('has nothing to save until the switch or the text changes', () => {
		expect(noteDraft(untouched, true, DEFAULT)).toMatchObject({ changed: false, saveable: false, resettable: false });
		expect(noteDraft(untouched, true, `${DEFAULT}\n`).changed).toBe(false);
		expect(noteDraft(untouched, false, DEFAULT)).toMatchObject({ changed: true, saveable: true });
		expect(noteDraft(untouched, true, 'Mine.')).toMatchObject({ changed: true, saveable: true, resettable: true });
	});

	it('offers the default back only while the text differs from it', () => {
		const edited = { ...untouched, note: 'Mine.' };
		expect(noteDraft(edited, true, 'Mine.').resettable).toBe(true);
		expect(noteDraft(edited, true, DEFAULT)).toMatchObject({ changed: true, resettable: false });
	});

	it('refuses a note over the limit with the reason', () => {
		const atLimit = 'é'.repeat(NOTE_LENGTH);
		expect(noteDraft(untouched, true, atLimit)).toMatchObject({ tooLong: false, saveable: true, reason: '' });
		expect(noteDraft(untouched, true, `${atLimit}x`)).toMatchObject({ tooLong: true, saveable: false, reason: TOO_LONG });
		expect(noteDraft(untouched, true, `  ${atLimit}  `).tooLong).toBe(false);
	});
});
