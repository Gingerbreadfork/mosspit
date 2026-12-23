import { describe, expect, it } from 'vitest';
import type { BotView, RunState, RunView, ScheduleView } from './core/index';
import {
	blankDraft,
	clockText,
	deleteQuestion,
	draftOf,
	endingWords,
	lateWords,
	newestLine,
	nextRunLine,
	nextRunShort,
	repeatOf,
	rowFact,
	ruleLine,
	runTime,
	scheduleNeedsYou,
	schedulesAttention,
	standing,
	whenWords,
	whyNot,
	type ScheduleDraft
} from './schedules';

const at = (y: number, mo: number, d: number, h: number, mi: number) => new Date(y, mo - 1, d, h, mi).getTime();
// Wednesday 10 June 2026, 08:00 in Melbourne.
const NOW = at(2026, 6, 10, 8, 0);

function row(state: RunState, id = 'r1'): BotView {
	return { id, conversation: id, state, title: 'Morning build check', name: 'Reed' } as BotView;
}

function schedule(patch: Partial<ScheduleView> = {}): ScheduleView {
	return {
		id: 's1',
		bot: 'reed',
		bot_name: 'Reed',
		look: 'Reed',
		name: 'Morning build check',
		message: 'Check the build.',
		repeat: { kind: 'weekdays', at: { hour: 9, minute: 0 } },
		rule_text: 'Weekdays at 09:00',
		catch_up: 'run_late',
		paused: false,
		pause_reason: null,
		failures: 0,
		next_due_ms: at(2026, 6, 11, 9, 0),
		done: false,
		runs: 0,
		last_ran_ms: null,
		last: null,
		row: null,
		awake: [],
		created_at_ms: NOW,
		...patch
	};
}

describe('when it next runs, short', () => {
	it('counts minutes within the hour', () => {
		expect(nextRunShort(NOW + 12 * 60_000, NOW, false)).toBe('In 12 min');
		expect(nextRunShort(NOW + 30_000, NOW, false)).toBe('In 1 min');
		expect(nextRunShort(NOW + 59 * 60_000, NOW, false)).toBe('In 59 min');
	});

	it('says today, tomorrow, the weekday within a week, then the date', () => {
		expect(nextRunShort(at(2026, 6, 10, 16, 30), NOW, false)).toBe('Today 16:30');
		expect(nextRunShort(at(2026, 6, 11, 9, 0), NOW, false)).toBe('Tomorrow 09:00');
		expect(nextRunShort(at(2026, 6, 15, 9, 0), NOW, false)).toBe('Mon 09:00');
		expect(nextRunShort(at(2026, 12, 3, 14, 0), NOW, false)).toBe('3 Dec 14:00');
		expect(nextRunShort(at(2027, 1, 4, 14, 0), NOW, false)).toBe('4 Jan 2027 14:00');
	});

	it('follows a 12-hour habit', () => {
		expect(nextRunShort(at(2026, 6, 10, 16, 30), NOW, true)).toBe('Today 4:30 PM');
		expect(clockText(0, 5, true)).toBe('12:05 AM');
		expect(clockText(12, 0, true)).toBe('12:00 PM');
		expect(clockText(9, 0, false)).toBe('09:00');
	});

	it('counts days on the calendar across a change of the clocks', () => {
		// Clocks go forward in Melbourne at 02:00 on 4 October 2026.
		const before = at(2026, 10, 3, 23, 0);
		expect(nextRunShort(at(2026, 10, 4, 9, 0), before, false)).toBe('Tomorrow 09:00');
		expect(whenWords(at(2026, 10, 5, 0, 30), at(2026, 10, 4, 23, 30), false)).toBe('tomorrow at 00:30');
	});
});

