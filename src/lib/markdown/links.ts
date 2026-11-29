import { openUrl } from '@tauri-apps/plugin-opener';

const ALLOWED = new Set(['http:', 'https:', 'mailto:']);

/**
 * The normalised address of a link that may be followed, or null.
 * Only absolute http, https and mailto addresses pass; relative ones have no page to resolve against.
 */
export function safeHref(href: string | null | undefined): string | null {
	if (!href) return null;
	let url: URL;
	try {
		url = new URL(href.trim());
	} catch {
		return null;
	}
	if (!ALLOWED.has(url.protocol)) return null;
	if (url.protocol !== 'mailto:' && !url.hostname) return null;
	return url.href;
}

/** Inside Tauri, sends a link click to the system browser instead of the webview. */
export function openLink(event: MouseEvent, href: string): void {
	if (!('__TAURI_INTERNALS__' in window)) return;
	event.preventDefault();
	openUrl(href).catch((error: unknown) => console.warn('Could not open link', error));
}
