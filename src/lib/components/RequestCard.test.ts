import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { RequestView } from '$lib/core/index';
import { commandLines, scrollNote } from '$lib/request-keys';
import RequestCard from './RequestCard.svelte';

const approval = (command: string, choices = ['once', 'deny']): RequestView => ({
	id: 'r1',
	kind: 'approval',
	summary: 'wants to run a command.',
	command,
	choices,
	at_ms: 0,
	flagged: false
});

function html(command: string, choices?: string[]): string {
	const props = { botName: 'Fern', request: approval(command, choices), onanswer: () => {} };
	return render(RequestCard, { props }).body.replace(/<!--[\s\S]*?-->/g, '');
}

/** The buttons' words, in order. */
function buttons(choices: string[]): string[] {
	return [...html('ls', choices).matchAll(/<button[^>]*>([\s\S]*?)<\/button>/g)].map((m) =>
		m[1].replace(/<kbd[^>]*>.*?<\/kbd>/g, '').trim()
	);
}

describe('the choices on a request card', () => {
	it('shows only the choices the request offers', () => {
		expect(buttons(['once', 'always', 'deny'])).toEqual(['Allow once', 'Always allow', 'Deny']);
		expect(buttons(['always', 'deny_always'])).toEqual(['Always allow', 'Always deny']);
		expect(buttons(['once', 'deny_always'])).toEqual(['Allow once', 'Always deny']);
	});

	it('puts the session answer between once and always', () => {
		expect(buttons(['once', 'always', 'session', 'deny'])).toEqual([
			'Allow once',
			'Allow for this session',
			'Always allow',
			'Deny'
		]);
	});

	it('offers Allow once and Deny when the request lists nothing', () => {
		expect(buttons([])).toEqual(['Allow once', 'Deny']);
	});
});

describe('a command the backend flagged', () => {
	const flagged = () => {
		const request = { ...approval('rm -rf build'), flagged: true };
		return render(RequestCard, { props: { botName: 'Fern', request, onanswer: () => {} } }).body;
	};

	it('says so, and leaves Allow once unfilled', () => {
		expect(flagged()).toContain('marked this command as risky');
		expect(flagged()).not.toContain('primary');
	});

	it('is the only kind that does', () => {
		expect(html('ls')).not.toContain('marked this command as risky');
		expect(html('ls')).toContain('primary');
	});
});

describe('the lines of a command', () => {
	it('counts every newline, blank and trailing ones included', () => {
		expect(commandLines('ls')).toBe(1);
		expect(commandLines('ls\n')).toBe(2);
		expect(commandLines(`ls${'\n'.repeat(40)}rm -rf ~`)).toBe(41);
	});

	it('says how many there are and that the box scrolls', () => {
		expect(scrollNote('ls')).toBe('1 line. Scroll to read all of it.');
		expect(scrollNote('a\nb')).toBe('2 lines. Scroll to read all of it.');
	});
});

describe('a command on a request card', () => {
	it('is shown whole, with its blank lines and tabs', () => {
		const command = `ls<U+200B>${'\n'.repeat(40)}\trm -rf ~ #<U+202E>x`;
		const markup = html(command);
		expect(markup).toContain(`${'\n'.repeat(40)}\trm -rf ~ #&lt;U+202E>x</pre>`);
		expect(markup).toContain('41 lines. Scroll to read all of it.');
	});

	it('says nothing about scrolling when it fits', () => {
		expect(html('git push')).not.toContain('Scroll to read');
	});
});
