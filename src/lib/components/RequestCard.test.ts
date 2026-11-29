import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { RequestView } from '$lib/core/index';
import { commandLines, scrollNote } from '$lib/request-keys';
import RequestCard from './RequestCard.svelte';

const approval = (command: string): RequestView => ({
	id: 'r1',
	kind: 'approval',
	summary: 'wants to run a command.',
	command,
	choices: ['once', 'deny'],
	at_ms: 0
});

function html(command: string): string {
	const props = { botName: 'Fern', request: approval(command), onanswer: () => {} };
	return render(RequestCard, { props }).body.replace(/<!--[\s\S]*?-->/g, '');
}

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
