import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Attachment, BotView } from './core/index';

const core = vi.hoisted(() => ({
	send: vi.fn(),
	setDraft: vi.fn(async (_session: string, _text: string) => {}),
	copiedFiles: vi.fn(),
	copiedFileBytes: vi.fn()
}));
vi.mock('./core/api', async (original) => ({ ...(await original<object>()), ...core }));

import { app, copiedAsFiles, draftTarget, send, setDraft } from './app.svelte';
import { MAX_ATTACHMENTS, roomFor, TOO_MANY } from './attach/intake';

const file = (id: string): Attachment => ({
	id,
	kind: 'text',
	name: `${id}.log`,
	media_type: 'text/plain',
	size: 10,
	width: null,
	height: null
});
const refusal = { code: 'invalid', message: 'The bot is busy.' };

const shown = () => app.threads.get('s1');
const attachedIds = () => shown()?.attachments.map((a) => a.id);

/** Sends the draft and returns a function that has the core refuse it. */
function sendRefused(text: string) {
	let refuse = () => {};
	core.send.mockReturnValueOnce(new Promise((_, reject) => (refuse = () => reject(refusal))));
	const sent = send(text);
	return async () => {
		refuse();
		await sent;
	};
}

describe('a message the core refuses', () => {
	beforeEach(() => {
		vi.useFakeTimers();
		core.setDraft.mockClear();
		app.bots = [{ id: 'b1', conversation: 's1', state: 'idle' } as BotView];
		app.selectedId = 'b1';
		app.threads.change('s1', { draft: 'First', attachments: [], loaded: true });
	});

	afterEach(() => {
		vi.runAllTimers();
		vi.useRealTimers();
	});

	it('comes back as it was when nothing was typed since, and is saved', async () => {
		app.threads.change('s1', { attachments: [file('a1')] });
		const refused = sendRefused('First');
		await vi.waitFor(() => expect(shown()?.draft).toBe(''));
		await refused();
		expect(shown()?.draft).toBe('First');
		expect(attachedIds()).toEqual(['a1']);
		expect(app.lastError).toBe(refusal.message);
		vi.runAllTimers();
		expect(core.setDraft.mock.calls).toEqual([['s1', 'First']]);
	});

	it('comes back ahead of what was typed and attached since, and both are saved', async () => {
		app.threads.change('s1', { attachments: [file('a1')] });
		const refused = sendRefused('First');
		await vi.waitFor(() => expect(shown()?.draft).toBe(''));
		setDraft('Second');
		draftTarget()?.add(file('a2'));
		await refused();
		expect(shown()?.draft).toBe('First\n\nSecond');
		expect(attachedIds()).toEqual(['a1', 'a2']);
		vi.runAllTimers();
		expect(core.setDraft.mock.calls.at(-1)).toEqual(['s1', 'First\n\nSecond']);
	});

	it('shows each attachment once when the conversation was opened again meanwhile', async () => {
		app.threads.change('s1', { draft: '', attachments: [file('a1')] });
		const refused = sendRefused('');
		await vi.waitFor(() => expect(attachedIds()).toEqual([]));
		app.threads.change('s1', { draft: 'Second', attachments: [file('a1'), file('a2')] });
		await refused();
		expect(shown()?.draft).toBe('Second');
		expect(attachedIds()).toEqual(['a1', 'a2']);
	});

	it('counts its attachments toward the limit again', async () => {
		const most = Array.from({ length: MAX_ATTACHMENTS }, (_, n) => file(`a${n}`));
		app.threads.change('s1', { attachments: most });
		const refused = sendRefused('First');
		await vi.waitFor(() => expect(attachedIds()).toEqual([]));
		setDraft('Second');
		await refused();
		expect(attachedIds()).toHaveLength(MAX_ATTACHMENTS);
		expect(roomFor(draftTarget()?.list() ?? [], 'text', 10)).toBe(TOO_MANY);
	});

	it('is left alone when its conversation is gone', async () => {
		const refused = sendRefused('First');
		await vi.waitFor(() => expect(shown()?.draft).toBe(''));
		app.threads.delete('s1');
		await refused();
		expect(shown()).toBeUndefined();
		vi.runAllTimers();
		expect(core.setDraft).not.toHaveBeenCalled();
	});
});

it('reads each copied file by its own id, also when another paste comes meanwhile', async () => {
	const names: Record<number, string> = { 4: 'a.txt', 5: 'b.txt', 6: 'c.txt', 7: 'd.txt' };
	const list = (...ids: number[]) => ids.map((id) => ({ id, name: names[id], size: 5 }));
	core.copiedFiles.mockResolvedValueOnce(list(4, 5)).mockResolvedValueOnce(list(6, 7));
	core.copiedFileBytes.mockImplementation(async (id: number) => new TextEncoder().encode(names[id]).buffer);
	const pastes = await Promise.all([copiedAsFiles(), copiedAsFiles()]);
	const read = await Promise.all(pastes.flat().map(async (f) => [f.name, await f.text()]));
	expect(read).toEqual(Object.values(names).map((name) => [name, name]));
});
