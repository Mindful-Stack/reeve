// @vitest-environment jsdom
// The sprint page: this sprint and the next side by side as one-line goals that open in place, the kb/ADR-0014 R2
// rule line above both columns, confidence recorded by a person (a suggestion pre-fills the form, never shows as
// recorded), the draft's goals, ticks and links, "+ goal" under each sprint and in the first bucket's rows, the close
// step that ends in "Open next sprint", and the history, where a closed sprint shows its counts at close beside the
// derived ones only when they differ (kb/ADR-0014 R6).
import { flushSync, mount, tick, unmount } from 'svelte';
import { page } from '$app/state';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ActivityEntry, Goal, Sprint, SprintCounts, SprintPlanning, Sprints, SprintView } from '#lib/api/types.ts';
import { fullLabel } from '#lib/board.ts';
import { activity, bucketGoal, bucketInitiative, goal, goalGates, goalInitiative, planning, sprint, sprintPromise, sprintView } from '#lib/test/fixtures.ts';
import { RULE, skipOnSprint } from '#lib/sprint.ts';
import Page from './+page.svelte';

let onLiveHandler: (() => void) | null = null;
let onLiveSkip: ((e: ActivityEntry) => boolean) | undefined;
vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	return { page: fakePage({ url: '/sprint' }).page };
});
vi.mock('$app/navigation', () => ({ goto: vi.fn() }));
vi.mock('#lib/events.svelte.ts', async (orig) => ({
	...(await orig<typeof import('#lib/events.svelte.ts')>()),
	onLive: (h: () => void, _delay?: number, _maxWait?: number, opts?: { skip?: (e: ActivityEntry) => boolean }) => {
		onLiveHandler = h;
		onLiveSkip = opts?.skip;
	},
	everyVisible: () => {}
}));

type Write = { method: string; path: string; search: string; body: unknown };
const net = vi.hoisted(() => ({
	sprints: null as null | Sprints,
	views: {} as Record<number, SprintView>,
	closedEntries: {} as Record<number, ActivityEntry[]>,
	/** The `opened` entries the left-out read answers (GRA-645). */
	openings: [] as ActivityEntry[],
	writes: [] as Write[],
	reads: [] as string[],
	planning: null as null | SprintPlanning,
	/** Fails a read with a 500 when it answers true. */
	fail: null as null | ((path: string) => boolean),
	/** Answers a write instead of the default (a value, or a Response for a refusal or error). */
	answer: null as null | ((w: Write) => unknown),
	/** Holds a read until the returned promise settles (to resolve reads out of order). */
	gate: null as null | ((path: string) => Promise<void> | undefined)
}));
vi.mock('#lib/api/client.ts', async (orig) => {
	const { failure, installFetch } = await import('#lib/test/net.ts');
	installFetch(async ({ method, url, path, body }) => {
		if (method === 'GET') {
			net.reads.push(path + url.search);
			if (net.fail?.(path)) return failure('boom');
			// The answer is what the server had when asked; a gate only delays its arrival.
			const one = path.match(/^\/api\/v1\/sprints\/(\d+)$/);
			let value: unknown;
			if (path === '/api/v1/sprints') value = structuredClone(net.sprints);
			else if (one) value = net.views[Number(one[1])];
			else if (path === '/api/v1/activity')
				value = url.searchParams.get('action') === 'opened' ? net.openings : (net.closedEntries[Number(url.searchParams.get('entity_key'))] ?? []);
			else if (path === '/api/v1/sprints/planning') value = structuredClone(net.planning ?? planning());
			else throw new Error(`unexpected GET ${path}`);
			const held = net.gate?.(path);
			if (held) await held;
			return value;
		}
		const w = { method, path, search: url.search, body };
		net.writes.push(w);
		if (net.answer) return net.answer(w);
		if (path === '/api/v1/goals') return { goal: goal({ id: 99 }), warnings: [] };
		if (path.endsWith('/close') || path.endsWith('/open')) return sprint();
		if (path.endsWith('/confidence')) return goal();
		return {};
	});
	return orig();
});

const refused = (reasons: unknown[]) => new Response(JSON.stringify({ outcome: 'refused', reasons }), { status: 200 });

let app: ReturnType<typeof mount> | null = null;
beforeEach(() => {
	net.sprints = { active: null, draft: null, closed: [], today: '2026-11-12' };
});
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
	net.views = {};
	net.closedEntries = {};
	net.openings = [];
	net.writes.length = 0;
	net.reads.length = 0;
	net.answer = null;
	net.gate = null;
	net.planning = null;
	net.fail = null;
});

/** Opens every closed goal row: a goal's detail is behind its disclosure. */
function expandAll() {
	for (const b of document.querySelectorAll<HTMLButtonElement>('button.disclose[aria-expanded="false"]')) b.click();
	flushSync();
}
/** The page loaded, with every goal open unless `closed`. */
async function open({ closed = false } = {}) {
	app = mount(Page, { target: document.body });
	await settle(() => expect(document.body.textContent).not.toContain('Loading…'));
	if (!closed) expandAll();
}
async function settle(check: () => void) {
	await vi.waitFor(() => {
		flushSync();
		check();
	});
}
const text = (el: Element | null | undefined) => el?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
const q = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document.body) => root.querySelector(sel) as T | null;
const button = (name: string | RegExp, root: ParentNode = document.body) =>
	[...root.querySelectorAll('button')].find((b) => {
		const n = b.getAttribute('aria-label') ?? text(b);
		return typeof name === 'string' ? n === name : name.test(n);
	}) as
		| HTMLButtonElement
		| undefined;
function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
	el.value = value;
	el.dispatchEvent(new Event('input', { bubbles: true }));
}
function pick(radio: HTMLInputElement) {
	radio.checked = true;
	radio.dispatchEvent(new Event('change', { bubbles: true }));
	radio.dispatchEvent(new Event('click', { bubbles: true }));
	flushSync();
}
const writes = (path: string) => net.writes.filter((w) => w.path === path);

function counts(goals: SprintCounts['goals'], completed = 0, upkeep = 0): SprintCounts {
	return { goals, completed, upkeep_completed: upkeep };
}
const progress = (goal_id: number, over: Partial<SprintCounts['goals'][number]> = {}) => ({
	goal_id,
	completed: 0,
	in_flight: 0,
	todo: 0,
	in_review: 0,
	blocked_decisions: 0,
	...over
});

function activeWith(goals: Goal[], view: Partial<SprintView> = {}): SprintView {
	return sprintView(sprint({ id: 1, goals, version: 3 }), view);
}

/** The draft sprint 2 (16–27 Nov, version 5) with these goals. */
const draft = (goals: Goal[] = []): Sprint => sprint({ id: 2, state: 'draft', starts_on: '2026-11-16', ends_on: '2026-11-27', opened_at: null, goals, version: 5 });

describe('a link to a goal', () => {
	it('scrolls to the goal named by the hash once the goals have rendered, and only then', async () => {
		const scroll = vi.fn();
		(Element.prototype as unknown as { scrollIntoView: () => void }).scrollIntoView = scroll;
		(page.url as URL).hash = '#goal-3';
		try {
			net.sprints = { active: activeWith([goal({ id: 2 }), goal({ id: 3 })]), draft: null, closed: [], today: '2026-11-12' };
			await open();
			await vi.waitFor(() => expect(scroll).toHaveBeenCalledTimes(1));
			expect(scroll.mock.contexts[0]).toBe(document.getElementById('goal-3'));
			net.sprints = { active: activeWith([goal({ id: 2 }), goal({ id: 3, outcome: 'Ana can cancel a room' })]), draft: null, closed: [], today: '2026-11-12' };
			onLiveHandler?.();
			await settle(() => expect(document.getElementById('goal-3-outcome')?.textContent).toBe('Ana can cancel a room'));
			await tick();
			expect(scroll, 'a live refetch does not move the page').toHaveBeenCalledTimes(1);
		} finally {
			(page.url as URL).hash = '';
			delete (Element.prototype as unknown as Record<string, unknown>).scrollIntoView;
		}
	});
});

