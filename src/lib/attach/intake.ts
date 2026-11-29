// The rules for attaching a file: what kind it is, whether it fits, how an image is made to
// fit, and how a name and a size are written. The core checks the same limits again.

import type { Attachment, AttachmentKind } from '$lib/core/index';

export const MAX_ATTACHMENTS = 10;
export const MAX_IMAGE_BYTES = 1_500_000;
/** All the images on one message together. */
export const MAX_IMAGES_BYTES = 6_000_000;
export const MAX_TEXT_BYTES = 200_000;
/** The longest side an image is sent at. */
export const MAX_SIDE = 2048;

export const TOO_MANY = 'A message can carry up to 10 attachments.';
export const TOO_LARGE_TOGETHER = 'These images are too large to send together. Remove one and try again.';

export const cannotAttach = (name: string) => `${name} can't be attached. Mosspit sends images and text files.`;
export const tooLong = (name: string) => `${name} is too long to attach. Text files can be up to 200 KB.`;
export const notAnImage = (name: string) => `${name} couldn't be read as an image.`;
export const unreadable = (name: string) => `Couldn't read ${name}. Check the file is still there and attach it again.`;

const IMAGE_EXTENSIONS = ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'avif'];

function extension(name: string): string {
	const dot = name.lastIndexOf('.');
	return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
}

/**
 * Whether a file is taken as an image, which is decoded and sent as PNG or JPEG, or as text,
 * whose bytes decide whether it can be sent. An SVG is text.
 */
export function kindOf(file: { name: string; type: string }): AttachmentKind {
	const type = file.type.toLowerCase();
	if (type === 'image/svg+xml' || extension(file.name) === 'svg') return 'text';
	if (type.startsWith('image/')) return 'image';
	if (!type && IMAGE_EXTENSIONS.includes(extension(file.name))) return 'image';
	return 'text';
}

/** Whether bytes are text Mosspit can send: valid UTF-8 with no NUL character. */
export function isSendableText(bytes: Uint8Array): boolean {
	try {
		const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
		return !text.includes('\0');
	} catch {
		return false;
	}
}

export interface Size {
	width: number;
	height: number;
}

/** The size an image is drawn at so its longer side is at most `max`, keeping its shape. */
export function fitSize(size: Size, max = MAX_SIDE): Size {
	const longer = Math.max(size.width, size.height);
	if (longer <= max) return { width: size.width, height: size.height };
	const scale = max / longer;
	return {
		width: Math.max(1, Math.round(size.width * scale)),
		height: Math.max(1, Math.round(size.height * scale))
	};
}

/** Whether an image can be sent as it is, without drawing it again. */
export function sendsAsIs(file: { type: string; size: number }, size: Size): boolean {
	const type = file.type.toLowerCase();
	return (
		(type === 'image/png' || type === 'image/jpeg') &&
		file.size <= MAX_IMAGE_BYTES &&
		Math.max(size.width, size.height) <= MAX_SIDE
	);
}

export interface Attempt {
	type: 'image/png' | 'image/jpeg';
	/** JPEG quality between 0 and 1. */
	quality?: number;
	width: number;
	height: number;
}

const QUALITIES = [0.9, 0.82, 0.74, 0.66];

/**
 * The encodings to try in order until one is small enough. A PNG keeps being a PNG when it
 * fits; after that comes JPEG at falling quality, then at smaller sizes.
 */
export function encodingPlan(type: string, size: Size): Attempt[] {
	const fitted = fitSize(size);
	const plan: Attempt[] = [];
	if (type.toLowerCase() !== 'image/jpeg') plan.push({ type: 'image/png', ...fitted });
	for (const quality of QUALITIES) plan.push({ type: 'image/jpeg', quality, ...fitted });
	let longer = Math.max(fitted.width, fitted.height);
	while (longer > 256) {
		longer = Math.round(longer * 0.75);
		plan.push({ type: 'image/jpeg', quality: 0.8, ...fitSize(size, longer) });
	}
	return plan;
}

