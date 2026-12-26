// @vitest-environment jsdom
// A comment body is Markdown, rendered and sanitised like a story's description (#lib/markdown.ts).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Comment } from '#lib/api/types.ts';
import { comment as commentDto, me } from '#lib/test/fixtures.ts';
import { session } from '#lib/me.svelte.ts';
import Comments from './Comments.svelte';

const net = vi.hoisted(() => ({ sent: [] as string[], bodies: [] as unknown[], hold: null as Promise<void> | null, answer: null as unknown, reload: null as unknown }));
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
		if (method === 'GET') return net.reload ?? [];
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
	net.reload = null;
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

	it('offers edit and remove on the signed-in person’s own comments only, and no edit on an ask', () => {
		session.me = me({ email: 'Dan@Example.com' });
		mountThread([
			commentDto({ id: 1, author: 'dan@example.com', body: 'mine' }),
			commentDto({ id: 2, author: 'eva@example.com', body: 'hers' }),
			commentDto({ id: 3, author: 'dan@example.com', body: 'which?', ask: { asked: ['eva@example.com'], state: 'answered', answered_by: 4 } })
		]);
		const [mine, hers, ask] = document.body.querySelectorAll('.thread > li');
		expect(buttons(mine)).toEqual(['Edit', 'Remove']);
		expect(buttons(hers)).toEqual([]);
		expect(buttons(ask)).toEqual(['Remove']);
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

	function startEditing(id: number, body: string, revision = 1) {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		net.bodies = [];
		const got: Comment[][] = [];
		mountThread([commentDto({ id, author: 'dan@example.com', body, revision })], (t) => got.push(t));
		const li = document.body.querySelector('.thread > li')!;
		[...li.querySelectorAll('button')].find((b) => b.textContent === 'Edit')!.click();
		flushSync();
		return { li, got };
	}
	function save(li: Element, text: string) {
		const area = li.querySelector<HTMLTextAreaElement>('textarea')!;
		area.value = text;
		area.dispatchEvent(new Event('input'));
		flushSync();
		li.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
	}

	it('edits through PATCH with the revision it read, warns that the earlier text stays, and hands back the server’s thread', async () => {
		const answered = [commentDto({ id: 7, author: 'dan@example.com', body: 'the plan', edited_at: '2026-10-02T00:00:00Z', revision: 4 })];
		net.answer = answered;
		const { li, got } = startEditing(7, 'teh plan', 3);
		expect(li.querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('teh plan');
		expect(li.textContent).toContain('The earlier text stays in the activity history');
		save(li, 'the plan');
		await vi.waitFor(() => expect(got).toHaveLength(1));
		expect(got[0]).toEqual(answered);
		expect(net.sent).toEqual(['PATCH /api/v1/comments/7']);
		expect(net.bodies.at(-1)).toEqual({ body: 'the plan', revision: 3 });
	});

	it('on a stale edit reloads the thread, shows the current wording beside the kept draft, and saves over that revision only when asked again', async () => {
		// r124 round 2: the person sees what they would replace before replacing it (lore/knowledge/general/architecture.md).
		const { json } = await import('#lib/test/net.ts');
		net.answer = json({ outcome: 'error', code: 'conflict', message: 'version conflict: current is 5', current: 5 }, 409);
		const reloaded = [commentDto({ id: 7, author: 'dan@example.com', body: 'the other tab’s wording', revision: 5 })];
		net.reload = reloaded;
		const { li, got } = startEditing(7, 'v3', 3);
		save(li, 'my draft');
		await vi.waitFor(() => expect(li.querySelector('[role=alert]')?.textContent).toContain('changed since you opened it'));
		expect(net.sent).toEqual(['PATCH /api/v1/comments/7', 'GET /api/v1/items/ABC-6/comments']);
		expect(got).toEqual([reloaded]);
		expect(li.querySelector('.current')?.textContent).toContain('the other tab’s wording');
		expect(li.querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('my draft');
		net.answer = [commentDto({ id: 7, body: 'my draft', revision: 6 })];
		li.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
		await vi.waitFor(() => expect(got).toHaveLength(2));
		expect(net.bodies.at(-1)).toEqual({ body: 'my draft', revision: 5 });
	});

	it('on a stale edit whose comment was removed meanwhile, closes the editor and says so', async () => {
		const { json } = await import('#lib/test/net.ts');
		net.answer = json({ outcome: 'error', code: 'conflict', message: 'version conflict: current is 5', current: 5 }, 409);
		net.reload = [commentDto({ id: 7, author: 'dan@example.com', body: '', removed_at: '2026-10-02T00:00:00Z', revision: 5 })];
		const { li } = startEditing(7, 'v3', 3);
		save(li, 'my draft');
		await vi.waitFor(() => expect(document.body.querySelector('p.error')?.textContent).toContain('was removed'));
		expect(li.querySelector('textarea')).toBeNull();
	});

	it('removes through DELETE on the comment, after a warning that earlier versions stay, and hands back the server’s thread', async () => {
		session.me = me({ email: 'dan@example.com' });
		net.sent = [];
		const answered = [commentDto({ id: 7, author: 'dan@example.com', body: '', removed_at: '2026-10-02T00:00:00Z' })];
		net.answer = answered;
		const ask = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true);
		const got: Comment[][] = [];
		mountThread([commentDto({ id: 7, author: 'dan@example.com', body: 'oops' })], (t) => got.push(t));
		const remove = () => [...document.body.querySelectorAll('.thread button')].find((b) => b.textContent === 'Remove') as HTMLButtonElement;
		remove().click();
		expect(net.sent).toEqual([]);
		remove().click();
		await vi.waitFor(() => expect(got).toHaveLength(1));
		expect(got[0]).toEqual(answered);
		expect(ask).toHaveBeenCalledTimes(2);
		expect(ask.mock.calls[0][0]).toContain('earlier versions of it stay in the activity history');
		expect(net.sent).toEqual(['DELETE /api/v1/comments/7']);
	});
});