describe('the active sprint', () => {
	it('states the rule above the counts and shows each goal with its numbers, the upkeep line and the demo list', async () => {
		const g = goal({
			id: 1,
			outcome: 'Ana can book a room',
			check: 'one real booking',
			owner: 'ana@example.com',
			notes: 'pairs with the calendar work',
			confidence: 'at_risk',
			confidence_note: 'calendar API slow',
			links: ['RV-4']
		});
		net.sprints!.active = activeWith([g], {
			counts: counts([progress(1, { completed: 2, in_flight: 3, in_review: 1, todo: 4, blocked_decisions: 2 })], 24, 7),
			demo: [{ key: 'RV-9', title: 'Booking form' }]
		});
		await open();
		const panel = q('[data-testid="active-sprint"]')!;
		expect(text(panel)).toContain('2026-11-02 – 2026-11-13');
		const rule = [...document.querySelectorAll('p')].find((p) => text(p) === RULE)!;
		const card = q('[data-testid="goal-1"]', panel)!;
		// The rule line heads both columns, above the counts (kb/ADR-0014 R2): before the columns container, not inside it.
		expect(rule.compareDocumentPosition(q('[data-testid="columns"]')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		expect(q('[data-testid="columns"]')!.contains(rule)).toBe(false);
		expect(rule.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		const t = text(card);
		for (const s of ['Ana can book a room', 'one real booking', 'ana@example.com', 'pairs with the calendar work', 'calendar API slow'])
			expect(t).toContain(s);
		expect(text(q('[data-testid="confidence"]', card))).toBe('at risk');
		expect(t).toContain('2 completed');
		expect(t).toContain('3 in flight (1 in review)');
		expect(t).toContain('4 todo');
		expect(text(panel)).toContain('7 of 24 completed stories were upkeep (29%; team line 20%)');
		const demo = q('[data-testid="demo"]')!; // folded below the columns, no longer in the sprint's panel
		expect(text(q('summary h2', demo))).toBe('Done in the last 7 days (1)');
		expect(text(demo)).toContain('RV-9');
		expect(text(demo)).toContain('Booking form');
	});

	it('shows a pending suggestion as a suggestion, never as the recorded confidence', async () => {
		const g = goal({ id: 1, suggested_confidence: 'off_track', suggested_by: 'agent@example.com', suggested_note: 'no PRs' });
		net.sprints!.active = activeWith([g]);
		await open();
		const card = q('[data-testid="goal-1"]')!;
		expect(text(q('[data-testid="confidence"]', card))).toBe('not recorded');
		expect(text(q('[data-testid="suggestion"]', card))).toContain('suggested: off track by agent@example.com');
	});
});

describe('recording confidence', () => {
	it('opens a form of three options and a note, and posts the choice', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		await open();
		button('Record confidence')!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="Record confidence"]')!;
		const radios = [...form.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
		expect(radios.map((r) => r.value)).toEqual(['on_track', 'at_risk', 'off_track']);
		expect(radios.some((r) => r.checked)).toBe(false);
		pick(radios[1]);
		type(q<HTMLTextAreaElement>('textarea', form)!, 'slow API');
		flushSync();
		button('Record', form)!.click();
		await settle(() => expect(writes('/api/v1/goals/1/confidence')).toHaveLength(1));
		expect(writes('/api/v1/goals/1/confidence')[0].body).toEqual({ confidence: 'at_risk', note: 'slow API' });
	});

	it('opens pre-filled with a suggestion, which can be recorded as is', async () => {
		const g = goal({ id: 1, suggested_confidence: 'off_track', suggested_by: 'agent@example.com', suggested_note: 'no PRs' });
		net.sprints!.active = activeWith([g]);
		await open();
		button('Record confidence')!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="Record confidence"]')!;
		expect(text(form)).toContain('Suggested by agent@example.com: no PRs');
		expect(q<HTMLInputElement>('input[value="off_track"]', form)!.checked).toBe(true);
		expect(q<HTMLTextAreaElement>('textarea', form)!.value).toBe('no PRs');
		button('Record', form)!.click();
		await settle(() => expect(writes('/api/v1/goals/1/confidence')).toHaveLength(1));
		expect(writes('/api/v1/goals/1/confidence')[0].body).toEqual({ confidence: 'off_track', note: 'no PRs' });
	});

	it('can change a suggestion before recording, or be dismissed without posting', async () => {
		const g = goal({ id: 1, suggested_confidence: 'off_track', suggested_by: 'agent@example.com', suggested_note: 'no PRs' });
		net.sprints!.active = activeWith([g]);
		await open();
		button('Record confidence')!.click();
		flushSync();
		button('Cancel', q('form[aria-label="Record confidence"]')!)!.click();
		flushSync();
		expect(q('form[aria-label="Record confidence"]')).toBeNull();
		expect(net.writes).toHaveLength(0);

		button('Record confidence')!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="Record confidence"]')!;
		pick(q<HTMLInputElement>('input[value="on_track"]', form)!);
		button('Record', form)!.click();
		await settle(() => expect(writes('/api/v1/goals/1/confidence')).toHaveLength(1));
		expect(writes('/api/v1/goals/1/confidence')[0].body).toMatchObject({ confidence: 'on_track' });
	});
});

describe('the next sprint (draft)', () => {
	it('adds a goal with a fresh idempotency key', async () => {
		net.sprints!.draft = draft();
		await open();
		// The form is behind its button, like the active sprint's.
		expect(q('form[aria-label="New goal for next sprint"]')).toBeNull();
		button('+ goal for next sprint', q('[data-testid="next-sprint"]')!)!.click();
		await settle(() => expect(document.activeElement).toBe(q('[data-testid="next-sprint"] input[name="outcome"]')));
		const form = q<HTMLFormElement>('form[aria-label="New goal for next sprint"]')!;
		const outcome = q<HTMLInputElement>('input[name="outcome"]', form)!;
		expect(outcome.placeholder).toBe('By 2026-11-27, <who> can <outcome>');
		type(outcome, 'By Friday, Ana can book a room');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'one real booking');
		type(q<HTMLInputElement>('input[name="owner"]', form)!, 'ana@example.com');
		type(q<HTMLTextAreaElement>('textarea[name="notes"]', form)!, 'pairs');
		flushSync();
		// Focus leaves the input (as a click on Add goal takes it), so its return below is the page's doing.
		outcome.blur();
		expect(document.activeElement).not.toBe(outcome);
		button('Add goal', form)!.click();
		await settle(() => expect(writes('/api/v1/goals')).toHaveLength(1));
		const body = writes('/api/v1/goals')[0].body as Record<string, unknown>;
		expect(body).toMatchObject({ outcome: 'By Friday, Ana can book a room', check: 'one real booking', owner: 'ana@example.com', notes: 'pairs' });
		expect(body.idempotency_key).toMatch(/^[0-9a-f-]{36}$/);
		expect(body.active).toBeUndefined();
		// The form stays open for the next goal, and focus is back in its outcome input.
		await settle(() => expect(document.activeElement).toBe(q('[data-testid="next-sprint"] input[name="outcome"]')));
		expect(q('form[aria-label="New goal for next sprint"]')).toBe(form);

		// The next goal is another goal, so it carries another key.
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'another');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'a check');
		flushSync();
		button('Add goal', form)!.click();
		await settle(() => expect(writes('/api/v1/goals')).toHaveLength(2));
		expect((writes('/api/v1/goals')[1].body as Record<string, unknown>).idempotency_key).not.toBe(body.idempotency_key);

		// Cancel closes it and hands focus back to the button.
		button('Cancel', q('form[aria-label="New goal for next sprint"]')!)!.click();
		const panel = q('[data-testid="next-sprint"]')!;
		await settle(() => expect(document.activeElement).toBe(button('+ goal for next sprint', panel)));
		expect(q('form[aria-label="New goal for next sprint"]')).toBeNull();
	});

	it('warns past three goals that go in, not past three goals in the draft', async () => {
		net.sprints!.draft = draft([1, 2, 3, 4].map((id) => goal({ id, sprint_id: 2, outcome: `G${id}` })));
		await open();
		const panel = q('[data-testid="next-sprint"]')!;
		expect(text(panel)).toContain('more than three goals thins focus');
		const box = q<HTMLInputElement>('input[aria-label="Goes in at open: G4"]', panel)!;
		box.click();
		flushSync();
		expect(text(panel)).not.toContain('thins focus');
		for (const id of [1, 2, 3]) q<HTMLInputElement>(`input[aria-label="Goes in at open: G${id}"]`, panel)!.click();
		flushSync();
		expect(text(panel)).toContain('the sprint has no goals');
	});

	it('removes a goal at its version, and links and unlinks an epic or initiative by key', async () => {
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, version: 2, links: ['RV-3'] })]);
		await open();
		const card = q('[data-testid="goal-5"]')!;
		const key = q<HTMLInputElement>('input[name="link"]', card)!;
		type(key, ' RV-7 ');
		flushSync();
		button('Link', card)!.click();
		await settle(() => expect(writes('/api/v1/goals/5/links')).toHaveLength(1));
		expect(writes('/api/v1/goals/5/links')[0].body).toEqual({ items: ['RV-7'] });

		button('Unlink RV-3', card)!.click();
		await settle(() => expect(writes('/api/v1/goals/5/links/RV-3')).toHaveLength(1));
		expect(writes('/api/v1/goals/5/links/RV-3')[0].method).toBe('DELETE');

		button('Remove', card)!.click();
		await settle(() => expect(writes('/api/v1/goals/5')).toHaveLength(1));
		expect(writes('/api/v1/goals/5')[0]).toMatchObject({ method: 'DELETE', search: '?version=2' });
	});

	it('shows a refusal in words', async () => {
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2 })]);
		net.answer = () => refused([{ reason: 'sprint_not_draft' }]);
		await open();
		button('Remove', q('[data-testid="goal-5"]')!)!.click();
		await settle(() => expect(text(document.body)).toContain("only a draft sprint's goals can be removed"));
	});

	it('opens with the ticked goals, names what stays, and ticks every goal of the new draft', async () => {
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, outcome: 'Five' }), goal({ id: 6, sprint_id: 2, outcome: 'Six' })]);
		await open();
		const panel = q('[data-testid="next-sprint"]')!;
		expect(button('Open sprint with 2 goals', panel)).toBeDefined();
		q<HTMLInputElement>('input[aria-label="Goes in at open: Six"]', panel)!.click();
		flushSync();
		expect(button('Open sprint with 1 goal', panel)).toBeDefined();
		expect(text(panel)).toContain('1 goal stays in Next sprint when it opens.');
		// The open's answer: the new draft (id 3) holds the goal left out.
		net.answer = (w) => {
			if (w.path.endsWith('/open')) {
				net.sprints = { active: activeWith([goal({ id: 5, sprint_id: 2, outcome: 'Five' })]), draft: sprint({ id: 3, state: 'draft', opened_at: null, goals: [goal({ id: 6, sprint_id: 3, outcome: 'Six' })], version: 1 }), closed: [], today: '2026-11-12' };
				return sprint();
			}
			return {};
		};
		button('Open sprint with 1 goal', panel)!.click();
		await settle(() => expect(writes('/api/v1/sprints/2/open')).toHaveLength(1));
		expect(writes('/api/v1/sprints/2/open')[0].body).toEqual({ version: 5, leave_out: [6] });
		await settle(() => expect(q<HTMLInputElement>('input[aria-label="Goes in at open: Six"]')!.checked).toBe(true));
	});
});

