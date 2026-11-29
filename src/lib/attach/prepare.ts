// Reads a file the person pasted, dropped or picked, and makes an image small enough to send.

import type { AttachmentKind } from '$lib/core/index';
import {
	cannotAttach,
	encodingPlan,
	isSendableText,
	kindOf,
	MAX_IMAGE_BYTES,
	MAX_TEXT_BYTES,
	notAnImage,
	renamed,
	unreadable,
	sendsAsIs,
	tooLong,
	type Attempt
} from './intake';

export interface Prepared {
	name: string;
	type: string;
	kind: AttachmentKind;
	bytes: Uint8Array;
}

export type Outcome = { ok: true; file: Prepared } | { ok: false; reason: string };

/** Reads a file into what is sent, or the sentence that says why it can't be attached. */
export async function prepare(file: File): Promise<Outcome> {
	try {
		return await (kindOf(file) === 'image' ? prepareImage(file) : prepareText(file));
	} catch (error) {
		if (isUnreadable(error)) return { ok: false, reason: unreadable(file.name) };
		throw error;
	}
}

/** The browser's error for a file moved or deleted after it was chosen. */
function isUnreadable(error: unknown): boolean {
	return error instanceof DOMException && (error.name === 'NotReadableError' || error.name === 'NotFoundError');
}

async function prepareText(file: File): Promise<Outcome> {
	if (file.size > MAX_TEXT_BYTES) return { ok: false, reason: tooLong(file.name) };
	const bytes = new Uint8Array(await file.arrayBuffer());
	if (!isSendableText(bytes)) return { ok: false, reason: cannotAttach(file.name) };
	return { ok: true, file: { name: file.name, type: file.type || 'text/plain', kind: 'text', bytes } };
}

async function prepareImage(file: File): Promise<Outcome> {
	let bitmap: ImageBitmap;
	try {
		bitmap = await createImageBitmap(file);
	} catch (error) {
		if (isUnreadable(error)) throw error;
		return { ok: false, reason: notAnImage(file.name) };
	}
	try {
		const size = { width: bitmap.width, height: bitmap.height };
		if (sendsAsIs(file, size)) {
			const bytes = new Uint8Array(await file.arrayBuffer());
			return { ok: true, file: { name: file.name, type: file.type.toLowerCase(), kind: 'image', bytes } };
		}
		for (const attempt of encodingPlan(file.type, size)) {
			const blob = await draw(bitmap, attempt);
			if (blob && blob.size <= MAX_IMAGE_BYTES) {
				const bytes = new Uint8Array(await blob.arrayBuffer());
				const name = renamed(file.name || 'image', attempt.type);
				return { ok: true, file: { name, type: attempt.type, kind: 'image', bytes } };
			}
		}
		return { ok: false, reason: notAnImage(file.name) };
	} finally {
		bitmap.close();
	}
}

/** Draws the image at the attempt's size and encodes it. JPEG has no transparency, so it gets a white ground. */
async function draw(bitmap: ImageBitmap, attempt: Attempt): Promise<Blob | null> {
	const canvas = document.createElement('canvas');
	canvas.width = attempt.width;
	canvas.height = attempt.height;
	const context = canvas.getContext('2d');
	if (!context) return null;
	if (attempt.type === 'image/jpeg') {
		context.fillStyle = '#ffffff';
		context.fillRect(0, 0, attempt.width, attempt.height);
	}
	context.imageSmoothingQuality = 'high';
	context.drawImage(bitmap, 0, 0, attempt.width, attempt.height);
	return new Promise((resolve) => canvas.toBlob(resolve, attempt.type, attempt.quality));
}
