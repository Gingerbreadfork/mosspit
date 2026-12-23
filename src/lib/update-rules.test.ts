import { describe, expect, it } from 'vitest';
import type { RunState } from './core/index';
import {
	CHECK_EVERY,
	afterFailedCheck,
	busyCount,
	busyWarning,
	canCheck,
	checkDue,
	firstLine,
	installable,
	mayRestart,
	nextStep,
	percent,
	shouldAnnounce,
	statusSentence,
	unresumable,
	updateLine,
	waitsToRestart,
	when,
	type UpdateState
} from './update-rules';

const bots = (...states: RunState[]) => states.map((state) => ({ state }));
const at = (h: number, m: number, day = 28) => new Date(2026, 10, day, h, m).getTime();
const NOW = at(15, 30);

describe('busyCount and mayRestart', () => {
	it('counts bots that are thinking, running a tool or waiting on the person', () => {
		expect(busyCount(bots('thinking', 'tool', 'waiting', 'idle', 'done', 'error', 'stop_unconfirmed'))).toBe(3);
		expect(busyCount([])).toBe(0);
	});

	it('allows a restart only when no bot is busy', () => {
		expect(mayRestart(bots('idle', 'done', 'error', 'stop_unconfirmed'))).toBe(true);
		expect(mayRestart(bots('idle', 'waiting'))).toBe(false);
		expect(mayRestart(bots('tool'))).toBe(false);
		expect(mayRestart([])).toBe(true);
	});
});

describe('unresumable', () => {
	const backends = [
		{ id: 'hermes', capabilities: { replay: 'by_sequence' } },
		{ id: 'chat', capabilities: { replay: 'none' } },
		{ id: 'unchecked', capabilities: null }
	];
	const on = (backend: string, state: RunState) => ({ backend, state });

	it('leaves out bots whose backend can pick a turn back up', () => {
		const all = [on('hermes', 'waiting'), on('chat', 'thinking'), on('unchecked', 'tool'), on('gone', 'tool')];
		expect(unresumable(all, backends).map((b) => b.backend)).toEqual(['chat', 'unchecked', 'gone']);
	});

	it('lets a restart go ahead when only resumable bots are busy', () => {
		expect(mayRestart(unresumable([on('hermes', 'waiting'), on('chat', 'done')], backends))).toBe(true);
		expect(mayRestart(unresumable([on('hermes', 'waiting'), on('chat', 'thinking')], backends))).toBe(false);
	});
});

describe('nextStep', () => {
	const ready: UpdateState = { kind: 'ready', version: '0.2.0' };
	const installed: UpdateState = { kind: 'installed', version: '0.2.0' };

	it('installs what is downloaded, then restarts, once no bot is busy', () => {
		expect(nextStep(ready, bots('idle', 'done'), false)).toBe('install');
		expect(nextStep(installed, bots('idle', 'done'), false)).toBe('restart');
	});

	it('waits for a busy bot before the restart as well as before the install', () => {
		expect(nextStep(ready, bots('idle', 'thinking'), false)).toBe(null);
		expect(nextStep(installed, bots('idle', 'thinking'), false)).toBe(null);
	});

	it('goes on past busy bots when the person chose to', () => {
		expect(nextStep(ready, bots('thinking'), true)).toBe('install');
		expect(nextStep(installed, bots('waiting'), true)).toBe('restart');
	});

	it('does nothing while no update waits', () => {
		const others: UpdateState[] = [
			{ kind: 'idle' },
			{ kind: 'checking' },
			{ kind: 'available', version: '0.2.0', note: '' },
			{ kind: 'downloading', version: '0.2.0', fraction: 1 },
			{ kind: 'installing', version: '0.2.0' },
			{ kind: 'failed', message: 'x', version: '0.2.0' }
		];
		for (const state of others) {
			expect(waitsToRestart(state)).toBe(false);
			expect(nextStep(state, [], true)).toBe(null);
		}
		expect([ready, installed].every(waitsToRestart)).toBe(true);
	});
});

