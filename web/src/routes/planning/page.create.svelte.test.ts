// @vitest-environment jsdom
// The planning page's "New initiative" form, in a dialog: horizon defaults to the first bucket, a bad month is refused locally with the
// draft kept, a failed create keeps the idempotency key for the retry, success navigates to the new initiative.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import Page from './+page.svelte';
import { session } from '#lib/me.svelte.ts';
import type { Initiative } from '#lib/api/types.ts';
import { briefTemplate, config, initiative, me } from '#lib/test/fixtures.ts';
import type { FakePage } from '#lib/test/net.ts';

const route = vi.hoisted(() => ({ fake: null as null | FakePage }));
vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	route.fake = fakePage({ url: '/planning' });
	return { page: route.fake.page };
});
const goto = vi.hoisted(() => vi.fn(async (to: string | URL, opts?: unknown) => route.fake!.goto(to, opts)));
vi.mock('$app/navigation', () => ({ goto }));

type Posted = {
	idempotency_key: string;
	title: string;
	horizon: string;
	target_month: string | null;
	brief: string | null;
	owner: string | null;
};

const net = vi.hoisted(() => ({
	posts: [] as Posted[],
	urgent: [] as { method: string; path: string; body: unknown }[],
	/** `GET /war-room` reads so far: the strip reloads after a card's write. */
	warRoomReads: 0,
	state: {
		failNext: 0,
		rejectNext: 0,
		initiatives: [] as Initiative[],
		hold: null as Promise<void> | null,
		refuse: false,
		templates: [] as unknown[],
		templatesFail: false,
		/** While set, the templates are not answered: the request waits on it. */
		templatesGate: null as Promise<void> | null
	}
}));
// The client captures `fetch` when it is created, so the fake goes in before the real module loads (#lib/test/net.ts).
vi.mock('#lib/api/client.ts', async (orig) => {
	const { installFetch, failure, json } = await import('#lib/test/net.ts');
	const { initiative } = await import('#lib/test/fixtures.ts');
	const state = net.state;
	installFetch(async ({ method, path, body }) => {
		if (method === 'GET' && path === '/api/v1/initiatives') return state.initiatives;
		if (method === 'GET' && path === '/api/v1/decisions') return [];
		if (method === 'GET' && path === '/api/v1/war-room') {
			net.warRoomReads++;
			return [];
		}
		if (method === 'POST' && path === '/api/v1/war-room/renew') {
			net.urgent.push({ method, path, body });
			for (const r of (body as { items: { key: string }[] }).items) {
				const i = state.initiatives.find((x) => x.key === r.key)!;
				i.urgent_mark = i.urgent_mark && { ...i.urgent_mark, stale: false, age_days: 0 };
			}
			return [];
		}
		if (method === 'GET' && path === '/api/v1/brief-templates') {
			if (state.templatesGate) await state.templatesGate;
			return state.templatesFail ? failure('no templates today') : state.templates;
		}
		const urgent = path.match(/^\/api\/v1\/initiatives\/([^/]+)\/urgent$/);
		if (urgent) {
			net.urgent.push({ method, path, body });
			if (state.refuse) return json({ outcome: 'refused', reasons: [{ reason: 'interactive_only' }], overridable: false }, 403);
			const i = state.initiatives.find((x) => x.key === urgent[1])!;
			const marked = method === 'POST';
			i.urgent_mark = marked
				? { at: '2026-11-09T09:00:00Z', by: 'dana@example.com', reason: (body as { reason: string | null }).reason, stale_since: '2026-11-23T09:00:00Z', stale: false, age_days: 0, done: false }
				: null;
			i.urgent_sources = marked ? [{ key: i.key, item: 'initiative' }] : [];
			return {};
		}
		const patch = path.match(/^\/api\/v1\/initiatives\/([^/]+)$/);
		if (method === 'PATCH' && patch) {
			const i = state.initiatives.find((x) => x.key === patch[1])!;
			i.horizon = (body as { horizon: string }).horizon;
			i.version = i.version + 1;
			return i;
		}
		if (method === 'POST' && path === '/api/v1/initiatives') {
			const posted = body as Posted;
			net.posts.push(posted);
			if (state.hold) await state.hold;
			if (state.rejectNext > 0) {
				state.rejectNext--;
				throw new TypeError('Failed to fetch');
			}
			if (state.failNext > 0) {
				state.failNext--;
				return failure('boom');
			}
			return initiative({ key: 'SMK-7', title: posted.title, horizon: posted.horizon });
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
	net.posts.length = 0;
	net.urgent.length = 0;
	net.warRoomReads = 0;
	net.state.failNext = 0;
	net.state.rejectNext = 0;
	net.state.initiatives = [];
	net.state.hold = null;
	net.state.refuse = false;
	net.state.templates = [];
	net.state.templatesFail = false;
	net.state.templatesGate = null;
	route.fake!.reset();
	session.me = null;
	goto.mockClear();
});

const q = <T extends Element>(sel: string) => document.body.querySelector(sel) as T;
function field(label: string): HTMLInputElement {
	const l = [...document.body.querySelectorAll('form[aria-label="New initiative"] label')].find((x) =>
		x.textContent?.trim().startsWith(label)
	);
	return l!.querySelector('input,select,textarea') as HTMLInputElement;
}
function type(el: HTMLInputElement, v: string) {
	el.value = v;
	el.dispatchEvent(new Event('input', { bubbles: true }));
	el.dispatchEvent(new Event('change', { bubbles: true }));
	flushSync();
}
function submit() {
	q<HTMLFormElement>('form[aria-label="New initiative"]').requestSubmit();
}

const submitButton = () => q<HTMLButtonElement>('form[aria-label="New initiative"] button[type="submit"]');
/** The open dialog's templates have loaded (or failed to): its submit button no longer says so. */
async function templatesLoaded() {
	await vi.waitFor(() => {
		flushSync();
		expect(submitButton().textContent).not.toContain('Loading templates');
	});
}
/** Cancels the dialog and opens it again, with the draft it keeps. */
async function reopen() {
	[...document.body.querySelectorAll('button')].find((b) => b.textContent === 'Cancel')!.click();
	flushSync();
	newButton().click();
	flushSync();
	await templatesLoaded();
}

async function open(wait = true) {
	session.config = config({ horizon_buckets: ['Now', 'Next'] });
	app = mount(Page, { target: document.body });
	await vi.waitFor(() => {
		flushSync();
		expect(document.body.textContent).toContain('Now');
	});
	newButton().click();
	flushSync();
	expect(document.body.querySelector('dialog form[aria-label="New initiative"]')).not.toBeNull();
	if (wait) await templatesLoaded();
}

function newButton(): HTMLButtonElement {
	return [...document.body.querySelectorAll('button')].find((b) => b.textContent === 'New initiative')!;
}

describe('planning page: new initiative', () => {
	it('gives the brief the room a template needs, as the brief editor of an initiative does', async () => {
		await open();
		expect((field('Brief') as unknown as HTMLTextAreaElement).rows).toBe(12);
	});

	it('defaults the horizon to the first configured bucket', async () => {
		await open();
		expect(field('Horizon').value).toBe('Now');
	});

	it('refuses a malformed month locally and keeps the draft', async () => {
		await open();
		type(field('Title'), 'Created');
		type(field('Target month'), '2026-13');
		submit();
		flushSync();
		expect(q('form[aria-label="New initiative"] [role="alert"]').textContent).toContain('YYYY-MM');
		expect(net.posts).toHaveLength(0);
		expect(field('Title').value).toBe('Created');
	});

	it('keeps the idempotency key across a failed create, then goes to the new initiative', async () => {
		await open();
		type(field('Title'), 'Created');
		type(field('Target month'), '2026-12');
		net.state.failNext = 1;
		submit();
		await vi.waitFor(() => {
			flushSync();
			expect(q('form[aria-label="New initiative"] [role="alert"]').textContent).toContain('boom');
		});
		expect(field('Title').value).toBe('Created');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledWith('/initiatives/SMK-7'));
		expect(net.posts).toHaveLength(2);
		expect(net.posts[1].idempotency_key).toBe(net.posts[0].idempotency_key);
		expect(net.posts[1]).toEqual({
			idempotency_key: expect.any(String),
			title: 'Created',
			horizon: 'Now',
			target_month: '2026-12',
			brief: null,
			owner: null
		});
	});

	it('mints a new key for the next create after a success', async () => {
		await open();
		type(field('Title'), 'Created');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledTimes(1));
		newButton().click();
		flushSync();
		await templatesLoaded();
		type(field('Title'), 'Created');
		submit();
		await vi.waitFor(() => expect(net.posts).toHaveLength(2));
		expect(net.posts[1].idempotency_key).not.toBe(net.posts[0].idempotency_key);
	});

	it('resets the draft after a success', async () => {
		await open();
		type(field('Title'), 'Created');
		type(field('Horizon'), 'Next');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledTimes(1));
		newButton().click();
		flushSync();
		await templatesLoaded();
		expect(field('Title').value).toBe('');
		expect(field('Horizon').value).toBe('Now');
	});

	it('sends one request for a double submit', async () => {
		await open();
		type(field('Title'), 'Created');
		submit();
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledTimes(1));
		expect(net.posts).toHaveLength(1);
	});

	it('mints a new key when the text changes after a failed send', async () => {
		await open();
		type(field('Title'), 'Created');
		net.state.failNext = 1;
		submit();
		await vi.waitFor(() => {
			flushSync();
			expect(q('form[aria-label="New initiative"] [role="alert"]').textContent).toContain('boom');
		});
		type(field('Title'), 'Created again');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledTimes(1));
		expect(net.posts[1].idempotency_key).not.toBe(net.posts[0].idempotency_key);
		expect(net.posts[1].title).toBe('Created again');
	});

	it('keeps the draft and the key when the request is rejected, and shows the error', async () => {
		await open();
		type(field('Title'), 'Created');
		net.state.rejectNext = 1;
		submit();
		await vi.waitFor(() => {
			flushSync();
			expect(q('form[aria-label="New initiative"] [role="alert"]').textContent).toContain('Failed to fetch');
		});
		expect(field('Title').value).toBe('Created');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledTimes(1));
		expect(net.posts[1].idempotency_key).toBe(net.posts[0].idempotency_key);
	});

	for (const how of ['Close', 'Escape'] as const) {
		it(`keeps the dialog open on ${how} while the create is pending`, async () => {
			await open();
			type(field('Title'), 'Created');
			let release!: () => void;
			net.state.hold = new Promise<void>((r) => (release = r));
			submit();
			await vi.waitFor(() => expect(net.posts).toHaveLength(1));
			flushSync();
			const dialog = q<HTMLDialogElement>('dialog');
			if (how === 'Close') {
				const close = q<HTMLButtonElement>('dialog button[aria-label="Close"]');
				expect(close.disabled).toBe(true);
				close.click();
			} else expect(dialog.dispatchEvent(new Event('cancel', { cancelable: true }))).toBe(false);
			flushSync();
			expect(q('dialog form[aria-label="New initiative"]')).not.toBeNull();
			release();
			await vi.waitFor(() => expect(goto).toHaveBeenCalledWith('/initiatives/SMK-7'));
		});
	}

	it('clears a stale error on Cancel and returns focus to the toggle', async () => {
		await open();
		type(field('Title'), 'Created');
		net.state.failNext = 1;
		submit();
		await vi.waitFor(() => {
			flushSync();
			expect(q('form[aria-label="New initiative"] [role="alert"]').textContent).toContain('boom');
		});
		const toggle = newButton();
		[...document.body.querySelectorAll('button')].find((b) => b.textContent === 'Cancel')!.click();
		await vi.waitFor(() => expect(document.activeElement).toBe(toggle));
		toggle.click();
		flushSync();
		await templatesLoaded();
		expect(document.body.querySelector('form[aria-label="New initiative"] [role="alert"]')).toBeNull();
	});

	const scenario = () => briefTemplate({ id: 3, level: 'initiative', name: 'Scenario', body: '# Scenario\n', is_default: true });
	const alertText = () => q('form[aria-label="New initiative"] [role="alert"]')?.textContent ?? '';

	it('starts a new initiative from the default template and sends what the author made of it, and nothing else', async () => {
		net.state.templates = [scenario()];
		await open();
		expect(field('Brief').value).toBe('# Scenario\n');
		expect(field('Template').value).toBe('3');
		type(field('Title'), 'Created');
		type(field('Brief'), '# Scenario\nWho books what.');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledWith('/initiatives/SMK-7'));
		expect(net.posts[0]).toEqual({
			idempotency_key: expect.any(String),
			title: 'Created',
			horizon: 'Now',
			target_month: null,
			brief: '# Scenario\nWho books what.',
			owner: null
		});
	});

	it('cannot be sent before the templates have loaded', async () => {
		const { settle } = await import('#lib/test/net.ts');
		let release!: () => void;
		net.state.templatesGate = new Promise<void>((r) => (release = r));
		net.state.templates = [scenario()];
		await open(false);
		type(field('Title'), 'Early');
		expect(submitButton().disabled).toBe(true);
		expect(submitButton().textContent).toContain('Loading templates');
		submit();
		await settle();
		flushSync();
		expect(net.posts).toHaveLength(0);
		release();
		await templatesLoaded();
		expect(field('Brief').value).toBe('# Scenario\n');
		submit();
		await vi.waitFor(() => expect(net.posts).toHaveLength(1));
		expect(net.posts[0].brief).toBe('# Scenario\n');
	});

	it('retries a lost answer as the same create, also after Cancel and reopen: the default does not come back into a sent draft', async () => {
		net.state.templates = [scenario()];
		await open();
		type(field('Title'), 'Created');
		type(field('Brief'), ''); // the author wants none of the template
		net.state.rejectNext = 1; // the server stores the initiative; the answer is lost
		submit();
		await vi.waitFor(() => {
			flushSync();
			expect(alertText()).toContain('Failed to fetch');
		});
		await reopen();
		// The draft is as it was sent. A fresh picker with a blank brief would have put the default in.
		expect(field('Title').value).toBe('Created');
		expect(field('Brief').value).toBe('');
		expect(field('Template').value).toBe('');
		submit();
		await vi.waitFor(() => expect(net.posts).toHaveLength(2));
		expect(net.posts[1]).toEqual(net.posts[0]);
	});

	it('does not bring the default back after the author chose No template and cancelled', async () => {
		net.state.templates = [scenario()];
		await open();
		expect(field('Brief').value).toBe('# Scenario\n');
		type(field('Title'), 'Bare');
		type(field('Template'), ''); // the text is the template's own, so this empties it without a question
		expect(field('Brief').value).toBe('');
		await reopen();
		// Never sent, and still as the author left it: a reopened picker does not prefill this draft again.
		expect(field('Title').value).toBe('Bare');
		expect(field('Brief').value).toBe('');
		expect(field('Template').value).toBe('');
	});

	it('does not bring the default back after the author emptied the brief and cancelled', async () => {
		net.state.templates = [scenario()];
		await open();
		expect(field('Brief').value).toBe('# Scenario\n');
		type(field('Title'), 'Bare');
		type(field('Brief'), '');
		await reopen();
		expect(field('Title').value).toBe('Bare');
		expect(field('Brief').value).toBe('');
		expect(field('Template').value).toBe('');
	});

	it("keeps a cancelled draft and still knows the default's text as the template's own", async () => {
		net.state.templates = [scenario(), briefTemplate({ id: 4, level: 'initiative', name: 'Tech debt', body: '## Debt\n' })];
		await open();
		type(field('Title'), 'Kept');
		await reopen();
		expect(field('Title').value).toBe('Kept');
		expect(field('Brief').value).toBe('# Scenario\n');
		// Not "No template" over the template's own text:
		expect(field('Template').value).toBe('3');
		// and so another entry replaces it without a question.
		type(field('Template'), '4');
		expect(alertText()).toBe('');
		expect(field('Brief').value).toBe('## Debt\n');
	});

	// Catches ownership inferred from the template list: the author edited the default's text until it was exactly
	// another template's body, and a reopened picker took that text for the other template's own and emptied it
	// for "No template" without asking.
	it("never takes the author's edit for a template's text after Cancel and reopen, even when it equals one", async () => {
		net.state.templates = [scenario(), briefTemplate({ id: 4, level: 'initiative', name: 'Tech debt', body: '## Debt\n' })];
		await open();
		expect(field('Brief').value).toBe('# Scenario\n');
		type(field('Title'), 'Edited');
		type(field('Brief'), '## Debt\n'); // typed by the author, not applied by the picker
		await reopen();
		expect(field('Brief').value).toBe('## Debt\n');
		// The text is the author's now: the select shows No template, not Tech debt, whose body it happens to be.
		expect(field('Template').value).toBe('');
		type(field('Template'), '3');
		expect(alertText()).toContain('Replace what you have written with the template "Scenario"?');
		expect(field('Brief').value).toBe('## Debt\n');
	});

	// Catches the same inference for text typed before the list arrived: it equals a listed template's body, and the
	// picker took it for that template's own, so choosing another replaced it without asking.
	it("never takes text typed before the templates arrived for a template's, even when it equals one", async () => {
		let release!: () => void;
		net.state.templatesGate = new Promise<void>((r) => (release = r));
		net.state.templates = [scenario(), briefTemplate({ id: 4, level: 'initiative', name: 'Tech debt', body: '## Debt\n' })];
		await open(false);
		type(field('Brief'), '## Debt\n');
		release();
		await templatesLoaded();
		expect(field('Brief').value).toBe('## Debt\n');
		expect(field('Template').value).toBe('');
		type(field('Template'), '3');
		expect(alertText()).toContain('Replace what you have written with the template "Scenario"?');
		expect(field('Brief').value).toBe('## Debt\n');
	});

	it('works as before when the templates cannot be loaded', async () => {
		net.state.templatesFail = true;
		await open();
		expect(q('form[aria-label="New initiative"]').textContent).toContain('Templates could not be loaded');
		type(field('Title'), 'Created');
		submit();
		await vi.waitFor(() => expect(goto).toHaveBeenCalledWith('/initiatives/SMK-7'));
		expect(net.posts[0].brief).toBeNull();
	});
});