describe('editing a goal', () => {
	async function edit(where: 'active' | 'draft') {
		const g = goal({ id: 5, sprint_id: where === 'active' ? 1 : 2, outcome: 'Old', check: 'old check', owner: 'ana@example.com', notes: 'n', version: 4 });
		if (where === 'active') net.sprints!.active = activeWith([g]);
		else net.sprints!.draft = sprint({ id: 2, state: 'draft', opened_at: null, goals: [g] });
		await open();
		const card = q(`[data-testid="${where === 'active' ? 'active-sprint' : 'next-sprint'}"] [data-testid="goal-5"]`)!;
		button('Edit', card)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="Edit goal"]', card)!;
		expect(q<HTMLInputElement>('input[name="outcome"]', form)!.value).toBe('Old');
		expect(q<HTMLInputElement>('input[name="check"]', form)!.value).toBe('old check');
		expect(q<HTMLInputElement>('input[name="owner"]', form)!.value).toBe('ana@example.com');
		expect(q<HTMLTextAreaElement>('textarea[name="notes"]', form)!.value).toBe('n');
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'New');
		type(q<HTMLTextAreaElement>('textarea[name="notes"]', form)!, '');
		flushSync();
		button('Save', form)!.click();
		return card;
	}

	it.each(['active', 'draft'] as const)('edits a %s goal at its version', async (where) => {
		await edit(where);
		await settle(() => expect(writes('/api/v1/goals/5')).toHaveLength(1));
		expect(writes('/api/v1/goals/5')[0]).toMatchObject({
			method: 'PATCH',
			body: { version: 4, outcome: 'New', check: 'old check', owner: 'ana@example.com', notes: '' }
		});
		await settle(() => expect(q('form[aria-label="Edit goal"]')).toBeNull());
		// Focus returns to the Edit button that opened the form, not to the top of the page.
		await settle(() => expect(document.activeElement).toBe(button('Edit', q('[data-testid="goal-5"]')!)));
	});

	it('returns focus to the Edit button on cancel', async () => {
		net.sprints!.active = activeWith([goal({ id: 5 })]);
		await open();
		const card = q('[data-testid="goal-5"]')!;
		button('Edit', card)!.click();
		flushSync();
		button('Cancel', q('form[aria-label="Edit goal"]', card)!)!.click();
		await settle(() => expect(document.activeElement).toBe(button('Edit', card)));
		expect(q('form[aria-label="Edit goal"]')).toBeNull();
	});

	it('on a conflict keeps the typed form, refetches, says so, and saves again at the current version', async () => {
		let first = true;
		net.answer = (w) => {
			if (w.method !== 'PATCH') return {};
			if (!first) return goal({ id: 5, version: 6 });
			first = false;
			// Someone else saved meanwhile: the refetch serves the goal at version 5.
			net.sprints!.active = activeWith([goal({ id: 5, outcome: 'Theirs', check: 'old check', version: 5 })]);
			return new Response(JSON.stringify({ outcome: 'error', code: 'conflict', message: 'stale', current: 5 }), { status: 409 });
		};
		await edit('active');
		await settle(() => expect(text(document.body)).toContain('someone else changed this goal; reloaded'));
		await settle(() => expect(text(q('[data-testid="goal-5"] .outcome'))).toBe('Theirs'));
		const form = q<HTMLFormElement>('form[aria-label="Edit goal"]')!;
		expect(form).not.toBeNull();
		expect(q<HTMLInputElement>('input[name="outcome"]', form)!.value).toBe('New');
		button('Save', form)!.click();
		await settle(() => expect(writes('/api/v1/goals/5')).toHaveLength(2));
		expect(writes('/api/v1/goals/5')[1].body).toMatchObject({ version: 5, outcome: 'New' });
		await settle(() => expect(q('form[aria-label="Edit goal"]')).toBeNull());
	});
});

describe('links on an active goal', () => {
	it('links and unlinks an epic or initiative by key, as on the draft', async () => {
		net.sprints!.active = activeWith([goal({ id: 1, links: ['RV-3'] })]);
		await open();
		const card = q('[data-testid="active-sprint"] [data-testid="goal-1"]')!;
		type(q<HTMLInputElement>('input[name="link"]', card)!, 'RV-8');
		flushSync();
		button('Link', card)!.click();
		await settle(() => expect(writes('/api/v1/goals/1/links')).toHaveLength(1));
		expect(writes('/api/v1/goals/1/links')[0].body).toEqual({ items: ['RV-8'] });
		button('Unlink RV-3', card)!.click();
		await settle(() => expect(writes('/api/v1/goals/1/links/RV-3')).toHaveLength(1));
		expect(writes('/api/v1/goals/1/links/RV-3')[0].method).toBe('DELETE');
	});
});

