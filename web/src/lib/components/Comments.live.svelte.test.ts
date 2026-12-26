// @vitest-environment jsdom
// r124: the thread changes under an open editor (a live reload after another tab removed or asked): removal wins over the
// editor, and an editor for a comment that can no longer be edited closes.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Comment } from '#lib/api/types.ts';
import { comment, me } from '#lib/test/fixtures.ts';
import { session } from '#lib/me.svelte.ts';
import Comments from './Comments.svelte';

const net = vi.hoisted(() => ({ patch: null as unknown, get: null as null | Promise<unknown>, sent: [] as string[], onPatch: null as null | ((b: unknown) => void) }));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch(async ({ method, path, body }) => {
		net.sent.push(`${method} ${path}`);
		if (method === 'PATCH') net.onPatch?.(body);
		if (method === 'PATCH' && net.patch) return net.patch;
		if (method === 'GET' && net.get) return await net.get;
		return [];
	});
	return orig();
});

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	session.me = null;
	net.patch = null;
	net.get = null;
	net.sent = [];
	net.onPatch = null;
});

function editing(): { props: { itemKey: string; comments: Comment[]; onposted: () => void }; li: () => Element } {
	session.me = me({ email: 'dan@example.com' });
	const props = $state({ itemKey: 'ABC-6', comments: [comment({ id: 7, author: 'dan@example.com', body: 'secret' })], onposted: () => {} });
	app = mount(Comments, { target: document.body, props });
	flushSync();
	const li = () => document.body.querySelector('.thread > li')!;
	[...li().querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
	flushSync();
	expect(li().querySelector('textarea')).not.toBeNull();
	return { props, li };
}

describe('Comments under a live reload', () => {
	it('shows the removal marker, not the editor and its old text, once the comment is removed', () => {
		const { props, li } = editing();
		props.comments = [comment({ id: 7, author: 'dan@example.com', body: '', removed_at: '2026-10-02T00:00:00Z' })];
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
		expect(li().textContent).not.toContain('secret');
		expect([...li().querySelectorAll('button')]).toEqual([]);
		// Restored by an undo elsewhere: the editor does not come back by itself.
		props.comments = [comment({ id: 7, author: 'dan@example.com', body: 'secret' })];
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
	});

	it('closes the editor when the comment leaves the thread', () => {
		const { props } = editing();
		props.comments = [];
		flushSync();
		props.comments = [comment({ id: 7, author: 'dan@example.com', body: 'secret' })];
		flushSync();
		expect(document.body.querySelector('.thread textarea')).toBeNull();
	});

	it('a conflict reload answered after a live refresh removed the comment neither reopens it nor hands back the older thread', async () => {
		// r124 round 5, the interleaving: the stale save's 409 starts a reload GET (it will read revision 4); before it
		// answers, the live refresh delivers revision 5, the removal, and the editor closes; then the GET answers.
		const { json } = await import('#lib/test/net.ts');
		net.patch = json({ outcome: 'error', code: 'conflict', message: 'version conflict: current is 4', current: 4 }, 409);
		let answerGet!: (v: unknown) => void;
		net.get = new Promise((r) => (answerGet = r));
		const handed: Comment[][] = [];
		session.me = me({ email: 'dan@example.com' });
		const props = $state({
			itemKey: 'ABC-6',
			comments: [comment({ id: 7, author: 'dan@example.com', body: 'secret', revision: 3 })],
			onposted: (t: Comment[]) => handed.push(t)
		});
		app = mount(Comments, { target: document.body, props });
		flushSync();
		const li = () => document.body.querySelector('.thread > li')!;
		[...li().querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
		flushSync();
		const area = li().querySelector<HTMLTextAreaElement>('textarea')!;
		area.value = 'my draft';
		area.dispatchEvent(new Event('input'));
		flushSync();
		li().querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(net.sent).toContain('GET /api/v1/items/ABC-6/comments'));
		props.comments = [comment({ id: 7, author: 'dan@example.com', body: '', removed_at: '2026-10-02T00:00:00Z', revision: 5 })];
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
		answerGet([comment({ id: 7, author: 'dan@example.com', body: 'the other tab’s wording', revision: 4 })]);
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(handed).toEqual([]);
		expect(li().querySelector('textarea')).toBeNull();
		expect(document.body.textContent).not.toContain('the other tab’s wording');
		expect(document.body.textContent).not.toContain('my draft');
	});

	it('a conflict reload answered after a live refresh brought a newer, still editable revision shows that revision and saves over it', async () => {
		// r124 round 6, the interleaving: the 409's reload GET is held (it will read revision 4); a live refresh delivers
		// revision 5, still editable; then the GET answers. The older thread is not handed back, but the conflict is shown
		// with the newer wording, and the next save names revision 5.
		const { json } = await import('#lib/test/net.ts');
		net.patch = json({ outcome: 'error', code: 'conflict', message: 'version conflict: current is 4', current: 4 }, 409);
		let answerGet!: (v: unknown) => void;
		net.get = new Promise((r) => (answerGet = r));
		const handed: Comment[][] = [];
		const bodies: unknown[] = [];
		session.me = me({ email: 'dan@example.com' });
		const props = $state({
			itemKey: 'ABC-6',
			comments: [comment({ id: 7, author: 'dan@example.com', body: 'third', revision: 3 })],
			onposted: (t: Comment[]) => handed.push(t)
		});
		app = mount(Comments, { target: document.body, props });
		flushSync();
		const li = () => document.body.querySelector('.thread > li')!;
		[...li().querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
		flushSync();
		const area = li().querySelector<HTMLTextAreaElement>('textarea')!;
		area.value = 'my draft';
		area.dispatchEvent(new Event('input'));
		flushSync();
		li().querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(net.sent).toContain('GET /api/v1/items/ABC-6/comments'));
		props.comments = [comment({ id: 7, author: 'dan@example.com', body: 'fifth wording', revision: 5 })];
		flushSync();
		answerGet([comment({ id: 7, author: 'dan@example.com', body: 'fourth wording', revision: 4 })]);
		await vi.waitFor(() => expect(li().querySelector('[role=alert]')?.textContent).toContain('changed since you opened it'));
		expect(handed).toEqual([]);
		expect(li().querySelector('.current')?.textContent).toContain('fifth wording');
		expect(li().querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('my draft');
		net.patch = [comment({ id: 7, body: 'my draft', revision: 6 })];
		net.onPatch = (b: unknown) => bodies.push(b);
		li().querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(handed).toHaveLength(1));
		expect(bodies.at(-1)).toEqual({ body: 'my draft', revision: 5 });
	});
});