describe('planning page: All or Mine', () => {
	const ini = (key: string, title: string, owner: string) => initiative({ key, title, horizon: 'Now', owner });

	async function show(search: string) {
		await route.fake!.goto(`/${search}`);
		session.config = config({ horizon_buckets: ['Now', 'Next'] });
		session.me = me({ email: 'me@example.com' });
		net.state.initiatives = [ini('R-1', 'Mine one', 'me@example.com'), ini('R-2', 'Theirs one', 'you@example.com')];
		app = mount(Page, { target: document.body });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.textContent).toContain('Mine one');
		});
	}
	const pressed = (label: string) =>
		[...document.body.querySelectorAll<HTMLButtonElement>('[aria-label="Show"] button')].find((b) => b.textContent === label)!;

	it('reads ?mine=1 and shows only the signed-in user\'s initiatives', async () => {
		await show('?mine=1');
		expect(pressed('Mine').getAttribute('aria-pressed')).toBe('true');
		expect(document.body.textContent).not.toContain('Theirs one');
	});

	it('shows everything without the parameter, and Mine writes ?mine=1 into the URL in place', async () => {
		await show('');
		expect(document.body.textContent).toContain('Theirs one');
		pressed('Mine').click();
		expect(goto).toHaveBeenCalledTimes(1);
		expect(String(goto.mock.calls[0][0])).toBe('http://localhost/?mine=1');
		expect(goto.mock.calls[0][1]).toEqual({ replace: true, reset: false });
	});

	it('All removes the parameter', async () => {
		await show('?mine=1');
		pressed('All').click();
		expect(String(goto.mock.calls[0][0])).toBe('http://localhost/');
	});
});