describe('the close step', () => {
	const goals = () => [
		goal({ id: 1, outcome: 'Book a room', check: 'one booking', confidence: 'on_track' }),
		goal({ id: 2, outcome: 'Export', check: 'a CSV', confidence: null })
	];
	async function openClose() {
		net.sprints!.active = activeWith(goals(), { counts: counts([progress(1, { completed: 3 }), progress(2, { completed: 0 })], 3) });
		net.sprints!.draft = sprint({ id: 2, state: 'draft', opened_at: null, version: 8, goals: [goal({ id: 7, sprint_id: 2, outcome: 'Seven' }), goal({ id: 8, sprint_id: 2, outcome: 'Eight' })] });
		await open();
		q<HTMLInputElement>('input[aria-label="Goes in at open: Eight"]')!.click();
		flushSync();
		button('Close…')!.click();
		flushSync();
		return q<HTMLElement>('[data-testid="close-sprint"]')!;
	}
	const verdict = (step: HTMLElement, id: number, v: string) => pick(q<HTMLInputElement>(`input[name="verdict-${id}"][value="${v}"]`, step)!);

	it('lists every goal with its check, confidence and completed count, and closes only with every verdict', async () => {
		const step = await openClose();
		const row1 = text(q('[data-testid="close-goal-1"]', step));
		expect(row1).toContain('one booking');
		expect(row1).toContain('on track');
		expect(row1).toContain('3 completed');
		const row2 = text(q('[data-testid="close-goal-2"]', step));
		expect(row2).toContain('a CSV');
		expect(row2).toContain('not recorded');
		const close = button('Close sprint', step)!;
		expect(close.disabled).toBe(true);
		verdict(step, 1, 'met');
		expect(close.disabled).toBe(true);
		verdict(step, 2, 'missed');
		expect(close.disabled).toBe(false);
		close.click();
		await settle(() => expect(writes('/api/v1/sprints/1/close')).toHaveLength(1));
		expect(writes('/api/v1/sprints/1/close')[0].body).toEqual({
			version: 3,
			verdicts: [
				{ goal_id: 1, verdict: 'met', note: null },
				{ goal_id: 2, verdict: 'missed', note: null }
			]
		});
	});

	it('marks the goals a verdict_missing refusal names', async () => {
		const step = await openClose();
		net.answer = () => refused([{ reason: 'verdict_missing', goals: [2] }]);
		verdict(step, 1, 'met');
		verdict(step, 2, 'partly_met');
		button('Close sprint', step)!.click();
		await settle(() => expect(q('[data-testid="close-goal-2"] [role="radiogroup"]', step)!.getAttribute('aria-invalid')).toBe('true'));
		expect(q('[data-testid="close-goal-1"] [role="radiogroup"]', step)!.getAttribute('aria-invalid')).toBeNull();
		expect(text(q('[data-testid="close-goal-2"]', step))).toContain('needs a verdict');
	});

	it('refetches the goals when verdict_missing names one the step does not list, and marks it', async () => {
		const step = await openClose();
		// A goal was added to the active sprint after the step opened.
		const g3 = goal({ id: 3, outcome: 'Late goal', check: 'c3' });
		net.views[1] = activeWith([...goals(), g3], { sprint: sprint({ id: 1, goals: [...goals(), g3], version: 4 }) });
		let refuse = true;
		net.answer = (w) => {
			if (!w.path.endsWith('/close')) return {};
			if (refuse) {
				refuse = false;
				return refused([{ reason: 'verdict_missing', goals: [3] }]);
			}
			return sprint();
		};
		verdict(step, 1, 'met');
		verdict(step, 2, 'missed');
		button('Close sprint', step)!.click();
		await settle(() => expect(q('[data-testid="close-goal-3"]', step)).not.toBeNull());
		expect(q('[data-testid="close-goal-3"] [role="radiogroup"]', step)!.getAttribute('aria-invalid')).toBe('true');
		expect(text(q('[data-testid="close-goal-3"]', step))).toContain('c3');
		expect(button('Close sprint', step)!.disabled).toBe(true);
		verdict(step, 3, 'partly_met');
		button('Close sprint', step)!.click();
		await settle(() => expect(writes('/api/v1/sprints/1/close')).toHaveLength(2));
		expect(writes('/api/v1/sprints/1/close')[1].body).toEqual({
			version: 4,
			verdicts: [
				{ goal_id: 1, verdict: 'met', note: null },
				{ goal_id: 2, verdict: 'missed', note: null },
				{ goal_id: 3, verdict: 'partly_met', note: null }
			]
		});
	});

	it('ends with "Open next sprint" carrying the goals unticked on the panel', async () => {
		const step = await openClose();
		verdict(step, 1, 'met');
		verdict(step, 2, 'missed');
		button('Close sprint', step)!.click();
		await settle(() => expect(button(/^Open next sprint/, step)).toBeDefined());
		expect(text(button(/^Open next sprint/, step))).toBe('Open next sprint with 1 goal');
		expect(text(step)).toContain('1 goal stays in Next sprint.');
		button(/^Open next sprint/, step)!.click();
		await settle(() => expect(writes('/api/v1/sprints/2/open')).toHaveLength(1));
		expect(writes('/api/v1/sprints/2/open')[0].body).toEqual({ version: 8, leave_out: [8] });
	});

	it('reloads when the opening is refused as a validation error, dropping the unticked id the draft no longer has', async () => {
		const step = await openClose();
		verdict(step, 1, 'met');
		verdict(step, 2, 'missed');
		button('Close sprint', step)!.click();
		await settle(() => expect(button(/^Open next sprint/, step)).toBeDefined());
		expect(text(step)).toContain('1 goal stays in Next sprint.');
		net.answer = (w) => {
			if (w.path.endsWith('/open')) {
				// Goal 8 was removed meanwhile: the server refuses the stale id, and the draft now lacks it.
				net.sprints!.draft = sprint({ id: 2, state: 'draft', opened_at: null, version: 8, goals: [goal({ id: 7, sprint_id: 2, outcome: 'Seven' })] });
				return new Response(JSON.stringify({ outcome: 'error', code: 'validation', message: 'goal 8 is not in this draft' }), { status: 200 });
			}
			return {};
		};
		button(/^Open next sprint/, step)!.click();
		await settle(() => expect(text(step)).toContain('goal 8 is not in this draft'));
		await settle(() => expect(text(button(/^Open next sprint/, step))).toBe('Open next sprint with 1 goal'));
		expect(text(step)).not.toContain('stays in Next sprint');
		net.answer = null;
		button(/^Open next sprint/, step)!.click();
		await settle(() => expect(writes('/api/v1/sprints/2/open')).toHaveLength(2));
		expect(writes('/api/v1/sprints/2/open')[1].body).toEqual({ version: 8, leave_out: [] });
	});
});

