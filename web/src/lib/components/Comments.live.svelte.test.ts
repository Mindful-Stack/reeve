// @vitest-environment jsdom
// r124: the thread changes under an open editor (a live reload after another tab removed or asked): removal wins over the
// editor, and an editor for a comment that can no longer be edited closes.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Comment } from '#lib/api/types.ts';
import { comment, me } from '#lib/test/fixtures.ts';
import { session } from '#lib/me.svelte.ts';
import Comments from './Comments.svelte';

vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch(async () => []);
	return orig();
});

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	session.me = null;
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
});
