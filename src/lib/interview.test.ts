import { describe, expect, it } from 'vitest';
import {
	answer,
	askMore,
	busy,
	choose,
	contextFor,
	currentQuestion,
	failed,
	firstLine,
	gotDraft,
	gotQuestions,
	placeholder,
	progress,
	putBack,
	replacesWork,
	retry,
	sendGoal,
	start,
	stop,
	useDraft,
	wordsLine,
	workingText,
	type EditorNow,
	type InterviewState
} from './interview';

const editor: EditorNow = { backend: 'b1', model: 'm1', name: 'Fern', role: '', instructions: '' };
const QUESTIONS = [
	{ question: 'Change files or suggest?', choices: ['Change them', 'Only suggest'] },
	{ question: 'What first?', choices: [] }
];
const DRAFT = { role: 'Reviews pull requests', instructions: 'Read the whole change.\n\nBe brief.' };

function atQuestions(): InterviewState {
	return gotQuestions(sendGoal(start(editor, 1), 'Review my PRs', 2), QUESTIONS, 3);
}

function atDraft(): InterviewState {
	return gotDraft(answer(answer(atQuestions(), 'Only suggest'), ''), DRAFT);
}

describe('firstLine', () => {
	it('asks what to help with when the editor is empty', () => {
		expect(firstLine('', '  ')).toBe('What should I help you with? A sentence or two is enough.');
	});

	it('asks what should change when there is a role or instructions', () => {
		expect(firstLine('Reviews code', '')).toMatch(/^I already have a role/);
		expect(firstLine('', 'Be brief.')).toMatch(/^I already have a role/);
	});
});

describe('the steps', () => {
	it('starts with the bot asking for a goal', () => {
		const s = start(editor);
		expect(s.step.kind).toBe('goal');
		expect(s.lines).toEqual([expect.objectContaining({ kind: 'bot' })]);
		expect(placeholder(s, 'Fern')).toBe('Say what you want Fern to do');
	});

	it('ignores an empty goal and starts asking on a real one', () => {
		const s = start(editor);
		expect(sendGoal(s, '   ')).toBe(s);
		const asking = sendGoal(s, ' Review my PRs ');
		expect(asking.step.kind).toBe('asking');
		expect(asking.goal).toBe('Review my PRs');
		expect(asking.lines.at(-1)).toMatchObject({ kind: 'you', text: 'Review my PRs' });
		expect(busy(asking)).toBe(true);
		expect(workingText(asking)).toBe('Thinking about what to ask…');
	});

	it('asks the questions one at a time and records answers and skips', () => {
		let s = atQuestions();
		expect(currentQuestion(s)?.question).toBe('Change files or suggest?');
		expect(progress(s)).toBe('Question 1 of 2');
		expect(placeholder(s, 'Fern')).toBe('Or answer in your own words');
		s = answer(s, 'Only suggest');
		expect(progress(s)).toBe('Question 2 of 2');
		expect(placeholder(s, 'Fern')).toBe('Your answer');
		s = answer(s, '');
		expect(s.step.kind).toBe('drafting');
		expect(workingText(s)).toBe('Writing a draft…');
		expect(s.answers).toEqual([
			{ question: 'Change files or suggest?', answer: 'Only suggest' },
			{ question: 'What first?', answer: '' }
		]);
		expect(s.lines.at(-1)).toMatchObject({ kind: 'you', text: '' });
	});

	it('goes straight to the draft when no questions come back', () => {
		const s = gotQuestions(sendGoal(start(editor), 'Help'), []);
		expect(s.step.kind).toBe('drafting');
	});

	it('shows the draft at the end and replaces it after more questions', () => {
		let s = atDraft();
		expect(s.step.kind).toBe('draft');
		expect(s.lines.at(-1)).toMatchObject({ kind: 'draft', draft: DRAFT });
		s = askMore(s);
		expect(s.step.kind).toBe('asking');
		expect(s.base).toEqual(DRAFT);
		s = gotQuestions(s, [{ question: 'Anything else?', choices: [] }]);
		s = answer(s, 'Use British spelling');
		s = gotDraft(s, { role: 'Reviews code', instructions: 'New' });
		expect(s.lines.filter((l) => l.kind === 'draft')).toHaveLength(1);
		expect(s.lines.at(-1)).toMatchObject({ kind: 'draft', draft: { role: 'Reviews code' } });
		expect(s.answers).toHaveLength(3);
	});

	it('tidies a drafted role to one line within the limit', () => {
		const s = gotDraft(answer(answer(atQuestions(), 'a'), 'b'), { role: 'Two\nlines' + 'x'.repeat(100), instructions: ' Hi ' });
		expect(s.draft?.role).not.toContain('\n');
		expect(s.draft?.role.length).toBeLessThanOrEqual(80);
		expect(s.draft?.instructions).toBe('Hi');
	});
});

