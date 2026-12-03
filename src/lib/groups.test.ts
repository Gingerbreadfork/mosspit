import { describe, expect, it } from 'vitest';
import type { BotView, GroupView, RunState } from './core/index';
import { arrange, matches, moved, NO_GROUP, sectionOf, waitingLine } from './groups';

function bot(id: string, state: RunState, group: string | null, role = ''): BotView {
	return { id, name: id, title: '', role, state, group } as BotView;
}

const GROUPS: GroupView[] = [
	{ id: 'g1', name: 'Gateway' },
	{ id: 'g2', name: 'Home' }
];

const OPEN = { filter: '', folded: [], selectedId: null };

function ids(bots: BotView[]): string[] {
	return bots.map((b) => b.id);
}

describe('arrange', () => {
	it('lists waiting bots apart and the rest under their groups', () => {
		const bots = [bot('a', 'idle', 'g1'), bot('b', 'waiting', 'g1'), bot('c', 'done', 'g2'), bot('d', 'waiting', null)];
		const rail = arrange(bots, GROUPS, OPEN);
		expect(ids(rail.waiting)).toEqual(['b', 'd']);
		expect(rail.sections.map((s) => [s.id, ids(s.bots)])).toEqual([
			['g1', ['a']],
			['g2', ['c']]
		]);
	});

	it('counts a group\'s waiting bots without listing them under it', () => {
		const [gateway] = arrange([bot('a', 'idle', 'g1'), bot('b', 'waiting', 'g1')], GROUPS, OPEN).sections;
		expect(gateway).toMatchObject({ total: 2, waiting: 1 });
	});

	it('puts stuck bots first, then working, then resting, keeping the given order within each', () => {
		const bots = [
			bot('rest1', 'idle', 'g1'),
			bot('work', 'thinking', 'g1'),
			bot('rest2', 'done', 'g1'),
			bot('stuck', 'error', 'g1'),
			bot('tool', 'tool', 'g1')
		];
		expect(ids(arrange(bots, GROUPS, OPEN).sections[0].bots)).toEqual(['stuck', 'work', 'tool', 'rest1', 'rest2']);
	});

	it('keeps an empty group, and shows no section for bots in no group when there are none', () => {
		const rail = arrange([bot('a', 'idle', 'g1')], GROUPS, OPEN);
		expect(rail.sections.map((s) => s.id)).toEqual(['g1', 'g2']);
		expect(rail.sections[1]).toMatchObject({ total: 0, bots: [] });
	});

	it('puts bots in no group, or in a group that is gone, in the last section', () => {
		const rail = arrange([bot('a', 'idle', null), bot('b', 'idle', 'gone')], GROUPS, OPEN);
		expect(rail.sections.at(-1)).toMatchObject({ id: NO_GROUP, total: 2 });
	});

	it('shows no section for bots in no group while all of them are waiting', () => {
		const rail = arrange([bot('a', 'waiting', null)], GROUPS, OPEN);
		expect(rail.sections.map((s) => s.id)).toEqual(['g1', 'g2']);
	});

	it('keeps the section for no group when asked, even with nothing in it', () => {
		expect(arrange([], GROUPS, { ...OPEN, keepNoGroup: true }).sections.at(-1)?.id).toBe(NO_GROUP);
	});

	it('hides a folded group\'s bots and says what they are doing', () => {
		const bots = [bot('a', 'thinking', 'g1'), bot('b', 'error', 'g1'), bot('c', 'idle', 'g1')];
		const [gateway] = arrange(bots, GROUPS, { ...OPEN, folded: ['g1'] }).sections;
		expect(gateway.folded).toBe(true);
		expect(gateway.bots).toEqual([]);
		expect(gateway.summary.map((s) => s.text)).toEqual(['1 working', '1 stuck']);
	});

	it('still shows the bot on screen in a folded group, and leaves it out of the summary', () => {
		const bots = [bot('a', 'thinking', 'g1'), bot('b', 'idle', 'g1')];
		const [gateway] = arrange(bots, GROUPS, { ...OPEN, folded: ['g1'], selectedId: 'a' }).sections;
		expect(ids(gateway.bots)).toEqual(['a']);
		expect(gateway.summary).toEqual([]);
	});

	it('never hides a waiting bot in a folded group', () => {
		const rail = arrange([bot('a', 'waiting', 'g1')], GROUPS, { ...OPEN, folded: ['g1'] });
		expect(ids(rail.waiting)).toEqual(['a']);
	});

	it('shows what a search finds in a folded group, and drops groups with nothing found', () => {
		const bots = [bot('reed', 'idle', 'g1'), bot('wren', 'idle', 'g2')];
		const rail = arrange(bots, GROUPS, { filter: 'reed', folded: ['g1'], selectedId: null });
		expect(rail.sections.map((s) => [s.id, s.folded, ids(s.bots)])).toEqual([['g1', false, ['reed']]]);
	});

	it('drops a group whose found bots are all listed as waiting', () => {
		const bots = [bot('reed', 'waiting', 'g1'), bot('wren', 'idle', 'g2')];
		const rail = arrange(bots, GROUPS, { ...OPEN, filter: 'reed' });
		expect(ids(rail.waiting)).toEqual(['reed']);
		expect(rail.sections).toEqual([]);
	});

	it('finds every bot of a group by the group\'s name', () => {
		const bots = [bot('reed', 'idle', 'g1'), bot('sedge', 'waiting', 'g1'), bot('wren', 'idle', 'g2')];
		const rail = arrange(bots, GROUPS, { ...OPEN, filter: 'gate' });
		expect(ids(rail.waiting)).toEqual(['sedge']);
		expect(rail.sections.map((s) => ids(s.bots))).toEqual([['reed']]);
	});
});