describe('planning page: moves', () => {
	it('focuses the moved card\'s menu trigger in its new column after a menu move', async () => {
		session.config = config({ horizon_buckets: ['Now', 'Next', 'Later'] });
		net.state.initiatives = [initiative({ key: 'R-1', title: 'Moving', horizon: 'Now' })];
		app = mount(Page, { target: document.body });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.textContent).toContain('Moving');
		});
		q<HTMLButtonElement>('button[aria-label="Actions for R-1"]').click();
		flushSync();
		[...document.body.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent === 'Move to Next')!.click();
		await vi.waitFor(() => {
			flushSync();
			const trigger = q('section[aria-label="Next"] [data-testid="card-R-1"] [data-control="menu"]');
			expect(trigger).not.toBeNull();
			expect(document.activeElement).toBe(trigger);
		});
	});

	it('expands the last horizon in configured order, before Other, and points the toggle at it', async () => {
		session.config = config({ horizon_buckets: ['Now', 'Next', 'Later'] });
		net.state.initiatives = [initiative({ key: 'R-1', title: 'Stray', horizon: 'Someday' })];
		app = mount(Page, { target: document.body });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.textContent).toContain('Stray');
		});
		const names = () => [...document.body.querySelectorAll('section.column')].map((c) => c.getAttribute('aria-label'));
		expect(names()).toEqual(['Now', 'Next', 'Other']);
		const toggle = q<HTMLButtonElement>('button.collapsed');
		toggle.click();
		flushSync();
		expect(names()).toEqual(['Now', 'Next', 'Later', 'Other']);
		expect(document.getElementById(toggle.getAttribute('aria-controls')!)!.getAttribute('aria-label')).toBe('Later');
	});
});


