// The rules of the Relations component: the Add form's choices from the server's name table and what each writes,
// grouping by type and side, the keys a removal names, where a linked item opens, a web link's host, when the
// informational line shows, and the Add form's hint for each choice.
import { afterEach, describe, expect, it } from 'vitest';
import type { LinkedItem } from '#lib/api/types.ts';
import { session } from '#lib/session.svelte.ts';
import { config, itemLink, linkNames } from '#lib/test/fixtures.ts';
import { addition, followsNote, groupLinks, linkChoices, linkedHref, linkedLevel, linkHint, linkSentence, linkWording, removal, webHost } from './relations.ts';

const to = (key: string, level: 'initiative' | 'epic' | 'story' = 'story') => ({ key, level, kind: level === 'story' ? ('story' as const) : null, title: `title of ${key}` });

afterEach(() => {
	session.config = null;
});

describe('linkChoices', () => {
	it("offers each name in the server's wording, and the reverse wording of a name with a direction (GRA-883)", () => {
		expect(linkChoices(linkNames()).map((c) => [c.text, c.type, c.direction])).toEqual([
			['follows', 'follows', 'out'],
			['is followed by', 'follows', 'in'],
			['duplicates', 'duplicates', 'out'],
			['is duplicated by', 'duplicates', 'in'],
			['relates to', 'relates_to', 'out']
		]);
	});
	it('takes every word from the table, none of its own: another wording shows as sent', () => {
		const table = [{ type: 'follows' as const, out: 'comes after', in: 'comes before', directed: true }];
		expect(linkChoices(table).map((c) => c.text)).toEqual(['comes after', 'comes before']);
	});
	it('reads the table the session holds, and offers nothing before it is loaded', () => {
		expect(linkChoices()).toEqual([]);
		session.config = config();
		expect(linkChoices().map((c) => c.text)).toContain('is followed by');
	});
	it('falls back to the three names it was built with when the server sends no table (a server from before GRA-883)', () => {
		const older = config();
		delete (older as Partial<typeof older>).item_link_names;
		session.config = older;
		expect(linkChoices().map((c) => [c.text, c.type, c.direction])).toEqual([
			['follows', 'follows', 'out'],
			['is followed by', 'follows', 'in'],
			['duplicates', 'duplicates', 'out'],
			['is duplicated by', 'duplicates', 'in'],
			['relates to', 'relates_to', 'out']
		]);
		expect(linkWording('duplicates')).toBe('duplicates');
		// A server table, when present, is the one used.
		session.config = config({ item_link_names: [{ type: 'follows', out: 'comes after', in: 'comes before', directed: true }] });
		expect(linkChoices().map((c) => c.text)).toEqual(['comes after', 'comes before']);
	});
});

describe('linkWording', () => {
	it("is a name's forward wording from the table, or null when the table does not have it", () => {
		expect(linkWording('relates_to', linkNames())).toBe('relates to');
		expect(linkWording('follows', linkNames())).toBe('follows');
		expect(linkWording('blocks', linkNames())).toBeNull();
		expect(linkWording('follows', [])).toBeNull();
	});
});

describe('linkSentence', () => {
	it("says what an item link states in the table's forward wordings, in the words of the item's level", () => {
		expect(linkSentence('epic', linkNames())).toBe('An item link says that this epic follows, duplicates or relates to another item.');
		const table = [
			{ type: 'follows' as const, out: 'comes after', in: 'comes before', directed: true },
			{ type: 'relates_to' as const, out: 'touches', in: 'touches', directed: false }
		];
		expect(linkSentence('story', table)).toBe('An item link says that this story comes after or touches another item.');
	});
	it('says nothing before the table is loaded', () => {
		expect(linkSentence('story', [])).toBe('');
	});
});

describe('addition', () => {
	const [follows, followedBy, , , relates] = linkChoices(linkNames());
	it('posts a forward choice on this item', () => {
		expect(addition('ABC-10', follows, 'ABC-11')).toEqual({ key: 'ABC-10', body: { type: 'follows', to: 'ABC-11' } });
		expect(addition('ABC-10', relates, 'ABC-11')).toEqual({ key: 'ABC-10', body: { type: 'relates_to', to: 'ABC-11' } });
	});
	it('posts a reverse choice in its forward form on the other item: "is followed by ABC-11" is "ABC-11 follows this"', () => {
		expect(addition('ABC-10', followedBy, 'ABC-11')).toEqual({ key: 'ABC-11', body: { type: 'follows', to: 'ABC-10' } });
	});
});

describe('linkHint', () => {
	const [follows, followedBy, duplicates, duplicatedBy, relates] = linkChoices(linkNames());
	it('says what follows states, from this item, in the words of its level, and what its reverse states', () => {
		expect(linkHint(follows, 'epic')).toBe('This epic comes after the item you pick.');
		expect(linkHint(follows, 'story')).toBe('This story comes after the item you pick.');
		expect(linkHint(followedBy, 'story')).toBe('The item you pick comes after this story.');
	});
	it('says what duplicates and its reverse state', () => {
		expect(linkHint(duplicates, 'initiative')).toBe('This initiative covers the same work as the item you pick.');
		expect(linkHint(duplicatedBy, 'story')).toBe('The item you pick covers the same work as this story.');
	});
	it('has no hint for relates_to: it reads the same from both sides', () => {
		expect(linkHint(relates, 'epic')).toBe('');
	});
	it('has no hint for a name a newer server added that this client has no hint for, rather than throwing', () => {
		const [blocks, blockedBy] = linkChoices([{ type: 'blocks' as never, out: 'blocks', in: 'is blocked by', directed: true }]);
		expect(linkHint(blocks, 'story')).toBe('');
		expect(linkHint(blockedBy, 'story')).toBe('');
	});
});