describe('contextFor', () => {
	it('sends the editor and the answers so far', () => {
		const s = answer(atQuestions(), 'Only suggest');
		const live = { ...editor, role: 'Old role', instructions: 'Old text' };
		expect(contextFor(s, live)).toEqual({
			backend: 'b1',
			model: 'm1',
			name: 'Fern',
			goal: 'Review my PRs',
			role: 'Old role',
			instructions: 'Old text',
			answers: [{ question: 'Change files or suggest?', answer: 'Only suggest' }]
		});
	});

	it('sends the draft as the current role and instructions after Ask me more', () => {
		const s = askMore(atDraft());
		const context = contextFor(s, { ...editor, role: 'Old role' });
		expect(context.role).toBe(DRAFT.role);
		expect(context.instructions).toBe(DRAFT.instructions);
		expect(context.answers).toHaveLength(2);
	});
});

describe('stopping and failing', () => {
	it('stops back to the goal with the text put back', () => {
		const s = start(editor);
		const back = stop(sendGoal(s, 'Review my PRs'));
		expect(back.state).toBe(s);
		expect(back.text).toBe('Review my PRs');
	});

	it('stops a draft back to the last question without its answer', () => {
		const before = answer(atQuestions(), 'x');
		const back = stop(answer(before, 'Look at tests'));
		expect(back.state).toBe(before);
		expect(back.text).toBe('Look at tests');
	});

	it('stops a draft after a choice with nothing put back', () => {
		const before = answer(atQuestions(), 'x');
		const back = stop(choose(before, 'Change them'));
		expect(back.state).toBe(before);
		expect(back.text).toBe('');
	});

	it('stops more questions back to the draft', () => {
		const draft = atDraft();
		expect(stop(askMore(draft)).state).toBe(draft);
	});

	it('shows a failure and retries the same call', () => {
		const s = failed(sendGoal(start(editor), 'Help'), 'No route to host.');
		expect(s.step).toEqual({ kind: 'failed', call: 'questions' });
		expect(s.lines.at(-1)).toMatchObject({ kind: 'error', text: 'No route to host.' });
		const again = retry(s);
		expect(again.step.kind).toBe('asking');
		expect(stop(again).state).toBe(s);
		const d = retry(failed(answer(answer(atQuestions(), 'a'), 'b'), 'Timed out.'));
		expect(d.step.kind).toBe('drafting');
	});
});

describe('wordsLine', () => {
	it('counts the words', () => {
		expect(wordsLine(DRAFT.instructions)).toBe('6 words.');
		expect(wordsLine('One')).toBe('1 word.');
	});
});

describe('using a draft', () => {
	const empty = { role: '', instructions: '', example: false, replaced: null };

	it('fills an empty editor with nothing to put back', () => {
		expect(useDraft(empty, DRAFT)).toEqual({ ...DRAFT, example: false, replaced: null });
	});

	it('keeps what it replaces and puts it back', () => {
		const before = { role: 'Edits writing', instructions: 'Keep my voice.', example: true, replaced: null };
		const used = useDraft(before, DRAFT);
		expect(used).toMatchObject({ ...DRAFT, example: false });
		expect(used.replaced).toEqual({ role: 'Edits writing', instructions: 'Keep my voice.', example: true });
		expect(putBack(used)).toEqual(before);
	});

	it('keeps nothing when the editor already holds the same text', () => {
		const same = { ...DRAFT, example: false, replaced: null };
		expect(replacesWork(same, DRAFT)).toBe(false);
		expect(useDraft(same, DRAFT).replaced).toBeNull();
	});

	it('says when the draft would replace work', () => {
		expect(replacesWork({ role: '', instructions: '' }, DRAFT)).toBe(false);
		expect(replacesWork({ role: 'Other', instructions: '' }, DRAFT)).toBe(true);
	});
});