describe('the history', () => {
	const closed = (id: number, goals: Goal[]) => sprint({ id, state: 'closed', closed_at: '2026-10-30T09:00:00Z', goals });
	function entry(id: number, c: SprintCounts): ActivityEntry {
		return activity({ entity_type: 'sprint', entity_key: String(id), action: 'closed', payload: { counts: c } });
	}
	async function expand(id: number) {
		await open();
		button(/^Show numbers/, q(`[data-testid="history-${id}"]`)!)!.click();
		await settle(() => expect(q(`[data-testid="history-${id}"] [data-testid="numbers"]`)).not.toBeNull());
		return q<HTMLElement>(`[data-testid="history-${id}"]`)!;
	}

	it('lists closed sprints in the order served (newest first) with goals, confidence and verdicts', async () => {
		net.sprints!.closed = [
			closed(7, [goal({ id: 3, outcome: 'Later', sprint_id: 7, confidence: 'on_track', verdict: 'partly_met', verdict_note: 'one booking' })]),
			closed(4, [goal({ id: 1, outcome: 'Earlier', sprint_id: 4, verdict: 'met' })])
		];
		await open();
		const rows = [...document.body.querySelectorAll('[data-testid^="history-"]')].map((r) => r.getAttribute('data-testid'));
		expect(rows).toEqual(['history-7', 'history-4']);
		const t = text(q('[data-testid="history-7"]'));
		expect(t).toContain('Later');
		expect(t).toContain('on track');
		expect(t).toContain('partly met');
		expect(t).toContain('one booking');
	});

	it('loads the view and the closed entry and shows "now · at close" where a number changed', async () => {
		const g = goal({ id: 3, sprint_id: 7 });
		net.sprints!.closed = [closed(7, [g])];
		net.views[7] = sprintView(closed(7, [g]), { counts: counts([progress(3, { completed: 4, todo: 1, blocked_decisions: 5 })], 6, 2) });
		net.closedEntries[7] = [entry(7, counts([progress(3, { completed: 3, todo: 1, blocked_decisions: 1 })], 5, 2))];
		const row = await expand(7);
		expect(net.reads).toContain('/api/v1/sprints/7');
		expect(net.reads).toContain('/api/v1/activity?entity_type=sprint&entity_key=7&action=closed');
		const numbers = q('[data-testid="numbers"]', row)!;
		expect(text(numbers)).toContain(RULE);
		expect(text(numbers)).toContain('changed since close: items moved between parents or reopened');
		const goalNumbers = text(q('[data-testid="numbers-3"]', numbers));
		expect(goalNumbers).toContain('now 4 · at close 3 completed');
		expect(goalNumbers).toContain('1 todo');
		expect(goalNumbers).not.toContain('now 1');
		// Blocked-by-decisions is the value at close only, never the recomputed one.
		expect(goalNumbers).toContain('blocked by 1 decision at close');
		expect(goalNumbers).not.toContain('5');
		expect(text(numbers)).toContain('2 of 6 completed stories were upkeep (at close: 2 of 5) · team line 20%');
	});

	// Equal counts: no now·at-close comparison and no changed-since-close note; blocked-by-decisions still shows, as the
	// closed entry's value labelled "at close" (it is never recomputed for a closed sprint).
	it('shows one set of numbers when nothing changed since close, with blocked-by-decisions at close only', async () => {
		const g = goal({ id: 3, sprint_id: 7 });
		net.sprints!.closed = [closed(7, [g])];
		const c = counts([progress(3, { completed: 3, blocked_decisions: 2 })], 5, 1);
		net.views[7] = sprintView(closed(7, [g]), { counts: { ...c, goals: [progress(3, { completed: 3, blocked_decisions: 0 })] } });
		net.closedEntries[7] = [entry(7, c)];
		const numbers = q('[data-testid="numbers"]', await expand(7))!;
		expect(text(numbers)).not.toContain('· at close');
		expect(text(numbers)).not.toContain('changed since close');
		expect(text(q('[data-testid="numbers-3"]', numbers))).toContain('3 completed');
		expect(text(q('[data-testid="numbers-3"]', numbers))).toContain('blocked by 2 decisions at close');
		expect(text(numbers)).toContain('1 of 5 completed stories were upkeep (20%; team line 20%)');
	});

	it('keeps the newest load when two loads of one entry resolve out of order', async () => {
		const g = goal({ id: 3, sprint_id: 7 });
		net.sprints!.closed = [closed(7, [g])];
		net.views[7] = sprintView(closed(7, [g]), { counts: counts([progress(3, { completed: 1 })], 1) });
		let release!: () => void;
		const first = new Promise<void>((r) => (release = r));
		let held = false;
		net.gate = (path) => {
			if (path !== '/api/v1/sprints/7' || held) return undefined;
			held = true;
			return first;
		};
		await open();
		const row = q('[data-testid="history-7"]')!;
		button(/^Show numbers/, row)!.click(); // load 1, held with the old numbers
		flushSync();
		button(/^Hide numbers/, row)!.click();
		flushSync();
		net.views[7] = sprintView(closed(7, [g]), { counts: counts([progress(3, { completed: 2 })], 2) });
		button(/^Show numbers/, row)!.click(); // load 2, answered at once
		await settle(() => expect(text(q('[data-testid="numbers-3"]', row))).toContain('2 completed'));
		release();
		await new Promise((r) => setTimeout(r, 20));
		flushSync();
		expect(text(q('[data-testid="numbers-3"]', row))).toContain('2 completed');
	});

	// A closed sprint always has its `closed` entry (the CLI treats a missing one as an error): without it the derived
	// numbers show under a one-line note, and no blocked-by value (the live one is today's, not the sprint's).
	it('says there is no record of the counts at close when the sprint has no closed entry', async () => {
		const g = goal({ id: 3, sprint_id: 7 });
		net.sprints!.closed = [closed(7, [g])];
		net.views[7] = sprintView(closed(7, [g]), { counts: counts([progress(3, { completed: 2, blocked_decisions: 4 })], 2) });
		const numbers = q('[data-testid="numbers"]', await expand(7))!;
		expect(text(q('[data-testid="no-close-record"]', numbers))).toBe('no record of the counts at close');
		expect(text(numbers)).not.toContain('· at close');
		expect(text(numbers)).not.toContain('blocked by');
		expect(text(q('[data-testid="numbers-3"]', numbers))).toContain('2 completed');
	});

	it('shows no such note when the closed entry is there', async () => {
		const g = goal({ id: 3, sprint_id: 7 });
		net.sprints!.closed = [closed(7, [g])];
		const c = counts([progress(3, { completed: 2 })], 2);
		net.views[7] = sprintView(closed(7, [g]), { counts: c });
		net.closedEntries[7] = [entry(7, c)];
		const numbers = q('[data-testid="numbers"]', await expand(7))!;
		expect(q('[data-testid="no-close-record"]', numbers)).toBeNull();
	});

	describe('its promises', () => {
		const promise = (key: string, over: Partial<SprintView['promises'][number]> = {}): SprintView['promises'][number] => ({
			key,
			title: `Title ${key}`,
			on: '2026-11-20',
			to: null,
			holder: 'own',
			epic_key: null,
			state: 'kept',
			done_on: '2026-11-19',
			days: null,
			...over
		});
		const dated = (id: number, starts_on: string, ends_on: string) => sprint({ id, state: 'closed', closed_at: `${ends_on}T16:00:00Z`, starts_on, ends_on });

		// The heading's first day is the day after the server's `promises_after`; the client never picks the previous sprint.
		it('lists them under the dates after the previous sprint\'s planned end, then the note', async () => {
			net.sprints!.closed = [dated(7, '2026-11-11', '2026-11-24')];
			net.views[7] = sprintView(dated(7, '2026-11-11', '2026-11-24'), {
				promises_after: '2026-11-10',
				promises: [
					promise('ABC-12', { to: 'Acme' }),
					promise('ABC-14', { on: '2026-11-21', state: 'late', done_on: '2026-11-23', days: 2 }),
					promise('ABC-15', { on: '2026-11-24', state: 'overdue', done_on: null, days: 3, holder: 'epic', epic_key: 'ABC-7' })
				]
			});
			const row = await expand(7);
			expect(button(/^Hide numbers and promises$/, row)).toBeDefined();
			const section = q('[data-testid="promises"]', row)!;
			expect(text(q('h4', section))).toBe('Promises due 11–24 Nov');
			const items = [...section.querySelectorAll('li')];
			expect(items.map(text)).toEqual([
				'ABC-12 Title ABC-12 · to Acme · Kept · 20 Nov',
				'ABC-14 Title ABC-14 · Done 2 d late · 21 Nov',
				'ABC-15 Title ABC-15 · Overdue 3 d · 24 Nov · via ABC-7'
			]);
			// The key and the title are the link, as in the demo list.
			expect(q('a', items[0])!.getAttribute('href')).toBe('?story=ABC-12');
			expect(text(q('a', items[0]))).toBe('ABC-12 Title ABC-12');
			expect(text(section)).toContain('A promise is to a date: work done after it counts as late, even inside the sprint.');
		});

		it('spans two months, and the first sprint takes every date up to its end', async () => {
			net.sprints!.closed = [dated(7, '2026-10-28', '2026-11-10'), dated(6, '2026-10-14', '2026-10-27')];
			net.views[7] = sprintView(dated(7, '2026-10-28', '2026-11-10'), { promises_after: '2026-10-27', promises: [promise('ABC-12', { on: '2026-11-02' })] });
			net.views[6] = sprintView(dated(6, '2026-10-14', '2026-10-27'), { promises: [promise('ABC-9', { on: '2026-10-20' })] });
			expect(text(q('[data-testid="promises"] h4', await expand(7)))).toBe('Promises due 28 Oct–10 Nov');
			button(/^Show numbers/, q('[data-testid="history-6"]')!)!.click();
			await settle(() => expect(q('[data-testid="history-6"] [data-testid="promises"]')).not.toBeNull());
			expect(text(q('[data-testid="history-6"] [data-testid="promises"] h4'))).toBe('Promises due up to 27 Oct');
		});

		it('says there are none, with no list and no note, without promises', async () => {
			net.sprints!.closed = [dated(7, '2026-11-11', '2026-11-24')];
			net.views[7] = sprintView(dated(7, '2026-11-11', '2026-11-24'));
			const row = await expand(7);
			expect(q('[data-testid="promises"]', row)).toBeNull();
			const none = q('[data-testid="no-promises"]', row)!;
			expect(text(none)).toBe('No promises due in this sprint.');
			expect(none.classList.contains('muted')).toBe(true);
			expect(text(row)).not.toContain('A promise is to a date');
		});
	});
});

