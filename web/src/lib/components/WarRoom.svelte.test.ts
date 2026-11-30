// @vitest-environment jsdom
// The war room strip: every mark on one line each, fresh first, with clear and renew in bulk behind an inline
// confirmation.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { WarRoomEntry } from '#lib/api/types.ts';
import WarRoom from './WarRoom.svelte';

const live = vi.hoisted(() => ({ fns: [] as (() => unknown)[] }));
vi.mock('#lib/events.svelte.ts', async (orig) => ({
	...(await orig<typeof import('#lib/events.svelte.ts')>()),
	onLive: (fn: () => unknown) => {
		live.fns.push(fn);
	}
}));
vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	return { page: fakePage({ url: '/' }).page };
});

// The age and staleness are the server's (`age_days`, `stale`): the strip reads no clock.
const fresh: WarRoomEntry = {
	item: { key: 'ABC-1', item: 'initiative' },
	title: 'Payments rebuild',
	initiative: { key: 'ABC-1', title: 'Payments rebuild', horizon: 'Now' },
	mark: { at: '2026-11-09T12:00:00Z', by: 'dana@example.com', reason: 'Customer escalation', stale_since: '2026-11-23T12:00:00Z', stale: false, age_days: 1, done: false }
};
const stale: WarRoomEntry = {
	item: { key: 'ABC-311', item: 'story' },
	title: 'Payments outage',
	initiative: { key: 'ABC-1', title: 'Payments rebuild', horizon: 'Next' },
	mark: { at: '2026-11-01T12:00:00Z', by: 'dana@example.com', reason: 'Still burning', stale_since: '2026-11-08T12:00:00Z', stale: true, age_days: 9, done: false }
};

const net = vi.hoisted(() => ({
	entries: [] as WarRoomEntry[],
	gets: 0,
	writes: [] as { method: string; path: string; body: unknown }[]
}));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch } = await import('#lib/test/net.ts');
	installFetch(async ({ method, path, body }) => {
		if (method === 'GET' && path === '/api/v1/war-room') {
			net.gets++;
			return net.entries;
		}
		if (method !== 'GET') {
			net.writes.push({ method, path, body });
			if (path === '/api/v1/war-room/clear') {
				const sent = (body as { items: { key: string }[] }).items.map((r) => r.key);
				net.entries = net.entries.filter((e) => !sent.includes(e.item.key));
			}
			if (method === 'DELETE') net.entries = net.entries.filter((e) => !path.includes(`/${e.item.key}/`));
			return path.startsWith('/api/v1/war-room') ? net.entries : {};
		}
		throw new Error(`unexpected ${method} ${path}`);
	});
	return orig();
});

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	net.entries = [];
	net.gets = 0;
	net.writes.length = 0;
	live.fns.length = 0;
});

async function open(entries: WarRoomEntry[]) {
	net.entries = entries;
	app = mount(WarRoom, { target: document.body, props: {} });
	if (entries.length) await vi.waitFor(() => expect(document.body.querySelector('section[aria-label="War room"]')).not.toBeNull());
	else await new Promise((r) => setTimeout(r, 20));
	flushSync();
}
const button = (name: string) =>
	[...document.body.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent?.trim()) === name || b.textContent?.trim() === name);
const click = (name: string) => {
	const b = button(name);
	expect(b, `button ${name}`).toBeDefined();
	b!.click();
	flushSync();
};

