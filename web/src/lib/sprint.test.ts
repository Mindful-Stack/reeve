import { describe, expect, it } from 'vitest';
import type { GoalProgress, SprintCounts, Sprints } from '#lib/api/types.ts';
import { activity, goal, goalInitiative, sprint, sprintView } from '#lib/test/fixtures.ts';
import words from './promise.fixture.json';
import {
	ACTIVITY_CAP,
	leftOutCounts,
	leftOutSince,
	leftOutText,
	promisesHeading,
	blockedText,
	confidenceLabel,
	confidenceTone,
	countsDiffer,
	goalFilter,
	goalHolds,
	goalOptionLabel,
	initiativeTag,
	nowThen,
	nudgeStillDue,
	RULE,
	shouldNudge,
	SPRINT_SKIP,
	skipOnSprint,
	sprintEnds,
	truncate,
	upkeepText,
	upkeepTextAt,
	verdictLabel,
	warningText
} from './sprint.ts';

describe('shouldNudge', () => {
	const story = (delivery: string, goals: unknown[] = []) => ({ delivery, goals }) as never;
	it('nudges a start from todo or done that serves no goal while a sprint is active', () => {
		expect(shouldNudge('todo', story('in_progress'), true)).toBe(true);
		expect(shouldNudge('done', story('testing'), true)).toBe(true);
	});
	it('stays quiet for moves between active states, moves into done, served stories, or no active sprint', () => {
		expect(shouldNudge('in_progress', story('in_review'), true)).toBe(false);
		expect(shouldNudge('in_progress', story('done'), true)).toBe(false);
		expect(shouldNudge('todo', story('in_progress', [{ id: 1 }]), true)).toBe(false);
		expect(shouldNudge('todo', story('in_progress'), false)).toBe(false);
		expect(shouldNudge('todo', story('done'), true)).toBe(false);
		expect(shouldNudge('done', story('todo'), true)).toBe(false);
	});
});

describe('upkeepText', () => {
	it('reads as a count of completions with the reference line, never a verdict', () => {
		expect(upkeepText({ completed: 24, upkeep_completed: 7 }, 20)).toBe(
			'7 of 24 completed stories were upkeep (29%; team line 20%)'
		);
		expect(upkeepText({ completed: 0, upkeep_completed: 0 }, 20)).toBe('nothing completed yet (team line 20%)');
	});
});

describe('countsDiffer', () => {
	const g = (goal_id: number, over: Partial<GoalProgress> = {}): GoalProgress => ({
		goal_id,
		completed: 2,
		in_flight: 1,
		todo: 3,
		in_review: 4,
		blocked_decisions: 5,
		...over
	});
	const c = (over: Partial<SprintCounts> = {}): SprintCounts => ({
		goals: [g(1), g(2)],
		completed: 2,
		upkeep_completed: 1,
		...over
	});

	it('is false for equal counts and for a missing entry', () => {
		expect(countsDiffer(c(), c())).toBe(false);
		expect(countsDiffer(c(), null)).toBe(false);
	});
	it('sees a changed total completed', () => {
		expect(countsDiffer(c({ completed: 3 }), c())).toBe(true);
	});
	it('sees a changed upkeep_completed', () => {
		expect(countsDiffer(c({ upkeep_completed: 2 }), c())).toBe(true);
	});
	it.each(['completed', 'in_flight', 'todo', 'in_review'] as const)('sees a changed goal %s', (field) => {
		expect(countsDiffer(c({ goals: [g(1, { [field]: 9 }), g(2)] }), c())).toBe(true);
	});
	it('ignores blocked_decisions, a live measure', () => {
		expect(countsDiffer(c({ goals: [g(1, { blocked_decisions: 0 }), g(2, { blocked_decisions: 9 })] }), c())).toBe(false);
	});
	it('ignores the order of goals and of keys', () => {
		const reordered = {
			upkeep_completed: 1,
			completed: 2,
			goals: [g(2), { blocked_decisions: 5, in_review: 4, todo: 3, in_flight: 1, completed: 2, goal_id: 1 }]
		};
		expect(countsDiffer(c(), reordered)).toBe(false);
	});
	it('sees a goal on one side only', () => {
		expect(countsDiffer(c({ goals: [g(1)] }), c())).toBe(true);
		expect(countsDiffer(c(), c({ goals: [g(1)] }))).toBe(true);
	});
	it('sees a different goal id at the same count', () => {
		expect(countsDiffer(c({ goals: [g(1), g(3)] }), c())).toBe(true);
	});
});