describe('gates, the first bucket and its "+ goal"', () => {
	it("shows each goal's gates: discovery by level, decisions by what they need, and the counts line", async () => {
		net.sprints!.active = activeWith([goal({ id: 1, links: ['ABC-2'] }), goal({ id: 2, links: ['ABC-2'] })]);
		net.planning = planning({
			goals: [
				goalGates({ goal_id: 2, initiatives: [goalInitiative('ABC-1')], decisions_total: 2 }),
				goalGates({
					goal_id: 1,
					initiatives: [goalInitiative('ABC-1')],
					discoveries: [{ key: 'ABC-1', item: 'initiative', title: 'Bookings', holds: 2 }],
					decisions: [{ on: 'ABC-2', reason: { reason: 'decision_no_record', decision_id: 7, title: 'Which calendar' }, holds: 1 }],
					discovery_total: 2,
					decisions_total: 3
				})
			]
		});
		await open();
		const block = q('[data-testid="goal-1"] [data-testid="gates"]')!;
		expect(text(q('h3', block))).toBe('Waits on');
		expect(q<HTMLAnchorElement>('[data-testid="discovery-ABC-1"] a', block)!.getAttribute('href')).toBe('/initiatives/ABC-1');
		expect(text(q('[data-testid="discovery-ABC-1"]', block))).toBe("ABC-1 Bookings initiative in discovery · holds 2 of this goal's stories");
		const row = q('[data-testid="decision-7"]', block)!;
		const link = q<HTMLAnchorElement>('a', row)!;
		expect(link.getAttribute('href')).toBe('/sprint?decision=7');
		expect(link.getAttribute('data-sveltekit-reset')).toBe('false');
		expect(text(link)).toBe('#7 Which calendar');
		expect(text(row)).toBe("#7 Which calendar · no record · on ABC-2 · holds 1 of this goal's stories");
		expect(text(q('[data-testid="gate-counts"]', block))).toBe('Discovery 1 of 2 marked · decisions 2 of 3 decided');
		expect(text(q('[data-testid="goal-1"]'))).not.toContain('blocked by');
		// A goal with no discovery items words the line with decisions only.
		expect(text(q('[data-testid="goal-2"] [data-testid="gate-counts"]'))).toBe('Decisions 2 of 2 decided');
		// Nothing waits, and a goal with no linked items says so.
		net.sprints!.active = activeWith([goal({ id: 1, links: ['ABC-20'] }), goal({ id: 2 })]);
		net.planning = planning({ goals: [goalGates({ goal_id: 1, initiatives: [goalInitiative('ABC-1')], discovery_total: 1 }), goalGates({ goal_id: 2 })] });
		onLiveHandler!();
		await settle(() => expect(text(q('[data-testid="goal-1"] [data-testid="gates"]'))).toContain('Nothing waits'));
		expandAll();
		const one = q('[data-testid="goal-1"] [data-testid="gates"]')!;
		expect(text(q('[data-testid="gate-counts"]', one))).toBe('Discovery 1 of 1 marked');
		expect(text(q('[data-testid="goal-2"] [data-testid="gates"]'))).toContain('No linked items yet');
	});

	it('states the rule once above the columns while a sprint is active, and dates each draft goal "Waiting since"', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, created_at: '2026-11-03T12:00:00Z' })]);
		await open();
		const hasRule = (sel: string) => [...q(sel)!.querySelectorAll('p')].some((p) => text(p) === RULE);
		expect([...document.querySelectorAll('p')].filter((p) => text(p) === RULE).length).toBe(1);
		expect(hasRule('[data-testid="columns"]')).toBe(false);
		expect(hasRule('[data-testid="active-sprint"]')).toBe(false);
		expect(hasRule('[data-testid="next-sprint"]')).toBe(false);
		expect(text(q('[data-testid="goal-5"]'))).toContain('Waiting since 3 Nov');
	});

	it('keeps the whole page and says so when one of the two reads fails on a reload', async () => {
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, outcome: 'Five' })]);
		await open();
		// The server's sprints change, but the planning read fails: nothing of the new answer may show.
		net.sprints!.draft = draft([goal({ id: 6, sprint_id: 2, outcome: 'Six' })]);
		net.fail = (path) => path === '/api/v1/sprints/planning';
		button('Remove', q('[data-testid="goal-5"]')!)!.click();
		await settle(() => expect(text(document.body)).toContain('Could not reload the sprint plan'));
		expect(q('[data-testid="goal-5"]')).not.toBeNull();
		expect(q('[data-testid="goal-6"]')).toBeNull();
	});

	/** A first bucket "Now" holding ABC-7, and a draft with no goal. */
	function withBucketRow() {
		net.planning = planning({ first_bucket: 'Now', first_bucket_initiatives: [bucketInitiative({ key: 'ABC-7', title: 'Bookings' })] });
		net.sprints!.draft = draft([]);
	}

	it('"+ goal" opens the add form for the next sprint and sends one POST /goals linking the initiative', async () => {
		withBucketRow();
		await open();
		const row = q('[data-testid="bucket-ABC-7"]')!;
		button('+ goal for ABC-7', row)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form', row)!;
		// The form is named by its title (aria-label), which also heads it.
		expect(form.getAttribute('aria-label')).toBe('New goal for next sprint · linked to ABC-7');
		expect(text(q('h3', form))).toBe('New goal for next sprint · linked to ABC-7');
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'By 27 Nov, Ana can book');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'one booking');
		flushSync();
		button('Add goal', form)!.click();
		await settle(() => expect(writes('/api/v1/goals')).toHaveLength(1));
		expect(writes('/api/v1/goals')[0].body).toMatchObject({ outcome: 'By 27 Nov, Ana can book', check: 'one booking', links: ['ABC-7'] });
		await settle(() => expect(q('form', row)).toBeNull());
	});

	it('focuses the new goal\'s card after "+ goal" adds it, once the bucket form has closed', async () => {
		withBucketRow();
		await open();
		const row = q('[data-testid="bucket-ABC-7"]')!;
		button('+ goal for ABC-7', row)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form', row)!;
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'By 27 Nov, Ana can book');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'one booking');
		flushSync();
		// What the reload after the add brings.
		net.sprints!.draft = draft([goal({ id: 99, sprint_id: 2, links: ['ABC-7'] })]);
		net.planning = planning({ goals: [goalGates({ goal_id: 99, initiatives: [goalInitiative('ABC-7', { horizon: 'Now', in_first_bucket: true })] })], first_bucket: 'Now' });
		button('Add goal', form)!.click();
		await settle(() => expect(document.activeElement).toBe(q('[data-testid="goal-99"]')));
	});

	it('focuses the outcome input on "+ goal" and returns focus to the button on cancel', async () => {
		withBucketRow();
		await open();
		const row = q('[data-testid="bucket-ABC-7"]')!;
		button('+ goal for ABC-7', row)!.click();
		await settle(() => expect(document.activeElement).toBe(q('input[name="outcome"]', row)));
		button('Cancel', row)!.click();
		await settle(() => expect(document.activeElement).toBe(button('+ goal for ABC-7', row)));
	});

	it('closes the "+ goal" form when a reload brings a different draft', async () => {
		withBucketRow();
		await open();
		const row = q('[data-testid="bucket-ABC-7"]')!;
		button('+ goal for ABC-7', row)!.click();
		flushSync();
		expect(q('form', row)).not.toBeNull();
		net.sprints!.draft = { ...draft([]), id: 9 };
		onLiveHandler?.();
		await settle(() => expect(q('form', q('[data-testid="bucket-ABC-7"]')!)).toBeNull());
	});

	describe('"Finish discovery" (GRA-646)', () => {
		const mark = { at: '2026-11-01T00:00:00Z', by: 'ana@example.com' };
		function bucket(...rows: ReturnType<typeof bucketInitiative>[]) {
			net.planning = planning({ first_bucket: 'Now', first_bucket_initiatives: rows });
			net.sprints!.draft = draft([]);
		}

		it('an in-discovery row without a goal offers both buttons; with a goal neither new one; a discovery-complete one only "+ goal"', async () => {
			bucket(
				bucketInitiative({ key: 'ABC-7', title: 'Bookings' }),
				bucketInitiative({ key: 'ABC-8', title: 'Payments', goals: [bucketGoal({ id: 3 })] }),
				bucketInitiative({ key: 'ABC-9', title: 'Reports', discovery_complete: mark })
			);
			await open();
			const row = (k: string) => q(`[data-testid="bucket-${k}"]`)!;
			expect([button('+ goal for ABC-7', row('ABC-7')), button('Finish discovery for ABC-7', row('ABC-7'))].every(Boolean)).toBe(true);
			expect([button('+ goal for ABC-8', row('ABC-8')), button('Finish discovery for ABC-8', row('ABC-8'))]).toEqual([undefined, undefined]);
			expect(button('+ goal for ABC-9', row('ABC-9'))).toBeDefined();
			expect(button('Finish discovery for ABC-9', row('ABC-9'))).toBeUndefined();
		});

		// Distinguishes a prefilled form from the empty "+ goal" one, and one write from a write plus a discovery mark.
		it('opens the same form prefilled, editable, and sends one POST /goals linking the initiative', async () => {
			bucket(bucketInitiative({ key: 'ABC-7', title: 'Bookings' }));
			await open();
			const row = q('[data-testid="bucket-ABC-7"]')!;
			button('Finish discovery for ABC-7', row)!.click();
			flushSync();
			const form = q<HTMLFormElement>('form', row)!;
			expect(form.getAttribute('aria-label')).toBe('New goal for next sprint · linked to ABC-7');
			const outcome = q<HTMLInputElement>('input[name="outcome"]', form)!;
			const check = q<HTMLInputElement>('input[name="check"]', form)!;
			expect([outcome.value, check.value]).toEqual(['Finish discovery for ABC-7 Bookings', 'ABC-7 and its epics are marked discovery complete']);
			expect(button('Finish discovery for ABC-7', row)).toBeUndefined();
			type(check, 'ABC-7 is marked discovery complete');
			flushSync();
			button('Add goal', form)!.click();
			await settle(() => expect(writes('/api/v1/goals')).toHaveLength(1));
			expect(writes('/api/v1/goals')[0].body).toMatchObject({ outcome: 'Finish discovery for ABC-7 Bookings', check: 'ABC-7 is marked discovery complete', links: ['ABC-7'] });
			expect(net.writes.map((w) => w.path)).toEqual(['/api/v1/goals']);
		});

		it('"+ goal" still opens an empty form, and Cancel returns focus to the button that opened it', async () => {
			bucket(bucketInitiative({ key: 'ABC-7', title: 'Bookings' }));
			await open();
			const row = q('[data-testid="bucket-ABC-7"]')!;
			button('+ goal for ABC-7', row)!.click();
			flushSync();
			expect(q<HTMLInputElement>('input[name="outcome"]', row)!.value).toBe('');
			button('Cancel', row)!.click();
			await settle(() => expect(document.activeElement).toBe(button('+ goal for ABC-7', row)));
			button('Finish discovery for ABC-7', row)!.click();
			await settle(() => expect(document.activeElement).toBe(q('input[name="outcome"]', row)));
			button('Cancel', row)!.click();
			await settle(() => expect(document.activeElement).toBe(button('Finish discovery for ABC-7', row)));
			// The Finish form's prefill does not carry over: "+ goal" opens empty again after it.
			button('+ goal for ABC-7', row)!.click();
			flushSync();
			expect(q<HTMLInputElement>('input[name="outcome"]', row)!.value).toBe('');
			expect(q<HTMLInputElement>('input[name="check"]', row)!.value).toBe('');
			button('Cancel', row)!.click();
			await settle(() => expect(document.activeElement).toBe(button('+ goal for ABC-7', row)));
		});
	});
});

