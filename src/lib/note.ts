// A backend's note about Mosspit: the line its row shows, and the checks its editor makes.

import type { BackendView } from './core/index';

/** The longest note the core keeps, in characters. */
export const NOTE_LENGTH = 4_000;

export const TOO_LONG = 'Keep the note to 4,000 characters or fewer.';

type Note = Pick<BackendView, 'note_on' | 'note' | 'note_default'>;

/** The line under a backend's row saying what its bots are told. An empty note sends nothing. */
export function noteLine(backend: Note): string {
	if (!backend.note_on || !backend.note.trim()) return 'Bots here are told nothing about Mosspit.';
	if (backend.note.trim() !== backend.note_default) return 'Bots here are told your own note about Mosspit.';
	return 'Bots here are told they are running in Mosspit.';
}

/** Characters as the core counts them. */
function length(text: string): number {
	return [...text.trim()].length;
}

/** What the note editor allows for a draft, compared with the saved note and the default. */
export function noteDraft(saved: Note, on: boolean, text: string) {
	const tooLong = length(text) > NOTE_LENGTH;
	const changed = on !== saved.note_on || text.trim() !== saved.note.trim();
	return {
		changed,
		tooLong,
		saveable: changed && !tooLong,
		reason: tooLong ? TOO_LONG : '',
		resettable: text.trim() !== saved.note_default
	};
}
