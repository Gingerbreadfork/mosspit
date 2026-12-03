// How the bot list is laid out once the person has made groups.

import type { BotView, GroupView, RunState } from './core/index';
import { attention, type Attention } from './hermes';

/** The id of the section that holds the bots in no group. */
export const NO_GROUP = '';
export const NO_GROUP_NAME = 'No group';
export const GROUP_NAME_LENGTH = 40;

export interface Section {
	/** A group's id, or `NO_GROUP`. */
	id: string;
	name: string;
	/** How many bots it has in all. */
	total: number;
	/** How many of them are waiting on the person, and so listed above every group. */
	waiting: number;
	folded: boolean;
	/** The rows drawn. A folded section draws only the bot on screen. */
	bots: BotView[];
	/** What a folded section says about the bots out of sight. */
	summary: Attention[];
}

export interface Arranged {
	/** Every bot waiting on the person, whatever its group. */
	waiting: BotView[];
	sections: Section[];
}

export interface ArrangeOptions {
	/** The words in the search box. */
	filter: string;
	/** The ids of the folded sections. */
	folded: readonly string[];
	/** The bot on screen, which a folded section still shows. */
	selectedId: string | null;
	/** Keeps the section for bots in no group even when it is empty. */
	keepNoGroup?: boolean;
}

// Stuck bots come first in a group, then the ones at work, then the ones at rest.
const RANK: Record<RunState, number> = {
	error: 0,
	stop_unconfirmed: 0,
	waiting: 1,
	thinking: 1,
	tool: 1,
	done: 2,
	idle: 2
};

/** The section a bot belongs in. A group that no longer exists counts as none. */
export function sectionOf(bot: Pick<BotView, 'group'>, groups: readonly GroupView[]): string {
	return bot.group !== null && groups.some((g) => g.id === bot.group) ? bot.group : NO_GROUP;
}

export function groupName(id: string, groups: readonly GroupView[]): string {
	return groups.find((g) => g.id === id)?.name ?? '';
}

/** Whether a search finds a bot: by its name, role, task or group. */
export function matches(bot: BotView, groups: readonly GroupView[], filter: string): boolean {
	const q = filter.trim().toLowerCase();
	if (!q) return true;
	const group = groupName(sectionOf(bot, groups), groups);
	return `${bot.name} ${bot.role} ${bot.title} ${group}`.toLowerCase().includes(q);
}

/**
 * Lays the bots out by group. Bots waiting on the person are listed apart, above every group.
 * A search shows what it finds whether or not its section is folded, and drops empty sections.
 */
export function arrange(bots: readonly BotView[], groups: readonly GroupView[], options: ArrangeOptions): Arranged {
	const searching = options.filter.trim() !== '';
	const found = bots.filter((b) => matches(b, groups, options.filter));
	const waiting = found.filter((b) => b.state === 'waiting');
	const section = (id: string, name: string): Section => {
		const members = found.filter((b) => sectionOf(b, groups) === id);
		const resting = members
			.filter((b) => b.state !== 'waiting')
			.map((bot, at) => ({ bot, at }))
			.sort((a, b) => RANK[a.bot.state] - RANK[b.bot.state] || a.at - b.at)
			.map((row) => row.bot);
		const folded = !searching && options.folded.includes(id);
		const unseen = resting.filter((b) => b.id !== options.selectedId);
		return {
			id,
			name,
			total: members.length,
			waiting: members.length - resting.length,
			folded,
			bots: folded ? resting.filter((b) => b.id === options.selectedId) : resting,
			summary: folded ? attention(unseen) : []
		};
	};
	// A search keeps only the groups with a row to show under them.
	const sections = groups.map((g) => section(g.id, g.name)).filter((s) => !searching || s.total > s.waiting);
	// With all its bots waiting, the section for no group would be a heading over nothing.
	const none = section(NO_GROUP, NO_GROUP_NAME);
	if (none.total > none.waiting || (options.keepNoGroup && !searching)) sections.push(none);
	return { waiting, sections };
}

/** The line under a waiting bot's name, which says where it belongs now that it is listed apart. */
export function waitingLine(bot: BotView, groups: readonly GroupView[]): string {
	const group = groupName(sectionOf(bot, groups), groups);
	const what = bot.role || bot.title;
	return group && what ? `${group} · ${what}` : group || what;
}

/** The ids with one moved to a new place, counted before it is taken out. */
export function moved(ids: readonly string[], id: string, to: number): string[] {
	const from = ids.indexOf(id);
	if (from < 0) return [...ids];
	const rest = ids.filter((x) => x !== id);
	rest.splice(to > from ? to - 1 : to, 0, id);
	return rest;
}

const FOLDED_KEY = 'mosspit.groups-folded';

/** The sections left folded. */
export function storedFolds(): string[] {
	try {
		const value: unknown = JSON.parse(localStorage.getItem(FOLDED_KEY) ?? '[]');
		return Array.isArray(value) ? value.filter((id) => typeof id === 'string') : [];
	} catch {
		return [];
	}
}

export function storeFolds(ids: readonly string[]) {
	try {
		localStorage.setItem(FOLDED_KEY, JSON.stringify(ids));
	} catch {
		// Without storage every section simply opens unfolded next time.
	}
}
