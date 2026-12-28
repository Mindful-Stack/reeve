import type { ActivityEntry, Confidence, Goal, GoalInitiative, GoalProgress, PromiseShortcut, SprintCounts, SprintWarning, Sprints, Story, Verdict } from '#lib/api/types.ts';
import { dayLabel } from '#lib/format.ts';

/** kb/ADR-0014 R2, shown wherever counts are (the CLI's `MEMBERSHIP_RULE`). */
export const RULE = 'Counts the work completed in this sprint; work started but not finished shows as in flight.';

export const ACTIVE = new Set<Story['delivery']>(['in_progress', 'in_review', 'testing']);

/** The start nudge: a move from todo or done into an active state, while a sprint is active, whose reply
 *  says the story serves no goal. `after` is the server's story from the move's reply, never the card before it. */
export function shouldNudge(from: Story['delivery'], after: Pick<Story, 'delivery' | 'goals'>, sprintActive: boolean): boolean {
	return sprintActive && (from === 'todo' || from === 'done') && ACTIVE.has(after.delivery) && after.goals.length === 0;
}

/** Whether an open nudge still asks a question: after a reload, the story (the server's, as reloaded) is still in an
 *  active state and still serves no goal. Linked meanwhile, or moved on, the bar goes. */
export function nudgeStillDue(s: Pick<Story, 'delivery' | 'goals'>): boolean {
	return ACTIVE.has(s.delivery) && s.goals.length === 0;
}

/** The board's `?goal=` value as a filter: a goal of the active sprint, `'any'` (some goal of it), `'none'` (upkeep),
 *  or null. The values are the server's (`GET /stories?goal=`, kb/ADR-0021). Without an active sprint, or for an id
 *  that is not one of its goals, nothing is filtered: the select that could clear it is not there. */
export function goalFilter(param: string | null, activeGoalIds: number[] | null): number | 'any' | 'none' | null {
	if (!activeGoalIds || !param) return null;
	if (param === 'any' || param === 'none') return param;
	const id = /^\d+$/.test(param) ? Number(param) : NaN;
	return activeGoalIds.includes(id) ? id : null;
}

export function upkeepText(c: Pick<SprintCounts, 'completed' | 'upkeep_completed'>, line: number): string {
	if (c.completed === 0) return `nothing completed yet (team line ${line}%)`;
	const pct = Math.round((100 * c.upkeep_completed) / c.completed);
	return `${c.upkeep_completed} of ${c.completed} completed stories were upkeep (${pct}%; team line ${line}%)`;
}

/** `blocked_decisions` is deliberately absent: it is a live measure, and a closed sprint shows the closed entry's value
 *  only, so a difference in it is not "changed since close" (the CLI's `counts_differ` ignores it too). */
const GOAL_FIELDS = ['completed', 'in_flight', 'todo', 'in_review'] as const satisfies readonly (keyof GoalProgress)[];

/** kb/ADR-0014 R6: show "at close" beside "now" only when they differ; `atClose` is the `closed` entry's counts.
 *  Compares the numbers field by field, goals keyed by `goal_id`: never serialised text, whose key and array order
 *  says nothing about the counts. */
export function countsDiffer(now: SprintCounts, atClose: SprintCounts | null): boolean {
	if (atClose === null) return false;
	if (now.completed !== atClose.completed || now.upkeep_completed !== atClose.upkeep_completed) return true;
	if (now.goals.length !== atClose.goals.length) return true;
	const then = new Map(atClose.goals.map((g) => [g.goal_id, g]));
	return now.goals.some((g) => {
		const t = then.get(g.goal_id);
		return !t || GOAL_FIELDS.some((f) => g[f] !== t[f]);
	});
}

const CONFIDENCE_LABEL: Record<Confidence, string> = {
	on_track: 'on track',
	at_risk: 'at risk',
	off_track: 'off track'
};

export const confidenceLabel = (c: Confidence): string => CONFIDENCE_LABEL[c];

/** A goal's text in the board's Goal select: the whole outcome (two goals may share a prefix, so it is never cut),
 *  then the confidence in parentheses when it is at risk or off track. On track and not recorded add nothing. */
export function goalOptionLabel(g: Pick<Goal, 'outcome' | 'confidence'>): string {
	return g.confidence === 'at_risk' || g.confidence === 'off_track'
		? `${g.outcome} (${confidenceLabel(g.confidence)})`
		: g.outcome;
}

