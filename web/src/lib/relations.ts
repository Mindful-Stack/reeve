// web/src/lib/relations.ts: the rules behind components/Relations.svelte (kb/ADR-0031). How a link reads is the
// server's: `label` on a link, and the name table (`GET /config`'s `item_link_names`) for the Add form and an activity
// entry, or the names this client was built with for a server that sends no table. Everything decided here depends on
// `type` and `direction` only, never on that text.
import type { ItemLink, ItemLinkDirection, ItemLinkName, ItemLinkType, ItemType, LinkedItem } from '#lib/api/types.ts';
import { storyHref } from '#lib/drawer.ts';
import { levelOfItem, levelOfKind, type Level } from '#lib/glyphs.ts';
import { session } from '#lib/session.svelte.ts';
import builtIn from './itemLinkNames.json';

/** The names this client was built with, generated from the protocol's table (`ItemLinkType::table`) and kept in step
 *  by a Rust test (crates/reeve-protocol/tests/link_names_snapshot.rs). Used only for a server from before GRA-883,
 *  whose config has no `item_link_names`. */
const BUILT_IN = builtIn as readonly ItemLinkName[];

/** The server's name table, as the session holds it; the built-in names for a server that sends none; none before the
 *  config is loaded. */
const table = (): readonly ItemLinkName[] => (session.config ? (session.config.item_link_names ?? BUILT_IN) : []);

/** One choice of the Add form's select: a name read from one side, worded by the server. `id` is the option's value. */
export type LinkChoice = { id: string; type: ItemLinkType; direction: ItemLinkDirection; text: string };

/** The Add form's choices, in the table's order: each name's own wording ("follows"), then, for a name with a
 *  direction, its reverse ("is followed by"), which `addition` writes in the forward form. The client words none of
 *  them: a name the table gains is offered, in its words, without a change here (GRA-883). */
export function linkChoices(names: readonly ItemLinkName[] = table()): LinkChoice[] {
	return names.flatMap((n) => {
		const out: LinkChoice = { id: `${n.type}-out`, type: n.type, direction: 'out', text: n.out };
		return n.directed ? [out, { id: `${n.type}-in`, type: n.type, direction: 'in', text: n.in }] : [out];
	});
}

/** What an item link states, for the empty section: "An item link says that this story follows, duplicates or relates
 *  to another item.", in the table's forward wordings; '' before the table is loaded. */
export function linkSentence(level: ItemType, names: readonly ItemLinkName[] = table()): string {
	const words = names.map((n) => n.out);
	if (words.length === 0) return '';
	const listed = words.length === 1 ? words[0] : `${words.slice(0, -1).join(', ')} or ${words[words.length - 1]}`;
	return `An item link says that this ${level} ${listed} another item.`;
}

/** A stored name in its forward wording, from the server's table, for an activity entry's words (format.ts); null for a
 *  name the table does not have, or before it is loaded. */
export function linkWording(type: unknown, names: readonly ItemLinkName[] = table()): string | null {
	return names.find((n) => n.type === type)?.out ?? null;
}

/** The `POST /items/{key}/links` that adds `choice` between the item on screen and `other`. Writes are always in the
 *  forward form (`AddItemLink`): a reverse choice ("this story is followed by ABC-11") is posted on the other item,
 *  with this one as `to` ("ABC-11 follows this story"). */
export function addition(itemKey: string, choice: LinkChoice, other: string): { key: string; body: { type: ItemLinkType; to: string } } {
	return choice.direction === 'in' ? { key: other, body: { type: choice.type, to: itemKey } } : { key: itemKey, body: { type: choice.type, to: other } };
}

/** The hint for each name from each side, with `{level}` for the item's level word. They restate kb/ADR-0031 R1's
 *  meanings from the side of the item on screen. `satisfies` makes a name the schema gains fail `npm run check` until
 *  it has an entry here; '' is the entry of a side that needs no hint. */
