// @vitest-environment jsdom
// Home: the decisions I decide (hidden for a non-decider, shown for a review count alone, the first three with a fold),
// Under way and its todo line, Pick next with Start (moved and focused, override prompt), the decision flag, the sprint,
// a failed reload that keeps the page, and the live refetch.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DecisionQueueEntry, Sprints, StoryWithReadiness, WarRoomEntry } from '#lib/api/types.ts';
import { goto } from '$app/navigation';
import { today } from '#lib/decisions.ts';
import { sprintLine } from '#lib/home.ts';
import { session } from '#lib/me.svelte.ts';
import { RULE } from '#lib/sprint.ts';
import { decision, goal, me, queueEntry, queueSummary, sprint, sprintView, withReadiness } from '#lib/test/fixtures.ts';
import type { FakePage } from '#lib/test/net.ts';
import Home from './+page.svelte';

const live = vi.hoisted(() => ({ fns: [] as (() => unknown)[] }));
vi.mock('#lib/events.svelte.ts', async (orig) => ({
	...(await orig<typeof import('#lib/events.svelte.ts')>()),
	onLive: (fn: () => unknown) => {
		live.fns.push(fn);
	}
}));

const route = vi.hoisted(() => ({ fake: null as null | FakePage }));
vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	route.fake = fakePage({ url: '/' });
	return { page: route.fake.page };
});
vi.mock('$app/navigation', () => ({ goto: vi.fn((to: string | URL) => route.fake!.goto(to)) }));

type Net = {
	gets: string[];
	posts: { path: string; body: unknown }[];
	entries: DecisionQueueEntry[];
	blocked: number;
	ready: StoryWithReadiness[];
	mine: StoryWithReadiness[];
	sprints: Sprints;
	failQueue: boolean;
	move: 'ok' | 'override';
	/** The war room `GET /war-room` answers; Home's strip filters it to the viewer's stale marks. */
	warRoom: WarRoomEntry[];
	failWarRoom: boolean;
};
const net = vi.hoisted(() => ({ state: null as unknown as Net }));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch, failure, json } = await import('#lib/test/net.ts');
	installFetch(({ method, path, url, body }) => {
		const n = net.state;
		if (method === 'GET' && path === '/api/v1/war-room') {
			n.gets.push(path);
			return n.failWarRoom ? failure('the war room is down') : n.warRoom;
		}
		// One story's read (the conversion reads the item's current promise): a fifth path segment.
		if (method === 'GET' && path.startsWith('/api/v1/stories/') && path.split('/').length === 5) {
			n.gets.push(path);
			const key = path.split('/')[4];
			return { ...withReadiness({ key }).story, promise: null };
		}
		if (method === 'POST' && path.startsWith('/api/v1/war-room/')) {
			n.posts.push({ path, body });
			const sent = body as { items?: { key: string }[]; item?: { key: string } };
			const keys = sent.items?.map((r) => r.key) ?? (sent.item ? [sent.item.key] : []);
			if (path === '/api/v1/war-room/renew') {
				n.warRoom = n.warRoom.map((e) => (keys.includes(e.item.key) ? { ...e, mark: { ...e.mark, stale: false, age_days: 0 } } : e));
			} else {
				n.warRoom = n.warRoom.filter((e) => !keys.includes(e.item.key));
			}
			return n.warRoom;
		}
		if (method === 'POST') {
			n.posts.push({ path, body });
			if (n.move === 'override') return json({ outcome: 'refused', reasons: [{ reason: 'no_criteria' }], overridable: true }, 422);
			const key = path.split('/')[4];
			const row = n.ready.find((r) => r.story.key === key)!;
			n.ready = n.ready.filter((r) => r !== row);
			const moved = { ...row.story, delivery: 'in_progress' as const, owner: 'me@example.com', version: 2 };
			n.mine = [...n.mine, { story: moved, readiness: row.readiness }];
			return moved;
		}
		n.gets.push(path);
		switch (path) {
			case '/api/v1/sprints':
				return n.sprints;
			case '/api/v1/decisions/queue':
				if (n.failQueue) return failure('the queue is down');
				return { entries: n.entries, summary: queueSummary({ blocked_stories: n.blocked }) };
			case '/api/v1/stories': {
				const q = url.searchParams;
				if (q.get('ready') === 'true' && q.get('delivery') === 'todo') return n.ready;
				// Under way reads my unfinished stories only: without the owner and done filters it would list everyone's.
				if (q.get('owner') === 'me@example.com' && q.get('done') === 'none') return n.mine;
				throw new Error(`unexpected story query ${q}`);
			}
		}
		throw new Error(`unexpected GET ${path}`);
	});
	return orig();
});

