// Finds, downloads and installs new releases through the updater plugin.
// In a plain browser the demo core stands in for it.

import { relaunch as restart } from '@tauri-apps/plugin-process';
import { check } from '@tauri-apps/plugin-updater';
import { inTauri } from './api';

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
	const update = await check();
	if (!update) return null;
	return {
		version: update.version,
		notes: update.body ?? '',
		async download(onProgress) {
			let total = 0;
			let got = 0;
			await update.download((event) => {
				if (event.event === 'Started') {
					total = event.data.contentLength ?? 0;
				} else if (event.event === 'Progress') {
					got += event.data.chunkLength;
					if (total > 0) onProgress(Math.min(1, got / total));
				} else {
					onProgress(1);
				}
			});
		},
		install: () => update.install(),
		close: () => update.close()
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