describe('planning page: urgent marks', () => {
	const mark = { at: '2026-11-09T09:00:00Z', by: 'dana@example.com', reason: null, stale_since: '2026-11-23T09:00:00Z', stale: false, age_days: 0, done: false };
	async function loaded() {
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.textContent).toContain('Hot one');
		});
	}
	const item = (label: string) =>
		[...document.body.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent === label)!;

	it('keeps an urgent initiative in its column with a chip reading Urgent', async () => {
		session.config = config({ horizon_buckets: ['Now', 'Next'] });
		net.state.initiatives = [
			initiative({ key: 'U-1', title: 'Hot one', horizon: 'Now', urgent_mark: mark, urgent_sources: [{ key: 'U-1', item: 'initiative' }] })
		];
		app = mount(Page, { target: document.body });
		await loaded();
		const card = q('section[aria-label="Now"] [data-testid="card-U-1"]');
		expect(card.querySelector('.urgent-chip')!.textContent).toBe('Urgent');
		expect(q('section[aria-label="Now"] h2').textContent).toContain('1');
	});

	it('marks from the card menu with a reason, shows the chip, and clears through the same menu', async () => {
		session.config = config({ horizon_buckets: ['Now', 'Next'] });
		net.state.initiatives = [initiative({ key: 'U-1', title: 'Hot one', horizon: 'Now' })];
		app = mount(Page, { target: document.body });
		await loaded();
		expect(document.body.querySelector('.urgent-chip')).toBeNull();
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		expect([...document.body.querySelectorAll('[role="menuitem"]')].some((b) => b.textContent === 'Clear urgent mark')).toBe(false);
		item('Mark urgent…').click();
		flushSync();
		type(q<HTMLInputElement>('dialog input'), 'Outage');
		q<HTMLFormElement>('form[aria-label="Mark urgent"]').requestSubmit();
		await vi.waitFor(() => expect(net.urgent).toHaveLength(1));
		expect(net.urgent[0]).toEqual({ method: 'POST', path: '/api/v1/initiatives/U-1/urgent', body: { reason: 'Outage' } });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('.urgent-chip')!.textContent).toBe('Urgent');
		});
		expect(document.body.querySelector('dialog')).toBeNull();
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		item('Mark urgent…').click();
		flushSync();
		expect(q<HTMLInputElement>('dialog input').value).toBe('Outage'); // the existing reason is prefilled
		q<HTMLButtonElement>('dialog button[type="button"]').click();
		flushSync();
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		item('Clear urgent mark').click();
		await vi.waitFor(() => expect(net.urgent).toHaveLength(2));
		expect(net.urgent[1]).toMatchObject({ method: 'DELETE', path: '/api/v1/initiatives/U-1/urgent' });
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('.urgent-chip')).toBeNull();
		});
	});

	it('renews a stale mark from the card menu through the war room and reloads the strip', async () => {
		session.config = config({ horizon_buckets: ['Now'] });
		net.state.initiatives = [
			initiative({
				key: 'U-1',
				title: 'Hot one',
				horizon: 'Now',
				urgent_mark: { ...mark, stale: true, age_days: 16 },
				urgent_sources: [{ key: 'U-1', item: 'initiative' }]
			})
		];
		app = mount(Page, { target: document.body });
		await loaded();
		await vi.waitFor(() => expect(net.warRoomReads).toBeGreaterThan(0));
		const reads = net.warRoomReads;
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		item('Renew urgent mark (stale, 16 d)').click();
		await vi.waitFor(() => expect(net.urgent).toHaveLength(1));
		expect(net.urgent[0]).toEqual({ method: 'POST', path: '/api/v1/war-room/renew', body: { items: [{ key: 'U-1', item: 'initiative' }] } });
		await vi.waitFor(() => expect(net.warRoomReads).toBeGreaterThan(reads));
		// The reloaded card's mark is fresh again: its menu no longer offers the renewal.
		await vi.waitFor(() => {
			flushSync();
			expect(q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').disabled).toBe(false);
		});
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		expect([...document.body.querySelectorAll('[role="menuitem"]')].map((b) => b.textContent)).toEqual(['Mark urgent…', 'Clear urgent mark']);
	});

	it('shows a refusal in the dialog and keeps it open', async () => {
		session.config = config({ horizon_buckets: ['Now'] });
		net.state.initiatives = [initiative({ key: 'U-1', title: 'Hot one', horizon: 'Now' })];
		net.state.refuse = true;
		app = mount(Page, { target: document.body });
		await loaded();
		q<HTMLButtonElement>('button[aria-label="Actions for U-1"]').click();
		flushSync();
		item('Mark urgent…').click();
		flushSync();
		q<HTMLFormElement>('form[aria-label="Mark urgent"]').requestSubmit();
		await vi.waitFor(() => {
			flushSync();
			expect(q('dialog [role="alert"]').textContent).toContain('interactive only');
		});
	});
});