it('states the membership rule in one sentence', () => {
	expect(RULE).toBe('Counts the work completed in this sprint; work started but not finished shows as in flight.');
});

it('labels confidence', () => {
	expect(confidenceLabel('at_risk')).toBe('at risk');
});

describe('truncate', () => {
	it('keeps text within the limit and cuts longer text to the limit with an ellipsis', () => {
		expect(truncate('Ship the import', 40)).toBe('Ship the import');
		expect(truncate('a'.repeat(40), 40)).toBe('a'.repeat(40));
		const cut = truncate('a'.repeat(41), 40);
		expect(cut).toBe(`${'a'.repeat(39)}…`);
		expect(cut.length).toBe(40);
	});
});

describe('confidenceTone', () => {
	it('maps a recorded confidence to a dot tone, and none to muted', () => {
		expect(confidenceTone('on_track')).toBe('ready');
		expect(confidenceTone('at_risk')).toBe('warn');
		expect(confidenceTone('off_track')).toBe('danger');
		expect(confidenceTone(null)).toBe('muted');
		expect(confidenceTone(undefined)).toBe('muted');
	});
});

describe('nudgeStillDue', () => {
	const story = (delivery: string, goals: unknown[] = []) => ({ delivery, goals }) as never;
	it('holds while the story is in active work and serves no goal', () => {
		expect(nudgeStillDue(story('in_progress'))).toBe(true);
		expect(nudgeStillDue(story('testing'))).toBe(true);
		expect(nudgeStillDue(story('in_progress', [{ id: 1 }]))).toBe(false);
		expect(nudgeStillDue(story('todo'))).toBe(false);
		expect(nudgeStillDue(story('done'))).toBe(false);
	});
});

describe('goalFilter', () => {
	it('reads a goal of the active sprint, any or none; anything else, or no active sprint, filters nothing', () => {
		expect(goalFilter('1', [1, 2])).toBe(1);
		expect(goalFilter('none', [1, 2])).toBe('none');
		expect(goalFilter('any', [1, 2])).toBe('any');
		// An active sprint with no goals still has the filter: every story is upkeep, and `any` shows none of them.
		expect(goalFilter('any', [])).toBe('any');
		expect(goalFilter('99', [1, 2])).toBeNull();
		expect(goalFilter('x', [1, 2])).toBeNull();
		expect(goalFilter(null, [1, 2])).toBeNull();
		expect(goalFilter('1', null)).toBeNull();
		expect(goalFilter('none', null)).toBeNull();
		expect(goalFilter('any', null)).toBeNull();
	});
});

describe('goalOptionLabel', () => {
	it('is the full outcome, with the confidence as a suffix only when the goal is at risk or off track', () => {
		const long = 'Ship the importer for every team that still plans in the old tracker';
		expect(goalOptionLabel(goal({ outcome: long, confidence: null }))).toBe(long);
		expect(goalOptionLabel(goal({ outcome: 'Ship it', confidence: 'on_track' }))).toBe('Ship it');
		expect(goalOptionLabel(goal({ outcome: 'Ship it', confidence: 'at_risk' }))).toBe('Ship it (at risk)');
		expect(goalOptionLabel(goal({ outcome: 'Ship it', confidence: 'off_track' }))).toBe('Ship it (off track)');
	});
});

describe('nowThen', () => {
	it('shows one number unless the value at close differs, then both', () => {
		expect(nowThen(4, undefined)).toBe('4');
		expect(nowThen(4, 4)).toBe('4');
		expect(nowThen(4, 3)).toBe('now 4 · at close 3');
		expect(nowThen(0, 1)).toBe('now 0 · at close 1');
	});
});

it('says how many decisions block, in the singular for one', () => {
	expect(blockedText(1)).toBe('blocked by 1 decision');
	expect(blockedText(0)).toBe('blocked by 0 decisions');
	expect(blockedText(3)).toBe('blocked by 3 decisions');
});

it('labels verdicts and warnings as the CLI does', () => {
	expect(verdictLabel('partly_met')).toBe('partly met');
	expect(verdictLabel('missed')).toBe('missed');
	expect(warningText('more_than_three_goals')).toBe('more than three goals thins focus');
	expect(warningText('no_goals')).toBe('the sprint has no goals');
});