let app: ReturnType<typeof mount> | null = null;
beforeEach(() => {
	session.me = me();
	live.fns.length = 0;
	net.state = {
		gets: [], posts: [], entries: [], blocked: 0, ready: [], mine: [],
		sprints: { active: null, closed: [], draft: null, today: '2026-11-12' }, failQueue: false, move: 'ok',
		warRoom: [], failWarRoom: false
	};
	vi.mocked(goto).mockClear();
});
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
});

async function open() {
	app = mount(Home, { target: document.body });
	await vi.waitFor(() => {
		flushSync();
		expect(document.body.textContent).toContain('Pick next');
	});
}
const text = () => document.body.textContent ?? '';
const heading = (name: string) => [...document.body.querySelectorAll('h2')].find((h) => h.textContent === name);

describe('home', () => {
	it('hides Decisions you decide from someone who decides nothing', async () => {
		net.state.entries = [queueEntry({ lane: 'this_sprint', decision: decision({ id: 4, decider: 'other@example.com' }) })];
		await open();
		expect(heading('Decisions you decide')).toBeUndefined();
		expect(text()).toContain('Nothing under way.');
	});

	it('shows the section for a record to review alone, linking to my queue', async () => {
		net.state.entries = [queueEntry({ lane: 'beyond', next_step: { kind: 'review_record', pr_url: 'https://github.com/o/r/pull/1' }, decision: decision({ id: 5, decider: 'me@example.com' }) })];
		await open();
		expect(heading('Decisions you decide')).toBeDefined();
		const review = [...document.body.querySelectorAll('a')].find((a) => a.textContent === '1 record to review →')!;
		expect(review.getAttribute('href')).toBe('/decisions?mine=1');
		expect(text()).toContain('1 more not needed in a sprint yet.');
	});

	it('lists urgent work first in Pick next and Start makes an unowned story mine', async () => {
		net.state.ready = [withReadiness({ key: 'P-1', title: 'plain work' }), withReadiness({ key: 'U-1', title: 'urgent work', urgent_sources: [{ item: 'story', key: 'U-1' }] })];
		await open();
		const keys = [...document.body.querySelectorAll('section[aria-labelledby="home-pick-next"] li')].map((li) => li.getAttribute('data-key'));
		expect(keys).toEqual(['U-1', 'P-1']);
		(document.body.querySelector('button[aria-label="Start U-1"]') as HTMLButtonElement).click();
		await vi.waitFor(() => {
			flushSync();
			expect(text()).toContain('U-1 is yours now.');
		});
		expect(net.state.posts).toEqual([{ path: '/api/v1/stories/U-1/move', body: { version: 1, to: 'in_progress' } }]);
		// Only the reload after the move puts the story under Under way, and focus follows it there.
		const moved = document.body.querySelector('section[aria-labelledby="home-under-way"] [data-key="U-1"] a');
		expect(moved?.textContent).toBe('urgent work');
		expect(document.activeElement).toBe(moved);
	});

	it('offers the override prompt when Start is refused for readiness', async () => {
		net.state.ready = [withReadiness({ key: 'U-1' })];
		net.state.move = 'override';
		await open();
		(document.body.querySelector('button[aria-label="Start U-1"]') as HTMLButtonElement).click();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('dialog')?.textContent).toContain('U-1');
		});
		expect(text()).not.toContain('was not moved'); // not the notice an automation token would get
	});

	it('flags the stories that wait on a decision and links to what is not ready', async () => {
		net.state.blocked = 3;
		await open();
		expect(text()).toContain('3 stories held by a decision.');
		const link = [...document.body.querySelectorAll('a')].find((a) => a.textContent === 'See what is not ready →')!;
		expect(link.getAttribute('href')).toBe('/board?notready=1');
	});

	it('lists the first three decisions needed soon and folds the rest behind a button', async () => {
		net.state.entries = [1, 2, 3, 4].map((id) => queueEntry({ lane: 'this_sprint', decision: decision({ id, title: `decision ${id}`, decider: 'me@example.com' }) }));
		await open();
		const rows = () => document.body.querySelectorAll('section[aria-labelledby="home-decisions"] [data-decision-row]').length;
		expect(rows()).toBe(3);
		const fold = [...document.body.querySelectorAll('button')].find((b) => b.textContent === '1 more')!;
		fold.click();
		flushSync();
		expect(rows()).toBe(4);
		expect(fold.textContent).toBe('Show fewer');
	});

	it('says how many of my todo stories are ready, linking to them in the backlog', async () => {
		net.state.mine = [
			withReadiness({ key: 'A', title: 'started work', delivery: 'in_progress' }),
			withReadiness({ key: 'B' }),
			withReadiness({ key: 'C' }, [{ reason: 'no_criteria' }])
		];
		await open();
		const line = [...document.body.querySelectorAll('a')].find((a) => a.textContent === '2 of yours in todo, 1 ready →')!;
		expect(line.getAttribute('href')).toBe('/backlog?mine=1');
		expect(text()).toContain('started work');
		expect(text()).not.toContain('Nothing under way.');
	});

	it('names the active sprint by its dates and opens the board filtered to a goal', async () => {
		const s = sprint({ starts_on: '2026-11-10', ends_on: '2026-11-24', goals: [goal({ id: 7, outcome: 'ship home' })] });
		net.state.sprints = { active: sprintView(s), closed: [], draft: null, today: '2026-11-12' };
		await open();
		expect(text()).toContain(sprintLine(s, today()));
		expect(heading('The sprint')).toBeDefined();
		(document.body.querySelector('[data-testid="goal-chip-7"]') as HTMLButtonElement).click();
		expect(vi.mocked(goto)).toHaveBeenCalledWith('/board?goal=7');
	});

	it('the sprint strip shows each goal with counts and confidence, Upkeep with its share, and the counting rule', async () => {
		const s = sprint({
			goals: [goal({ id: 1, outcome: 'Ship the import', confidence: 'at_risk' }), goal({ id: 2, outcome: 'Faster board' })]
		});
		net.state.sprints = {
			active: sprintView(s, {
				counts: {
					completed: 3,
					upkeep_completed: 1,
					goals: [
						{ goal_id: 1, completed: 2, in_flight: 1, todo: 4, in_review: 0, blocked_decisions: 0 },
						{ goal_id: 2, completed: 0, in_flight: 0, todo: 1, in_review: 0, blocked_decisions: 0 }
					]
				}
			}),
			closed: [],
			draft: null,
			today: '2026-11-12'
		};
		await open();
		const strip = document.body.querySelector('[data-testid="goals-strip"]')!;
		const chip = (id: number | 'upkeep') => strip.querySelector<HTMLButtonElement>(`[data-testid="goal-chip-${id}"]`)!;
		const chips = [...strip.querySelectorAll('button')];
		expect(chips.map((b) => b.dataset.testid)).toEqual(['goal-chip-1', 'goal-chip-2', 'goal-chip-upkeep']);
		expect(chip(1).textContent).toContain('Ship the import');
		expect(chip(1).textContent).toContain('2 / 1 / 4');
		expect(chip(1).querySelector('[role="img"]')?.getAttribute('aria-label')).toBe('confidence: at risk');
		expect(chip(2).querySelector('[role="img"]')?.getAttribute('aria-label')).toBe('confidence: not recorded');
		expect(chip('upkeep').textContent?.trim()).toBe('Upkeep');
		expect(chip('upkeep').title).toBe('1 of 3 completed stories were upkeep (33%; team line 20%)');
		// kb/ADR-0014 R2: the rule is a visible line where counts show, not only a tooltip.
		expect(strip.getAttribute('title')).toBe(RULE);
		expect(strip.querySelector('.rule')?.textContent).toBe(RULE);
		// The pills open the board; they are not toggles and carry no pressed state.
		expect(chips.some((b) => b.hasAttribute('aria-pressed'))).toBe(false);

		chip('upkeep').click();
		expect(vi.mocked(goto)).toHaveBeenCalledWith('/board?goal=none');
	});

	it('keeps the page and says so when a live reload fails', async () => {
		net.state.ready = [withReadiness({ key: 'P-1', title: 'plain work' })];
		await open();
		net.state.failQueue = true;
		await live.fns[0]!();
		flushSync();
		expect(text()).toContain('Could not load Home');
		expect(text()).toContain('plain work');
	});

	it('refetches all four reads on a live entry, and the war room for its strip', async () => {
		await open();
		net.state.gets = [];
		// Home and its strip each subscribe: a live entry reaches both.
		await Promise.all(live.fns.map((f) => f()));
		expect([...net.state.gets].sort()).toEqual([
			'/api/v1/decisions/queue',
			'/api/v1/sprints',
			'/api/v1/stories',
			'/api/v1/stories',
			'/api/v1/war-room'
		]);
	});
});