describe('checkDue', () => {
	it('is due when never checked, or six hours after the last check', () => {
		expect(checkDue(NOW, null)).toBe(true);
		expect(checkDue(NOW, NOW - CHECK_EVERY + 1)).toBe(false);
		expect(checkDue(NOW, NOW - CHECK_EVERY)).toBe(true);
	});

	it('is due when the clock went backwards', () => {
		expect(checkDue(NOW, NOW + 60_000)).toBe(true);
	});
});

describe('canCheck', () => {
	it('never interrupts an update under way', () => {
		const states: [UpdateState, boolean][] = [
			[{ kind: 'idle' }, true],
			[{ kind: 'checking' }, false],
			[{ kind: 'current', checkedAt: NOW }, true],
			[{ kind: 'available', version: '0.2.0', note: '' }, true],
			[{ kind: 'downloading', version: '0.2.0', fraction: 0.5 }, false],
			[{ kind: 'ready', version: '0.2.0' }, false],
			[{ kind: 'installing', version: '0.2.0' }, false],
			[{ kind: 'installed', version: '0.2.0' }, false],
			[{ kind: 'failed', message: 'x', version: null }, true]
		];
		for (const [state, expected] of states) expect(canCheck(state)).toBe(expected);
	});
});

describe('installable', () => {
	it('offers an available version and one whose install failed', () => {
		expect(installable({ kind: 'available', version: '0.2.0', note: '' })).toBe('0.2.0');
		expect(installable({ kind: 'failed', message: 'x', version: '0.2.0' })).toBe('0.2.0');
		expect(installable({ kind: 'failed', message: 'x', version: null })).toBe(null);
		expect(installable({ kind: 'ready', version: '0.2.0' })).toBe(null);
		expect(installable({ kind: 'installed', version: '0.2.0' })).toBe(null);
	});
});

describe('afterFailedCheck', () => {
	const current: UpdateState = { kind: 'current', checkedAt: NOW };
	const available: UpdateState = { kind: 'available', version: '0.2.0', note: '' };

	it('keeps what the last good check found when the check ran by itself', () => {
		expect(afterFailedCheck(current, 'offline', false)).toBe(current);
		expect(afterFailedCheck(available, 'offline', false)).toBe(available);
	});

	it('reports a failure when nothing better is known', () => {
		expect(afterFailedCheck({ kind: 'idle' }, 'offline', false)).toEqual({ kind: 'failed', message: 'offline', version: null });
	});

	it('always reports a check made by hand', () => {
		expect(afterFailedCheck(current, 'offline', true)).toEqual({ kind: 'failed', message: 'offline', version: null });
	});
});

describe('shouldAnnounce', () => {
	it('announces each version once', () => {
		expect(shouldAnnounce('0.2.0', null)).toBe(true);
		expect(shouldAnnounce('0.2.0', '0.2.0')).toBe(false);
		expect(shouldAnnounce('0.3.0', '0.2.0')).toBe(true);
	});
});

describe('firstLine', () => {
	it('takes the first line with text, without heading marks', () => {
		expect(firstLine('\n## Bots can share a key\n\nMore below.')).toBe('Bots can share a key');
		expect(firstLine('Fixes the reconnect test.\nSecond line.')).toBe('Fixes the reconnect test.');
		expect(firstLine('  \n')).toBe('');
	});

	it('passes over a line that only names the version', () => {
		expect(firstLine('## Mosspit 0.1.1\n\nPicks up runs after a restart.', '0.1.1')).toBe('Picks up runs after a restart.');
		expect(firstLine('## Mosspit 0.1.1\n', '0.1.1')).toBe('');
	});
});

describe('percent', () => {
	it('rounds down and stays between 0 and 100', () => {
		expect(percent(0.42)).toBe(42);
		expect(percent(0.999)).toBe(99);
		expect(percent(1)).toBe(100);
		expect(percent(1.2)).toBe(100);
		expect(percent(-1)).toBe(0);
	});
});

describe('busyWarning', () => {
	it('names how many bots a restart cuts short', () => {
		expect(busyWarning(2)).toBe('2 bots are working. Updating restarts Mosspit and cuts their turns short.');
		expect(busyWarning(1)).toBe('1 bot is working. Updating restarts Mosspit and cuts its turn short.');
	});
});

