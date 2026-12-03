// The keys Mosspit answers to, as Settings lists them.

export interface Shortcut {
	keys: string;
	does: string;
}

export const SHORTCUTS: readonly Shortcut[] = [
	{ keys: 'Ctrl+K', does: 'Find a bot' },
	{ keys: 'Up, Down', does: 'Move through the bot list' },
	{ keys: 'Ctrl+J', does: 'Go to the next request waiting on you' },
	{ keys: 'Y, N', does: 'Allow once or deny the request on screen' },
	{ keys: 'Shift+Y', does: 'Always allow it, when that is offered' },
	{ keys: 'Enter', does: 'Send the message' },
	{ keys: 'Shift+Enter', does: 'Start a new line' },
	{ keys: 'Up', does: 'Edit your last message, from an empty message box' },
	{ keys: 'Ctrl+O', does: 'Attach files' },
	{ keys: 'Ctrl+Shift+S', does: 'Stop the bot on screen' },
	{ keys: 'Ctrl+Shift+C', does: 'Copy the last reply' },
	{ keys: 'Ctrl+Shift+N', does: 'New conversation' },
	{ keys: 'Ctrl+N', does: 'New bot' },
	{ keys: 'Ctrl+I', does: 'Show or hide the inspector' },
	{ keys: 'F2', does: 'Rename the group whose heading has the cursor' },
	{ keys: 'Alt+Up, Alt+Down', does: 'Move that group up or down' },
	{ keys: 'Ctrl+Enter', does: 'Save in the bot editor' },
	{ keys: 'Ctrl+Q', does: 'Quit Mosspit' }
];