describe('groupLinks', () => {
	it('groups by type and direction in the order the server sent, whatever the labels say', () => {
		const groups = groupLinks([
			itemLink({ type: 'follows', direction: 'out', label: 'follows', item: to('ABC-2') }),
			itemLink({ type: 'follows', direction: 'in', label: 'same words', item: to('ABC-3') }),
			itemLink({ type: 'duplicates', direction: 'in', label: 'same words', item: to('ABC-4') }),
			itemLink({ type: 'follows', direction: 'out', label: 'another wording', item: to('ABC-5') })
		]);
		expect(groups.map((g) => [g.id, g.label, g.links.map((l) => l.item.key)])).toEqual([
			['follows-out', 'follows', ['ABC-2', 'ABC-5']],
			['follows-in', 'same words', ['ABC-3']],
			['duplicates-in', 'same words', ['ABC-4']]
		]);
	});
	it('has no group for no links', () => {
		expect(groupLinks([])).toEqual([]);
	});
});

describe('removal', () => {
	it('names this item first for an out link', () => {
		expect(removal('ABC-10', itemLink({ type: 'duplicates', direction: 'out', item: to('ABC-7') }))).toEqual({ key: 'ABC-10', type: 'duplicates', to: 'ABC-7' });
	});
	it('swaps the two keys for an in link: writes are always in the forward form', () => {
		expect(removal('ABC-10', itemLink({ type: 'follows', direction: 'in', label: 'is followed by', item: to('ABC-12') }))).toEqual({ key: 'ABC-12', type: 'follows', to: 'ABC-10' });
	});
	it('sends relates_to as shown: it has one side', () => {
		expect(removal('ABC-10', itemLink({ type: 'relates_to', direction: 'out', label: 'relates to', item: to('ABC-3') }))).toEqual({ key: 'ABC-10', type: 'relates_to', to: 'ABC-3' });
	});
});

describe('linkedHref', () => {
	const url = { href: 'http://localhost/epics/ABC-2?decision=4#stories' };
	it('opens a story in the drawer over the current view, and an epic or an initiative on its page', () => {
		expect(linkedHref(url, to('ABC-11'))).toBe('/epics/ABC-2?story=ABC-11#stories');
		expect(linkedHref(url, to('ABC-5', 'epic'))).toBe('/epics/ABC-5');
		expect(linkedHref(url, to('ABC-1', 'initiative'))).toBe('/initiatives/ABC-1');
	});
});

describe('linkedLevel', () => {
	it("shows a linked story's kind, so a bug or a chore has its own glyph (GRA-884)", () => {
		expect(linkedLevel({ ...to('ABC-11'), kind: 'bug' })).toBe('bug');
		expect(linkedLevel({ ...to('ABC-11'), kind: 'chore' })).toBe('chore');
		expect(linkedLevel(to('ABC-11'))).toBe('story');
		expect(linkedLevel(to('ABC-5', 'epic'))).toBe('epic');
		expect(linkedLevel(to('ABC-1', 'initiative'))).toBe('initiative');
	});
	it('shows a story from an older server, which sends no kind, as a story', () => {
		const { kind: _, ...older } = to('ABC-11');
		expect(linkedLevel(older as LinkedItem)).toBe('story');
	});
});

describe('webHost', () => {
	it('is the host of an http or https URL, with its port', () => {
		expect(webHost('https://example.com/wiki/scenario?x=1')).toBe('example.com');
		expect(webHost('http://wiki.example.com:8443/a')).toBe('wiki.example.com:8443');
	});
	it('is null for anything that must not become a live link', () => {
		for (const bad of ['javascript:alert(1)', 'data:text/html,x', 'ftp://example.com/file', 'example.com/wiki', '']) expect(webHost(bad), bad).toBeNull();
	});
});

describe('followsNote', () => {
	it('names both stories for a follows between two stories, and the blocker control above holds this one', () => {
		expect(followsNote('follows', 'out', 'ABC-10', 'story', { key: 'ABC-11', item: 'story' })).toEqual({ key: 'ABC-10', by: 'ABC-11', here: true });
	});
	it('names the other story for "is followed by": it is the one that follows, and is held back on its own page', () => {
		expect(followsNote('follows', 'in', 'ABC-10', 'story', { key: 'ABC-11', item: 'story' })).toEqual({ key: 'ABC-11', by: 'ABC-10', here: false });
	});
	it('is null for any other name and for any end that is not a story', () => {
		expect(followsNote('duplicates', 'out', 'ABC-10', 'story', { key: 'ABC-11', item: 'story' })).toBeNull();
		expect(followsNote('duplicates', 'in', 'ABC-10', 'story', { key: 'ABC-11', item: 'story' })).toBeNull();
		expect(followsNote('relates_to', 'out', 'ABC-10', 'story', { key: 'ABC-11', item: 'story' })).toBeNull();
		expect(followsNote('follows', 'out', 'ABC-10', 'story', { key: 'ABC-5', item: 'epic' })).toBeNull();
		expect(followsNote('follows', 'in', 'ABC-5', 'epic', { key: 'ABC-11', item: 'story' })).toBeNull();
		expect(followsNote('follows', 'out', 'ABC-1', 'initiative', { key: 'ABC-5', item: 'epic' })).toBeNull();
	});
});