/** A file's name for the type it ends up as, such as "cat.jpg" for "cat.webp" sent as JPEG. */
export function renamed(name: string, type: string): string {
	const wanted = type === 'image/png' ? 'png' : 'jpg';
	const ext = extension(name);
	if (ext === wanted || (wanted === 'jpg' && ext === 'jpeg')) return name;
	const base = ext ? name.slice(0, name.length - ext.length - 1) : name;
	return `${base || 'image'}.${wanted}`;
}

/** Why one more attachment of this kind and size can't join `existing`, or null when it can. */
export function roomFor(existing: readonly Pick<Attachment, 'kind' | 'size'>[], kind: AttachmentKind, size: number): string | null {
	if (existing.length >= MAX_ATTACHMENTS) return TOO_MANY;
	if (kind === 'image') {
		const images = existing.filter((a) => a.kind === 'image').reduce((sum, a) => sum + a.size, 0);
		if (images + size > MAX_IMAGES_BYTES) return TOO_LARGE_TOGETHER;
	}
	return null;
}

/** Whether a paste attaches files. A clipboard that also holds plain text pastes as text. */
export function pasteTakesFiles(types: readonly string[], files: number): boolean {
	return files > 0 && !types.includes('text/plain');
}

/**
 * Whether pasted text is a list of copied files: every line a file address or a full path.
 * Some webviews paste files copied in a file manager this way instead of as files.
 */
export function namesCopiedFiles(uriList: string, text: string): boolean {
	const lines = (uriList || text)
		.split(/\r?\n/)
		.map((line) => line.trim())
		.filter((line) => line && !line.startsWith('#'));
	return lines.length > 0 && lines.every((line) => line.startsWith('file://') || line.startsWith('/'));
}

/** Whether a drag carries files from outside the page. */
export function carriesFiles(types: readonly string[] | undefined): boolean {
	return !!types && Array.from(types).includes('Files');
}

/** A name shortened in the middle so its start and its extension both show. */
export function shortName(name: string, max = 28): string {
	const chars = Array.from(name);
	if (chars.length <= max) return name;
	const ext = extension(name);
	const tail = Math.min(chars.length - 1, Math.max(6, ext.length + 5));
	const head = Math.max(1, max - 1 - tail);
	return `${chars.slice(0, head).join('')}…${chars.slice(chars.length - tail).join('')}`;
}

/** A size in bytes as people read it, such as "840 B", "1.2 KB", "34 KB" or "1.5 MB". */
export function formatSize(bytes: number): string {
	if (bytes < 1000) return `${bytes} B`;
	const [unit, value] = bytes < 1_000_000 ? ['KB', bytes / 1000] : ['MB', bytes / 1_000_000];
	const shown = value < 10 ? (Math.round(value * 10) / 10).toFixed(1).replace(/\.0$/, '') : String(Math.round(value));
	// Rounding up to 1000 KB reads better as the next unit.
	if (unit === 'KB' && shown === '1000') return '1 MB';
	return `${shown} ${unit}`;
}

/** The facts the viewer shows under an attachment's name, such as "1.2 MB, 1600 × 900". */
export function details(attachment: Pick<Attachment, 'size' | 'width' | 'height'>): string {
	const size = formatSize(attachment.size);
	if (attachment.width === null || attachment.height === null) return size;
	return `${size}, ${attachment.width} × ${attachment.height}`;
}

/** The size a sent image is shown at in the conversation: at most `tall` pixels high. */
export function thumbSize(attachment: Pick<Attachment, 'width' | 'height'>, tall = 180): Size {
	const width = attachment.width ?? tall;
	const height = attachment.height ?? tall;
	const shown = Math.min(tall, height);
	return { width: Math.max(1, Math.round((width * shown) / height)), height: shown };
}