describe('when, in a sentence', () => {
	it('names the day the way a person would', () => {
		expect(whenWords(at(2026, 6, 10, 9, 0), NOW, false)).toBe('today at 09:00');
		expect(whenWords(at(2026, 6, 11, 9, 0), NOW, false)).toBe('tomorrow at 09:00');
		expect(whenWords(at(2026, 6, 9, 9, 0), NOW, false)).toBe('yesterday at 09:00');
		expect(whenWords(at(2026, 6, 15, 9, 0), NOW, false)).toBe('on Monday at 09:00');
		expect(whenWords(at(2026, 12, 3, 14, 0), NOW, false)).toBe('on 3 Dec at 14:00');
	});
});

describe('when a run ran', () => {
	it('gives the time today, then yesterday, then the date', () => {
		expect(runTime(at(2026, 6, 10, 7, 5), NOW, false)).toBe('07:05');
		expect(runTime(at(2026, 6, 9, 9, 0), NOW, true)).toBe('Yesterday 9:00 AM');
		expect(runTime(at(2026, 6, 1, 9, 0), NOW, false)).toBe('1 Jun 09:00');
	});
});

describe('the rail row', () => {
	it('puts the bot ahead of the rule', () => {
		expect(ruleLine({ bot_name: 'Reed', rule_text: 'Weekdays at 09:00' })).toBe('Reed, weekdays at 09:00');
		expect(ruleLine({ bot_name: 'Fern', rule_text: 'Once on 3 Dec at 14:00' })).toBe('Fern, once on 3 Dec at 14:00');
		expect(ruleLine({ bot_name: 'Fern', rule_text: 'Mon, Wed and Fri at 07:30' })).toBe('Fern, Mon, Wed and Fri at 07:30');
		expect(ruleLine({ bot_name: 'Fern', rule_text: 'Tuesdays at 18:00' })).toBe('Fern, Tuesdays at 18:00');
	});

	it('shows the run while it needs showing, else paused, else when it next runs', () => {
		expect(rowFact(schedule(), NOW, false)).toEqual({ text: 'Tomorrow 09:00', tone: '' });
		expect(rowFact(schedule({ row: row('thinking') }), NOW, false)).toEqual({ text: 'thinking', tone: 'live' });
		expect(rowFact(schedule({ row: row('waiting') }), NOW, false)).toEqual({ text: 'waiting on you', tone: 'waiting' });
		expect(rowFact(schedule({ row: row('error') }), NOW, false)).toEqual({ text: 'stuck', tone: 'stuck' });
		expect(rowFact(schedule({ row: row('done') }), NOW, false)).toEqual({ text: 'done', tone: 'done' });
		expect(rowFact(schedule({ row: row('idle'), paused: true, next_due_ms: null }), NOW, false)).toEqual({
			text: 'paused',
			tone: ''
		});
		// An older run waiting on the person shows ahead of a newer one that finished.
		expect(rowFact(schedule({ row: row('done'), awake: [row('waiting', 'r0')] }), NOW, false).text).toBe('waiting on you');
		expect(rowFact(schedule({ done: true, next_due_ms: null, last_ran_ms: NOW }), NOW, false).text).toBe('ran once');
	});

	it('is bold only when a run needs the person', () => {
		expect(scheduleNeedsYou(schedule())).toBe(false);
		expect(scheduleNeedsYou(schedule({ row: row('thinking') }))).toBe(false);
		expect(scheduleNeedsYou(schedule({ row: row('waiting') }))).toBe(true);
		expect(scheduleNeedsYou(schedule({ row: row('done') }))).toBe(true);
		expect(scheduleNeedsYou(schedule({ row: row('idle'), awake: [row('error', 'r0')] }))).toBe(true);
	});

	it('a closed heading counts every run that needs the person or is under way', () => {
		const views = [schedule({ row: row('waiting') }), schedule({ row: row('thinking'), awake: [row('done', 'r0')] }), schedule()];
		expect(schedulesAttention(views)).toEqual([
			{ text: '1 waiting', tone: 'waiting' },
			{ text: '1 working', tone: 'live' },
			{ text: '1 done', tone: 'done' }
		]);
	});
});