describe('goal rows and the two columns', () => {
	it('shows this sprint and the next side by side, every goal as one closed line', async () => {
		net.sprints!.active = activeWith([goal({ id: 1, check: 'check one' }), goal({ id: 2, check: 'check two' })]);
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, check: 'check five' })]);
		await open({ closed: true });
		const columns = q('[data-testid="columns"]')!;
		expect([...columns.children].map((c) => c.getAttribute('data-testid'))).toEqual(['active-sprint', 'next-sprint']);
		expect(text(q('h2', q('[data-testid="active-sprint"]')!))).toContain('This sprint');
		expect(document.querySelectorAll('button.disclose[aria-expanded="false"]').length).toBe(3);
		expect(document.body.textContent).not.toContain('check one');
		expect(document.body.textContent).not.toContain('check five');
	});

	it('keeps a goal open across a refetch, and forgets one that left', async () => {
		const both = (c1: string) => activeWith([goal({ id: 1, check: c1 }), goal({ id: 2, check: 'check two' })]);
		net.sprints!.active = both('check one');
		await open(); // both open
		expect(text(q('[data-testid="goal-2"]'))).toContain('check two');
		// Goal 2 leaves: its open state is pruned (this pins the pruning code; the server does not reuse ids, so a returning id
		// is only a way to observe it).
		net.sprints!.active = activeWith([goal({ id: 1, check: 'check one, edited' })]);
		onLiveHandler!();
		await settle(() => expect(q('[data-testid="goal-2"]')).toBeNull());
		expect(text(q('[data-testid="goal-1"]'))).toContain('check one, edited');
		net.sprints!.active = both('check one, edited');
		onLiveHandler!();
		await settle(() => expect(q('[data-testid="goal-2"]')).not.toBeNull());
		expect(text(q('[data-testid="goal-2"]'))).not.toContain('check two');
		expect(text(q('[data-testid="goal-1"]'))).toContain('check one, edited');
	});

	it('lists goals in the order served', async () => {
		net.sprints!.active = activeWith([goal({ id: 2 }), goal({ id: 1 })]);
		await open({ closed: true });
		const ids = [...document.querySelectorAll('[data-testid="active-sprint"] [data-testid^="goal-"]')].map((e) => e.getAttribute('data-testid'));
		expect(ids).toEqual(['goal-2', 'goal-1']);
	});

	it('keeps a half-typed form and the tick boxes across a refetch', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2 }), goal({ id: 6, sprint_id: 2 })]);
		await open({ closed: true });
		q<HTMLInputElement>('input[aria-label="Goes in at open: outcome 6"]')!.click();
		button('+ goal to this sprint', q('[data-testid="active-sprint"]')!)!.click();
		flushSync();
		type(q<HTMLInputElement>('form[aria-label="New goal for this sprint"] input[name="outcome"]')!, 'half');
		onLiveHandler!();
		await settle(() => expect(net.reads.filter((r) => r === '/api/v1/sprints/planning').length).toBe(2));
		await settle(() => expect(net.reads.filter((r) => r === '/api/v1/sprints').length).toBe(2));
		await Promise.resolve();
		flushSync();
		expect(q<HTMLInputElement>('input[aria-label="Goes in at open: outcome 6"]')!.checked).toBe(false);
		expect(q<HTMLInputElement>('form[aria-label="New goal for this sprint"] input[name="outcome"]')!.value).toBe('half');
	});

	it('reads exactly /sprints and /sprints/planning on load', async () => {
		await open();
		expect([...net.reads].sort()).toEqual(['/api/v1/sprints', '/api/v1/sprints/planning']);
	});

	// What would go red: the page calling onLive without the sprint deny-list (it would refetch on every comment).
	it('refetches on live entries through the sprint deny-list', async () => {
		await open();
		expect(onLiveSkip).toBe(skipOnSprint);
	});

	it('adds a goal to the active sprint from its column', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.sprints!.draft = draft();
		await open();
		const column = q('[data-testid="active-sprint"]')!;
		button('+ goal to this sprint', column)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="New goal for this sprint"]', column)!;
		// A goal can only be removed from a draft, so the form says this one stays.
		expect(text(q('.note', form))).toBe('A goal added to this sprint stays until the sprint closes.');
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'A late goal');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'it is done');
		form.requestSubmit();
		await settle(() => expect(writes('/api/v1/goals').length).toBe(1));
		expect(writes('/api/v1/goals')[0].body).toMatchObject({ outcome: 'A late goal', check: 'it is done', active: true });
	});

	it('shows a refused add in words, keeps the form open and what was typed', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.answer = () => refused([{ reason: 'sprint_not_active' }]);
		await open();
		const column = q('[data-testid="active-sprint"]')!;
		button('+ goal to this sprint', column)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="New goal for this sprint"]', column)!;
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'A late goal');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'done');
		form.requestSubmit();
		await settle(() => expect(text(q('[role="alert"]', form))).toBe(fullLabel({ reason: 'sprint_not_active' })));
		expect(q('form[aria-label="New goal for this sprint"]', column)).not.toBeNull();
		expect(q<HTMLInputElement>('input[name="outcome"]', form)!.value).toBe('A late goal');
	});

	it('puts the form under this sprint\'s end date, and focuses its own outcome input with an Edit form open', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		await open();
		const column = q('[data-testid="active-sprint"]')!;
		button('Edit', q('[data-testid="goal-1"]')!)!.click();
		flushSync();
		button('+ goal to this sprint', column)!.click();
		await settle(() => expect(document.activeElement).toBe(q('form[aria-label="New goal for this sprint"] input[name="outcome"]', column)));
		expect(q<HTMLInputElement>('form[aria-label="New goal for this sprint"] input[name="outcome"]', column)!.placeholder).toBe('By 2026-11-13, <who> can <outcome>');
		button('Cancel', q('form[aria-label="New goal for this sprint"]', column)!)!.click();
		await settle(() => expect(document.activeElement).toBe(button('+ goal to this sprint', column)));
	});

	it('focuses the new goal\'s row after an add to this sprint', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		await open();
		const column = q('[data-testid="active-sprint"]')!;
		button('+ goal to this sprint', column)!.click();
		flushSync();
		const form = q<HTMLFormElement>('form[aria-label="New goal for this sprint"]', column)!;
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'New one');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'c');
		net.sprints!.active = activeWith([goal({ id: 1 }), goal({ id: 99 })]);
		form.requestSubmit();
		await settle(() => expect(document.activeElement).toBe(q('[data-testid="goal-99"]')));
	});

	it('adds to the next sprint without the active flag', async () => {
		net.sprints!.draft = draft();
		await open();
		button('+ goal for next sprint', q('[data-testid="next-sprint"]')!)!.click();
		flushSync();
		const form = q<HTMLFormElement>('[data-testid="next-sprint"] form[aria-label="New goal for next sprint"]')!;
		type(q<HTMLInputElement>('input[name="outcome"]', form)!, 'Later');
		type(q<HTMLInputElement>('input[name="check"]', form)!, 'c');
		form.requestSubmit();
		await settle(() => expect(writes('/api/v1/goals').length).toBe(1));
		expect((writes('/api/v1/goals')[0].body as { active?: boolean }).active).not.toBe(true);
	});

	it('says there is no active sprint, with no way to close or add to one', async () => {
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2 })]);
		await open();
		const column = q('[data-testid="active-sprint"]')!;
		expect(text(column)).toContain('No active sprint');
		expect(button('Close…', column)).toBeUndefined();
		expect(button('+ goal to this sprint', column)).toBeUndefined();
		expect(button(/^Open sprint with 1 goal$/)).toBeDefined();
	});

	it('shows the tick boxes beside an active sprint, and counts the unticked goals as staying', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2 }), goal({ id: 6, sprint_id: 2 })]);
		await open({ closed: true });
		const box = q<HTMLInputElement>('input[aria-label="Goes in at open: outcome 6"]')!;
		expect(box.checked).toBe(true);
		box.click();
		flushSync();
		expect(text(q('[data-testid="next-sprint"]'))).toContain('1 goal stays in Next sprint when it opens.');
		expect(text(q('[data-testid="next-sprint"]'))).toContain('Ticked goals go in when the sprint opens.');
	});

	it('lists the first bucket with its goals, or no goal, in the order served', async () => {
		net.sprints!.active = activeWith([goal({ id: 1, outcome: 'Bookings work' })]);
		net.sprints!.draft = draft([goal({ id: 5, sprint_id: 2, outcome: 'Reports work' })]);
		const mark = { at: '2026-11-01T00:00:00Z', by: 'ana@example.com' };
		net.planning = planning({
			goals: [
				goalGates({ goal_id: 1, initiatives: [goalInitiative('ABC-9', { horizon: 'Soon', in_first_bucket: true })] }),
				goalGates({ goal_id: 5, initiatives: [goalInitiative('ABC-9', { horizon: 'Soon', in_first_bucket: true })] })
			],
			first_bucket: 'Soon',
			first_bucket_initiatives: [
				// Served order [8, 7, 9] is what counts: it differs from key order (7, 8, 9), from title order (Alpha, Mike,
				// Zulu: 9, 7, 8) and from dated-first-then-title order (9, 8, 7), so no client sort passes.
				bucketInitiative({ key: 'ABC-8', title: 'Zulu Reports', target_month: '2026-12', discovery_complete: mark }),
				bucketInitiative({ key: 'ABC-7', title: 'Mike Payments', discovery_complete: mark }),
				bucketInitiative({ key: 'ABC-9', title: 'Alpha Bookings', target_month: '2026-11', goals: [bucketGoal({ id: 1, outcome: 'Bookings work' }), bucketGoal({ id: 5, outcome: 'Reports work', active: false }), bucketGoal({ id: 77, outcome: 'Only the planning read knows', active: false })] })
			]
		});
		await open({ closed: true });
		const section = q('[data-testid="bucket-initiatives"]')!;
		expect(text(q('h2', section))).toBe('Soon initiatives');
		expect([...section.querySelectorAll('[data-testid^="bucket-ABC"]')].map((r) => r.getAttribute('data-testid'))).toEqual(['bucket-ABC-8', 'bucket-ABC-7', 'bucket-ABC-9']);
		const first = q('[data-testid="bucket-ABC-9"]')!;
		expect(text(first)).toContain('Nov 2026');
		expect(text(first)).toContain('in discovery');
		// The chips come from the planning read alone: a goal the sprints read does not hold still shows.
		expect([...first.querySelectorAll('a.goal-chip')].map((a) => [text(a), a.getAttribute('href')])).toEqual([
			['Bookings work · this sprint', '#goal-1'],
			['Reports work · next sprint', '#goal-5'],
			['Only the planning read knows · next sprint', '#goal-77']
		]);
		const second = q('[data-testid="bucket-ABC-7"]')!;
		expect(text(second)).toContain('no goal');
		expect(text(second)).not.toContain('in discovery');
		expect(button('+ goal for ABC-7', second)).toBeDefined();
	});

	it('shows no bucket section when the server names no bucket', async () => {
		net.planning = planning({ first_bucket: null });
		await open();
		expect(q('[data-testid="bucket-initiatives"]')).toBeNull();
	});

	it('keeps the upkeep line, and folds the demo list and the history', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })], { demo: [{ key: 'ABC-4', title: 'Done thing' }] });
		await open();
		expect(text(q('[data-testid="active-sprint"]'))).toContain('nothing completed yet (team line 20%)');
		const demo = q<HTMLDetailsElement>('details[data-testid="demo"]')!;
		expect(demo.open).toBe(false);
		expect(text(q('summary h2', demo))).toBe('Done in the last 7 days (1)');
		const history = q<HTMLDetailsElement>('details[data-testid="history"]')!;
		expect(history.open).toBe(false);
		expect(text(q('summary h2', history))).toBe('History (0)');
	});

	const mark = (id: number) => q(`[data-testid="goal-${id}"] .tag .mark`);

	it('marks a goal whose initiative is outside the first bucket, or that has none, only while a bucket is named', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 }), goal({ id: 2 }), goal({ id: 3 })]);
		const goals = [
			goalGates({ goal_id: 1, initiatives: [goalInitiative('ABC-1', { horizon: 'Later', in_first_bucket: false })] }),
			goalGates({ goal_id: 2 }),
			goalGates({ goal_id: 3, initiatives: [goalInitiative('ABC-2', { horizon: 'Now', in_first_bucket: true })] })
		];
		net.planning = planning({ goals, first_bucket: 'Now' });
		await open({ closed: true });
		expect(text(mark(1))).toBe('!');
		expect(text(mark(2))).toBe('!');
		expect(mark(3)).toBeNull();

		net.planning = planning({ goals, first_bucket: null });
		onLiveHandler!();
		await settle(() => expect(q('[data-testid="bucket-initiatives"]')).toBeNull());
		expect(mark(1)).toBeNull();
		expect(mark(2)).toBeNull();
	});

	it('draws an active goal the counts miss as an active row, with its confidence', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })], { counts: counts([], 0) });
		await open({ closed: true });
		const row = q('[data-testid="goal-1"]')!;
		expect(row.classList.contains('draft')).toBe(false);
		expect(q('[data-testid="confidence-mark"]', row)).not.toBeNull();
	});
});

