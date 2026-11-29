// The words a tool row shows for a call.

const MCP = 'mcp_';

/**
 * What a tool call did, in words for the skill tools and the tools of MCP servers, and as
 * `name: input` for every other tool.
 */
export function toolRow(name: string, input: string): string {
	switch (name) {
		case 'skill_view':
			if (!input) return 'Loaded a skill';
			return input.includes(' → ') ? `Read from skill: ${input}` : `Loaded skill: ${input}`;
		case 'skills_list':
			return input ? `Listed skills: ${input}` : 'Listed skills';
		case 'skill_manage':
			return input ? `Changed skill: ${input}` : 'Changed a skill';
	}
	// The server and tool names run together, so the rest of the name is shown whole.
	if (name.startsWith(MCP) && name.length > MCP.length) {
		const tool = name.slice(MCP.length);
		return input ? `MCP tool ${tool}: ${input}` : `MCP tool ${tool}`;
	}
	return input ? `${name}: ${input}` : name;
}
