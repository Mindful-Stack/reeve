import type { ItemRef, UrgentMark } from '#lib/api/types.ts';
import { short } from '#lib/format.ts';
import { storyHref } from '#lib/drawer.ts';

/** "today" or "N d ago", from the server's `age_days`: the client never reads its own clock for a mark. */
export function age(days: number): string {
	return days === 0 ? 'today' : `${days} d ago`;
}
/** "marked by dana, 2 d ago · 'reason'": who, how long ago and why, never staleness. The compact chips' tooltip
 *  (`urgentLine`) uses this: those surfaces do not show staleness (spec §7). */
export function markedText(mark: UrgentMark): string {
	const parts = [`marked by ${short(mark.by)}, ${age(mark.age_days)}`];
	if (mark.reason) parts.push(`'${mark.reason}'`);
	return parts.join(' · ');
}
/** `markedText`, then "· stale" for a stale mark that is not a done story's (kb/ADR-0024 R4). Only for the views that
 *  offer the stale mark's actions: `UrgentLine`'s own span and the war room's why line. */
export function ownMarkText(mark: UrgentMark): string {
	return mark.stale && !mark.done ? `${markedText(mark)} · stale` : markedText(mark);
}
/** The first source that is not the item itself, its title when known, and how many more there are. */
export function via(
	sources: ItemRef[],
	key: string,
	titleOf: (r: ItemRef) => string | undefined
): { ref: ItemRef; title: string | undefined; more: number } | null {
	const others = sources.filter((s) => s.key !== key);
	return others[0] ? { ref: others[0], title: titleOf(others[0]), more: others.length - 1 } : null;
}
/** Where an item's page is; a story opens the drawer over `url`'s page. */
export function itemRoute(r: ItemRef, url: { readonly href: string }): string {
	if (r.item === 'story') return storyHref(url, r.key);
	return `/${r.item === 'initiative' ? 'initiatives' : 'epics'}/${encodeURIComponent(r.key)}`;
}
/** The chip's tooltip: 'Urgent', the own mark without staleness, and where else it comes from. `own` is the item's own
 *  mark when it is among the sources. */
export function urgentLine(
	own: UrgentMark | null | undefined,
	sources: ItemRef[],
	key: string,
	titleOf: (r: ItemRef) => string | undefined
): string {
	const parts: string[] = [];
	if (own && sources.some((s) => s.key === key)) parts.push(markedText(own));
	const v = via(sources, key, titleOf);
	if (v) parts.push(`via ${v.ref.item} ${v.ref.key}${v.title ? ` ${v.title}` : ''}${v.more > 0 ? ` and ${v.more} more` : ''}`);
	return ['Urgent', ...parts].join(' · ');
}
