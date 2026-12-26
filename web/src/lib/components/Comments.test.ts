// @vitest-environment jsdom
// A comment body is Markdown, rendered and sanitised like a story's description (#lib/markdown.ts).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Comment } from '#lib/api/types.ts';
import { comment as commentDto, me } from '#lib/test/fixtures.ts';
import { session } from '#lib/me.svelte.ts';
import Comments from './Comments.svelte';

const net = vi.hoisted(() => ({ sent: [] as string[], bodies: [] as unknown[], hold: null as Promise<void> | null }));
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
		return [];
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
	function mountThread(cs: Comment[], onposted: (t: Comment[]) => void = () => {}) {
		app = mount(Comments, { target: document.body, props: { itemKey: 'ABC-6', comments: cs, onposted } });
		flushSync();
	}
	const buttons = (li: Element) => [...li.querySelectorAll('button')].map((b) => b.textContent);

	it('offers edit and remove on the signed-in person’s own comments only', () => {
		session.me = me({ email: 'Dan@Example.com' });
		mountThread([commentDto({ id: 1, author: 'dan@example.com', body: 'mine' }), commentDto({ id: 2, author: 'eva@example.com', body: 'hers' })]);
		const [mine, hers] = document.body.querySelectorAll('.thread > li');
		expect(buttons(mine)).toEqual(['Edit', 'Remove']);
		expect(buttons(hers)).toEqual([]);
	});

	it('offers nothing before the signed-in person is known, nor on a removed comment', () => {
		mountThread([commentDto({ id: 1, author: 'dan@example.com', body: 'mine' })]);
		expect(buttons(document.body.querySelector('.thread > li')!)).toEqual([]);
		unmount(app!);
		session.me = me({ email: 'dan@example.com' });
		mountThread([commentDto({ id: 1, author: 'dan@example.com', body: '', removed_at: '2026-10-02T00:00:00Z' })]);
		const li = document.body.querySelector('.thread > li')!;
		expect(buttons(li)).toEqual([]);
		expect(li.textContent).toContain('removed by its author');
		expect(li.querySelector('.comment-body')).toBeNull();
	});

	it('marks an edited comment as edited', () => {
		mountThread([commentDto({ id: 1, author: 'dan@example.com', body: 'x', edited_at: '2026-10-02T00:00:00Z' })]);
		expect(document.body.querySelector('.thread > li')!.textContent).toContain('edited');
	});

	it('edits through PATCH on the comment and hands the thread back', async () => {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		net.bodies = [];
		let thread: Comment[] | null = null;
		mountThread([commentDto({ id: 7, author: 'dan@example.com', body: 'teh plan' })], (t) => (thread = t));
		const li = document.body.querySelector('.thread > li')!;
		[...li.querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
		flushSync();
		const area = li.querySelector<HTMLTextAreaElement>('textarea')!;
		expect(area.value).toBe('teh plan');
		area.value = 'the plan';
		area.dispatchEvent(new Event('input'));
		flushSync();
		li.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(thread).not.toBeNull());
		expect(net.sent).toEqual(['PATCH /api/v1/comments/7']);
		expect(net.bodies.at(-1)).toEqual({ body: 'the plan' });
	});

	it('removes through DELETE on the comment, after asking', async () => {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		const ask = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true);
		let thread: Comment[] | null = null;
		mountThread([commentDto({ id: 7, author: 'dan@example.com', body: 'oops' })], (t) => (thread = t));
		const remove = () => [...document.body.querySelectorAll('.thread button')].find((b) => b.textContent === 'Remove') as HTMLButtonElement;
		remove().click();
		expect(net.sent).toEqual([]);
		remove().click();
		await vi.waitFor(() => expect(thread).not.toBeNull());
		expect(ask).toHaveBeenCalledTimes(2);
		expect(net.sent).toEqual(['DELETE /api/v1/comments/7']);
	});
});
