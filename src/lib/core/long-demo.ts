// A long conversation for the demo core, made the same way every time from a seed.

import type { Attachment, ThreadItem, ToolCallView } from './index';

/** A small PNG that every demo image attachment shows. */
export const LONG_IMAGE_PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAgAAAAGCAIAAABxZ0isAAAAEUlEQVR42mOIqvLCihgGUgIAulc1oclYHYIAAAAASUVORK5CYII=';

/** A generator of numbers in [0, 1) that repeats for the same seed. */
export function seeded(seed: number): () => number {
	let a = seed >>> 0;
	return () => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}

const SUBJECTS = ['the reconnect logic', 'the upload worker', 'the billing export', 'the search index', 'the release script', 'the cache layer', 'the login flow', 'the queue consumer', 'the settings page', 'the nightly report'];
const ASKS = [
	'Can you look into {s}? It has been flaky since Tuesday.',
	'Why does {s} take so long on the first run?',
	'Write a short summary of how {s} works for the new starter.',
	'Compare two ways to clean up {s} and say which you would pick.',
	'Add a test for {s} that fails before the fix and passes after.',
	'What would break if we removed {s} entirely?',
	'Make {s} log less. It fills the disk on the build machines.',
	'Check whether {s} handles a timeout from the backend.'
];
const SENTENCES = [
	'The slow part is the first query, which reads every row before it filters.',
	'Nothing else calls this function, so changing its signature is safe.',
	'I ran the tests twenty times in a row and they all passed.',
	'The retry waits a fixed second, which is why a burst of failures piles up.',
	'Two workers can pick up the same job when the lock expires during a long step.',
	'The config is read once at start, so a change needs a restart to take effect.',
	'Most of the time goes to parsing the response, not waiting on the network.',
	'The old path is still used by the import job, so it has to stay for now.',
	'A smaller batch size keeps memory flat without making the run much longer.',
	'The error message hides the real cause, which is a missing permission on the folder.',
	'The cache key leaves out the locale, so people see each other’s dates.',
	'I left the public interface as it was and changed only what sits behind it.'
];
const LIST_ITEMS = ['Read the config once and pass it down', 'Drop the second retry loop', 'Log the request id with each failure', 'Keep the old flag for one release', 'Move the timeout into the settings file', 'Add a metric for queue depth'];
const NAMES = ['fetchRows', 'retryLater', 'parseReply', 'flushQueue', 'loadSettings', 'writeReport', 'openSocket', 'trimCache'];

const LANGUAGES = ['typescript', 'rust', 'python', 'go', 'sql'] as const;

function pick<T>(rand: () => number, list: readonly T[]): T {
	return list[Math.floor(rand() * list.length)];
}

function paragraph(rand: () => number): string {
	const count = 2 + Math.floor(rand() * 3);
	return Array.from({ length: count }, () => pick(rand, SENTENCES)).join(' ');
}

/** About thirty lines of code in `lang`. */
function code(rand: () => number, lang: (typeof LANGUAGES)[number]): string {
	const name = pick(rand, NAMES);
	const lines: string[] = [];
	const steps = 9 + Math.floor(rand() * 3);
	switch (lang) {
		case 'typescript':
			lines.push(`import { retry } from './retry';`, '', `export async function ${name}(ids: string[], limit = 50): Promise<number> {`, '\tlet done = 0;');
			for (let i = 0; i < steps; i++) lines.push(`\tconst part${i} = ids.slice(${i * 10}, ${i * 10 + 10});`, `\tif (part${i}.length === 0) return done;`, `\tdone += await retry(() => send(part${i}), { limit, wait: ${100 + i * 25} });`);
			lines.push('\treturn done;', '}');
			break;
		case 'rust':
			lines.push('use std::time::Duration;', '', `pub fn ${name}(ids: &[String], limit: usize) -> Result<usize, Error> {`, '    let mut done = 0;');
			for (let i = 0; i < steps; i++) lines.push(`    let part = &ids[${i * 10}..(${i * 10 + 10}).min(ids.len())];`, `    // Waits ${100 + i * 25} ms between tries.`, `    done += retry(|| send(part), limit, Duration::from_millis(${100 + i * 25}))?;`);
			lines.push('    Ok(done)', '}');
			break;
		case 'python':
			lines.push('import time', '', `def ${name}(ids, limit=50):`, '    done = 0');
			for (let i = 0; i < steps; i++) lines.push(`    part = ids[${i * 10}:${i * 10 + 10}]`, '    if not part:', `        return done  # nothing left after step ${i}`);
			lines.push('    time.sleep(0.1)', '    return done');
			break;
		case 'go':
			lines.push('package worker', '', `func ${name}(ids []string, limit int) (int, error) {`, '\tdone := 0');
			for (let i = 0; i < steps; i++) lines.push(`\tn, err := send(ids[${i * 10}:min(${i * 10 + 10}, len(ids))], limit)`, '\tif err != nil {', '\t\treturn done, err', '\t}', `\tdone += n`);
			lines.push('\treturn done, nil', '}');
			break;
		case 'sql':
			lines.push('-- Jobs that were picked up but never finished.', 'select j.id, j.kind, j.started_at, w.name');
			lines.push('from jobs j', 'join workers w on w.id = j.worker_id', 'where j.finished_at is null');
			for (let i = 0; i < steps; i++) lines.push(`  and j.kind <> 'kind_${i}'`, `  and j.attempts < ${3 + i}`);
			lines.push('order by j.started_at', 'limit 100;');
			break;
	}
	return lines.slice(0, 34).join('\n');
}

