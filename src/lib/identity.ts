// Rules for a bot's identity as the editor shows it: limits, wording, examples and change checks.

import type { BackendKind } from './core/index';
import { COLOURS, parseLook, TOPS, type Colour, type Top } from './critter/look';

export const NAME_LENGTH = 40;
export const ROLE_LENGTH = 80;
export const INSTRUCTIONS_LENGTH = 20_000;
/** Above this many characters the line under Instructions warns about the limit. */
export const NEAR_LIMIT = 18_000;
/** Above this many words the line under Instructions mentions cost. */
export const LONG_WORDS = 600;

/** Names offered to a new bot, in order. */
export const NAMES = ['Fern', 'Reed', 'Sedge', 'Juniper', 'Alder', 'Clover', 'Wren', 'Bramble', 'Pip', 'Moss', 'Thistle', 'Lichen'];

/** The first offered name nobody uses yet, else the first name with a number. */
export function unusedName(taken: readonly string[]): string {
	const used = new Set(taken.map((n) => n.trim().toLowerCase()));
	const free = NAMES.find((n) => !used.has(n.toLowerCase()));
	if (free) return free;
	for (let i = 2; ; i++) {
		const name = `${NAMES[0]} ${i}`;
		if (!used.has(name.toLowerCase())) return name;
	}
}

/** The name to use in sentences: the one typed, or "the bot" while it is empty. */
export function nameOr(name: string): string {
	return name.trim() || 'the bot';
}

export function wordCount(text: string): number {
	const trimmed = text.trim();
	return trimmed ? trimmed.split(/\s+/).length : 0;
}

/** The quiet line under Instructions, and whether it warns about the length limit. */
export function instructionsStatus(text: string): { text: string; nearLimit: boolean } {
	if (text.length > NEAR_LIMIT) {
		return { text: `${text.length.toLocaleString('en-US')} of 20,000 characters.`, nearLimit: true };
	}
	const words = wordCount(text);
	if (words === 0) return { text: 'Sent with every message, once there are some.', nearLimit: false };
	let line = `${words.toLocaleString('en-US')} ${words === 1 ? 'word' : 'words'}, sent with every message.`;
	if (words > LONG_WORDS) line += ' Long instructions make every turn cost more.';
	return { text: line, nearLimit: false };
}

/** A role as the core stores it: one trimmed line. */
export function tidyRole(role: string): string {
	return role.replace(/\r\n|[\r\n]/g, ' ').trim();
}

/** A bot's identity as saved, with the model for a chat backend. */
export interface SavedIdentity {
	name: string;
	role: string;
	instructions: string;
	look: string;
	model: string | null;
}

/** Whether the draft differs from what is saved, comparing the values the core would store. */
export function identityChanged(saved: SavedIdentity, draft: SavedIdentity, withModel: boolean): boolean {
	return (
		draft.name.trim() !== saved.name ||
		tidyRole(draft.role) !== saved.role ||
		draft.instructions.trim() !== saved.instructions ||
		draft.look !== saved.look ||
		(withModel && (draft.model ?? '') !== (saved.model ?? ''))
	);
}

/** Whether leaving a new-bot draft would lose anything beyond the suggested name. */
export function newDraftHasWork(draft: { role: string; instructions: string; lookPicked: boolean }): boolean {
	return draft.role.trim() !== '' || draft.instructions.trim() !== '' || draft.lookPicked;
}

/** Whether the role or instructions differ from those of the trial's last send. */
export function trialDraftMoved(
	last: { role: string; instructions: string } | null,
	draft: { role: string; instructions: string }
): boolean {
	if (!last) return false;
	return tidyRole(draft.role) !== tidyRole(last.role) || draft.instructions.trim() !== last.instructions.trim();
}

/** `count` new face seeds that differ from each other and from `avoid`. */
export function freshSeeds(count: number, avoid: readonly string[] = [], random: () => number = Math.random): string[] {
	const seen = new Set(avoid);
	const out: string[] = [];
	while (out.length < count) {
		const seed = Math.floor(random() * 36 ** 8)
			.toString(36)
			.padStart(8, '0');
		if (seen.has(seed)) continue;
		seen.add(seed);
		out.push(seed);
	}
	return out;
}

/**
 * The colour and top for a new bot, chosen so it stands apart from the bots that exist.
 * It takes the pair fewest bots wear, and among those the least used colour, then the least used top.
 * The name settles what is still tied, so the same name beside the same bots gets the same pair.
 */
export function freshLook(looks: readonly string[], name: string): { colour: Colour; top: Top } {
	const worn = looks.map(parseLook);
	const count = (same: (look: { colour: Colour; top: Top }) => boolean) => worn.filter(same).length;
	const ranked = COLOURS.flatMap((colour) =>
		TOPS.map((top) => ({
			colour,
			top,
			uses: [count((l) => l.colour === colour && l.top === top), count((l) => l.colour === colour), count((l) => l.top === top)]
		}))
	).sort((a, b) => a.uses[0] - b.uses[0] || a.uses[1] - b.uses[1] || a.uses[2] - b.uses[2]);
	const tied = ranked.filter((pair) => pair.uses.every((n, i) => n === ranked[0].uses[i]));

	let hash = 2166136261;
	for (const c of name.trim().toLowerCase()) {
		hash ^= c.codePointAt(0)!;
		hash = Math.imul(hash, 16777619);
	}
	const { colour, top } = tied[(hash >>> 0) % tied.length];
	return { colour, top };
}

/**
 * The line under "What … is sent", or the line shown when nothing is sent. `told` says the
 * backend's note about Mosspit is sent, which is when a schedule's run adds its own line.
 */
export function sentNote(kind: BackendKind | undefined, name: string, sent: string | null, told: boolean): string {
	const hermes = kind === 'hermes';
	const who = name.trim() || 'The bot';
	if (sent !== null) {
		const where = hermes
			? 'Hermes adds this to its own instructions on every run.'
			: 'This goes first in every request, before the conversation.';
		return told ? `${where} A schedule's run adds a line naming the schedule.` : where;
	}
	return hermes
		? `Nothing yet. ${who} runs as Hermes's own agent until it has a role or instructions.`
		: `Nothing yet. ${who} runs as the plain model until it has a role or instructions.`;
}

export interface Example {
	label: string;
	role: string;
	instructions: string;
}

export const EXAMPLES: readonly Example[] = [
	{
		label: 'Code reviewer',
		role: 'Reviews code changes',
		instructions: `Review the change I give you.

Start with anything that could break, lose data or open a security hole. Then correctness, then clarity. Quote the line you mean.

If the change is fine, say so in one sentence. Do not rewrite code I did not ask about.`
	},
	{
		label: 'Pair programmer',
		role: 'Builds features with me',
		instructions: `Work in small steps. Before you change files, say in a sentence or two what you are about to do.

Run the tests after each change and show me what failed. When a requirement is unclear, ask instead of guessing.

Keep explanations short unless I ask for more.`
	},
	{
		label: 'Writing editor',
		role: 'Edits my writing',
		instructions: `Edit what I give you for clarity and length. Keep my voice and my meaning.

Show the edited text first. Then list what you changed and why, in a few short points.

Do not add claims I did not make. If I ask you a question instead of giving you text, just answer it.`
	},
	{
		label: 'Home planner',
		role: 'Plans errands and chores',
		instructions: `Help me plan things at home: errands, chores, meals and appointments.

Ask what is already fixed before you suggest a plan. Give plans as short checklists with days and rough times.

Keep answers brief and practical.`
	}
];