describe('home: your stale marks', () => {
	/** A war-room row for the story `key`, marked by `by`. */
	const row = (key: string, by: string, over: { stale?: boolean; done?: boolean } = {}): WarRoomEntry => {
		const stale = over.stale ?? true;
		return {
			item: { key, item: 'story' },
			title: `Work ${key}`,
			initiative: null,
			mark: { at: '2026-11-01T12:00:00Z', by, reason: null, stale_since: '2026-11-15T12:00:00Z', stale, age_days: stale ? 16 : 2, done: over.done ?? false }
		};
	};
	const strip = () => document.body.querySelector<HTMLElement>('section[aria-label="Your stale marks"]');
	const keys = () => [...(strip()?.querySelectorAll('li .key') ?? [])].map((k) => k.textContent);
	const dispatch = () => Promise.all(live.fns.map((f) => f()));
	const settle = async () => {
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
	};

	it("shows the viewer's stale marks and nothing else", async () => {
		net.state.warRoom = [
			row('S-1', 'Me@Example.com'),
			row('S-2', 'other@example.com'),
			row('S-3', 'me@example.com', { stale: false }),
			row('S-4', 'me@example.com', { done: true })
		];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(keys()).toEqual(['story S-1']);
		});
		expect(strip()!.querySelector('h2')!.textContent).toBe('Your stale marks');
		const labels = [...document.body.querySelectorAll('button')].map((b) => b.textContent?.trim());
		expect(labels).not.toContain('Renew all stale');
		expect(labels).not.toContain('End war room');
	});

	it('hides the section when the viewer has no stale mark', async () => {
		net.state.warRoom = [row('S-2', 'other@example.com'), row('S-3', 'me@example.com', { stale: false })];
		await open();
		await settle();
		expect(net.state.gets).toContain('/api/v1/war-room');
		expect(strip()).toBeNull();
	});

	it('a failed war-room read hides the section and nothing else', async () => {
		net.state.warRoom = [row('S-1', 'me@example.com')];
		net.state.failWarRoom = true;
		await open();
		await settle();
		expect(strip()).toBeNull();
		expect(heading('Under way')).toBeDefined();
		expect(text()).not.toContain('Could not load Home');
	});

	it('a failed refresh after a good read hides the section', async () => {
		net.state.warRoom = [row('S-1', 'me@example.com')];
		net.state.ready = [withReadiness({ key: 'P-1', title: 'plain work' })];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(strip()).not.toBeNull();
		});
		net.state.failWarRoom = true;
		await dispatch();
		flushSync();
		expect(strip()).toBeNull();
		expect(text()).toContain('plain work');
		expect(heading('Under way')).toBeDefined();
	});

	it("the conversion uses Home's sprints", async () => {
		net.state.sprints = {
			active: sprintView(sprint({ ends_on: '2026-11-24' })),
			draft: sprint({ id: 2, state: 'draft', ends_on: '2026-12-08' }),
			closed: [],
			today: '2026-11-12'
		};
		net.state.warRoom = [row('S-1', 'me@example.com')];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(strip()).not.toBeNull();
		});
		const sprintReads = net.state.gets.filter((g) => g === '/api/v1/sprints').length;
		strip()!.querySelector<HTMLButtonElement>('button[aria-label="Promise S-1 Work S-1…"]')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('dialog h2')?.textContent).toBe('Turn the urgent mark on S-1 into a promise');
		});
		const shortcuts = [...document.body.querySelectorAll('dialog button')].map((b) => b.textContent);
		expect(shortcuts).toContain('End of this sprint (24 Nov)');
		expect(shortcuts).toContain('End of next sprint (8 Dec)');
		expect(net.state.gets.filter((g) => g === '/api/v1/sprints').length).toBe(sprintReads);
	});

	it("after a renewal it reloads its list and the page's lists", async () => {
		net.state.warRoom = [row('S-1', 'me@example.com'), row('S-2', 'me@example.com')];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(keys()).toEqual(['story S-1', 'story S-2']);
		});
		const storyReads = net.state.gets.filter((g) => g === '/api/v1/stories').length;
		strip()!.querySelector<HTMLButtonElement>('button[aria-label="Renew urgent mark on S-1 Work S-1"]')!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(keys()).toEqual(['story S-2']);
		});
		expect(net.state.posts).toEqual([{ path: '/api/v1/war-room/renew', body: { items: [{ key: 'S-1', item: 'story' }] } }]);
		expect(net.state.posts.some((p) => p.path.endsWith('/move'))).toBe(false);
		await vi.waitFor(() => expect(net.state.gets.filter((g) => g === '/api/v1/stories').length).toBeGreaterThan(storyReads));
	});

	it('a live entry refreshes the strip and the page\'s lists, each on its own', async () => {
		net.state.warRoom = [row('S-1', 'me@example.com')];
		net.state.ready = [withReadiness({ key: 'P-1', title: 'plain work' })];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(keys()).toEqual(['story S-1']);
		});
		net.state.warRoom = [row('S-1', 'me@example.com'), row('S-2', 'me@example.com')];
		net.state.ready = [withReadiness({ key: 'P-2', title: 'other work' })];
		await dispatch();
		flushSync();
		expect(keys()).toEqual(['story S-1', 'story S-2']);
		expect(text()).toContain('other work');
		net.state.failWarRoom = true;
		await dispatch();
		flushSync();
		expect(strip()).toBeNull();
		expect(text()).toContain('other work');
		expect(text()).not.toContain('Could not load Home');
	});

	it('focus moves to Under way when a write empties the strip', async () => {
		net.state.warRoom = [row('S-1', 'me@example.com')];
		await open();
		await vi.waitFor(() => {
			flushSync();
			expect(strip()).not.toBeNull();
		});
		const renew = strip()!.querySelector<HTMLButtonElement>('button[aria-label="Renew urgent mark on S-1 Work S-1"]')!;
		renew.focus();
		renew.click();
		await vi.waitFor(() => {
			flushSync();
			expect(strip()).toBeNull();
			expect(document.activeElement).toBe(document.getElementById('home-under-way'));
		});
	});
});
