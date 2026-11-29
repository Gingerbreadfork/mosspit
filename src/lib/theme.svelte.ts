// The theme choice, kept in localStorage and applied to <html>.

import { readChoice, resolveTheme, THEME_KEY, type ThemeChoice } from './theme';

function stored(): string | null {
	try {
		return localStorage.getItem(THEME_KEY);
	} catch {
		return null;
	}
}

/** The ring drawn around a bot that is waiting, as the current theme's `--ring` token gives it. */
function ringColour(): string {
	try {
		return getComputedStyle(document.documentElement).getPropertyValue('--ring').trim();
	} catch {
		return '';
	}
}

export const theme = $state<{ choice: ThemeChoice; ring: string }>({ choice: readChoice(stored()), ring: ringColour() });

const darkQuery = () => window.matchMedia('(prefers-color-scheme: dark)');

function apply() {
	document.documentElement.dataset.theme = resolveTheme(theme.choice, darkQuery().matches);
	theme.ring = ringColour();
}

export function setTheme(choice: ThemeChoice) {
	theme.choice = choice;
	try {
		localStorage.setItem(THEME_KEY, choice);
	} catch {
		// The choice still holds until the app closes.
	}
	apply();
}

/** Applies the theme and follows the system setting while "Match the system" is chosen. */
export function startTheme(): () => void {
	apply();
	const query = darkQuery();
	query.addEventListener('change', apply);
	return () => query.removeEventListener('change', apply);
}
