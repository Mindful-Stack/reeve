// @vitest-environment jsdom
// An item's activity shows each entry in the server's words, newest first, and an override with its reason.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { activity } from '#lib/test/fixtures.ts';
import ActivityList from './ActivityList.svelte';

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
});

describe('ActivityList', () => {
	it("shows the server's words, newest first", () => {
		app = mount(ActivityList, {
			target: document.body,
			props: {
				entries: [
					activity({ id: 1, action: 'moved', text: 'moved to in progress, now owned by ann@example.com' }),
					activity({ id: 2, action: 'override', payload: { reason: 'hotfix' }, text: 'override via claude.ai' })
				]
			}
		});
		flushSync();
		expect([...document.body.querySelectorAll('.action')].map((e) => e.textContent)).toEqual([
			'override via claude.ai',
			'moved to in progress, now owned by ann@example.com'
		]);
		expect(document.body.querySelector('.why')?.textContent).toBe('“hotfix”');
	});
});