describe('where things stand', () => {
	it('says when it ran and when it runs next', () => {
		expect(standing(schedule({ last_ran_ms: at(2026, 6, 10, 9, 0), next_due_ms: at(2026, 6, 11, 9, 0) }), at(2026, 6, 10, 12, 0), false)).toBe(
			'Ran today at 09:00. Next run tomorrow at 09:00.'
		);
		expect(standing(schedule(), NOW, false)).toBe("Hasn't run yet. First run tomorrow at 09:00.");
	});

	it('says why it is paused', () => {
		expect(standing(schedule({ paused: true, next_due_ms: null }), NOW, false)).toBe('Paused.');
		expect(standing(schedule({ paused: true, pause_reason: 'The backend is limiting requests.', failures: 3, next_due_ms: null }), NOW, false)).toBe(
			'Paused after failing 3 times in a row.'
		);
	});

	it('says a once has run, or was missed', () => {
		const once = schedule({ done: true, next_due_ms: null, last_ran_ms: at(2026, 12, 3, 14, 0) });
		expect(standing(once, NOW, false)).toBe('Ran once on 3 Dec at 14:00.');
		const missed = schedule({
			done: true,
			next_due_ms: null,
			last: { kind: 'missed', due_ms: at(2026, 6, 9, 14, 0), at_ms: NOW, late: false }
		});
		expect(standing(missed, NOW, false)).toBe('Missed yesterday at 14:00.');
	});
});

describe('how a run ended', () => {
	const run = (ending: RunView['ending'], reason = ''): Pick<RunView, 'ending' | 'reason'> => ({ ending, reason });

	it('has one word for each ending, with the reason where there is one', () => {
		expect(endingWords(run('working'))).toBe('Working');
		expect(endingWords(run('waiting'))).toBe('Waiting on you');
		expect(endingWords(run('finished'))).toBe('Done');
		expect(endingWords(run('stuck', 'The backend is limiting requests.'))).toBe('Stuck: The backend is limiting requests.');
		expect(endingWords(run('stopped'))).toBe('Stopped');
		expect(endingWords(run('skipped', 'the last run was still going.'))).toBe('Skipped: the last run was still going.');
		expect(endingWords(run('missed'))).toBe('Missed');
	});

	it('says when a run ran late and when it was due', () => {
		const late = { late: true, ending: 'finished' as const, due_ms: at(2026, 6, 10, 9, 0), at_ms: at(2026, 6, 10, 11, 0) };
		expect(lateWords(late, false)).toBe('Ran late, due 09:00');
		expect(lateWords({ ...late, due_ms: at(2026, 6, 9, 9, 0) }, false)).toBe('Ran late, due yesterday 09:00');
		expect(lateWords({ ...late, due_ms: at(2026, 6, 5, 9, 0) }, false)).toBe('Ran late, due 5 Jun 09:00');
		expect(lateWords({ ...late, late: false }, false)).toBe(null);
		expect(lateWords({ ...late, ending: 'missed' }, false)).toBe(null);
	});

	it('asks once before deleting, counting the runs', () => {
		expect(deleteQuestion('Morning build check', 12)).toBe('Delete Morning build check and its 12 runs?');
		expect(deleteQuestion('Morning build check', 1)).toBe('Delete Morning build check and its run?');
		expect(deleteQuestion('Morning build check', 0)).toBe('Delete Morning build check?');
	});

	it('says when a list leaves the older runs out', () => {
		expect(newestLine(200, 5000)).toBe('Only the newest 200 of 5,000 runs are listed.');
		expect(newestLine(1200, 5000)).toBe('Only the newest 1,200 of 5,000 runs are listed.');
	});
});

