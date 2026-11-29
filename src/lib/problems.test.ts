import { describe, expect, it } from 'vitest';
import { isRefusal, rejectionMessage } from './problems';

describe('rejectionMessage', () => {
	it('names the error and keeps its message for the core to clean', () => {
		expect(rejectionMessage(new TypeError('x is not a function'))).toBe(
			'Unhandled rejection: TypeError: x is not a function'
		);
		expect(rejectionMessage('timed out')).toBe('Unhandled rejection: timed out');
	});

	it('says nothing more for a value that is not an error or text', () => {
		expect(rejectionMessage({ code: 'unreachable', message: 'at 10.0.0.5' })).toBe('Unhandled rejection');
		expect(rejectionMessage(undefined)).toBe('Unhandled rejection');
	});
});

describe('isRefusal', () => {
	it('spots a signature that did not match', () => {
		expect(isRefusal('Signature verification failed')).toBe(true);
		expect(isRefusal('The signature abc could not be decoded')).toBe(true);
		expect(isRefusal('error sending request for url')).toBe(false);
	});
});