describe('WarRoom', () => {
	it('lists fresh and stale marks in a named region', async () => {
		await open([fresh, stale]);
		const region = document.body.querySelector('section[aria-label="War room"]')!;
		expect(region.getAttribute('aria-label')).toBe('War room');
		const rows = region.querySelectorAll('li');
		expect(rows).toHaveLength(2);
		expect(rows[0].textContent).toContain('Payments rebuild');
		expect(rows[0].textContent).toContain('Now');
		// The same wording as the item pages' own-mark line (ownMarkText), and the item type before the key.
		expect(rows[0].querySelector('.why')!.textContent).toBe("marked by dana, 1 d ago · 'Customer escalation'");
		expect(rows[0].querySelector('.key')!.textContent).toBe('initiative ABC-1');
		expect(rows[1].querySelector('.key')!.textContent).toBe('story ABC-311');
		expect(rows[1].classList.contains('done'), 'a stale row is not muted').toBe(false);
		expect(rows[1].querySelector('.why')!.textContent).toBe("marked by dana, 9 d ago · 'Still burning' · stale");
		expect([...rows[1].querySelectorAll('button')].map((b) => b.textContent?.trim())).toEqual(['Re-mark', 'Clear']);
	});

	it('shows the initiative and horizon of a story row', async () => {
		await open([stale]);
		expect(document.body.querySelector('li')!.textContent).toContain('in Payments rebuild · Next');
	});

	it('renders nothing when there are no marks', async () => {
		await open([]);
		expect(net.gets).toBeGreaterThan(0);
		expect(document.body.querySelector('section[aria-label="War room"]')).toBeNull();
	});

	it('ends the war room after an inline confirmation, sending exactly the refs on screen', async () => {
		await open([fresh, stale]);
		click('End war room');
		expect(button('End war room')).toBeUndefined();
		expect(document.body.textContent).toContain('Clear 2 marks?');
		click('Cancel');
		expect(button('End war room')).toBeDefined();
		click('End war room');
		click('Clear');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({
			method: 'POST',
			path: '/api/v1/war-room/clear',
			body: { items: [fresh.item, stale.item] }
		});
		await vi.waitFor(() => expect(document.body.querySelector('section[aria-label="War room"]')).toBeNull());
	});

	it('renews only the stale rows', async () => {
		await open([fresh, stale]);
		click('Re-mark all expired');
		expect(document.body.textContent).toContain('Re-mark 1 expired for another cycle?');
		click('Re-mark');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({ method: 'POST', path: '/api/v1/war-room/renew', body: { items: [stale.item] } });
	});

	it('never offers to re-mark a done story, alone or in bulk', async () => {
		const done: WarRoomEntry = {
			item: { key: 'ABC-312', item: 'story' },
			title: 'Shipped fix',
			initiative: null,
			mark: { ...stale.mark, done: true }
		};
		await open([fresh, done]);
		const row = document.body.querySelectorAll('li')[1];
		expect(row.querySelector('.why')!.textContent).toContain(' · done: makes nothing urgent');
		expect(row.classList.contains('done')).toBe(true);
		expect([...row.querySelectorAll('button')].map((b) => b.textContent?.trim())).toEqual(['Clear']);
		expect(button('Re-mark all expired'), 'every stale row is done').toBeUndefined();
		unmount(app!);
		app = null;
		document.body.innerHTML = '';
		await open([fresh, stale, done]);
		click('Re-mark all expired');
		expect(document.body.textContent).toContain('Re-mark 1 expired for another cycle?');
		click('Re-mark');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({ method: 'POST', path: '/api/v1/war-room/renew', body: { items: [stale.item] } });
	});

	it('clears one row through its own route', async () => {
		await open([fresh, stale]);
		const row = document.body.querySelectorAll('li')[1];
		[...row.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Clear')!.click();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toMatchObject({ method: 'DELETE', path: '/api/v1/stories/ABC-311/urgent' });
	});

	it('re-marks one row with its reason prefilled', async () => {
		await open([fresh, stale]);
		expect(document.body.querySelectorAll('li')[0].textContent).not.toContain('Re-mark');
		button('Re-mark ABC-311 Payments outage')!.click();
		flushSync();
		expect(document.body.querySelector('dialog h2')!.textContent).toBe('Mark ABC-311 urgent');
		const input = document.body.querySelector<HTMLInputElement>('dialog input')!;
		expect(input.value).toBe('Still burning');
		click('Mark urgent');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({ method: 'POST', path: '/api/v1/stories/ABC-311/urgent', body: { reason: 'Still burning' } });
	});

	it('links each row to its own page: the drawer for a story', async () => {
		await open([fresh, stale]);
		const hrefs = [...document.body.querySelectorAll('li a')].map((a) => a.getAttribute('href'));
		expect(hrefs).toEqual(['/initiatives/ABC-1', '/?story=ABC-311']);
	});

	it('names every row button by its item', async () => {
		await open([fresh, stale]);
		expect(button('Clear urgent mark on ABC-1 Payments rebuild')).toBeDefined();
		expect(button('Clear urgent mark on ABC-311 Payments outage')).toBeDefined();
		click('End war room');
		expect(button('Clear 2 marks')).toBeDefined();
	});

	it('moves focus into the confirmation and back to the opener on cancel', async () => {
		await open([fresh, stale]);
		click('End war room');
		await vi.waitFor(() => expect(document.activeElement?.hasAttribute('data-confirm')).toBe(true));
		click('Cancel');
		await vi.waitFor(() => expect(document.activeElement).toBe(button('End war room')));
	});

	it('sends what was confirmed, not a row that arrived after the confirmation opened', async () => {
		await open([fresh, stale]);
		click('End war room');
		const extra: WarRoomEntry = { ...fresh, item: { key: 'ABC-2', item: 'epic' }, title: 'Late one' };
		net.entries = [fresh, stale, extra];
		for (const f of live.fns) void f();
		await vi.waitFor(() => expect(document.body.querySelectorAll('li')).toHaveLength(3));
		expect(document.body.textContent).toContain('Clear 2 marks?');
		click('Clear');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect((net.writes[0].body as { items: unknown[] }).items).toEqual([fresh.item, stale.item]);
	});

	it('drops the confirmation when a confirmed row vanishes', async () => {
		await open([fresh, stale]);
		click('End war room');
		net.entries = [fresh];
		for (const f of live.fns) void f();
		await vi.waitFor(() => expect(button('End war room')).toBeDefined());
		expect(document.body.textContent).not.toContain('Clear 2 marks?');
	});

	it('drops a renew confirmation when a confirmed row is no longer stale', async () => {
		await open([fresh, stale]);
		click('Re-mark all expired');
		expect(document.body.textContent).toContain('Re-mark 1 expired for another cycle?');
		net.entries = [fresh, { ...stale, mark: { ...stale.mark, stale: false, age_days: 0 } }];
		for (const f of live.fns) void f();
		await vi.waitFor(() => expect(document.body.textContent).not.toContain('Re-mark 1 expired for another cycle?'));
		expect(button('End war room')).toBeDefined();
	});

	it('moves focus to the next row after a row clear', async () => {
		await open([fresh, stale]);
		button('Clear urgent mark on ABC-1 Payments rebuild')!.click();
		await vi.waitFor(() => expect(document.body.querySelectorAll('li')).toHaveLength(1));
		await vi.waitFor(() => expect(document.activeElement?.closest('li')).toBe(document.body.querySelector('li')));
	});
});
