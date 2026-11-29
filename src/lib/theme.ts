// Turns the stored theme choice and the system setting into the theme to draw.
// static/theme.js applies the same rule before first paint.

export type ThemeChoice = 'dark' | 'light' | 'system';
export type Theme = 'dark' | 'light';

export const THEME_KEY = 'mosspit.theme';

export const THEME_CHOICES: readonly { value: ThemeChoice; label: string }[] = [
	{ value: 'dark', label: 'Dark' },
	{ value: 'light', label: 'Light' },
	{ value: 'system', label: 'Match the system' }
];

/** The stored choice, or dark when nothing usable is stored. */
export function readChoice(stored: string | null): ThemeChoice {
	return stored === 'light' || stored === 'system' ? stored : 'dark';
}

export function resolveTheme(stored: string | null, systemDark: boolean): Theme {
	const choice = readChoice(stored);
	if (choice === 'system') return systemDark ? 'dark' : 'light';
	return choice;
}