const HINTS = {
	out: {
		follows: 'This {level} comes after the item you pick.',
		duplicates: 'This {level} covers the same work as the item you pick.',
		relates_to: ''
	} satisfies Record<ItemLinkType, string>,
	in: {
		follows: 'The item you pick comes after this {level}.',
		duplicates: 'The item you pick covers the same work as this {level}.',
		relates_to: ''
	} satisfies Record<ItemLinkType, string>
};

/** What the Add form says above its controls once `choice` is chosen, in the words of the item's level; '' for none,
 *  and for a name a newer server added that this client has no hint for. */
export function linkHint(choice: LinkChoice, level: ItemType): string {
	const hints: Partial<Record<string, string>> = HINTS[choice.direction];
	return (hints[choice.type] ?? '').replaceAll('{level}', level);
}

export type LinkGroup = { id: string; label: string; links: ItemLink[] };

/** The links as the section lists them: one group per name and side, in the order the server sent them (follows,
 *  duplicates, relates_to; within a name, this item's side first). A group is keyed by `type` and `direction`; its
 *  label is the first member's, which is the server's wording for that side. */
export function groupLinks(links: readonly ItemLink[]): LinkGroup[] {
	const groups = new Map<string, LinkGroup>();
	for (const l of links) {
		const id = `${l.type}-${l.direction}`;
		const g = groups.get(id);
		if (g) g.links.push(l);
		else groups.set(id, { id, label: l.label, links: [l] });
	}
	return [...groups.values()];
}

/** The path of the DELETE that removes `link` as `itemKey` shows it. Writes are always in the forward form (the item
 *  that follows or duplicates comes first), so a link read from the other side (`in`) is removed by naming the other
 *  item first. `relates_to` is always `out`, and the server takes either order for it. */
export function removal(itemKey: string, link: ItemLink): { key: string; type: ItemLinkType; to: string } {
	return link.direction === 'in' ? { key: link.item.key, type: link.type, to: itemKey } : { key: itemKey, type: link.type, to: link.item.key };
}

/** Where a linked item opens: a story in the drawer over the current view (as a blocker's key does), an epic or an
 *  initiative on its page. */
export function linkedHref(url: { readonly href: string }, item: LinkedItem): string {
	const k = encodeURIComponent(item.key);
	if (item.level === 'initiative') return `/initiatives/${k}`;
	if (item.level === 'epic') return `/epics/${k}`;
	return storyHref(url, item.key);
}

/** The glyph a linked item shows: a story's kind (a bug's, a chore's), else its level. A story from an older server,
 *  which sends no kind, shows as a story (GRA-884). */
export function linkedLevel(item: LinkedItem): Level {
	return item.level === 'story' && item.kind ? levelOfKind(item.kind) : levelOfItem(item.level);
}

/** The host shown beside a web link's title, or null when the URL is not http(s): the server stores nothing else, and
 *  a stored `javascript:` URL must still never become a live link (as `safePrUrl` holds for pull requests). */
export function webHost(url: string): string | null {
	try {
		const u = new URL(url);
		return u.protocol === 'http:' || u.protocol === 'https:' ? u.host : null;
	} catch {
		return null;
	}
}

/** `key`: the story that follows, which the line says is not held back. `by`: the story it follows, its blocker if
 *  it is to be held back. `here`: whether the "+ Add blocker" above reaches `key` (this story follows); false for "is
 *  followed by", where `key` is the other story and is held back on its own page. */
export type FollowsNote = { key: string; by: string; here: boolean };

/** The keys of the informational line, shown after `follows` is added between two stories, from either side: a
 *  `follows` reads like a dependency and holds nothing back (kb/ADR-0031 R3). Null for every other name and level. */
export function followsNote(type: ItemLinkType, direction: ItemLinkDirection, itemKey: string, level: ItemType, other: { key: string; item: ItemType }): FollowsNote | null {
	if (type !== 'follows' || level !== 'story' || other.item !== 'story') return null;
	return direction === 'in' ? { key: other.key, by: itemKey, here: false } : { key: itemKey, by: other.key, here: true };
}