describe('upkeepTextAt', () => {
	it('reads as upkeepText unless a total changed since close, then the now sentence with the at-close figures in one parenthesis', () => {
		const now = { completed: 6, upkeep_completed: 2 };
		expect(upkeepTextAt(now, null, 20)).toBe(upkeepText(now, 20));
		expect(upkeepTextAt(now, { completed: 6, upkeep_completed: 2 }, 20)).toBe(upkeepText(now, 20));
		expect(upkeepTextAt(now, { completed: 5, upkeep_completed: 2 }, 20)).toBe(
			'2 of 6 completed stories were upkeep (at close: 2 of 5) · team line 20%'
		);
		expect(upkeepTextAt(now, { completed: 6, upkeep_completed: 3 }, 20)).toBe(
			'2 of 6 completed stories were upkeep (at close: 3 of 6) · team line 20%'
		);
		expect(upkeepTextAt({ completed: 0, upkeep_completed: 0 }, { completed: 1, upkeep_completed: 1 }, 20)).toBe(
			'0 of 0 completed stories were upkeep (at close: 1 of 1) · team line 20%'
		);
	});
});

// The heading rows live in promise.fixture.json, which the CLI's sprint view heading (crates/reeve/src/promise.rs)
// reads too.
const headingRows = words.promisesHeading as { label: string; after: string | null; ends_on: string; text: string }[];

describe('a closed sprint\'s promise dates', () => {
	it('has heading rows', () => expect(headingRows.length).toBeGreaterThan(0));
	it.each(headingRows.map((r) => [r.label, r] as const))('promisesHeading: %s', (_, r) =>
		expect(promisesHeading(r.after, r.ends_on)).toBe(r.text)
	);
});

describe('sprintEnds', () => {
	const sprints = (activeEnds: string | null, draftEnds: string | null, today: string | null): Sprints => ({
		active: activeEnds ? sprintView(sprint({ ends_on: activeEnds })) : null,
		draft: draftEnds ? sprint({ id: 2, state: 'draft', ends_on: draftEnds }) : null,
		closed: [],
		today
	});
	it('offers both ends from today on, labelled with the day', () => {
		expect(sprintEnds(sprints('2026-11-17', '2026-12-01', '2026-11-12'))).toEqual([
			{ shortcut: 'this_sprint', label: 'End of this sprint (17 Nov)', ends: '2026-11-17' },
			{ shortcut: 'next_sprint', label: 'End of next sprint (1 Dec)', ends: '2026-12-01' }
		]);
	});
	it('offers an end on today itself, never a past one, and none while today is unknown', () => {
		expect(sprintEnds(sprints('2026-11-12', null, '2026-11-12')).map((x) => x.shortcut)).toEqual(['this_sprint']);
		expect(sprintEnds(sprints('2026-11-10', null, '2026-11-12'))).toEqual([]);
		expect(sprintEnds(sprints('2026-11-17', '2026-12-01', null))).toEqual([]);
		expect(sprintEnds(null)).toEqual([]);
	});
});

describe('initiativeTag', () => {
	it('names the first initiative and counts the rest', () => {
		expect(initiativeTag([goalInitiative('ABC-1')], 'Now')).toEqual({ text: 'ABC-1 Now', warn: false, label: 'Initiative ABC-1, Now' });
		expect(initiativeTag([goalInitiative('ABC-1'), goalInitiative('ABC-2')], 'Now').text).toBe('ABC-1 Now +1');
	});
	it('warns when any initiative is outside the first bucket, the first included or not', () => {
		const later = goalInitiative('ABC-5', { horizon: 'Later', in_first_bucket: false });
		expect(initiativeTag([later], 'Now')).toEqual({ text: 'ABC-5 Later', warn: true, label: 'Initiative ABC-5, Later, not in Now' });
		// The first is in the bucket, the second is not: the row still warns.
		expect(initiativeTag([goalInitiative('ABC-1'), later], 'Now')).toEqual({
			text: 'ABC-1 Now +1',
			warn: true,
			label: 'Initiative ABC-1, Now, and 1 more, not all in Now'
		});
	});
	it('says none when every one of several is outside the first bucket', () => {
		const out = (k: string) => goalInitiative(k, { horizon: 'Later', in_first_bucket: false });
		expect(initiativeTag([out('ABC-5'), out('ABC-6')], 'Now')).toEqual({
			text: 'ABC-5 Later +1',
			warn: true,
			label: 'Initiative ABC-5, Later, and 1 more, none in Now'
		});
	});
	it('says no initiative, as a warning only when a bucket is configured', () => {
		expect(initiativeTag([], 'Now')).toEqual({ text: 'no initiative', warn: true, label: 'No initiative' });
		expect(initiativeTag([], null)).toEqual({ text: 'no initiative', warn: false, label: 'No initiative' });
	});
	it('never warns without a configured bucket', () => {
		const any = goalInitiative('ABC-5', { horizon: 'Later', in_first_bucket: false });
		expect(initiativeTag([any], null).warn).toBe(false);
	});
});

