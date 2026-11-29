// Self-updates: when to check, what was found, and when the app may restart to install it.

import { app, toError } from './app.svelte';
import * as core from './core/api';
import type { AgentView, UpdateNote, UpdateSettings } from './core/index';
import { checkForUpdate, relaunch, updateError, type FoundUpdate } from './core/updates';
import { isRefusal } from './problems';
import {
	afterFailedCheck,
	busyCount,
	canCheck,
	checkDue,
	firstLine,
	mayRestart,
	shouldAnnounce,
	unresumable,
	type UpdateState
} from './update-rules';

const CHECKED_AT_KEY = 'mosspit.update-checked-at';
const ANNOUNCED_KEY = 'mosspit.update-announced';
/** How often the timer looks at whether a check is due. Short so a suspended laptop catches up. */
const TICK = 10 * 60 * 1000;

export const updates = $state({
	/** Empty until the core has answered. */
	version: '',
	/** False under Flatpak and on mobile, where a store updates the app. */
	selfUpdates: false,
	/** False under Flatpak, whose sandbox can't start Codex or any other agent. */
	codex: true,
	/** The command-line agents Mosspit knows by name. */
	agents: [] as AgentView[],
	settings: { check: true, install: false } as UpdateSettings,
	/** Why the settings could not be saved. */
	settingsError: '',
	state: { kind: 'idle' } as UpdateState,
	/** True while the person is asked whether to cut busy bots short. */
	confirming: false,
	/** Read out once for each new version. */
	announcement: '',
	lastCheckedAt: readNumber(CHECKED_AT_KEY)
});

/** The bots a restart would cut short. */
export const atRisk = () => unresumable(app.bots, app.backends);

let found: FoundUpdate | null = null;
let timer: ReturnType<typeof setInterval> | undefined;

/** Writes what happened to the log. The log is never worth failing an update over. */
function note(what: UpdateNote) {
	core.noteUpdate(what).catch(() => {});
}

function readNumber(key: string): number | null {
	try {
		const value = Number(localStorage.getItem(key));
		return Number.isFinite(value) && value > 0 ? value : null;
	} catch {
		return null;
	}
}

function readText(key: string): string | null {
	try {
		return localStorage.getItem(key);
	} catch {
		return null;
	}
}

function remember(key: string, value: string) {
	try {
		localStorage.setItem(key, value);
	} catch {
		// Without storage the app forgets across restarts, nothing more.
	}
}

/** Reads the version and settings, then starts checking if the app updates itself. */
export async function startUpdates() {
	try {
		const info = await core.appInfo();
		updates.version = info.version;
		updates.selfUpdates = info.self_updates;
		updates.codex = info.codex;
		updates.agents = info.agents;
	} catch {
		return;
	}
	if (!updates.selfUpdates) return;
	try {
		updates.settings = await core.updateSettings();
	} catch {
		// The defaults stand.
	}
	// A downloaded update installs as soon as the last busy bot finishes.
	$effect.root(() => {
		$effect(() => {
			if (updates.state.kind === 'ready' && mayRestart(atRisk())) void finish();
		});
	});
	schedule();
}

/** Checks now and whenever a check falls due, while checking is on. */
function schedule() {
	clearInterval(timer);
	timer = undefined;
	if (!updates.selfUpdates || !updates.settings.check) return;
	void check(false);
	timer = setInterval(() => {
		if (checkDue(Date.now(), updates.lastCheckedAt)) void check(false);
	}, TICK);
}

/** The check the person asked for, which always reports what happened. */
export function checkNow() {
	return check(true);
}

async function check(byHand: boolean) {
	const before = updates.state;
	if (!canCheck(before)) return;
	updates.state = { kind: 'checking' };
	try {
		const next = await checkForUpdate();
		const now = Date.now();
		updates.lastCheckedAt = now;
		remember(CHECKED_AT_KEY, String(now));
		if (found) void found.close().catch(() => {});
		found = next;
		if (!next) {
			note({ type: 'current' });
			updates.state = { kind: 'current', checkedAt: now };
			return;
		}
		note({ type: 'available', version: next.version });
		updates.state = { kind: 'available', version: next.version, note: firstLine(next.notes, next.version) };
		if (shouldAnnounce(next.version, readText(ANNOUNCED_KEY))) {
			remember(ANNOUNCED_KEY, next.version);
			updates.announcement = `Mosspit ${next.version} is available.`;
		}
		if (updates.settings.install) void download(false);
	} catch (error) {
		note({ type: 'check_failed' });
		updates.state = afterFailedCheck(before, updateError(error), byHand);
	}
}

/** Starts an update from a click. Returns false when busy bots must be confirmed first. */
export function requestUpdate(): boolean {
	if (busyCount(atRisk()) > 0) {
		updates.confirming = true;
		return false;
	}
	// A bot that starts working during the download still holds the restart back.
	updateWhenIdle();
	return true;
}

/** Updates and restarts now, whatever the bots are doing. */
export function updateAnyway() {
	updates.confirming = false;
	if (updates.state.kind === 'ready') void finish();
	else void download(true);
}

/** Downloads now and restarts once no bot is busy. */
export function updateWhenIdle() {
	updates.confirming = false;
	if (updates.state.kind === 'ready') {
		if (mayRestart(atRisk())) void finish();
	} else {
		void download(false);
	}
}

export function cancelUpdate() {
	updates.confirming = false;
}

async function download(restartNow: boolean) {
	const update = found;
	const kind = updates.state.kind;
	if (!update || kind === 'downloading' || kind === 'ready' || kind === 'installing') return;
	updates.state = { kind: 'downloading', version: update.version, fraction: 0 };
	try {
		await update.download((fraction) => {
			if (updates.state.kind === 'downloading') updates.state = { ...updates.state, fraction };
		});
	} catch (error) {
		const message = updateError(error);
		const version = update.version;
		note(isRefusal(message) ? { type: 'refused', version } : { type: 'download_failed', version });
		updates.state = { kind: 'failed', message, version };
		return;
	}
	note({ type: 'downloaded', version: update.version });
	updates.state = { kind: 'ready', version: update.version };
	if (restartNow) await finish();
}

/** Installs the downloaded update and restarts into it. */
async function finish() {
	const update = found;
	if (!update || updates.state.kind !== 'ready') return;
	updates.state = { kind: 'installing', version: update.version };
	note({ type: 'installing', version: update.version });
	try {
		await update.install();
		await relaunch();
	} catch (error) {
		const message = updateError(error);
		const version = update.version;
		note(isRefusal(message) ? { type: 'refused', version } : { type: 'install_failed', version });
		updates.state = { kind: 'failed', message, version };
	}
}

export async function setUpdateSettings(patch: Partial<UpdateSettings>) {
	const before = updates.settings;
	const next = { ...before, ...patch };
	updates.settings = next;
	updates.settingsError = '';
	try {
		await core.setUpdateSettings(next);
	} catch (error) {
		updates.settings = before;
		updates.settingsError = `The setting could not be saved: ${toError(error).message}`;
		return;
	}
	if (patch.check !== undefined && patch.check !== before.check) schedule();
	if (patch.install && updates.state.kind === 'available') void download(false);
}
