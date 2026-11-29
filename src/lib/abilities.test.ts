import { describe, expect, it } from 'vitest';
import type { SkillView, ToolsetView } from './core/index';
import { abilitiesState, categoryWords, findSkills, groupSkills, toolsCount, type Abilities } from './abilities';

const set = (name: string, enabled: boolean): ToolsetView => ({ name, label: name, enabled, configured: true, tools: [] });
const skill = (name: string, category: string | null, description = ''): SkillView => ({ name, description, category });

describe('abilitiesState', () => {
	const view = { hermes: true, toolsets: [], toolsets_error: null, skills: [], skills_error: null };
	const entry = (over: Partial<Abilities>): Abilities => ({ view: null, reading: false, error: '', ...over });

	it('is loading until the first answer, then read', () => {
		expect(abilitiesState(undefined)).toBe('loading');
		expect(abilitiesState(entry({ reading: true }))).toBe('loading');
		expect(abilitiesState(entry({ view }))).toBe('read');
	});

	it('is refreshing while what was read is read again', () => {
		expect(abilitiesState(entry({ view, reading: true }))).toBe('refreshing');
	});

	it('has failed when the first read did', () => {
		expect(abilitiesState(entry({ error: 'Not found' }))).toBe('failed');
	});
});

describe('toolsCount', () => {
	it('counts the toolsets on and off', () => {
		expect(toolsCount([set('a', true), set('b', false), set('c', true)])).toBe('2 on, 1 off');
	});

	it('leaves out a side with none', () => {
		expect(toolsCount([set('a', true), set('b', true)])).toBe('2 on');
		expect(toolsCount([set('a', false)])).toBe('1 off');
		expect(toolsCount([])).toBe('None');
	});
});

describe('categoryWords', () => {
	it('writes a category as words with a capital', () => {
		expect(categoryWords('software-development')).toBe('Software development');
		expect(categoryWords('smart_home')).toBe('Smart home');
		expect(categoryWords('github')).toBe('Github');
	});

	it('calls no category Other', () => {
		expect(categoryWords(null)).toBe('Other');
		expect(categoryWords('')).toBe('Other');
	});
});

describe('groupSkills', () => {
	it('groups by category in the order the server first names each, with Other last', () => {
		const groups = groupSkills([
			skill('a', 'creative'),
			skill('b', null),
			skill('c', 'software-development'),
			skill('d', 'creative'),
			skill('e', null)
		]);
		expect(groups.map((g) => [g.title, g.skills.map((s) => s.name)])).toEqual([
			['Creative', ['a', 'd']],
			['Software development', ['c']],
			['Other', ['b', 'e']]
		]);
	});

	it('has no groups for no skills', () => {
		expect(groupSkills([])).toEqual([]);
	});
});

describe('findSkills', () => {
	const skills = [
		skill('release-notes', 'writing', 'Draft notes for a release.'),
		skill('github-pr', 'github', 'Open and review pull requests.'),
		skill('arxiv', 'research', 'Search papers on arXiv.')
	];

	it('narrows by name and description, ignoring case', () => {
		expect(findSkills(skills, 'GITHUB').map((s) => s.name)).toEqual(['github-pr']);
		expect(findSkills(skills, 'papers').map((s) => s.name)).toEqual(['arxiv']);
		expect(findSkills(skills, 're').map((s) => s.name)).toEqual(['release-notes', 'github-pr']);
	});

	it('keeps every skill for empty words and none for words that match nothing', () => {
		expect(findSkills(skills, '  ')).toHaveLength(3);
		expect(findSkills(skills, 'zz')).toEqual([]);
	});
});
