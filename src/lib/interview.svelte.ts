// The live state of an interview in the bot editor. The steps themselves are in interview.ts.

import * as core from './core/api';
import { toError } from './errors';
import * as steps from './interview';

export class Interview {
	state = $state.raw<steps.InterviewState>() as steps.InterviewState;
	/** The composer's text. */
	text = $state('');

	busy = $derived(steps.busy(this.state));

	/** The running call's id, which also marks its answer as still wanted. */
	private call: string | null = null;
	private editor: () => steps.EditorNow;

	constructor(editor: () => steps.EditorNow) {
		this.editor = editor;
		this.state = steps.start(editor());
	}

	/** Sends the composer's text as the goal or as the answer to the current question. */
	send() {
		if (this.state.step.kind === 'goal') this.move(steps.sendGoal(this.state, this.text));
		else if (this.text.trim()) this.move(steps.answer(this.state, this.text));
	}

	choose(choice: string) {
		this.move(steps.choose(this.state, choice));
	}

	skip() {
		this.move(steps.answer(this.state, ''));
	}

	askMore() {
		this.move(steps.askMore(this.state));
	}

	retry() {
		this.move(steps.retry(this.state));
	}

	/** Cancels the running call and goes back to just before it. */
	stop() {
		if (!this.busy) return;
		this.cancel();
		const back = steps.stop(this.state);
		this.state = back.state;
		this.text = back.text;
	}

	/** Cancels any running call. Call it when the interview ends. */
	close() {
		this.cancel();
	}

	private cancel() {
		if (this.call) core.interviewCancel(this.call).catch(() => {});
		this.call = null;
	}

	private move(next: steps.InterviewState) {
		if (next === this.state) return;
		this.state = next;
		this.text = '';
		this.run();
	}

	/** Makes the call the current step is waiting on, if any. */
	private async run() {
		const step = this.state.step.kind;
		if (step !== 'asking' && step !== 'drafting') return;
		const id = crypto.randomUUID();
		this.call = id;
		const context = steps.contextFor(this.state, this.editor());
		try {
			if (step === 'asking') {
				const questions = await core.interviewQuestions(id, context);
				if (this.call !== id) return;
				this.call = null;
				this.move(steps.gotQuestions(this.state, questions));
			} else {
				const draft = await core.interviewDraft(id, context);
				if (this.call !== id) return;
				this.call = null;
				this.state = steps.gotDraft(this.state, draft);
			}
		} catch (e) {
			if (this.call !== id) return;
			this.call = null;
			const error = toError(e);
			if (error.code === 'cancelled') {
				const back = steps.stop(this.state);
				this.state = back.state;
				this.text = back.text;
			} else {
				this.state = steps.failed(this.state, error.message);
			}
		}
	}
}
