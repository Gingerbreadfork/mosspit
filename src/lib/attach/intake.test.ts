import { describe, expect, it } from 'vitest';
import {
	carriesFiles,
	details,
	encodingPlan,
	fitSize,
	formatSize,
	isSendableText,
	kindOf,
	namesCopiedFiles,
	pasteTakesFiles,
	renamed,
	roomFor,
	sendsAsIs,
	shortName,
	thumbSize,
	TOO_LARGE_TOGETHER,
	TOO_MANY
} from './intake';

describe('kindOf', () => {
	it('takes images by type, and by name when the type is missing', () => {
		expect(kindOf({ name: 'shot.png', type: 'image/png' })).toBe('image');
		expect(kindOf({ name: 'cat', type: 'image/webp' })).toBe('image');
		expect(kindOf({ name: 'anim.GIF', type: '' })).toBe('image');
		expect(kindOf({ name: 'photo.jpeg', type: '' })).toBe('image');
	});

	it('takes an SVG and everything else as text', () => {
		expect(kindOf({ name: 'logo.svg', type: 'image/svg+xml' })).toBe('text');
		expect(kindOf({ name: 'logo.svg', type: '' })).toBe('text');
		expect(kindOf({ name: 'build.log', type: 'text/plain' })).toBe('text');
		expect(kindOf({ name: 'tool.bin', type: 'application/octet-stream' })).toBe('text');
	});
});

describe('isSendableText', () => {
	const bytes = (text: string) => new TextEncoder().encode(text);

	it('accepts UTF-8 text', () => {
		expect(isSendableText(bytes('plain\nlines, été, 日本'))).toBe(true);
		expect(isSendableText(new Uint8Array())).toBe(true);
	});

	it('refuses invalid UTF-8 and a NUL character', () => {
		expect(isSendableText(new Uint8Array([0xc3, 0x28]))).toBe(false);
		expect(isSendableText(bytes('a\0b'))).toBe(false);
	});
});

describe('image sizes', () => {
	it('scales the longer side down to 2048 and keeps the shape', () => {
		expect(fitSize({ width: 4096, height: 2048 })).toEqual({ width: 2048, height: 1024 });
		expect(fitSize({ width: 1000, height: 3000 })).toEqual({ width: 683, height: 2048 });
		expect(fitSize({ width: 800, height: 600 })).toEqual({ width: 800, height: 600 });
		expect(fitSize({ width: 10000, height: 1 })).toEqual({ width: 2048, height: 1 });
	});

	it('sends a small PNG or JPEG as it is', () => {
		expect(sendsAsIs({ type: 'image/png', size: 1_500_000 }, { width: 2048, height: 10 })).toBe(true);
		expect(sendsAsIs({ type: 'image/png', size: 1_500_001 }, { width: 10, height: 10 })).toBe(false);
		expect(sendsAsIs({ type: 'image/jpeg', size: 100 }, { width: 2049, height: 10 })).toBe(false);
		expect(sendsAsIs({ type: 'image/webp', size: 100 }, { width: 10, height: 10 })).toBe(false);
	});

	it('tries PNG first, then JPEG at falling quality, then smaller', () => {
		const plan = encodingPlan('image/png', { width: 4000, height: 3000 });
		expect(plan[0]).toEqual({ type: 'image/png', width: 2048, height: 1536 });
		expect(plan.slice(1, 5).map((a) => [a.type, a.quality, a.width])).toEqual([
			['image/jpeg', 0.9, 2048],
			['image/jpeg', 0.82, 2048],
			['image/jpeg', 0.74, 2048],
			['image/jpeg', 0.66, 2048]
		]);
		const smaller = plan.slice(5).map((a) => a.width);
		expect(smaller[0]).toBe(1536);
		expect(smaller.every((width, i) => i === 0 || width < smaller[i - 1])).toBe(true);
		expect(Math.max(plan.at(-1)!.width, plan.at(-1)!.height)).toBeLessThanOrEqual(256);
	});

	it('never turns a JPEG into a PNG', () => {
		const plan = encodingPlan('image/jpeg', { width: 3000, height: 3000 });
		expect(plan.every((a) => a.type === 'image/jpeg')).toBe(true);
	});

	it('renames a converted image for its new type', () => {
		expect(renamed('cat.webp', 'image/jpeg')).toBe('cat.jpg');
		expect(renamed('cat.webp', 'image/png')).toBe('cat.png');
		expect(renamed('photo.jpeg', 'image/jpeg')).toBe('photo.jpeg');
		expect(renamed('shot.png', 'image/png')).toBe('shot.png');
		expect(renamed('pasted', 'image/png')).toBe('pasted.png');
	});

	it('shows a sent image at most 180 pixels tall', () => {
		expect(thumbSize({ width: 1600, height: 900 })).toEqual({ width: 320, height: 180 });
		expect(thumbSize({ width: 60, height: 40 })).toEqual({ width: 60, height: 40 });
		expect(thumbSize({ width: null, height: null })).toEqual({ width: 180, height: 180 });
	});
});