/** `text` cut to at most `max` characters, the last an ellipsis when cut (show the full text as a `title`). */
export function truncate(text: string, max: number): string {
	return text.length <= max ? text : `${text.slice(0, max - 1)}…`;
}

/** A goal's confidence dot tone (the `--ready`, `--warn`, `--danger` tokens); muted when none is recorded. */
export function confidenceTone(c: Confidence | null | undefined): 'ready' | 'warn' | 'danger' | 'muted' {
	return c === 'on_track' ? 'ready' : c === 'at_risk' ? 'warn' : c === 'off_track' ? 'danger' : 'muted';
}

/** A window number in a closed sprint's view: the derived value alone, or both when the `closed` entry's value differs
 *  (kb/ADR-0014 R6; the CLI's `now_then`). */
export function nowThen(now: number, atClose: number | undefined): string {
	return atClose === undefined || atClose === now ? String(now) : `now ${now} · at close ${atClose}`;
}

/** "blocked by 1 decision", "blocked by 3 decisions". */
export const blockedText = (n: number): string => `blocked by ${n} decision${n === 1 ? '' : 's'}`;

const VERDICT_LABEL: Record<Verdict, string> = { met: 'met', partly_met: 'partly met', missed: 'missed' };
export const verdictLabel = (v: Verdict): string => VERDICT_LABEL[v];

const WARNING_TEXT: Record<SprintWarning, string> = {
	no_goals: 'the sprint has no goals',
	more_than_three_goals: 'more than three goals thins focus'
};
/** Advice from the goal count, in the CLI's words. */
export const warningText = (w: SprintWarning): string => WARNING_TEXT[w];

/** The upkeep line of a closed sprint: `upkeepText` while its totals match the `closed` entry's (or there is none),
 *  else the derived sentence first with the totals at close in one parenthesis. */
export function upkeepTextAt(
	now: Pick<SprintCounts, 'completed' | 'upkeep_completed'>,
	atClose: Pick<SprintCounts, 'completed' | 'upkeep_completed'> | null,
	line: number
): string {
	if (!atClose || (atClose.completed === now.completed && atClose.upkeep_completed === now.upkeep_completed))
		return upkeepText(now, line);
	return `${now.upkeep_completed} of ${now.completed} completed stories were upkeep (at close: ${atClose.upkeep_completed} of ${atClose.completed}) · team line ${line}%`;
}

/** The ISO day after `iso` (calendar arithmetic only, no clock). */
function nextDay(iso: string): string {
	const d = new Date(`${iso}T00:00:00Z`);
	d.setUTCDate(d.getUTCDate() + 1);
	return d.toISOString().slice(0, 10);
}

/** kb/ADR-0025 R8: shown under a sprint's promise list, the active sprint's and a closed one's (the CLI's `PROMISE_RULE`). */
export const PROMISE_RULE = 'A promise is to a date: work done after it counts as late, even inside the sprint.';

/** A closed sprint's promise list heading: "Promises due 11–24 Nov" (the day after the previous planned end to this
 *  one's), "Promises due 28 Oct–10 Nov" across months, "Promises due up to 27 Oct" for the first sprint. */
export function promisesHeading(previous: string | null, endsOn: string): string {
	const end = dayLabel(endsOn);
	if (previous == null) return `Promises due up to ${end}`;
	const from = nextDay(previous);
	const sameMonth = from.slice(0, 7) === endsOn.slice(0, 7);
	return `Promises due ${sameMonth ? String(Number(from.slice(8, 10))) : dayLabel(from)}–${end}`;
}

/** A sprint-end shortcut: which end, its words with the day, and the date it fills. */
export type SprintEnd = { shortcut: PromiseShortcut; label: string; ends: string };

/** The sprint-end shortcuts on the server's `today` (`GET /sprints`): the active sprint's end and the draft's, the next
 *  sprint (kb/ADR-0025, kb/ADR-0026), each only when it is today or later (a promise refuses a past date; a past end is
 *  no use as a due date either). None while the sprints or `today` are unknown. The promise dialog and a decision's Due
 *  date offer the same ones. */
export function sprintEnds(sprints: Pick<Sprints, 'active' | 'draft' | 'today'> | null): SprintEnd[] {
	const today = sprints?.today;
	if (!sprints || today == null) return [];
	const ends = [
		['this_sprint', 'End of this sprint', sprints.active?.sprint.ends_on],
		['next_sprint', 'End of next sprint', sprints.draft?.ends_on]
	] as const;
	return ends.flatMap(([shortcut, label, on]) => (on != null && on >= today ? [{ shortcut, label: `${label} (${dayLabel(on)})`, ends: on }] : []));
}

