// @vitest-environment jsdom
// GRA-570: the board reads closed epics too, so a done card under a closed epic still shows its epic's title; the
// Epic filter offers open epics only (`openEpics`, tested in lib/epic.test.ts).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { epic, withReadiness } from '#lib/test/fixtures.ts';
import type { Call } from '#lib/test/net.ts';
import Page from './+page.svelte';

vi.mock('$app/state', async () => {
	const { SvelteURL } = await import('svelte/reactivity');
	return { page: { url: new SvelteURL('http://localhost/board') } };
});
vi.mock('$app/navigation', () => ({ goto: vi.fn() }));
vi.mock('#lib/me.svelte.ts', async () => ({
	session: await (async () => {
		const { config, me } = await import('#lib/test/fixtures.ts');
		return { me: me({ email: 'me@example.com' }), config: config({ done_window_days: 14 }) };
	})(),
	isInteractive: () => true,
	isAdmin: () => false,
	load: () => Promise.resolve()
}));
vi.mock('#lib/events.svelte.ts', () => ({
	live: { connected: false, lastId: 0, version: 0, latest: null, recent: [] },
	onLive: () => {},
	freshNote: () => null
}));
const net = vi.hoisted(() => ({ epicQueries: [] as string[], handler: (_c: import('#lib/test/net.ts').Call): unknown => null }));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch((c) => net.handler(c));
	return orig();
});

const closed = { at: '2026-12-26T09:00:00Z', by: 'a@example.com', resolution: 'completed' as const, merged_into: null };

function serve(c: Call): unknown {
	const { method, path, url } = c;
	if (method === 'GET' && path === '/api/v1/stories')
		return [withReadiness({ key: 'ABC-1', epic: 'ABC-7', delivery: 'done', resolution: 'completed' })];
	if (method === 'GET' && path === '/api/v1/epics') {
		net.epicQueries.push(url.search);
		const all = url.searchParams.get('include_closed') === 'true';
		return all ? [epic({ key: 'ABC-7', title: 'Old billing', closed })] : [];
	}
	if (method === 'GET' && path === '/api/v1/sprints') return { active: null, closed: [], draft: null, today: '2026-12-26' };
	throw new Error(`unexpected ${method} ${path}`);
}

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	net.epicQueries = [];
});

describe('the board and closed epics', () => {
	it("reads closed epics too, so a done card keeps its closed epic's title", async () => {
		net.handler = serve;
		app = mount(Page, { target: document.body });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('[data-testid="card-ABC-1"] .epic')?.textContent).toBe('Old billing');
		});
		expect(net.epicQueries).toEqual(['?include_closed=true']);
	});
});
