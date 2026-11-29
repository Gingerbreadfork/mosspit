import { describe, expect, it } from 'vitest';
import { toolRow } from './tool-row';

describe('toolRow', () => {
	it.each([
		['skill_view', 'release-notes', 'Loaded skill: release-notes'],
		['skill_view', 'release-notes → scripts/draft.py', 'Read from skill: release-notes → scripts/draft.py'],
		['skill_view', '', 'Loaded a skill'],
		['skills_list', '', 'Listed skills'],
		['skills_list', 'github', 'Listed skills: github'],
		['skill_manage', 'release-notes', 'Changed skill: release-notes'],
		['skill_manage', '', 'Changed a skill'],
		['mcp_time_get_current_time', 'Europe/Paris', 'MCP tool time_get_current_time: Europe/Paris'],
		['mcp_time_get_current_time', '', 'MCP tool time_get_current_time']
	])('words %s with %j as %j', (name, input, row) => {
		expect(toolRow(name, input)).toBe(row);
	});

	it('leaves every other tool as its name and input', () => {
		expect(toolRow('terminal', 'ls -la')).toBe('terminal: ls -la');
		expect(toolRow('web_search', '')).toBe('web_search');
	});

	it('leaves a name that is only the MCP prefix as it is', () => {
		expect(toolRow('mcp_', '')).toBe('mcp_');
		expect(toolRow('mcp_', 'x')).toBe('mcp_: x');
	});
});
