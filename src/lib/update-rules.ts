// The decisions behind self-updates, kept free of plugins and timers so they can be tested.

import { clockTime } from './core/fact';
import type { RunState } from './core/index';

export const CHECK_EVERY = 6 * 60 * 60 * 1000;

/** Where an update stands. A failure with a version is a download or install that can be tried again. */
export type UpdateState =
	| { kind: 'idle' }
	| { kind: 'checking' }
	| { kind: 'current'; checkedAt: number }
	| { kind: 'available'; version: string; note: string }
	| { kind: 'downloading'; version: string; fraction: number }
	| { kind: 'ready'; version: string }
	| { kind: 'installing'; version: string }
	| { kind: 'installed'; version: string }
	| { kind: 'failed'; message: string; version: string | null };

const BUSY: readonly RunState[] = ['thinking', 'tool', 'waiting'];

/** Bots whose turn a restart would cut short: thinking, running a tool, or waiting on the person. */
export function busyCount(bots: readonly { state: RunState }[]): number {
	return bots.filter((b) => BUSY.includes(b.state)).length;
}

export function mayRestart(bots: readonly { state: RunState }[]): boolean {
	return busyCount(bots) === 0;
}

/**
 * The bots whose turn a restart would lose. A backend that replays a run lets the app
 * pick the turn back up afterwards, so its bots are left out.
 */
export function unresumable<B extends { backend: string }>(
	bots: readonly B[],
	backends: readonly { id: string; capabilities: { replay: string } | null }[]
): B[] {
	const resumes = new Set(backends.filter((b) => b.capabilities?.replay === 'by_sequence').map((b) => b.id));
	return bots.filter((bot) => !resumes.has(bot.backend));
}

/** Whether an update has been downloaded or installed and waits for the bots to finish. */
export function waitsToRestart(state: UpdateState): boolean {
	return state.kind === 'ready' || state.kind === 'installed';
}

/**
 * What to do now with an update that waits. Busy bots hold back both steps, since one can start
 * work while the package installs, unless the person chose to update `anyway`.
 */
export function nextStep(
	state: UpdateState,
	bots: readonly { state: RunState }[],
	anyway: boolean
): 'install' | 'restart' | null {
	if (!waitsToRestart(state) || !(anyway || mayRestart(bots))) return null;
	return state.kind === 'installed' ? 'restart' : 'install';
}

/** Whether a background check is due. A clock that went backwards counts as due. */
export function checkDue(now: number, lastCheckedAt: number | null): boolean {
	return lastCheckedAt === null || now - lastCheckedAt >= CHECK_EVERY || now < lastCheckedAt;
}

/** Whether a check may start now. Nothing interrupts an update that is already under way. */
export function canCheck(state: UpdateState): boolean {
	return !['checking', 'downloading', 'ready', 'installing', 'installed'].includes(state.kind);
}

/** Whether there is something to download and install. */
export function installable(state: UpdateState): string | null {
	if (state.kind === 'available') return state.version;
	if (state.kind === 'failed') return state.version;
	return null;
}

/** A background failure keeps what the last good check found. A check by hand always reports. */
export function afterFailedCheck(before: UpdateState, message: string, byHand: boolean): UpdateState {
	if (!byHand && (before.kind === 'current' || before.kind === 'available')) return before;
	return { kind: 'failed', message, version: null };
}

/** A new version is announced once, even across restarts. */
export function shouldAnnounce(version: string, lastAnnounced: string | null): boolean {
	return version !== lastAnnounced;
}

/**
 * The first line of the release notes that says something, with any heading marks taken off.
 * A line that only names the version is passed over.
 */
export function firstLine(notes: string, version = ''): string {
	for (const line of notes.split('\n')) {
		const text = line.replace(/^#+\s*/, '').trim();
		if (text && !(version && text.includes(version))) return text;
	}
	return '';
}

export function percent(fraction: number): number {
	return Math.floor(Math.min(1, Math.max(0, fraction)) * 100);
}

export function botCount(n: number): string {
	return n === 1 ? '1 bot' : `${n} bots`;
}

/** What the person is told before an update cuts busy bots short. */
export function busyWarning(n: number): string {
	return n === 1
		? '1 bot is working. Updating restarts Mosspit and cuts its turn short.'
		: `${n} bots are working. Updating restarts Mosspit and cuts their turns short.`;
}

/** "at 14:02" for today, else "on 27 Nov at 14:02", on the clock the system uses. */
export function when(at: number, now: number): string {
	const date = new Date(at);
	const time = `at ${clockTime(at)}`;
	if (date.toDateString() === new Date(now).toDateString()) return time;
	const day = date.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
	return `on ${day} ${time}`;
}

function sentence(text: string): string {
	return /[.!?]$/.test(text) ? text : `${text}.`;
}

/** The About dialog's one sentence about updates. */
export function statusSentence(state: UpdateState, now: number, lastCheckedAt: number | null, busy: number): string {
	switch (state.kind) {
		case 'idle':
			return lastCheckedAt === null ? 'Not checked yet.' : `Last checked ${when(lastCheckedAt, now)}.`;
		case 'checking':
			return 'Checking for updates…';
		case 'current':
			return `Up to date, checked ${when(state.checkedAt, now)}.`;
		case 'available':
			return `Version ${state.version} is available.`;
		case 'downloading':
			return `Downloading ${percent(state.fraction)}%.`;
		case 'ready':
			return `Version ${state.version} is downloaded. Mosspit restarts when ${botCount(busy)} ${busy === 1 ? 'finishes' : 'finish'}.`;
		case 'installing':
			return `Installing version ${state.version}. Mosspit restarts by itself.`;
		case 'installed':
			return busy === 0
				? `Version ${state.version} is installed. Restart Mosspit to use it.`
				: `Version ${state.version} is installed. Mosspit restarts when ${botCount(busy)} ${busy === 1 ? 'finishes' : 'finish'}.`;
		case 'failed':
			return state.version === null
				? `The last check failed: ${sentence(state.message)}`
				: `Version ${state.version} could not be installed: ${sentence(state.message)}`;
	}
}

/**
 * The update line at the foot of the rail: what it says, and the button that starts the update
 * when there is one to start. Null when there is nothing to show.
 */
export function updateLine(state: UpdateState, busy: number): { text: string; action: string | null } | null {
	switch (state.kind) {
		case 'available':
			return { text: `Version ${state.version} is available`, action: 'Update' };
		case 'downloading':
			return { text: `Updating ${percent(state.fraction)}%`, action: null };
		case 'ready':
			return { text: `Update ready, waiting for ${botCount(busy)}`, action: null };
		case 'installing':
			return { text: 'Installing update', action: null };
		case 'installed':
			return { text: busy === 0 ? 'Update installed' : `Update installed, waiting for ${botCount(busy)}`, action: null };
		case 'failed':
			return state.version === null ? null : { text: `Version ${state.version} could not be installed`, action: 'Try again' };
		default:
			return null;
	}
}
