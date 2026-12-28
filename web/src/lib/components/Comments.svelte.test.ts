// @vitest-environment jsdom
// A comment body is Markdown, rendered and sanitised like a story's description (#lib/markdown.ts).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Comment } from '#lib/api/types.ts';
import { comment as commentDto, me } from '#lib/test/fixtures.ts';
import { session } from '#lib/me.svelte.ts';
import Comments from './Comments.svelte';

const net = vi.hoisted(() => ({ sent: [] as string[], bodies: [] as unknown[], hold: null as Promise<void> | null, answer: null as unknown }));
// The client captures `fetch` when it is created, so the fake goes in before the real module loads (#lib/test/net.ts).
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch(async ({ method, path, body }) => {
		net.sent.push(`${method} ${path}`);
		net.bodies.push(body);
		if (path === '/api/v1/attachments') {
			if (net.hold) await net.hold;
			return { id: 'img1', url: '/api/v1/attachments/img1', filename: 'shot.png', content_type: 'image/png', byte_size: 4, uploaded_by: 'dan@example.com', uploaded_at: '2026-11-10T09:00:00Z' };
		}
		if (method === 'GET') return [];
		if (method !== 'POST' && net.answer instanceof Response) return net.answer;
		return method === 'POST' ? [] : (net.answer ?? []);
	});
	return orig();
});

function comment(body: string): Comment {
	return commentDto({ id: 1, author: 'dan@example.com', at: '2026-10-01T00:00:00Z', body });
}

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	session.me = null;
	net.answer = null;
	vi.restoreAllMocks();
});

function render(body: string): HTMLElement {
	app = mount(Comments, {
		target: document.body,
		props: { itemKey: 'RV-1', comments: [comment(body)], onposted: () => {} }
	});
	flushSync();
	return document.body.querySelector('.thread') as HTMLElement;
}

describe('Comments body', () => {
	it('renders an imported Markdown link as an anchor', () => {
		const a = render('[attachment](https://x)').querySelector('a');
		expect(a?.getAttribute('href')).toBe('https://x');
		expect(a?.textContent).toBe('attachment');
	});

	it('renders no script from a script body', () => {
		const thread = render('hi <script>alert(1)</script>');
		expect(thread.querySelector('script')).toBeNull();
		expect(thread.innerHTML).not.toContain('alert');
	});
});

describe('Comments composer', () => {
	it('posts to the item by its key, whatever level it is', async () => {
		let posted = false;
		app = mount(Comments, {
			target: document.body,
			props: { itemKey: 'ABC-6', comments: [], onposted: () => (posted = true) }
		});
		flushSync();
		const area = document.body.querySelector('textarea')!;
		area.value = 'Should Orion go first?';
		area.dispatchEvent(new Event('input'));
		document.body.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(posted).toBe(true));
		expect(net.sent).toEqual(['POST /api/v1/items/ABC-6/comments']);
		expect(area.getAttribute('aria-label')).toBe('comment on ABC-6');
	});
});

describe('Comments images', () => {
	it('blocks posting while an image uploads, then sends it and empties the row', async () => {
		const { file } = await import('#lib/test/events.ts');
		let release!: () => void;
		net.hold = new Promise((r) => (release = r));
		net.sent = [];
		net.bodies = [];
		app = mount(Comments, { target: document.body, props: { itemKey: 'ABC-6', comments: [], onposted: () => {} } });
		flushSync();
		const input = document.body.querySelector<HTMLInputElement>('input[type=file]')!;
		Object.defineProperty(input, 'files', { value: [file('shot.png')], configurable: true });
		input.dispatchEvent(new Event('change', { bubbles: true }));
		flushSync();
		const button = document.body.querySelector<HTMLButtonElement>('button[type=submit]')!;
		await vi.waitFor(() => expect(button.textContent).toBe('Uploading…'));
		expect(button.disabled).toBe(true);
		release();
		await vi.waitFor(() => expect(document.body.querySelector('textarea')!.value).toBe('![shot](/api/v1/attachments/img1)'));
		flushSync();
		expect(button.disabled).toBe(false);
		document.body.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(net.sent).toContain('POST /api/v1/items/ABC-6/comments'));
		expect(net.bodies.at(-1)).toMatchObject({ body: '![shot](/api/v1/attachments/img1)', attachments: ['img1'] });
		await vi.waitFor(() => expect(document.body.querySelector('.uploads li')).toBeNull());
		net.hold = null;
	});

	it('keeps Add image from submitting the form', () => {
		app = mount(Comments, { target: document.body, props: { itemKey: 'ABC-6', comments: [], onposted: () => {} } });
		flushSync();
		const add = [...document.body.querySelectorAll('button')].find((b) => b.textContent === 'Add image')!;
		expect(add.type).toBe('button');
	});
});

