// Sets the theme before first paint. Same rule as resolveTheme in src/lib/theme.ts.
(function () {
	var stored = null;
	try {
		stored = localStorage.getItem('mosspit.theme');
	} catch (e) {}
	var theme = stored === 'light' ? 'light' : 'dark';
	if (stored === 'system') {
		theme = window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
	}
	document.documentElement.setAttribute('data-theme', theme);
})();
