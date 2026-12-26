// @vitest-environment jsdom
// GRA-570: a closed epic's page says that it is closed, how, by whom and when, and links the epic a merged one went
// into; an open epic's page says nothing of it.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Epic } from '#lib/api/types.ts';
import type { FakePage } from '#lib/test/net.ts';
import Page from './+page.svelte';

const route = vi.hoisted(() => ({ fake: null as null | FakePage }));
vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	route.fake = fakePage({ url: '/epics/ABC-5', params: { key: 'ABC-5' } });
	return { page: route.fake.page };
});

const net = vi.hoisted(() => ({ closed: null as Epic['closed'] }));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch(async ({ method, path }) => {
		if (method === 'GET' && path === '/api/v1/epics/ABC-5')
			return {
				key: 'ABC-5',
				title: 'Login',
				brief: '',
				version: 3,
				initiative: null,
				discovery_complete: null,
				external_ref: null,
				closed: net.closed,
				urgent_mark: null,
				urgent_sources: [],
				promise: null
			} satisfies Epic;
		if (method === 'GET' && (path === '/api/v1/initiatives' || path === '/api/v1/stories' || path === '/api/v1/activity' || path === '/api/v1/decisions'))
			return [];
		throw new Error(`unexpected ${method} ${path}`);
	});
	return orig();
});

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	net.closed = null;
	route.fake!.reset();
});

async function open() {
	app = mount(Page, { target: document.body });
	await vi.waitFor(() => {
		flushSync();
		expect(document.querySelector('h1')?.textContent).toBe('Login');
	});
}
const banner = () => document.querySelector('[aria-label="Closed"]');
const newStory = () => [...document.querySelectorAll('#stories button')].find((b) => b.textContent === 'New story');

describe('a closed epic', () => {
	it('says it was merged, by whom and when, and links the epic it went into', async () => {
		// The page formats in the reader's locale and zone; the test fixes both, so the date it shows is known.
		const local = Date.prototype.toLocaleDateString;
		const spy = vi
			.spyOn(Date.prototype, 'toLocaleDateString')
			.mockImplementation(function (this: Date, _l?: Intl.LocalesArgument, o?: Intl.DateTimeFormatOptions) {
				return local.call(this, 'en-GB', { ...o, timeZone: 'Pacific/Kiritimati' });
			});
		net.closed = { at: '2026-12-26T23:00:00Z', by: 'dan@example.com', resolution: 'merged', merged_into: 'ABC-9' };
		await open();
		spy.mockRestore();
		const b = banner();
		// 23:00 UTC is the next day at UTC+14: the date shown is the reader's, not the server's.
		expect(b?.textContent).toContain('on 27 Dec 2026.');
		expect(b?.textContent).toContain('This epic is closed: merged into ABC-9.');
		expect(b?.textContent).toContain('dan');
		expect(b?.querySelector('a')?.getAttribute('href')).toBe('/epics/ABC-9');
	});

	it('says nothing of closing while it is open, and offers New story', async () => {
		await open();
		expect(banner()).toBeNull();
		expect(newStory()).toBeDefined();
	});

	it('offers no New story: a closed epic takes no story', async () => {
		net.closed = { at: '2026-12-26T09:00:00Z', by: 'dan@example.com', resolution: 'completed', merged_into: null };
		await open();
		expect(banner()).not.toBeNull();
		expect(document.querySelector('#stories')).not.toBeNull();
		expect(newStory()).toBeUndefined();
	});
});