function table(rand: () => number): string {
	const rows = 3 + Math.floor(rand() * 3);
	const body = Array.from({ length: rows }, (_, i) => `| ${pick(rand, NAMES)} | ${(rand() * 900 + 20).toFixed(0)} ms | ${i % 2 ? 'yes' : 'no'} |`);
	return ['| Step | Time | Cached |', '| --- | ---: | :---: |', ...body].join('\n');
}

function tools(rand: () => number, turn: number, at: number): ToolCallView[] {
	const count = 2 + Math.floor(rand() * 3);
	return Array.from({ length: count }, (_, k): ToolCallView => {
		const failed = rand() < 0.15;
		const output = Array.from({ length: 2 + Math.floor(rand() * 6) }, (_, l) => `src/${pick(rand, NAMES)}.ts:${10 + l * 7}: ${pick(rand, SENTENCES)}`).join('\n');
		return {
			id: `L${turn}c${k}`,
			name: k % 2 ? 'edit' : 'terminal',
			input: k % 2 ? `src/${pick(rand, NAMES)}.ts` : `rg -n "${pick(rand, NAMES)}" src`,
			status: failed ? 'failed' : 'ok',
			summary: failed ? 'exit 1' : `${1 + Math.floor(rand() * 20)} matches`,
			output,
			started_at_ms: at + k * 2_000,
			finished_at_ms: at + k * 2_000 + 400 + Math.floor(rand() * 3_000)
		};
	});
}

/** A reply in Markdown: paragraphs, sometimes a list and a table, and sometimes a code block. */
function reply(rand: () => number, withCode: boolean): string {
	const parts = [paragraph(rand)];
	if (rand() < 0.35) {
		parts.push('What I would change:', LIST_ITEMS.filter(() => rand() < 0.6).map((item) => `- ${item}`).join('\n') || `- ${LIST_ITEMS[0]}`);
	}
	if (rand() < 0.2) parts.push(table(rand));
	if (withCode) {
		const lang = pick(rand, LANGUAGES);
		parts.push('Here is the version I would keep:', `\`\`\`${lang}\n${code(rand, lang)}\n\`\`\``);
	}
	if (rand() < 0.5) parts.push(paragraph(rand));
	return parts.join('\n\n');
}

/**
 * `turns` turns of a conversation, the last ending at `endMs`. Each turn is your message and
 * a reply with its usage. One reply in five has a code block, one turn in six has tool calls.
 */
export function longConversation(turns: number, endMs: number, seed = 1): ThreadItem[] {
	const rand = seeded(seed);
	const items: ThreadItem[] = [];
	const step = 3 * 60_000;
	for (let i = 0; i < turns; i++) {
		const at = endMs - (turns - i) * step;
		const subject = pick(rand, SUBJECTS);
		const attachments: Attachment[] =
			i % 25 === 7 ? [{ id: `L${i}img`, kind: 'image', name: `screenshot-${i}.png`, media_type: 'image/png', size: 74, width: 640, height: 480 }] : [];
		items.push({ kind: 'message', id: `L${i}y`, author: 'you', from: null, at_ms: at, text: pick(rand, ASKS).replace('{s}', subject), reasoning: '', attachments });
		const reasoning = rand() < 0.3 ? `Start with ${subject}, since that is where the trouble shows. ${pick(rand, SENTENCES)}` : '';
		if (i % 6 === 3) {
			items.push({ kind: 'message', id: `L${i}a`, author: 'bot', from: null, at_ms: at + 5_000, text: 'Let me look at the code first.', reasoning, attachments: [] });
			items.push({ kind: 'tools', id: `L${i}t`, calls: tools(rand, i, at + 10_000) });
			items.push({ kind: 'message', id: `L${i}r`, author: 'bot', from: null, at_ms: at + 60_000, text: reply(rand, i % 5 === 2), reasoning: '', attachments: [] });
		} else {
			items.push({ kind: 'message', id: `L${i}r`, author: 'bot', from: null, at_ms: at + 30_000, text: reply(rand, i % 5 === 2), reasoning, attachments: [] });
		}
		const input = 2_000 + i * 40 + Math.floor(rand() * 500);
		items.push({ kind: 'usage', id: `L${i}u`, at_ms: at + 61_000, input_tokens: input, output_tokens: 80 + Math.floor(rand() * 900), reasoning_tokens: reasoning ? 40 + Math.floor(rand() * 200) : null, working_ms: 4000 + Math.floor(rand() * 20_000) });
	}
	return items;
}

/** The turn count asked for with `?long=N`, or 0 when there is none. */
export function longTurns(search: string): number {
	const n = Number(new URLSearchParams(search).get('long'));
	return Number.isInteger(n) && n > 0 ? Math.min(n, 20_000) : 0;
}
