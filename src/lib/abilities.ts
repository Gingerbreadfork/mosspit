// Rules and words for what an agent can use: its toolsets and skills.

import type { AbilitiesView, SkillView, ToolsetView } from './core/index';

/** One agent's lists as this session has read them. */
export interface Abilities {
	/** Null until the server first answers. */
	view: AbilitiesView | null;
	/** True while a read is under way. */
	reading: boolean;
	/** Why the last read failed altogether, when the server's answer can't say. */
	error: string;
}

/** Where an agent's lists are: loading the first time, read, refreshing what was read, or failed. */
export type AbilitiesState = 'loading' | 'read' | 'refreshing' | 'failed';

export function abilitiesState(entry: Abilities | undefined): AbilitiesState {
	if (entry?.view) return entry.reading ? 'refreshing' : 'read';
	if (!entry || entry.reading) return 'loading';
	return 'failed';
}

/** How many skills a list has before it offers a field to find one. */
export const FIND_FROM = 12;

/** The Tools heading's count, such as "14 on, 12 off". */
export function toolsCount(toolsets: ToolsetView[]): string {
	const on = toolsets.filter((t) => t.enabled).length;
	const off = toolsets.length - on;
	if (toolsets.length === 0) return 'None';
	if (off === 0) return `${on} on`;
	if (on === 0) return `${off} off`;
	return `${on} on, ${off} off`;
}

/** A category written as words: `software-development` is "Software development". */
export function categoryWords(category: string | null): string {
	const words = (category ?? '').replace(/[-_\s]+/g, ' ').trim();
	return words ? words[0].toUpperCase() + words.slice(1) : 'Other';
}

export interface SkillGroup {
	/** The category in words. */
	title: string;
	skills: SkillView[];
}

/** Skills grouped by category, in the order the server first names each, with "Other" last. */
export function groupSkills(skills: SkillView[]): SkillGroup[] {
	const groups = new Map<string, SkillView[]>();
	for (const skill of skills) {
		const title = categoryWords(skill.category);
		const group = groups.get(title);
		if (group) group.push(skill);
		else groups.set(title, [skill]);
	}
	const other = categoryWords(null);
	const named = [...groups].filter(([title]) => title !== other);
	const rest = groups.get(other);
	return [...named, ...(rest ? [[other, rest] as [string, SkillView[]]] : [])].map(([title, skills]) => ({
		title,
		skills
	}));
}

/** The skills whose name or description holds the words, ignoring case. */
export function findSkills(skills: SkillView[], query: string): SkillView[] {
	const q = query.trim().toLowerCase();
	if (!q) return skills;
	return skills.filter((s) => s.name.toLowerCase().includes(q) || s.description.toLowerCase().includes(q));
}
