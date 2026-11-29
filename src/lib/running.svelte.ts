// Keeping Mosspit running without its window, starting it at login, and quitting.

import { toError } from './app.svelte';
import * as core from './core/api';

export const running = $state({
	/** False until the core has answered, and while it can't be read. */
	loaded: false,
	keepRunning: false,
	startAtLogin: false,
	/** False where the system decides when Mosspit runs. */
	switches: true,
	canQuit: true,
	/** True while the login entry is being changed. */
	changing: false,
	/** Why the settings could not be read or saved. */
	settingsError: '',
	/** The question to answer before quitting, while it is asked. */
	question: null as string | null,
	/** Why the app could not quit. */
	quitError: ''
});

export async function loadRunningSettings() {
	try {
		const view = await core.runningSettings();
		running.keepRunning = view.keep_running;
		running.startAtLogin = view.start_at_login;
		running.switches = view.switches;
		running.canQuit = view.can_quit;
		running.settingsError = '';
		running.loaded = true;
	} catch (error) {
		running.settingsError = `The running settings could not be read: ${toError(error).message}`;
	}
}

export async function setKeepRunning(on: boolean) {
	const before = running.keepRunning;
	running.keepRunning = on;
	running.settingsError = '';
	try {
		await core.setKeepRunning(on);
	} catch (error) {
		running.keepRunning = before;
		running.settingsError = `The setting could not be saved: ${toError(error).message}`;
	}
}

/** Changes the login entry, then shows what the system really has. */
export async function setStartAtLogin(on: boolean) {
	if (running.changing) return;
	const before = running.startAtLogin;
	running.startAtLogin = on;
	running.changing = true;
	running.settingsError = '';
	try {
		running.startAtLogin = await core.setStartAtLogin(on);
	} catch (error) {
		running.startAtLogin = before;
		await loadRunningSettings();
		running.settingsError = `The setting could not be saved: ${toError(error).message}`;
	} finally {
		running.changing = false;
	}
}

/** Quits, or asks first when a bot is working. Asking again while the question is open does nothing. */
export async function requestQuit() {
	if (running.question !== null) return;
	await quit(false);
}

export async function quitAnyway() {
	running.question = null;
	await quit(true);
}

/** Closes the question or the error without quitting. */
export function cancelQuit() {
	running.question = null;
	running.quitError = '';
}

async function quit(anyway: boolean) {
	running.quitError = '';
	try {
		running.question = await core.quit(anyway);
	} catch (error) {
		running.quitError = `Mosspit could not quit: ${toError(error).message}`;
	}
}
