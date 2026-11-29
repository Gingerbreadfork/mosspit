// Desktop notifications: the switches in Settings, the faces they carry, and opening a bot
// from one.

import { listen } from '@tauri-apps/api/event';
import { allRows, app, toError } from './app.svelte';
import * as core from './core/api';
import type { BotId, NoticeKind, NotificationOpened, NotificationSettings } from './core/index';
import { facesFor, facesKey } from './critter/face';

/** The event the shell sends when the person clicks a notification. */
const OPENED_EVENT = 'notification-opened';
/** How long the test button says "Sent". */
const SENT_FOR = 2500;

export const notifications = $state({
	/** False until the core has answered, and while it can't be read. */
	loaded: false,
	supported: false,
	settings: { needs_you: true, finished: true, stuck: true } as NotificationSettings,
	/** Why the settings could not be read or saved. */
	settingsError: '',
	test: 'idle' as 'idle' | 'sending' | 'sent',
	/** Why the desktop refused the test notification. */
	testError: ''
});

let sentTimer: ReturnType<typeof setTimeout> | undefined;

export async function loadNotificationSettings() {
	try {
		const view = await core.notificationSettings();
		notifications.supported = view.supported;
		notifications.settings = view.settings;
		notifications.settingsError = '';
		notifications.loaded = true;
	} catch (error) {
		notifications.settingsError = `The notification settings could not be read: ${toError(error).message}`;
	}
}

export async function setNotificationSettings(patch: Partial<NotificationSettings>) {
	const before = notifications.settings;
	const next = { ...before, ...patch };
	notifications.settings = next;
	notifications.settingsError = '';
	try {
		await core.setNotificationSettings(next);
	} catch (error) {
		notifications.settings = before;
		notifications.settingsError = `The setting could not be saved: ${toError(error).message}`;
	}
}

export async function sendTestNotification() {
	if (notifications.test === 'sending') return;
	clearTimeout(sentTimer);
	notifications.test = 'sending';
	notifications.testError = '';
	try {
		await core.testNotification();
		notifications.test = 'sent';
		sentTimer = setTimeout(() => (notifications.test = 'idle'), SENT_FOR);
	} catch (error) {
		notifications.test = 'idle';
		notifications.testError = `Your desktop didn't accept the notification: ${toError(error).message}`;
	}
}

/**
 * Keeps the shell told about the bots' faces and the bot on screen, and calls `onOpened` when
 * the person opens a bot from a notification. Returns a function that stops all of it.
 */
export function startNotifications(onOpened: (bot: BotId, kind: NoticeKind) => void): () => void {
	let sentKey: string | null = null;
	const stopEffects = $effect.root(() => {
		$effect(() => {
			if (!app.ready) return;
			const rows = allRows();
			const key = facesKey(rows);
			if (key === sentKey) return;
			sentKey = key;
			core.setFaces(facesFor(rows)).catch(() => {
				// Without the files a notification simply has no face.
			});
		});
		$effect(() => {
			core.setBotOnScreen(app.selectedId).catch(() => {});
		});
	});
	// Said again when the window comes back, so a notice about what is on screen always closes.
	const tellOnScreen = () => core.setBotOnScreen(app.selectedId).catch(() => {});
	window.addEventListener('focus', tellOnScreen);

	let stopListening: (() => void) | undefined;
	let stopped = false;
	if (core.inTauri) {
		listen<NotificationOpened>(OPENED_EVENT, (event) => onOpened(event.payload.bot, event.payload.kind))
			.then((unlisten) => {
				if (stopped) unlisten();
				else stopListening = unlisten;
			})
			.catch(() => {});
	}
	return () => {
		stopped = true;
		stopEffects();
		window.removeEventListener('focus', tellOnScreen);
		stopListening?.();
	};
}