describe('roomFor', () => {
	const image = (size: number) => ({ kind: 'image' as const, size });
	const text = { kind: 'text' as const, size: 10 };

	it('allows ten attachments on a message', () => {
		expect(roomFor(Array(9).fill(text), 'text', 10)).toBeNull();
		expect(roomFor(Array(10).fill(text), 'text', 10)).toBe(TOO_MANY);
	});

	it('allows six megabytes of images on a message', () => {
		expect(roomFor([image(1_500_000), image(1_500_000), image(1_500_000)], 'image', 1_500_000)).toBeNull();
		expect(roomFor(Array(4).fill(image(1_500_000)), 'image', 1)).toBe(TOO_LARGE_TOGETHER);
		expect(roomFor(Array(4).fill(image(1_500_000)), 'text', 200_000)).toBeNull();
	});
});

describe('what a paste or a drag carries', () => {
	it('attaches pasted files only when there is no plain text with them', () => {
		expect(pasteTakesFiles(['Files'], 1)).toBe(true);
		expect(pasteTakesFiles(['image/png'], 1)).toBe(true);
		expect(pasteTakesFiles(['text/plain', 'Files'], 1)).toBe(false);
		expect(pasteTakesFiles(['text/plain'], 0)).toBe(false);
	});

	it('knows pasted text that is a list of copied files', () => {
		expect(namesCopiedFiles('file:///home/me/notes.md\r\n', '')).toBe(true);
		expect(namesCopiedFiles('', '/home/me/notes.md\n/home/me/shot.png')).toBe(true);
		expect(namesCopiedFiles('# copied\nfile:///home/me/a.txt', 'ignored when there is a list')).toBe(true);
		expect(namesCopiedFiles('', 'see /home/me/notes.md')).toBe(false);
		expect(namesCopiedFiles('', '/home/me/notes.md\nand some words')).toBe(false);
		expect(namesCopiedFiles('', 'https://example.com/a.png')).toBe(false);
		expect(namesCopiedFiles('', '')).toBe(false);
	});

	it('knows a drag of files from a drag of text', () => {
		expect(carriesFiles(['Files'])).toBe(true);
		expect(carriesFiles(['text/plain', 'text/html'])).toBe(false);
		expect(carriesFiles(undefined)).toBe(false);
	});
});

describe('words', () => {
	it('shortens a long name in the middle and keeps its extension', () => {
		expect(shortName('build.log')).toBe('build.log');
		const short = shortName('nightly-integration-report-2026-11-28.log');
		expect(short).toBe('nightly-integration…1-28.log');
		expect(Array.from(short)).toHaveLength(28);
		expect(shortName('averyveryveryverylongnamewithoutanyextension', 20)).toBe('averyveryvery…ension');
	});

	it('writes sizes as people read them', () => {
		expect(formatSize(0)).toBe('0 B');
		expect(formatSize(840)).toBe('840 B');
		expect(formatSize(1000)).toBe('1 KB');
		expect(formatSize(1240)).toBe('1.2 KB');
		expect(formatSize(34_400)).toBe('34 KB');
		expect(formatSize(199_999)).toBe('200 KB');
		expect(formatSize(999_999)).toBe('1 MB');
		expect(formatSize(1_500_000)).toBe('1.5 MB');
		expect(formatSize(12_300_000)).toBe('12 MB');
	});

	it('gives an image its size and dimensions and a file its size', () => {
		expect(details({ size: 1_200_000, width: 1600, height: 900 })).toBe('1.2 MB, 1600 × 900');
		expect(details({ size: 4200, width: null, height: null })).toBe('4.2 KB');
	});
});
