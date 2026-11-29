import type { GrammarState, HighlighterCore, LanguageRegistration, ThemedToken } from 'shiki/core';

type Grammar = { default: LanguageRegistration[] };

// Each grammar is its own chunk, fetched from the app bundle when a block first needs it.
const GRAMMARS: Record<string, () => Promise<Grammar>> = {
	typescript: () => import('shiki/langs/typescript.mjs'),
	javascript: () => import('shiki/langs/javascript.mjs'),
	tsx: () => import('shiki/langs/tsx.mjs'),
	jsx: () => import('shiki/langs/jsx.mjs'),
	json: () => import('shiki/langs/json.mjs'),
	rust: () => import('shiki/langs/rust.mjs'),
	python: () => import('shiki/langs/python.mjs'),
	shellscript: () => import('shiki/langs/shellscript.mjs'),
	html: () => import('shiki/langs/html.mjs'),
	css: () => import('shiki/langs/css.mjs'),
	svelte: () => import('shiki/langs/svelte.mjs'),
	sql: () => import('shiki/langs/sql.mjs'),
	yaml: () => import('shiki/langs/yaml.mjs'),
	toml: () => import('shiki/langs/toml.mjs'),
	diff: () => import('shiki/langs/diff.mjs'),
	markdown: () => import('shiki/langs/markdown.mjs'),
	go: () => import('shiki/langs/go.mjs'),
	c: () => import('shiki/langs/c.mjs'),
	cpp: () => import('shiki/langs/cpp.mjs'),
	java: () => import('shiki/langs/java.mjs')
};

const ALIASES: Record<string, string> = {
	ts: 'typescript',
	mts: 'typescript',
	cts: 'typescript',
	js: 'javascript',
	mjs: 'javascript',
	cjs: 'javascript',
	py: 'python',
	rs: 'rust',
	sh: 'shellscript',
	bash: 'shellscript',
	shell: 'shellscript',
	zsh: 'shellscript',
	yml: 'yaml',
	md: 'markdown',
	golang: 'go',
	h: 'c',
	'c++': 'cpp',
	cc: 'cpp',
	hpp: 'cpp',
	patch: 'diff',
	htm: 'html'
};

const THEME = 'mosspit';

// Past these sizes a grammar can stall the page, so the block is shown plain.
const MAX_HIGHLIGHTED_LENGTH = 200_000;
const MAX_HIGHLIGHTED_LINE = 2_000;

/** The grammar name for a fence's language, or null when there is none bundled. */
export function languageId(lang: string | undefined): string | null {
	const name = (lang ?? '').trim().split(/\s/)[0].toLowerCase();
	const id = ALIASES[name] ?? name;
	return id in GRAMMARS ? id : null;
}

let core: Promise<HighlighterCore> | undefined;
let ready: HighlighterCore | undefined;
const loaded = new Set<string>();
const failed = new Set<string>();

// Shiki itself is also a separate chunk, loaded with the first code block that has a known language.
async function createHighlighter(): Promise<HighlighterCore> {
	const [shiki, engine] = await Promise.all([import('shiki/core'), import('shiki/engine/javascript')]);
	ready = await shiki.createHighlighterCore({
		themes: [shiki.createCssVariablesTheme({ name: THEME, variablePrefix: '--md-code-' })],
		langs: [],
		engine: engine.createJavaScriptRegexEngine({ forgiving: true })
	});
	return ready;
}

function highlighter(): Promise<HighlighterCore> {
	core ??= createHighlighter();
	return core;
}

export function isLoaded(id: string): boolean {
	return loaded.has(id);
}

/** Loads a grammar once. Resolves false if it could not be loaded. */
export async function loadLanguage(id: string): Promise<boolean> {
	if (loaded.has(id)) return true;
	if (failed.has(id) || !(id in GRAMMARS)) return false;
	try {
		const [h, grammar] = await Promise.all([highlighter(), GRAMMARS[id]()]);
		await h.loadLanguage(grammar.default);
		loaded.add(id);
		return true;
	} catch (error) {
		failed.add(id);
		console.warn(`Could not load the ${id} grammar`, error);
		return false;
	}
}

export interface Highlighted {
	lines: ThemedToken[][];
	/** Whether the highlighted lines end with a line break. */
	broken: boolean;
	/** Text after the highlighted lines, shown plain until its line is complete. */
	rest: string;
}

/**
 * Highlights a code block that may keep growing.
 * Each update tokenises only the complete lines added since the last one, carrying the grammar state across.
 */
export class LineHighlighter {
	#id: string;
	#done = '';
	#lines: ThemedToken[][] = [];
	#state: GrammarState | undefined;
	#plain = false;

	constructor(id: string) {
		this.#id = id;
	}

	update(code: string, final: boolean): Highlighted {
		if (!ready || !loaded.has(this.#id) || this.#plain) return { lines: [], broken: false, rest: code };
		const done = this.#done;
		const resumable = code.startsWith(done) && (done === '' || done.endsWith('\n') || done === code);
		if (!resumable) {
			this.#done = '';
			this.#lines = [];
			this.#state = undefined;
		}

		const end = final ? code.length : code.lastIndexOf('\n') + 1;
		if (end > this.#done.length) {
			const chunk = code.slice(this.#done.length, end).replace(/\n$/, '');
			if (code.length > MAX_HIGHLIGHTED_LENGTH || chunk.split('\n').some((line) => line.length > MAX_HIGHLIGHTED_LINE)) {
				this.#plain = true;
				return { lines: [], broken: false, rest: code };
			}
			try {
				const result = ready.codeToTokens(chunk, { lang: this.#id, theme: THEME, grammarState: this.#state });
				this.#lines = this.#lines.concat(result.tokens);
				this.#state = result.grammarState;
				this.#done = code.slice(0, end);
			} catch (error) {
				console.warn('Could not highlight code', error);
				return { lines: [], broken: false, rest: code };
			}
		}
		return { lines: this.#lines, broken: this.#done.endsWith('\n'), rest: code.slice(this.#done.length) };
	}
}
