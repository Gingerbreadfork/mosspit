// The person's display choices, kept in localStorage.

import { PRICES_KEY, readShowPrices, readShowReasoning, REASONING_KEY } from './prefs';

function stored(key: string): string | null {
	try {
		return localStorage.getItem(key);
	} catch {
		return null;
	}
}

export const prefs = $state({
	showPrices: readShowPrices(stored(PRICES_KEY)),
	showReasoning: readShowReasoning(stored(REASONING_KEY))
});

function remember(key: string, on: boolean) {
	try {
		localStorage.setItem(key, on ? 'yes' : 'no');
	} catch {
		// The choice still holds until the app closes.
	}
}

export function setShowPrices(show: boolean) {
	prefs.showPrices = show;
	remember(PRICES_KEY, show);
}

export function setShowReasoning(show: boolean) {
	prefs.showReasoning = show;
	remember(REASONING_KEY, show);
}