describe('left out (GRA-645)', () => {
	const opened = (id: number, left_out: number[]) => activity({ id, entity_type: 'sprint', entity_key: String(id), action: 'opened', payload: { left_out } });
	const lineOf = (id: number) => text(q(`[data-testid="goal-${id}"] .line`));
	beforeEach(() => {
		net.sprints!.draft = draft([
			goal({ id: 5, sprint_id: 2, created_at: '2026-11-03T12:00:00Z' }),
			goal({ id: 6, sprint_id: 2, created_at: '2026-11-04T12:00:00Z' }),
			goal({ id: 7, sprint_id: 2, created_at: '2026-11-12T12:00:00Z' })
		]);
	});

	/** The third read is not awaited by `reload`, and an answer that hides the counts changes nothing visible on a first
	 *  load. So the page first loads with goal 5 counted once; then a refetch's third read gets `answer`, and the count
	 *  going away is the sign that read was handled (the counts stay as they were until it is). */
	async function refetchCounts(answer: () => void) {
		net.openings = [opened(30, [5])];
		await open({ closed: true });
		await settle(() => expect(lineOf(5)).toContain('left out ×1'));
		answer();
		onLiveHandler!();
		await settle(() => {
			expect(net.reads.filter((r) => r.startsWith('/api/v1/activity?'))).toHaveLength(2);
			expect(lineOf(5)).not.toContain('left out');
		});
	}

	it('reads the openings since the oldest draft goal, and counts 3, 1 and none', async () => {
		net.openings = [opened(30, [5]), opened(31, [5, 6]), opened(32, [5, 8]), opened(33, [8])];
		await open({ closed: true });
		await settle(() => expect(lineOf(5)).toContain('left out ×3'));
		const read = net.reads.find((r) => r.startsWith('/api/v1/activity?'))!;
		expect(Object.fromEntries(new URLSearchParams(read.split('?')[1]))).toEqual({ entity_type: 'sprint', action: 'opened', since: '2026-11-03T12:00:00Z', limit: '500' });
		expect(lineOf(6)).toContain('left out ×1');
		// Goal 7 was created after the openings that left others out.
		expect(lineOf(7)).not.toContain('left out');
	});

	it('keeps the page and hides only the counts when the read fails', async () => {
		await refetchCounts(() => (net.fail = (path) => path === '/api/v1/activity'));
		expect(q('[data-testid="goal-5"]')).not.toBeNull();
		expect(text(document.body)).not.toContain('Could not');
	});

	it('hides the counts for a saturated (500-entry) answer', async () => {
		await refetchCounts(() => (net.openings = Array.from({ length: 500 }, (_, i) => opened(i + 1, [5]))));
	});

	it('shows the page before the third read answers, and the counts once it does', async () => {
		net.openings = [opened(30, [5])];
		let release!: () => void;
		const held = new Promise<void>((r) => (release = r));
		net.gate = (path) => (path === '/api/v1/activity' ? held : undefined);
		await open({ closed: true });
		expect(q('[data-testid="goal-5"]')).not.toBeNull();
		expect(lineOf(5)).not.toContain('left out');
		release();
		await settle(() => expect(lineOf(5)).toContain('left out ×1'));
	});

	it('shows no count on an active goal', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		net.openings = [opened(30, [1, 5])];
		await open({ closed: true });
		await settle(() => expect(lineOf(5)).toContain('left out ×1'));
		expect(lineOf(1)).not.toContain('left out');
	});
});

describe("this sprint's promises (GRA-648)", () => {
	const block = () => q('[data-testid="active-promises"]');
	it('lists its own under the range, then "Earlier, unfinished", after the goals and before "+ goal", with the rule once', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })], {
			promises_after: '2026-11-10',
			promises: [sprintPromise('ABC-12', { to: 'Acme' })],
			earlier_unfinished: [sprintPromise('ABC-15', { on: '2026-11-03', state: 'overdue', days: 9 })]
		});
		await open({ closed: true });
		const b = block()!;
		expect(q('[data-testid="active-sprint"]')!.contains(b)).toBe(true);
		expect([...b.querySelectorAll('h3')].map(text)).toEqual(['Promises due 11–13 Nov', 'Earlier, unfinished']);
		expect([...b.querySelectorAll('li')].map(text)).toEqual(['ABC-12 Title ABC-12 · to Acme · Promised by 12 Nov', 'ABC-15 Title ABC-15 · Overdue 9 d · 3 Nov']);
		expect(q('[data-testid="goal-1"]')!.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		expect(b.compareDocumentPosition(button('+ goal to this sprint')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		expect(text(b).split('A promise is to a date').length).toBe(2);
	});

	it('shows only the earlier block when the sprint has none of its own', async () => {
		net.sprints!.active = activeWith([], {
			promises_after: '2026-11-10',
			earlier_unfinished: [sprintPromise('ABC-15', { on: '2026-11-03', state: 'overdue', days: 9 })]
		});
		await open({ closed: true });
		expect([...block()!.querySelectorAll('h3')].map(text)).toEqual(['Earlier, unfinished']);
	});

	it('is hidden when both are empty', async () => {
		net.sprints!.active = activeWith([goal({ id: 1 })]);
		await open({ closed: true });
		expect(block()).toBeNull();
		expect(text(q('[data-testid="active-sprint"]'))).not.toContain('No promises');
	});
});
