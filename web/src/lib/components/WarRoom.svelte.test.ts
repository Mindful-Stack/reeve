// @vitest-environment jsdom
// The war room strip: every mark on one line each, fresh first, with clear and renew in bulk behind an inline
// confirmation, and a stale row's renew, clear and promise (kb/ADR-0024 R4). Home mounts it filtered to the viewer's
// stale marks, so it scopes its focus to its own section.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PromiseFact, Sprints, WarRoomEntry } from '#lib/api/types.ts';
import { epic as epicDto, sprint, sprintView, story as storyDto } from '#lib/test/fixtures.ts';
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

const staleEpic: WarRoomEntry = {
	item: { key: 'ABC-40', item: 'epic' },
	title: 'Checkout',
	initiative: { key: 'ABC-1', title: 'Payments rebuild', horizon: 'Now' },
	mark: { ...stale.mark, reason: null, age_days: 20 }
};
const staleInitiative: WarRoomEntry = {
	item: { key: 'ABC-2', item: 'initiative' },
	title: 'Ledger',
	initiative: { key: 'ABC-2', title: 'Ledger', horizon: 'Later' },
	mark: { ...stale.mark, age_days: 30 }
};
const done: WarRoomEntry = {
	item: { key: 'ABC-312', item: 'story' },
	title: 'Shipped fix',
	initiative: null,
	mark: { ...stale.mark, done: true }
};
const fact = (on: string): PromiseFact => ({ on, to: 'Acme', by: 'dana@example.com', at: '2026-11-01T09:00:00Z' });
/** The sprints: this one ends 24 Nov, the next 8 Dec, and the server's date is 12 Nov. */
const sprintsFixture: Sprints = {
	active: sprintView(sprint({ ends_on: '2026-11-24' })),
	draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-08' }),
	closed: [],
	today: '2026-11-12'
};
/** ABC-311 as `GET /stories/ABC-311` answers it: its own promise on 1 Dec. */
const storyRead = storyDto({
	key: 'ABC-311',
	title: 'Payments outage',
	promise: { own: fact('2026-12-01'), epic: null, on: '2026-12-01', holder: 'own', state: 'open', due: 'later', days: null }
});
/** ABC-40 as `GET /epics/ABC-40` answers it: its promise on 5 Dec. */
const epicRead = epicDto({ key: 'ABC-40', title: 'Checkout', promise: { fact: fact('2026-12-05'), due: 'later', past: false } });

