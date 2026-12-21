// Finds, downloads and installs new releases through the app's update commands.
// In a plain browser the demo core stands in for them.

import { Channel, invoke } from '@tauri-apps/api/core';
import { relaunch as restart } from '@tauri-apps/plugin-process';
import { inTauri } from './api';
import type { NewRelease } from './bindings/NewRelease';

export interface FoundUpdate {
	version: string;
	/** The release notes, which may be empty. */
	notes: string;
	/** Downloads the package, reporting progress from 0 to 1 when its size is known. */
	download(onProgress: (fraction: number) => void): Promise<void>;
	/** Installs the downloaded package. The new version runs after a restart. */
	install(): Promise<void>;
	/** Lets go of the package the core holds. */
	close(): Promise<void>;
}

/** The newer release, if there is one. */
export async function checkForUpdate(): Promise<FoundUpdate | null> {
	if (!inTauri) return (await import('./demo')).demoCheck();
	const release = await invoke<NewRelease | null>('update_check');
	if (!release) return null;
	return {
		version: release.version,
		notes: release.notes,
		async download(onProgress) {
			const progress = new Channel<number>();
			progress.onmessage = onProgress;
			await invoke('update_download', { progress });
		},
		install: () => invoke('update_install'),
		close: () => invoke('update_close')
	};
}

/** Restarts the app. The demo stays where it is. */
export async function relaunch(): Promise<void> {
	if (inTauri) await restart();
}

/** The plugin rejects with plain strings. */
export function updateError(error: unknown): string {
	if (typeof error === 'string') return error;
	if (error instanceof Error) return error.message;
	return String(error);
}
