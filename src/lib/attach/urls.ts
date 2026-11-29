// Object URLs for attached images: one per attachment, shared by everything that shows it,
// and released a little after the last one stops showing it.

import { attachmentBytes } from '$lib/core/api';
import type { Attachment, AttachmentId } from '$lib/core/index';

/** Long enough for a thumbnail to move from the composer into the sent message. */
const RELEASE_DELAY = 5000;

interface Entry {
	url: Promise<string>;
	users: number;
	release?: ReturnType<typeof setTimeout>;
}

const entries = new Map<AttachmentId, Entry>();

/** Starts an image's URL from bytes already in hand, such as a file just attached. */
export function seed(attachment: Attachment, bytes: Uint8Array) {
	if (entries.has(attachment.id)) return;
	const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: attachment.media_type }));
	entries.set(attachment.id, { url: Promise.resolve(url), users: 0 });
	scheduleRelease(attachment.id);
}

/** An image's URL, fetched from the core the first time. Call `release` when it stops showing. */
export function acquire(attachment: Attachment): Promise<string> {
	let entry = entries.get(attachment.id);
	if (!entry) {
		const url = attachmentBytes(attachment.id).then((bytes) =>
			URL.createObjectURL(new Blob([bytes], { type: attachment.media_type }))
		);
		entry = { url, users: 0 };
		entries.set(attachment.id, entry);
		// A failed fetch is tried again by the next user.
		url.catch(() => entries.delete(attachment.id));
	}
	clearTimeout(entry.release);
	entry.release = undefined;
	entry.users += 1;
	return entry.url;
}

export function release(id: AttachmentId) {
	const entry = entries.get(id);
	if (!entry) return;
	entry.users = Math.max(0, entry.users - 1);
	if (entry.users === 0) scheduleRelease(id);
}

function scheduleRelease(id: AttachmentId) {
	const entry = entries.get(id);
	if (!entry) return;
	clearTimeout(entry.release);
	entry.release = setTimeout(() => {
		if (entries.get(id) !== entry || entry.users > 0) return;
		entries.delete(id);
		entry.url.then((url) => URL.revokeObjectURL(url)).catch(() => {});
	}, RELEASE_DELAY);
}

/** An attachment's text, for the viewer. */
export async function readText(attachment: Attachment): Promise<string> {
	return new TextDecoder().decode(await attachmentBytes(attachment.id));
}