const net = vi.hoisted(() => ({
	entries: [] as WarRoomEntry[],
	gets: 0,
	failWarRoom: false,
	writes: [] as { method: string; path: string; body: unknown }[],
	/** The answer to each item read, by path (`/api/v1/stories/ABC-311`). */
	items: {} as Record<string, unknown>,
	/** Item reads that fail, by path. */
	itemFail: [] as string[],
	/** While set for a path, its read answers only when the gate resolves. */
	itemGates: {} as Record<string, Promise<void>>,
	itemReads: [] as string[],
	sprints: null as unknown,
	sprintsGets: 0,
	sprintsFail: false,
	/** While set, a write answers (with the list as it stood when it wrote) only when the gate resolves. */
	writeGate: null as Promise<void> | null,
	/** While set, a war room read waits for the gate, then answers with the list as it stands then. */
	readGate: null as Promise<void> | null,
	/** While set, a sprints read answers (with the sprints as they stood when it was sent) only when the gate resolves. */
	sprintsGate: null as Promise<void> | null
}));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch, failure } = await import('#lib/test/net.ts');
	installFetch(async ({ method, path, body }) => {
		if (method === 'GET' && path === '/api/v1/war-room') {
			net.gets++;
			const gate = net.readGate;
			if (gate) await gate;
			return net.failWarRoom ? failure('the war room is down') : net.entries;
		}
		if (method === 'GET' && path === '/api/v1/sprints') {
			net.sprintsGets++;
			const answer = net.sprintsFail ? failure('no sprints today') : net.sprints;
			const gate = net.sprintsGate;
			if (gate) await gate;
			return answer;
		}
		if (method === 'GET' && /^\/api\/v1\/(stories|epics)\/[^/]+$/.test(path)) {
			net.itemReads.push(path);
			const gate = net.itemGates[path];
			if (gate) await gate;
			if (net.itemFail.includes(path)) return failure(`cannot read ${path}`);
			return net.items[path];
		}
		if (method !== 'GET') {
			net.writes.push({ method, path, body });
			const sent = (body as { items?: { key: string }[]; item?: { key: string } } | null) ?? {};
			const keys = sent.items?.map((r) => r.key) ?? (sent.item ? [sent.item.key] : []);
			if (path === '/api/v1/war-room/clear' || path === '/api/v1/war-room/promise') {
				net.entries = net.entries.filter((e) => !keys.includes(e.item.key));
			}
			if (path === '/api/v1/war-room/renew') {
				net.entries = net.entries.map((e) => (keys.includes(e.item.key) ? { ...e, mark: { ...e.mark, stale: false, age_days: 0 } } : e));
			}
			if (method === 'DELETE') net.entries = net.entries.filter((e) => !path.includes(`/${e.item.key}/`));
			const answer = path.startsWith('/api/v1/war-room') ? net.entries : {};
			if (net.writeGate) await net.writeGate;
			return answer;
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
	net.failWarRoom = false;
	net.writes.length = 0;
	net.items = {};
	net.itemFail = [];
	net.itemGates = {};
	net.itemReads.length = 0;
	net.sprints = sprintsFixture;
	net.sprintsGets = 0;
	net.sprintsFail = false;
	net.writeGate = null;
	net.readGate = null;
	net.sprintsGate = null;
	live.fns.length = 0;
});

type Props = Record<string, unknown>;
async function open(entries: WarRoomEntry[], props: Props = {}) {
	net.entries = entries;
	app = mount(WarRoom, { target: document.body, props });
	const label = (props.label as string | undefined) ?? 'War room';
	if (entries.length) await vi.waitFor(() => expect(document.body.querySelector(`section[aria-label="${label}"]`)).not.toBeNull());
	else await new Promise((r) => setTimeout(r, 20));
	flushSync();
}
/** The mounted strip's exported `reload()`. */
const reload = () => (app as unknown as { reload: () => Promise<void> }).reload();
const confirmButton = () => document.body.querySelector<HTMLButtonElement>('[data-confirm]')!;
const dialog = () => document.body.querySelector('dialog');
const alertText = () => document.body.querySelector('section [role="alert"]')?.textContent;
/** A promise the test resolves itself: an item read held until `release()`. */
function held() {
	let release = () => {};
	const gate = new Promise<void>((r) => (release = r));
	return { gate, release };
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
	it('lists fresh, then stale, and mutes only done rows', async () => {
		await open([fresh, stale, done]);
		const region = document.body.querySelector('section[aria-label="War room"]')!;
		expect(region.querySelector('h2')!.textContent).toBe('War room');
		const rows = region.querySelectorAll('li');
		expect(rows).toHaveLength(3);
		expect(rows[0].textContent).toContain('Payments rebuild');
		expect(rows[0].textContent).toContain('Now');
		// The same wording as the item pages' own-mark line (ownMarkText), and the item type before the key.
		expect(rows[0].querySelector('.why')!.textContent).toBe("marked by dana, 1 d ago · 'Customer escalation'");
		expect(rows[0].querySelector('.key')!.textContent).toBe('initiative ABC-1');
		expect(rows[1].querySelector('.key')!.textContent).toBe('story ABC-311');
		expect(rows[1].classList.contains('done'), 'a stale row is not muted').toBe(false);
		expect(rows[1].querySelector('.why')!.textContent).toBe("marked by dana, 9 d ago · 'Still burning' · stale");
		expect([...rows[1].querySelectorAll('button')].map((b) => b.textContent?.trim())).toEqual(['Renew', 'Clear', 'Promise…']);
		expect(rows[2].classList.contains('done')).toBe(true);
		expect(rows[0].classList.contains('done')).toBe(false);
		expect(region.textContent).not.toContain('expired');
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
		confirmButton().click();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({
			method: 'POST',
			path: '/api/v1/war-room/clear',
			body: { items: [fresh.item, stale.item] }
		});
		await vi.waitFor(() => expect(document.body.querySelector('section[aria-label="War room"]')).toBeNull());
	});

	it('renews only the stale rows that are not done', async () => {
		await open([fresh, stale, done]);
		click('Renew all stale');
		expect(document.body.textContent).toContain('Renew 1 stale mark?');
		expect(confirmButton().textContent).toBe('Renew');
		expect(confirmButton().getAttribute('aria-label')).toBe('Renew 1 mark');
		confirmButton().click();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({ method: 'POST', path: '/api/v1/war-room/renew', body: { items: [stale.item] } });
	});

	it('never offers to renew a done story, alone or in bulk', async () => {
		await open([fresh, done]);
		const row = document.body.querySelectorAll('li')[1];
		expect(row.querySelector('.why')!.textContent).toContain(' · done: makes nothing urgent');
		expect(row.classList.contains('done')).toBe(true);
		expect([...row.querySelectorAll('button')].map((b) => b.textContent?.trim())).toEqual(['Clear']);
		expect(button('Renew all stale'), 'every stale row is done').toBeUndefined();
	});

	it('clears one row through its own route', async () => {
		await open([fresh, stale]);
		const row = document.body.querySelectorAll('li')[1];
		[...row.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Clear')!.click();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toMatchObject({ method: 'DELETE', path: '/api/v1/stories/ABC-311/urgent' });
	});

	it('renews one stale row without a dialog', async () => {
		const onchange = vi.fn();
		await open([fresh, stale], { onchange });
		expect(document.body.querySelectorAll('li')[0].textContent).not.toContain('Renew');
		button('Renew urgent mark on ABC-311 Payments outage')!.click();
		flushSync();
		expect(dialog()).toBeNull();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({ method: 'POST', path: '/api/v1/war-room/renew', body: { items: [stale.item] } });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelectorAll('li')[1].querySelector('.why')!.textContent).not.toContain('stale');
		});
		expect(onchange).toHaveBeenCalledTimes(1);
		expect(dialog()).toBeNull();
	});

	it('links each row to its own page: the drawer for a story', async () => {
		await open([fresh, stale]);
		const hrefs = [...document.body.querySelectorAll('li a')].map((a) => a.getAttribute('href'));
		expect(hrefs).toEqual(['/initiatives/ABC-1', '/?story=ABC-311']);
	});

	it('names every row button by its item', async () => {
		await open([fresh, stale, staleInitiative]);
		const labels = (i: number) => [...document.body.querySelectorAll('li')[i].querySelectorAll('button')].map((b) => b.getAttribute('aria-label'));
		expect(labels(0)).toEqual(['Clear urgent mark on ABC-1 Payments rebuild']);
		expect(labels(1)).toEqual([
			'Renew urgent mark on ABC-311 Payments outage',
			'Clear urgent mark on ABC-311 Payments outage',
			'Promise ABC-311 Payments outage…'
		]);
		expect(labels(2), 'an initiative is never promised').toEqual(['Renew urgent mark on ABC-2 Ledger', 'Clear urgent mark on ABC-2 Ledger']);
		click('End war room');
		expect(button('Clear 3 marks')).toBeDefined();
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
		confirmButton().click();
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
		click('Renew all stale');
		expect(document.body.textContent).toContain('Renew 1 stale mark?');
		net.entries = [fresh, { ...stale, mark: { ...stale.mark, stale: false, age_days: 0 } }];
		for (const f of live.fns) void f();
		await vi.waitFor(() => expect(document.body.textContent).not.toContain('Renew 1 stale mark?'));
		expect(button('End war room')).toBeDefined();
	});

	it('moves focus to the next row after a row clear', async () => {
		await open([fresh, stale]);
		button('Clear urgent mark on ABC-1 Payments rebuild')!.click();
		await vi.waitFor(() => expect(document.body.querySelectorAll('li')).toHaveLength(1));
		await vi.waitFor(() => expect(document.activeElement?.closest('li')).toBe(document.body.querySelector('li')));
	});

	it('disables bulk renew above 100 stale rows and says why', async () => {
		const many = Array.from({ length: 101 }, (_, i): WarRoomEntry => ({ ...stale, item: { key: `ABC-${1000 + i}`, item: 'story' }, title: `Row ${i}` }));
		await open(many);
		const section = document.body.querySelector('section[aria-label="War room"]')!;
		expect(button('Renew all stale')!.disabled).toBe(true);
		expect(section.textContent).toContain('More than 100 stale marks: renew them row by row');
		unmount(app!);
		app = null;
		document.body.innerHTML = '';
		await open(many.slice(0, 100));
		expect(button('Renew all stale')!.disabled).toBe(false);
		expect(document.body.textContent).not.toContain('More than 100 stale marks');
	});

	it('disables End war room above 100 marks and says why', async () => {
		const many = Array.from({ length: 101 }, (_, i): WarRoomEntry => ({ ...fresh, item: { key: `ABC-${1000 + i}`, item: 'story' }, title: `Row ${i}` }));
		await open(many);
		const section = document.body.querySelector('section[aria-label="War room"]')!;
		expect(button('End war room')!.disabled).toBe(true);
		expect(section.textContent).toContain('More than 100 marks: clear them row by row');
		unmount(app!);
		app = null;
		document.body.innerHTML = '';
		await open(many.slice(0, 100));
		expect(button('End war room')!.disabled).toBe(false);
		expect(document.body.textContent).not.toContain('More than 100 marks');
	});

	it('a write answered after a newer read landed never brings back what that read removed', async () => {
		await open([stale, staleEpic]);
		const w = held();
		net.writeGate = w.gate;
		click('Renew urgent mark on ABC-311 Payments outage');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		// ABC-40 is cleared in another tab after the renewal took its answer; the live refresh removes it.
		net.entries = net.entries.filter((e) => e.item.key !== 'ABC-40');
		await reload();
		flushSync();
		expect(document.body.querySelectorAll('li')).toHaveLength(1);
		const gets = net.gets;
		w.release();
		await vi.waitFor(() => expect(net.gets).toBeGreaterThan(gets));
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect([...document.body.querySelectorAll('li')].map((l) => l.querySelector('.key')?.textContent)).toEqual(['story ABC-311']);
		expect(button('Renew urgent mark on ABC-311 Payments outage')).toBeUndefined();
	});

	it('a write never brings back what a read already in flight when it started removed', async () => {
		await open([stale, staleEpic]);
		// A live refresh is out before the renewal and takes its snapshot late.
		const r = held();
		net.readGate = r.gate;
		const before = net.gets;
		const refresh = reload();
		await vi.waitFor(() => expect(net.gets).toBe(before + 1));
		net.readGate = null;
		const w = held();
		net.writeGate = w.gate;
		click('Renew urgent mark on ABC-311 Payments outage');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		// The renewal took its answer with both rows; then ABC-40 is cleared in another tab, and the refresh sees that.
		net.entries = net.entries.filter((e) => e.item.key !== 'ABC-40');
		r.release();
		await refresh;
		flushSync();
		const keys = () => [...document.body.querySelectorAll('li')].map((l) => l.querySelector('.key')?.textContent);
		expect(keys()).toEqual(['story ABC-311']);
		// The renewal answers, and the read that settles it is held: ABC-40 stays gone meanwhile.
		const g = held();
		net.readGate = g.gate;
		const gets = net.gets;
		w.release();
		await vi.waitFor(() => expect(net.gets).toBe(gets + 1));
		await new Promise((res) => setTimeout(res, 20));
		flushSync();
		expect(keys()).toEqual(['story ABC-311']);
		g.release();
		await vi.waitFor(() => {
			flushSync();
			expect(button('Renew urgent mark on ABC-311 Payments outage')).toBeUndefined();
		});
		expect(keys()).toEqual(['story ABC-311']);
	});

	/** Renews ABC-311 while a live read is out, so its answer is settled by a fresh read, and fails every read from then
	 *  on: the reconciliation read after the write fails. */
	async function renewThenFailTheRead() {
		const r = held();
		net.readGate = r.gate;
		const before = net.gets;
		const refresh = reload();
		await vi.waitFor(() => expect(net.gets).toBe(before + 1));
		net.readGate = null;
		net.failWarRoom = true;
		click('Renew urgent mark on ABC-311 Payments outage');
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		r.release();
		await refresh;
	}

	it('a failed read after a write shows a retryable error instead of the rows it could not confirm', async () => {
		await open([stale, staleEpic]);
		await renewThenFailTheRead();
		await vi.waitFor(() => {
			flushSync();
			expect(alertText()).toContain('Could not refresh the war room: the war room is down');
		});
		// The rows may be the ones the renewal replaced: none is shown, so none can be acted on.
		expect(document.body.querySelectorAll('section[aria-label="War room"] li')).toHaveLength(0);
		expect(button('Renew urgent mark on ABC-311 Payments outage')).toBeUndefined();
		expect(button('End war room')).toBeUndefined();
		// Retry reads again: the rows come back as the server has them now, and the error goes.
		net.failWarRoom = false;
		click('Retry');
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelectorAll('section[aria-label="War room"] li')).toHaveLength(2);
		});
		expect(alertText()).toBeUndefined();
		expect(button('Renew urgent mark on ABC-311 Payments outage')).toBeUndefined();
		expect(button('Renew urgent mark on ABC-40 Checkout')).toBeDefined();
	});

	it('a live read that supersedes the write\'s own read, both failing, still shows the retryable error', async () => {
		await open([stale, staleEpic]);
		const r = held();
		net.readGate = r.gate;
		net.failWarRoom = true;
		const before = net.gets;
		const first = reload();
		await vi.waitFor(() => expect(net.gets).toBe(before + 1));
		click('Renew urgent mark on ABC-311 Payments outage');
		await vi.waitFor(() => expect(net.gets).toBe(before + 2)); // the write's own reconciling read, held
		const second = reload(); // the write's live event: a newer read that supersedes it
		await vi.waitFor(() => expect(net.gets).toBe(before + 3));
		r.release();
		await first;
		await second;
		await vi.waitFor(() => {
			flushSync();
			expect(alertText()).toContain('Could not refresh the war room: the war room is down');
		});
		expect(button('Renew urgent mark on ABC-311 Payments outage')).toBeUndefined();
		expect(button('End war room')).toBeUndefined();
		net.readGate = null;
		net.failWarRoom = false;
		click('Retry');
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelectorAll('section[aria-label="War room"] li')).toHaveLength(2);
		});
		expect(alertText()).toBeUndefined();
	});

	it('a failed read after a write hides the strip when keepOnFailure is false', async () => {
		await open([stale, staleEpic], { keepOnFailure: false });
		await renewThenFailTheRead();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('section')).toBeNull();
		});
	});

	it('turns a stale row into a promise after reading the item and the sprints', async () => {
		const onchange = vi.fn();
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		await open([fresh, stale], { onchange });
		button('Promise ABC-311 Payments outage…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()?.querySelector('h2')?.textContent).toBe('Turn the urgent mark on ABC-311 into a promise');
		});
		expect(net.itemReads).toEqual(['/api/v1/stories/ABC-311']);
		expect(dialog()!.querySelector<HTMLInputElement>('input[type="date"]')!.value).toBe('2026-12-01');
		await vi.waitFor(() => {
			flushSync();
			expect([...dialog()!.querySelectorAll('button')].some((b) => b.textContent === 'End of next sprint (8 Dec)')).toBe(true);
		});
		expect(net.sprintsGets).toBe(1);
		dialog()!.querySelector('form')!.requestSubmit();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0]).toEqual({
			method: 'POST',
			path: '/api/v1/war-room/promise',
			body: { item: { key: 'ABC-311', item: 'story' }, on: '2026-12-01', mark_at: stale.mark.at }
		});
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()).toBeNull();
			expect(document.body.querySelectorAll('li')).toHaveLength(1);
		});
		expect(onchange).toHaveBeenCalledTimes(1);
	});

	it('shows a failed item read in the strip and opens no dialog', async () => {
		net.itemFail = ['/api/v1/stories/ABC-311'];
		await open([stale]);
		button('Promise ABC-311 Payments outage…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(alertText()).toContain('cannot read /api/v1/stories/ABC-311');
		});
		expect(dialog()).toBeNull();
		expect(net.writes).toEqual([]);
	});

	it('a slower read for an earlier Promise… click never opens over a later one', async () => {
		const a = held();
		const b = held();
		net.itemGates['/api/v1/stories/ABC-311'] = a.gate;
		net.itemGates['/api/v1/epics/ABC-40'] = b.gate;
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		net.items['/api/v1/epics/ABC-40'] = epicRead;
		await open([stale, staleEpic]);
		button('Promise ABC-311 Payments outage…')!.click();
		button('Promise ABC-40 Checkout…')!.click();
		await vi.waitFor(() => expect(net.itemReads).toHaveLength(2));
		b.release();
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()?.querySelector('h2')?.textContent).toBe('Turn the urgent mark on ABC-40 into a promise');
		});
		a.release();
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(document.body.querySelectorAll('dialog')).toHaveLength(1);
		expect(dialog()!.querySelector('h2')!.textContent).toBe('Turn the urgent mark on ABC-40 into a promise');
		expect(dialog()!.querySelector<HTMLInputElement>('input[type="date"]')!.value).toBe('2026-12-05');
		dialog()!.querySelector('form')!.requestSubmit();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0].body).toEqual({ item: { key: 'ABC-40', item: 'epic' }, on: '2026-12-05', mark_at: staleEpic.mark.at });
	});

	it('a failure answering for a superseded Promise… click sets no error', async () => {
		const a = held();
		net.itemGates['/api/v1/stories/ABC-311'] = a.gate;
		net.itemFail = ['/api/v1/stories/ABC-311'];
		net.items['/api/v1/epics/ABC-40'] = epicRead;
		await open([stale, staleEpic]);
		button('Promise ABC-311 Payments outage…')!.click();
		button('Promise ABC-40 Checkout…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()?.querySelector('h2')?.textContent).toBe('Turn the urgent mark on ABC-40 into a promise');
		});
		a.release();
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(alertText()).toBeUndefined();
		expect(dialog()).not.toBeNull();
	});

	for (const [what, after] of [
		['fresh', [{ ...stale, mark: { ...stale.mark, stale: false, age_days: 0 } }]],
		['done', [{ ...stale, mark: { ...stale.mark, done: true } }]],
		['cleared', [fresh]]
	] as [string, WarRoomEntry[]][]) {
		it(`a live refresh that makes the row ineligible (${what}) while its item read is held opens no dialog`, async () => {
			const a = held();
			net.itemGates['/api/v1/stories/ABC-311'] = a.gate;
			net.items['/api/v1/stories/ABC-311'] = storyRead;
			await open([fresh, stale]);
			button('Promise ABC-311 Payments outage…')!.click();
			await vi.waitFor(() => expect(net.itemReads).toHaveLength(1));
			net.entries = after;
			await reload();
			flushSync();
			a.release();
			await new Promise((r) => setTimeout(r, 20));
			flushSync();
			expect(dialog()).toBeNull();
			expect(alertText()).toBeUndefined();
			expect(net.writes.filter((w) => w.path === '/api/v1/war-room/promise')).toEqual([]);
		});
	}

	it('a row that turns ineligible while the dialog is open is not saved', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		await open([fresh, stale]);
		button('Promise ABC-311 Payments outage…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()).not.toBeNull();
		});
		net.entries = [fresh, { ...stale, mark: { ...stale.mark, stale: false, age_days: 0 } }];
		await reload();
		flushSync();
		const date = dialog()!.querySelector<HTMLInputElement>('input[type="date"]')!;
		date.value = '2026-12-24';
		date.dispatchEvent(new Event('input', { bubbles: true }));
		flushSync();
		dialog()!.querySelector('form')!.requestSubmit();
		await vi.waitFor(() => {
			flushSync();
			expect(dialog()).toBeNull();
		});
		expect(net.writes.filter((w) => w.path === '/api/v1/war-room/promise')).toEqual([]);
		expect(alertText()).toBe('The urgent mark on ABC-311 is no longer stale; nothing was saved.');
	});

	it('uses the host\'s sprints and reads none', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		net.sprints = null;
		await open([stale], { sprints: { ...sprintsFixture, draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-15' }) } });
		button('Promise ABC-311 Payments outage…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect([...(dialog()?.querySelectorAll('button') ?? [])].some((b) => b.textContent === 'End of next sprint (15 Dec)')).toBe(true);
		});
		expect(net.sprintsGets).toBe(0);
	});

	it('follows the host\'s sprints while the dialog is open', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		const props = $state({ sprints: { ...sprintsFixture, draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-15' }) } as Sprints });
		await open([stale], props);
		button('Promise ABC-311 Payments outage…')!.click();
		const shortcut = (label: string) => [...(dialog()?.querySelectorAll('button') ?? [])].find((b) => b.textContent === label);
		await vi.waitFor(() => {
			flushSync();
			expect(shortcut('End of next sprint (15 Dec)')).toBeDefined();
		});
		shortcut('End of next sprint (15 Dec)')!.click();
		flushSync();
		// The sprint's end moves elsewhere and the host refetches: the dialog offers the new end and sends the date shown.
		props.sprints = { ...sprintsFixture, draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-18' }) };
		flushSync();
		expect(shortcut('End of next sprint (18 Dec)')).toBeDefined();
		dialog()!.querySelector('form')!.requestSubmit();
		await vi.waitFor(() => expect(net.writes).toHaveLength(1));
		expect(net.writes[0].body).toEqual({ item: { key: 'ABC-311', item: 'story' }, on: '2026-12-15', mark_at: stale.mark.at });
	});

	it('rereads its own sprints on a live change while the dialog is open', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		await open([stale]);
		button('Promise ABC-311 Payments outage…')!.click();
		const shortcut = (label: string) => [...(dialog()?.querySelectorAll('button') ?? [])].find((b) => b.textContent === label);
		await vi.waitFor(() => {
			flushSync();
			expect(shortcut('End of next sprint (8 Dec)')).toBeDefined();
		});
		net.sprints = { ...sprintsFixture, draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-11' }) };
		for (const fn of live.fns) await fn();
		await vi.waitFor(() => {
			flushSync();
			expect(shortcut('End of next sprint (11 Dec)')).toBeDefined();
		});
		expect(net.sprintsGets).toBe(2);
	});

	it('an older sprints read answering last never brings back an older sprint end', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		await open([stale]);
		button('Promise ABC-311 Payments outage…')!.click();
		const shortcut = (label: string) => [...(dialog()?.querySelectorAll('button') ?? [])].find((b) => b.textContent === label);
		await vi.waitFor(() => {
			flushSync();
			expect(shortcut('End of next sprint (8 Dec)')).toBeDefined();
		});
		// A live change's reread is held with the 8 Dec end; a later one answers with 11 Dec; then the first answers.
		const h = held();
		net.sprintsGate = h.gate;
		for (const fn of live.fns) await fn();
		await vi.waitFor(() => expect(net.sprintsGets).toBe(2));
		net.sprintsGate = null;
		net.sprints = { ...sprintsFixture, draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-11' }) };
		for (const fn of live.fns) await fn();
		await vi.waitFor(() => {
			flushSync();
			expect(shortcut('End of next sprint (11 Dec)')).toBeDefined();
		});
		h.release();
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(shortcut('End of next sprint (11 Dec)')).toBeDefined();
		expect(shortcut('End of next sprint (8 Dec)')).toBeUndefined();
	});

	it('a failed read empties the strip when keepOnFailure is false, and keeps it otherwise', async () => {
		await open([fresh, stale], { keepOnFailure: false });
		net.failWarRoom = true;
		await reload();
		flushSync();
		expect(document.body.querySelector('section')).toBeNull();
		unmount(app!);
		app = null;
		document.body.innerHTML = '';
		net.failWarRoom = false;
		await open([fresh, stale]);
		net.failWarRoom = true;
		await reload();
		flushSync();
		expect(document.body.querySelectorAll('section[aria-label="War room"] li')).toHaveLength(2);
	});

	it('says shortcuts are unavailable when the sprints read fails', async () => {
		net.items['/api/v1/stories/ABC-311'] = storyRead;
		net.sprintsFail = true;
		await open([stale]);
		button('Promise ABC-311 Payments outage…')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('[data-testid="promise-shortcuts-unavailable"]')).not.toBeNull();
		});
	});

	it('filters, names and scopes itself', async () => {
		net.entries = [fresh, stale, staleEpic];
		const target = document.createElement('div');
		document.body.append(target);
		const first = mount(WarRoom, { target, props: {} });
		const second = document.createElement('div');
		document.body.append(second);
		app = mount(WarRoom, {
			target: second,
			props: { filter: (e: WarRoomEntry) => e.mark.stale, heading: 'Your stale marks', label: 'Your stale marks', bulk: false }
		});
		await vi.waitFor(() => expect(document.body.querySelector('section[aria-label="Your stale marks"]')).not.toBeNull());
		await vi.waitFor(() => expect(document.body.querySelector('section[aria-label="War room"]')).not.toBeNull());
		flushSync();
		const mine = document.body.querySelector<HTMLElement>('section[aria-label="Your stale marks"]')!;
		expect(mine.querySelector('h2')!.textContent).toBe('Your stale marks');
		expect([...mine.querySelectorAll('li .key')].map((k) => k.textContent)).toEqual(['story ABC-311', 'epic ABC-40']);
		expect(mine.querySelector('[data-bulk]')).toBeNull();
		expect([...mine.querySelectorAll('button')].some((b) => b.textContent?.trim() === 'End war room')).toBe(false);
		mine.querySelector<HTMLButtonElement>('button[aria-label="Clear urgent mark on ABC-311 Payments outage"]')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('section[aria-label="Your stale marks"]')!.querySelectorAll('li')).toHaveLength(1);
			expect(document.activeElement?.closest('section')).toBe(document.body.querySelector('section[aria-label="Your stale marks"]'));
		});
		unmount(first);
	});

	it('renders nothing when the filter keeps no row', async () => {
		net.entries = [fresh];
		app = mount(WarRoom, { target: document.body, props: { filter: (e: WarRoomEntry) => e.mark.stale, label: 'Your stale marks' } });
		await vi.waitFor(() => expect(net.gets).toBeGreaterThan(0));
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(document.body.querySelector('section')).toBeNull();
	});
});
