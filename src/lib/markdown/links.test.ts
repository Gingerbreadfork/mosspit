import { describe, expect, it } from 'vitest';
import { safeHref } from './links';

describe('safeHref', () => {
	it('allows http, https and mailto', () => {
		expect(safeHref('https://example.com/a?b=c#d')).toBe('https://example.com/a?b=c#d');
		expect(safeHref('HTTP://Example.com')).toBe('http://example.com/');
		expect(safeHref('mailto:someone@example.com')).toBe('mailto:someone@example.com');
	});

	it.each([
		'javascript:alert(1)',
		'JaVaScRiPt:alert(1)',
		' javascript:alert(1)',
		'java\tscript:alert(1)',
		'java\nscript:alert(1)',
		'\u0000javascript:alert(1)',
		'vbscript:msgbox(1)',
		'data:text/html,<script>alert(1)</script>',
		'file:///etc/passwd',
		'blob:https://example.com/x',
		'ftp://example.com',
		'tauri://localhost',
		'asset://localhost/x',
		'ipc://localhost',
		'/relative/path',
		'#anchor',
		'//example.com',
		'example.com',
		'',
		null,
		undefined
	])('rejects %j', (href) => {
		expect(safeHref(href)).toBeNull();
	});

	it('normalises the address it returns', () => {
		expect(safeHref('https://example.com/a b"<>')).toBe('https://example.com/a%20b%22%3C%3E');
	});
});
