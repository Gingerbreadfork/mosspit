import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import Markdown from './Markdown.svelte';

/** Server-rendered markup without Svelte's hydration comments. */
function html(text: string, streaming = false): string {
	return render(Markdown, { props: { text, streaming } }).body.replace(/<!--[\s\S]*?-->/g, '');
}

/** The real opening tags in the output. Text never contains a bare `<`, since it is escaped. */
function openTags(markup: string): { name: string; attrs: string }[] {
	return [...markup.matchAll(/<([a-z][a-z0-9]*)([^>]*)>/gi)].map((m) => ({ name: m[1].toLowerCase(), attrs: m[2] }));
}

function tags(markup: string): string[] {
	return openTags(markup).map((t) => t.name);
}

const ALLOWED_TAGS = new Set([
	'div', 'p', 'span', 'strong', 'em', 'del', 'code', 'pre', 'br', 'a', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6',
	'ul', 'ol', 'li', 'blockquote', 'hr', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'input', 'button'
]);

describe('raw HTML', () => {
	it.each([
		'<script>alert(1)</script>',
		'<img src=x onerror=alert(1)>',
		'<iframe src="https://example.com"></iframe>',
		'<form action="https://example.com"><input name=a></form>',
		'<div style="position:fixed;inset:0">cover</div>',
		'<svg><animate onbegin=alert(1)></svg>',
		'Inline <b onmouseover="alert(1)">bold</b> text',
		'<a href="javascript:alert(1)">x</a>',
		'<style>body{display:none}</style>',
		'<!-- comment --><details open ontoggle=alert(1)>',
		'<math><mtext><table><mglyph><style><img src=x onerror=alert(1)>'
	])('shows %j as text', (input) => {
		const out = html(input);
		for (const { name, attrs } of openTags(out)) {
			expect(ALLOWED_TAGS.has(name), name).toBe(true);
			expect(attrs).not.toMatch(/\s(on[a-z]+|style|src|action|href)=/i);
		}
		expect(out).toContain('&lt;');
	});

	it('keeps raw HTML inside code as text', () => {
		const out = html('`<script>` and\n\n```html\n<script>alert(1)</script>\n```');
		expect(out).not.toContain('<script');
		expect(out).toContain('&lt;script>');
	});

	it('does not turn entities into markup', () => {
		const out = html('&lt;script&gt;alert(1)&lt;/script&gt;');
		expect(out).not.toContain('<script');
		expect(out).toContain('&lt;script>alert(1)&lt;/script>');
	});
});

describe('links', () => {
	it('makes a safe link open outside the app and show its address', () => {
		const out = html('[docs](https://example.com/docs)');
		expect(out).toContain('href="https://example.com/docs"');
		expect(out).toContain('title="https://example.com/docs"');
		expect(out).toContain('target="_blank"');
		expect(out).toContain('rel="noopener noreferrer"');
	});

	it.each([
		'[x](javascript:alert(1))',
		'[x](JAVASCRIPT:alert(1))',
		'[x](java&#x09;script:alert(1))',
		'[x](&#106;avascript:alert(1))',
		'[x](data:text/html;base64,PHNjcmlwdD4=)',
		'[x](file:///etc/passwd)',
		'[x](vbscript:x)',
		'[x](/local)',
		'<javascript:alert(1)>',
		'[x][ref]\n\n[ref]: javascript:alert(1)'
	])('renders %j as plain text', (input) => {
		const out = html(input);
		expect(out).not.toContain('<a');
		expect(out).not.toContain('href');
	});

	it('quotes an address that tries to break out of the attribute', () => {
		const out = html('[x](https://example.com/"onmouseover="alert(1))');
		for (const { attrs } of openTags(out)) expect(attrs).not.toMatch(/\son[a-z]+=/i);
	});

	it('links bare addresses', () => {
		expect(html('see www.example.com and https://example.org.')).toContain('href="https://example.org/"');
		expect(html('mail me@example.com')).toContain('href="mailto:me@example.com"');
	});
});

describe('images', () => {
	it('shows an image as a link to it, never loading it', () => {
		const out = html('![a chart](https://example.com/leak?d=secret)');
		expect(out).not.toContain('<img');
		expect(out).toContain('href="https://example.com/leak?d=secret"');
		expect(out).toContain('>a chart</a>');
	});

	it('shows an image with an unsafe address as text', () => {
		const out = html('![x](javascript:alert(1))');
		expect(out).not.toContain('<img');
		expect(out).not.toContain('<a');
	});
});

describe('features', () => {
	it('renders the usual blocks', () => {
		const out = html(
			'# H\n\n**b** *i* ~~s~~ `c`\n\n- [x] done\n- [ ] todo\n  1. inner\n\n> q\n\n---\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |'
		);
		for (const tag of ['h1', 'strong', 'em', 'del', 'code', 'ul', 'ol', 'li', 'blockquote', 'hr', 'table', 'th', 'td']) {
			expect(tags(out), tag).toContain(tag);
		}
		expect(out).toMatch(/<input[^>]*type="checkbox"[^>]*checked[^>]*disabled/);
	});

	it('renders an open fence as a code block, not backticks', () => {
		const out = html('Look:\n\n```py\nprint(1)\n``', true);
		expect(out).toContain('<pre');
		expect(out).toContain('print(1)');
		expect(out).not.toContain('``');
	});

	it('ignores leading blank lines', () => {
		expect(html('\n\n  \nHello')).toMatch(/<p[^>]*>Hello<\/p>/);
	});
});
