// Runs work one piece at a time once the reader has stopped scrolling and typing for a moment.

/** How long scrolling and typing must have paused before a piece of work runs. */
export const QUIET_MS = 150;

export class QuietQueue {
	#jobs = new Set<() => void>();
	#last = -Infinity;
	#timer: ReturnType<typeof setTimeout> | undefined;
	#now: () => number;

	constructor(now: () => number = () => performance.now()) {
		this.#now = now;
	}

	/** Notes that the reader just scrolled or typed. */
	busy() {
		this.#last = this.#now();
	}

	/** Queues `job` behind the others. Returns a function that takes it off the queue. */
	add(job: () => void): () => void {
		this.#jobs.add(job);
		this.#pump();
		return () => this.#jobs.delete(job);
	}

	get size(): number {
		return this.#jobs.size;
	}

	// Each piece runs in its own task, so the page can draw and take input between them.
	#pump() {
		if (this.#timer !== undefined || this.#jobs.size === 0) return;
		const wait = Math.max(0, this.#last + QUIET_MS - this.#now());
		this.#timer = setTimeout(() => {
			this.#timer = undefined;
			const [job] = this.#jobs;
			if (job && this.#now() - this.#last >= QUIET_MS) {
				this.#jobs.delete(job);
				job();
			}
			this.#pump();
		}, wait);
	}
}

let shared: QuietQueue | undefined;

/** The page's queue, which follows scrolling and typing anywhere in the document. */
export function quiet(): QuietQueue {
	if (!shared) {
		const queue = new QuietQueue();
		const busy = () => queue.busy();
		document.addEventListener('scroll', busy, { capture: true, passive: true });
		document.addEventListener('wheel', busy, { capture: true, passive: true });
		document.addEventListener('keydown', busy, { capture: true, passive: true });
		// The first piece of work usually comes from a scroll that began before anyone listened.
		queue.busy();
		shared = queue;
	}
	return shared;
}
