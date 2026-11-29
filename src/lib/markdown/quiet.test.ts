import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QUIET_MS, QuietQueue } from './quiet';

describe('QuietQueue', () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	const queue = () => new QuietQueue(() => Date.now());

	it('runs work in order, one piece per task', () => {
		const q = queue();
		const ran: number[] = [];
		q.add(() => ran.push(1));
		q.add(() => ran.push(2));
		vi.advanceTimersToNextTimer();
		expect(ran).toEqual([1]);
		vi.advanceTimersToNextTimer();
		expect(ran).toEqual([1, 2]);
	});

	it('waits until scrolling or typing has paused', () => {
		const q = queue();
		const ran: string[] = [];
		q.busy();
		q.add(() => ran.push('a'));
		vi.advanceTimersByTime(QUIET_MS - 10);
		q.busy();
		vi.advanceTimersByTime(QUIET_MS - 10);
		expect(ran).toEqual([]);
		vi.advanceTimersByTime(20);
		expect(ran).toEqual(['a']);
	});

	it('drops work taken off the queue', () => {
		const q = queue();
		const ran: string[] = [];
		const cancel = q.add(() => ran.push('a'));
		q.add(() => ran.push('b'));
		cancel();
		vi.runAllTimers();
		expect(ran).toEqual(['b']);
		expect(q.size).toBe(0);
	});
});