describe('skipOnSprint', () => {
	// What would go red: a list that drops one of the page-neutral actions, or that grows a page-changing one.
	it('skips exactly the comment, withdrawn ask, attachment, urgent-mark and pull-request status actions', () => {
		expect([...SPRINT_SKIP]).toEqual(['commented', 'ask_withdrawn', 'comment_edited', 'comment_removed', 'attachment_added', 'attachment_removed', 'urgent_marked', 'urgent_renewed', 'urgent_cleared', 'pr_updated']);
		for (const action of SPRINT_SKIP) expect(skipOnSprint({ action }), action).toBe(true);
	});
	it('never skips an action that can change the page, nor one it does not know', () => {
		for (const action of ['created', 'edited', 'goal_linked', 'goal_unlinked', 'moved', 'required', 'discovery_marked', 'promised', 'promise_cleared', 'opened', 'closed', 'pr_linked', 'frobnicated'])
			expect(skipOnSprint({ action }), action).toBe(false);
	});
});

describe('goalHolds', () => {
	it("words the count by its scope, the goal's, never the queue's bare count", () => {
		expect(goalHolds(1)).toBe("holds 1 of this goal's stories");
		expect(goalHolds(3)).toBe("holds 3 of this goal's stories");
		expect(goalHolds(0)).toBe("holds 0 of this goal's stories");
	});
});

describe('left-out counts', () => {
	const opened = (id: number, left_out: number[]) => activity({ id, entity_type: 'sprint', entity_key: String(id), action: 'opened', payload: { starts_on: '2026-11-03', ends_on: '2026-11-17', next_draft: 9, left_out } });

	it('reads since the oldest draft goal, and not at all without one', () => {
		expect(leftOutSince([goal({ id: 1, created_at: '2026-11-10T09:00:00Z' }), goal({ id: 2, created_at: '2026-11-03T12:00:00Z' })])).toBe('2026-11-03T12:00:00Z');
		expect(leftOutSince([])).toBeNull();
	});

	// RFC 3339 strings with and without a fraction mis-order as strings ('.' sorts before 'Z'): the instants decide.
	it('picks the earlier of two goals in the same second that differ only by a fraction', () => {
		const whole = goal({ id: 1, created_at: '2026-11-03T09:00:00Z' });
		const half = goal({ id: 2, created_at: '2026-11-03T09:00:00.500Z' });
		expect(leftOutSince([whole, half])).toBe('2026-11-03T09:00:00Z');
		expect(leftOutSince([half, whole])).toBe('2026-11-03T09:00:00Z');
	});

	// Distinguishes counting entries from counting ids: goal 5 appears in three entries, goal 6 in one, goal 7 in none
	// although an opening left others out after it was created.
	it('counts the openings whose left_out names each goal, 0, 1 and 3, and omits a goal never left out', () => {
		const goals = [goal({ id: 5 }), goal({ id: 6 }), goal({ id: 7 })];
		const entries = [opened(30, [5]), opened(31, [5, 6]), opened(32, [5, 8]), opened(33, [8])];
		expect(leftOutCounts(goals, entries)).toEqual(new Map([[5, 3], [6, 1]]));
		expect(leftOutCounts(goals, [])).toEqual(new Map());
	});

	it('ignores an entry whose payload names no ids (an older or malformed entry)', () => {
		expect(leftOutCounts([goal({ id: 5 })], [activity({ action: 'opened', payload: {} }), activity({ action: 'opened', payload: { left_out: 'x' } })])).toEqual(new Map());
	});

	// A full answer may miss older openings (the route has no cursor): no count rather than a short one.
	it('gives no counts for a saturated answer', () => {
		const entries = Array.from({ length: ACTIVITY_CAP }, (_, i) => opened(i + 1, [5]));
		expect(ACTIVITY_CAP).toBe(500);
		expect(leftOutCounts([goal({ id: 5 })], entries)).toBeNull();
		expect(leftOutCounts([goal({ id: 5 })], entries.slice(1))).toEqual(new Map([[5, 499]]));
	});

	it('says the full sentence', () => {
		expect(leftOutText(1)).toBe('Left out of 1 earlier sprint');
		expect(leftOutText(3)).toBe('Left out of 3 earlier sprints');
	});
});