describe('when', () => {
	it('gives the time for today and the date before that', () => {
		expect(when(at(14, 2), NOW)).toBe('at 14:02');
		expect(when(at(9, 5, 27), NOW)).toBe('on 27 Nov at 09:05');
	});
});

describe('statusSentence', () => {
	const say = (state: UpdateState, last: number | null = null, busy = 0) => statusSentence(state, NOW, last, busy);

	it('reads each state as one plain sentence', () => {
		expect(say({ kind: 'idle' })).toBe('Not checked yet.');
		expect(say({ kind: 'idle' }, at(8, 0))).toBe('Last checked at 08:00.');
		expect(say({ kind: 'checking' })).toBe('Checking for updates…');
		expect(say({ kind: 'current', checkedAt: at(14, 2) })).toBe('Up to date, checked at 14:02.');
		expect(say({ kind: 'available', version: '0.2.0', note: 'x' })).toBe('Version 0.2.0 is available.');
		expect(say({ kind: 'downloading', version: '0.2.0', fraction: 0.42 })).toBe('Downloading 42%.');
		expect(say({ kind: 'ready', version: '0.2.0' }, null, 2)).toBe('Version 0.2.0 is downloaded. Mosspit restarts when 2 bots finish.');
		expect(say({ kind: 'ready', version: '0.2.0' }, null, 1)).toBe('Version 0.2.0 is downloaded. Mosspit restarts when 1 bot finishes.');
		expect(say({ kind: 'installing', version: '0.2.0' })).toBe('Installing version 0.2.0. Mosspit restarts by itself.');
		expect(say({ kind: 'installed', version: '0.2.0' }, null, 2)).toBe('Version 0.2.0 is installed. Mosspit restarts when 2 bots finish.');
		expect(say({ kind: 'installed', version: '0.2.0' }, null, 1)).toBe('Version 0.2.0 is installed. Mosspit restarts when 1 bot finishes.');
		expect(say({ kind: 'installed', version: '0.2.0' })).toBe('Version 0.2.0 is installed. Restart Mosspit to use it.');
	});

	it('quotes the error and ends it with one full stop', () => {
		expect(say({ kind: 'failed', message: 'the connection timed out', version: null })).toBe('The last check failed: the connection timed out.');
		expect(say({ kind: 'failed', message: 'Offline.', version: null })).toBe('The last check failed: Offline.');
		expect(say({ kind: 'failed', message: 'bad signature', version: '0.2.0' })).toBe('Version 0.2.0 could not be installed: bad signature.');
	});
});

describe('updateLine', () => {
	it('shows the update line only when there is something to say', () => {
		expect(updateLine({ kind: 'idle' }, 0)).toBe(null);
		expect(updateLine({ kind: 'checking' }, 0)).toBe(null);
		expect(updateLine({ kind: 'current', checkedAt: NOW }, 0)).toBe(null);
		expect(updateLine({ kind: 'failed', message: 'x', version: null }, 0)).toBe(null);
	});

	it('offers a button only when there is an update to start', () => {
		expect(updateLine({ kind: 'available', version: '0.2.0', note: '' }, 0)).toEqual({ text: 'Version 0.2.0 is available', action: 'Update' });
		expect(updateLine({ kind: 'failed', message: 'x', version: '0.2.0' }, 0)).toEqual({
			text: 'Version 0.2.0 could not be installed',
			action: 'Try again'
		});
		expect(updateLine({ kind: 'downloading', version: '0.2.0', fraction: 0.42 }, 0)).toEqual({ text: 'Updating 42%', action: null });
		expect(updateLine({ kind: 'ready', version: '0.2.0' }, 2)).toEqual({ text: 'Update ready, waiting for 2 bots', action: null });
		expect(updateLine({ kind: 'ready', version: '0.2.0' }, 1)).toEqual({ text: 'Update ready, waiting for 1 bot', action: null });
		expect(updateLine({ kind: 'installing', version: '0.2.0' }, 0)).toEqual({ text: 'Installing update', action: null });
		expect(updateLine({ kind: 'installed', version: '0.2.0' }, 1)).toEqual({ text: 'Update installed, waiting for 1 bot', action: null });
		expect(updateLine({ kind: 'installed', version: '0.2.0' }, 0)).toEqual({ text: 'Update installed', action: null });
	});
});
