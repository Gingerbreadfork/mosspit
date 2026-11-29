// The words of the message box that change with what the bot is doing.

/** What becomes of a message sent while the bot works: held for the next turn, or read during this one. */
export function workingHint(name: string, held: boolean, request: boolean): string {
	if (held) return `Sent when ${name} finishes.`;
	return request ? `${name} reads it after you answer.` : `${name} reads it after this step.`;
}