// GRA-1054: the author edits or removes their own comment; the thread shows an edited one as edited and a removed one
// as a marker without text.
describe('Comments edit and remove', () => {
	/** Mounts with reactive props, so a test can play a live reload by setting `props.comments`. */
	function mountThread(cs: Comment[], onposted: (t: Comment[]) => void = () => {}) {
		const props = $state({ itemKey: 'ABC-6', comments: cs, onposted });
		app = mount(Comments, { target: document.body, props });
		flushSync();
		return props;
	}
	const buttons = (li: Element) => [...li.querySelectorAll('button')].map((b) => b.textContent);
	const items = () => [...document.body.querySelectorAll('.thread > li')];
	const mine = (id: number, body: string, more: Partial<Comment> = {}) => commentDto({ id, author: 'dan@example.com', body, ...more });

	it('offers edit and remove on the signed-in person’s own comments only, and no edit on an ask', () => {
		session.me = me({ email: 'Dan@Example.com' });
		mountThread([
			mine(1, 'mine'),
			commentDto({ id: 2, author: 'eva@example.com', body: 'hers' }),
			mine(3, 'which?', { ask: { asked: ['eva@example.com'], state: 'answered', answered_by: 4 } })
		]);
		expect(items().map(buttons)).toEqual([['Edit', 'Remove'], [], ['Remove']]);
	});

	it('offers nothing before the signed-in person is known, nor on a removed comment', () => {
		mountThread([mine(1, 'mine')]);
		expect(buttons(items()[0])).toEqual([]);
		unmount(app!);
		session.me = me({ email: 'dan@example.com' });
		mountThread([mine(1, '', { removed_at: '2026-10-02T00:00:00Z' })]);
		const li = items()[0];
		expect(buttons(li)).toEqual([]);
		expect(li.textContent).toContain('removed by its author');
		expect(li.querySelector('.comment-body')).toBeNull();
	});

	it('marks an edited comment as edited', () => {
		mountThread([mine(1, 'x', { edited_at: '2026-10-02T00:00:00Z' })]);
		expect(items()[0].textContent).toContain('edited');
	});

	function startEditing(cs: Comment[]) {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		net.bodies = [];
		const got: Comment[][] = [];
		const props = mountThread(cs, (t) => got.push(t));
		const li = items()[0];
		[...li.querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
		flushSync();
		return { li: () => items()[0], got, props };
	}
	function type(li: Element, text: string) {
		const area = li.querySelector<HTMLTextAreaElement>('textarea')!;
		area.value = text;
		area.dispatchEvent(new Event('input'));
		flushSync();
	}
	const submit = (li: Element) => li.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));

	it('edits through PATCH with the version it read and hands back the server’s thread', async () => {
		const answered = [mine(7, 'the plan', { edited_at: '2026-10-02T00:00:00Z', version: 4 })];
		net.answer = answered;
		const { li, got } = startEditing([mine(7, 'teh plan', { version: 3 })]);
		expect(li().querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('teh plan');
		type(li(), 'the plan');
		submit(li());
		await vi.waitFor(() => expect(got).toEqual([answered]));
		expect(net.sent).toEqual(['PATCH /api/v1/comments/7']);
		expect(net.bodies.at(-1)).toEqual({ body: 'the plan', version: 3 });
	});

	it('on a stale edit (409) keeps the draft, says so, and a second Save replaces the current version on purpose', async () => {
		// lore/knowledge/general/architecture.md: a 409 says so, keeps the user's text, and the base becomes the current one.
		const { json } = await import('#lib/test/net.ts');
		net.answer = json({ outcome: 'error', code: 'conflict', message: 'version conflict: current is 5', current: 5 }, 409);
		const { li, got } = startEditing([mine(7, 'v3', { version: 3 })]);
		type(li(), 'my draft');
		submit(li());
		await vi.waitFor(() =>
			expect(li().querySelector('[role=alert]')?.textContent).toBe('This comment changed meanwhile. Save again to replace it with your text.')
		);
		expect(got).toEqual([]);
		expect(li().querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('my draft');
		const answered = [mine(7, 'my draft', { version: 6 })];
		net.answer = answered;
		submit(li());
		await vi.waitFor(() => expect(got).toEqual([answered]));
		expect(net.bodies.at(-1)).toEqual({ body: 'my draft', version: 5 });
	});

	it('while one comment is edited, the other Edit buttons wait, so its draft is never dropped', () => {
		const { li } = startEditing([mine(7, 'first'), mine(8, 'second')]);
		type(li(), 'my draft');
		const other = [...items()[1].querySelectorAll('button')].find((b) => b.textContent === 'Edit')!;
		expect(other.disabled).toBe(true);
		other.click();
		flushSync();
		expect(li().querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('my draft');
		expect(items()[1].querySelector('textarea')).toBeNull();
	});

	it('closes the editor when a live reload brings the comment’s removal, and never reopens it', () => {
		const { li, props } = startEditing([mine(7, 'secret')]);
		props.comments = [mine(7, '', { removed_at: '2026-10-02T00:00:00Z' })];
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
		expect(li().textContent).not.toContain('secret');
		expect(buttons(li())).toEqual([]);
		props.comments = [mine(7, 'secret')];
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
	});

	it('keeps the editor and its draft through a reload that came back without the comment', () => {
		// The epic and initiative pages once turned a failed read into an empty list: that is no removal.
		const { li, props } = startEditing([mine(7, 'v1')]);
		type(li(), 'my draft');
		props.comments = [];
		flushSync();
		props.comments = [mine(7, 'v1')];
		flushSync();
		expect(li().querySelector<HTMLTextAreaElement>('textarea')?.value).toBe('my draft');
	});

	it('closes the editor and drops its draft when another person signs in, and keeps it for the same person', () => {
		const { li } = startEditing([mine(7, 'v1')]);
		type(li(), 'private draft');
		session.me = me({ email: 'DAN@example.com' });
		flushSync();
		expect(li().querySelector<HTMLTextAreaElement>('textarea')?.value).toBe('private draft');
		session.me = me({ email: 'eva@example.com' });
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
		expect(document.body.textContent).not.toContain('private draft');
		session.me = me({ email: 'dan@example.com' });
		flushSync();
		expect(li().querySelector('textarea')).toBeNull();
	});

	it('removes through DELETE on the comment, after a confirm that says images stay, and hands back the server’s thread', async () => {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		const answered = [mine(7, '', { removed_at: '2026-10-02T00:00:00Z' })];
		net.answer = answered;
		const ask = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true);
		const got: Comment[][] = [];
		mountThread([mine(7, 'oops')], (t) => got.push(t));
		const remove = () => [...document.body.querySelectorAll('.thread button')].find((b) => b.textContent === 'Remove') as HTMLButtonElement;
		remove().click();
		expect(net.sent).toEqual([]);
		remove().click();
		await vi.waitFor(() => expect(got).toEqual([answered]));
		expect(ask.mock.calls[0][0]).toBe('Remove this comment? Its text leaves the thread for everyone. Images pasted into it stay on the item.');
		expect(net.sent).toEqual(['DELETE /api/v1/comments/7']);
	});
});