describe('matches', () => {
	it('finds a bot by name, role or task, whatever the case', () => {
		const b = { ...bot('Reed', 'idle', null, 'Fixes flaky tests'), title: 'Reconnect' };
		expect(matches(b, [], 'REED')).toBe(true);
		expect(matches(b, [], 'flaky')).toBe(true);
		expect(matches(b, [], 'reconn')).toBe(true);
		expect(matches(b, [], 'garden')).toBe(false);
	});
});

describe('sectionOf', () => {
	it('is the bot\'s group, or none when the group is gone', () => {
		expect(sectionOf({ group: 'g1' }, GROUPS)).toBe('g1');
		expect(sectionOf({ group: 'gone' }, GROUPS)).toBe(NO_GROUP);
		expect(sectionOf({ group: null }, GROUPS)).toBe(NO_GROUP);
	});
});

describe('waitingLine', () => {
	it('names the group ahead of the role', () => {
		expect(waitingLine(bot('a', 'waiting', 'g1', 'Fixes flaky tests'), GROUPS)).toBe('Gateway · Fixes flaky tests');
	});

	it('is the role alone for a bot in no group, and the group alone for one with no role', () => {
		expect(waitingLine(bot('a', 'waiting', null, 'Fixes flaky tests'), GROUPS)).toBe('Fixes flaky tests');
		expect(waitingLine(bot('a', 'waiting', 'g2'), GROUPS)).toBe('Home');
	});
});

describe('moved', () => {
	const order = ['a', 'b', 'c', 'd'];

	it('moves one up or down to the place it was dropped at', () => {
		expect(moved(order, 'c', 0)).toEqual(['c', 'a', 'b', 'd']);
		expect(moved(order, 'a', 3)).toEqual(['b', 'c', 'a', 'd']);
		expect(moved(order, 'a', 4)).toEqual(['b', 'c', 'd', 'a']);
	});

	it('leaves the order alone when dropped beside itself or when the id is unknown', () => {
		expect(moved(order, 'b', 1)).toEqual(order);
		expect(moved(order, 'b', 2)).toEqual(order);
		expect(moved(order, 'x', 0)).toEqual(order);
	});
});
