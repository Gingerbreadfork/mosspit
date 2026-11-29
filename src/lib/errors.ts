import { isCommandError } from './core/api';
import type { CommandError } from './core/index';

/** Turns any rejection into the core's error shape. */
export function toError(error: unknown): CommandError {
	if (isCommandError(error)) return error;
	const message = error instanceof Error ? error.message : String(error);
	return { code: 'protocol', message: `Something went wrong: ${message}` };
}