/** A goal's initiative tag on its row: the first initiative its links reach with its horizon, "+n" for the rest, or
 *  "no initiative". It warns when any of them is outside the first bucket, or there is none; never when no bucket is
 *  configured (`firstBucket` null). Display only: a goal may link to any initiative or none (kb/ADR-0014 R3). */
export function initiativeTag(initiatives: GoalInitiative[], firstBucket: string | null): { text: string; warn: boolean; label: string } {
	const [first, ...rest] = initiatives;
	if (!first) return { text: 'no initiative', warn: firstBucket !== null, label: 'No initiative' };
	const warn = firstBucket !== null && initiatives.some((i) => !i.in_first_bucket);
	const more = rest.length ? ` +${rest.length}` : '';
	let label = `Initiative ${first.key}, ${first.horizon}`;
	if (rest.length) label += `, and ${rest.length} more`;
	if (warn) {
		const none = initiatives.every((i) => !i.in_first_bucket);
		label += rest.length ? (none ? `, none in ${firstBucket}` : `, not all in ${firstBucket}`) : `, not in ${firstBucket}`;
	}
	return { text: `${first.key} ${first.horizon}${more}`, warn, label };
}

/** The live entries the sprint page ignores (GRA-649): nothing it shows can change on them. A comment, its edit or
 *  removal (GRA-1054), a withdrawn ask, an attachment, an urgent-mark action (the page shows no urgency, kb/ADR-0024 R7) and a pull-request status
 *  entry. A deny-list, so an action this build does not know still refetches; every (re)connect refetches too
 *  (`onLive`). */
export const SPRINT_SKIP = ['commented', 'ask_withdrawn', 'comment_edited', 'comment_removed', 'attachment_added', 'attachment_removed', 'urgent_marked', 'urgent_renewed', 'urgent_cleared', 'pr_updated'] as const;

const SKIPPED: ReadonlySet<string> = new Set(SPRINT_SKIP);

/** `onLive`'s `skip` for /sprint. */
export const skipOnSprint = (e: Pick<ActivityEntry, 'action'>): boolean => SKIPPED.has(e.action);

/** A gate's count on a goal (GRA-647): the goal's share of what the queue shows for the same item, so worded by its
 *  scope, never as the queue's "holds N stories". */
export const goalHolds = (n: number): string => `holds ${n} of this goal's stories`;

/** The most entries `GET /activity` answers (its `limit` cap); the route has no cursor. */
export const ACTIVITY_CAP = 500;

/** The `since` of the left-out read (GRA-645): the oldest draft goal's `created_at`, as the server sent it, or null
 *  without draft goals, when nothing is read. Compared as parsed instants, not as strings: RFC 3339 strings with and
 *  without a fraction ("…09:00:00Z", "…09:00:00.500Z") do not sort in time order. */
export function leftOutSince(goals: Pick<Goal, 'created_at'>[]): string | null {
	let min: { at: number; s: string } | null = null;
	for (const g of goals) {
		const at = Date.parse(g.created_at);
		if (min === null || at < min.at) min = { at, s: g.created_at };
	}
	return min?.s ?? null;
}

/** The goal ids an `opened` entry's payload left out; none for a payload without a list of numbers. */
function leftOutIds(payload: unknown): number[] {
	const ids = (payload as { left_out?: unknown } | null)?.left_out;
	return Array.isArray(ids) ? ids.filter((x): x is number => typeof x === 'number') : [];
}

/** How many earlier openings left each goal out: the `opened` entries whose `left_out` names it (kb/ADR-0026's
 *  consequences let views count them; planning never reads the log, kb/ADR-0010's observation of 2026-11-04). A goal
 *  never left out has no entry. Null for a saturated answer, which may miss older openings: then no count shows. */
export function leftOutCounts(goals: Pick<Goal, 'id'>[], entries: Pick<ActivityEntry, 'payload'>[]): Map<number, number> | null {
	if (entries.length >= ACTIVITY_CAP) return null;
	const out = new Map<number, number>();
	for (const e of entries) for (const id of new Set(leftOutIds(e.payload))) if (goals.some((g) => g.id === id)) out.set(id, (out.get(id) ?? 0) + 1);
	return out;
}

/** "Left out of 1 earlier sprint", "Left out of 3 earlier sprints". */
export const leftOutText = (n: number): string => `Left out of ${n} earlier sprint${n === 1 ? '' : 's'}`;
