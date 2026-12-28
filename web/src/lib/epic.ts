// Pure helpers for the epic page: the decisions its status strip names.
// Readiness and blocking come from server data only (kb/ADR-0027 R1/R3).
import type { Epic, EpicClosing, RequiredDecision, StoryWithReadiness } from '#lib/api/types.ts';
import type { PickerOption } from '#lib/picker.ts';
import { blocking } from '#lib/decisions.ts';

/** The blocking decisions on the epic itself, then those on its initiative (which hold up every epic under it), each
 *  named by the item it holds up. `underInitiative` is `GET /decisions?initiative=`: every decision under the initiative,
 *  so only those on the initiative itself are kept (the epic's own come from `onEpic`, other epics' are not this page's). */
export function epicStripDecisions(
	onEpic: RequiredDecision[],
	underInitiative: RequiredDecision[],
	epic: Pick<Epic, 'key' | 'title' | 'initiative'>,
	initiativeTitle: string | null
): { onTitle: string }[] {
	const own = blocking(onEpic.filter((d) => d.on === epic.key)).map(() => ({ onTitle: epic.title }));
	const ini = epic.initiative;
	if (!ini) return own;
	const above = blocking(underInitiative.filter((d) => d.on === ini)).map(() => ({ onTitle: initiativeTitle ?? ini }));
	return [...own, ...above];
}

/** Whether the page's two-minute refetch has work: an open decision with a record to check on the epic, one of its
 *  stories, or its initiative itself. `underInitiative` also holds sibling epics' decisions, which are not this page's.
 *  An epic under no initiative has no initiative list, so its stories' decisions are not known here. */
export function pollsChecks(
	onEpic: RequiredDecision[],
	underInitiative: RequiredDecision[],
	epic: Pick<Epic, 'key' | 'initiative'>,
	stories: StoryWithReadiness[]
): boolean {
	const mine = new Set([epic.key, ...stories.map((s) => s.story.key)]);
	if (epic.initiative) mine.add(epic.initiative);
	return [...onEpic, ...underInitiative].some((d) => mine.has(d.on) && !!d.record && !d.closed);
}

/** How an epic was closed, in a few words: `completed`, `dropped` or `merged into <key>` (GRA-570). */
export function closedWords(c: EpicClosing): string {
	return c.resolution === 'merged' ? `merged into ${c.merged_into}` : c.resolution;
}

/** The epics a picker or a filter offers: the open ones. A closed epic (GRA-570) takes no story and is found by key. */
export function openEpics(epics: Epic[]): Epic[] {
	return epics.filter((e) => !e.closed);
}

/** A story's Epic picker (GRA-570): the open epics, and its own epic marked "(closed)" when that one is closed, since
 *  keeping it changes nothing. */
export function epicOptions(epics: readonly Epic[], current?: string | null): readonly PickerOption[] {
	return epics
		.filter((e) => !e.closed || e.key === current)
		.map((e) => ({ value: e.key, label: `${e.key} ${e.title}${e.closed ? ' (closed)' : ''}` }));
}
