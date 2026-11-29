// Help with problems: the window's own errors go to the log, and Settings can copy the details
// a problem report needs or open the page for one.

import { openUrl } from '@tauri-apps/plugin-opener';
import * as core from './core/api';
import { inTauri } from './core/api';

export const REPORT_URL = 'https://github.com/Gingerbreadfork/mosspit/issues/new';

/** What a rejected promise carries, in words. The core cleans it before writing it. */
export function rejectionMessage(reason: unknown): string {
	if (reason instanceof Error) return `Unhandled rejection: ${reason.name}: ${reason.message}`;
	if (typeof reason === 'string') return `Unhandled rejection: ${reason}`;
	return 'Unhandled rejection';
}

/** Whether an updater error says the package's signature didn't match. */
export function isRefusal(message: string): boolean {
	return /signature/i.test(message);
}

/** Sends errors nothing else caught to the log until the returned function is called. */
export function watchWindowErrors(): () => void {
	const report = (message: string, source: string, line: number, column: number) => {
		// A report that fails has nowhere left to go.
		core.reportWindowError(message, source, line, column).catch(() => {});
	};
	const onError = (event: ErrorEvent) => {
		const name = event.error instanceof Error ? `${event.error.name}: ` : '';
		const message = event.message.startsWith(name) ? event.message : `${name}${event.message}`;
		report(message, event.filename ?? '', event.lineno ?? 0, event.colno ?? 0);
	};
	const onRejection = (event: PromiseRejectionEvent) => report(rejectionMessage(event.reason), '', 0, 0);
	window.addEventListener('error', onError);
	window.addEventListener('unhandledrejection', onRejection);
	return () => {
		window.removeEventListener('error', onError);
		window.removeEventListener('unhandledrejection', onRejection);
	};
}

/** Opens the page for a new issue in the browser. */
export async function openReportPage(): Promise<void> {
	if (inTauri) await openUrl(REPORT_URL);
	else window.open(REPORT_URL, '_blank', 'noopener');
}