describe('the dialog', () => {
	const ready = (patch: Partial<ScheduleDraft> = {}): ScheduleDraft => ({
		...blankDraft('reed', NOW),
		name: 'Morning build check',
		message: 'Check the build.',
		...patch
	});

	it('starts on weekdays at nine, with a Once on the next whole hour', () => {
		const draft = blankDraft('reed', NOW);
		expect(draft.choice).toBe('weekdays');
		expect(draft.time).toBe('09:00');
		expect(draft.date).toBe('2026-06-10');
		expect(draft.catchUp).toBe('run_late');
	});

	it('turns each choice into the rule the core takes', () => {
		expect(repeatOf(ready())).toEqual({ repeat: { kind: 'weekdays', at: { hour: 9, minute: 0 } } });
		expect(repeatOf(ready({ choice: 'daily', time: '07:05' }))).toEqual({ repeat: { kind: 'daily', at: { hour: 7, minute: 5 } } });
		expect(repeatOf(ready({ choice: 'days', days: [5, 1] }))).toEqual({
			repeat: { kind: 'days', days: [1, 5], at: { hour: 9, minute: 0 } }
		});
		expect(repeatOf(ready({ choice: 'hours', everyHours: 3, minutePast: 15 }))).toEqual({ repeat: { kind: 'hours', every: 3, minute: 15 } });
		expect(repeatOf(ready({ choice: 'minutes', everyMinutes: 30 }))).toEqual({ repeat: { kind: 'minutes', every: 30 } });
		expect(repeatOf(ready({ choice: 'once', date: '2026-12-03', time: '14:00' }))).toEqual({
			repeat: { kind: 'once', on: { year: 2026, month: 12, day: 3 }, at: { hour: 14, minute: 0 } }
		});
	});

	it('says what is missing before it can create, one thing at a time', () => {
		const due = at(2026, 6, 10, 9, 0);
		expect(whyNot(ready(), due)).toBe(null);
		expect(whyNot(ready({ bot: '' }), due)).toBe('Choose a bot.');
		expect(whyNot(ready({ name: '  ' }), due)).toBe('Give it a name.');
		expect(whyNot(ready({ name: 'x'.repeat(61) }), due)).toBe('A name can be at most 60 characters.');
		expect(whyNot(ready({ name: 'x'.repeat(60) }), due)).toBe(null);
		expect(whyNot(ready({ message: '' }), due)).toBe('Write the message to send.');
		expect(whyNot(ready({ message: 'm'.repeat(20_001) }), due)).toBe('A message can be at most 20,000 characters.');
		expect(whyNot(ready({ time: '' }), due)).toBe('Choose a time.');
		expect(whyNot(ready({ choice: 'days', days: [] }), due)).toBe('Choose at least one day.');
		expect(whyNot(ready({ choice: 'minutes', everyMinutes: 4 }), due)).toBe('The shortest is 5 minutes.');
		expect(whyNot(ready({ choice: 'minutes', everyMinutes: 721 }), due)).toBe(
			'The longest is 720 minutes. For longer, use every few hours.'
		);
		expect(whyNot(ready({ choice: 'minutes', everyMinutes: 7.5 }), due)).toBe('Choose how many minutes.');
		expect(whyNot(ready({ choice: 'hours', everyHours: 25 }), due)).toBe('Choose every 1 to 24 hours.');
		expect(whyNot(ready({ choice: 'once', date: '2027-02-29' }), due)).toBe('Choose a date.');
		expect(whyNot(ready({ choice: 'once', date: '2026-06-01' }), null)).toBe("Choose a time that hasn't passed yet.");
	});

	it('says when it would first run', () => {
		expect(nextRunLine(at(2026, 6, 11, 9, 0), NOW, false)).toBe('Next run tomorrow at 09:00.');
		expect(nextRunLine(null, NOW, false)).toBe('That time has passed.');
		expect(nextRunLine(undefined, NOW, false)).toBe('');
	});

	it('opens a schedule for editing with its own fields', () => {
		const once = schedule({ repeat: { kind: 'once', on: { year: 2026, month: 12, day: 3 }, at: { hour: 14, minute: 5 } }, catch_up: 'skip' });
		const draft = draftOf(once, NOW);
		expect([draft.choice, draft.date, draft.time, draft.catchUp, draft.name]).toEqual([
			'once',
			'2026-12-03',
			'14:05',
			'skip',
			'Morning build check'
		]);
		const hours = draftOf(schedule({ repeat: { kind: 'hours', every: 4, minute: 30 } }), NOW);
		expect([hours.choice, hours.everyHours, hours.minutePast]).toEqual(['hours', 4, 30]);
	});
});
