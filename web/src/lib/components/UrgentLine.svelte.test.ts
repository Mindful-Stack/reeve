// @vitest-environment jsdom
// The urgent line words the age the server sends (it reads no clock), and separates its parts.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { UrgentMark } from '#lib/api/types.ts';
import UrgentLine from './UrgentLine.svelte';

vi.mock('$app/state', async () => {
	const { fakePage } = await import('#lib/test/net.ts');
	return { page: fakePage({ url: '/epics/ABC-5', params: { key: 'ABC-5' } }).page };
});

const mark: UrgentMark = { at: '2026-11-01T00:00:00Z', by: 'dan@example.com', reason: null, stale_since: '2099-01-01T00:00:00Z', stale: false, age_days: 0, done: false };
let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
});

describe('UrgentLine', () => {
	it('re-renders the age the server sends', () => {
		const props = $state({ mark: { ...mark, age_days: 2 } });
		app = mount(UrgentLine, {
			target: document.body,
			props: {
				itemKey: 'ABC-5',
				get mark() {
					return props.mark;
				},
				sources: [{ key: 'ABC-5', item: 'epic' }, { key: 'ABC-9', item: 'story' }],
				titleOf: () => undefined,
				onrenew: () => {},
				onclear: () => {}
			}
		});
		flushSync();
		const line = () => document.body.querySelector('[data-testid="urgent-line"]')!;
		expect(line().textContent).toContain('2 d ago');
		expect(line().querySelector('span[aria-hidden="true"]')?.textContent).toBe('·');
		props.mark = { ...mark, age_days: 3 };
		flushSync();
		expect(line().textContent).toContain('3 d ago');
		expect(line().textContent).not.toContain('stale');
	});

	function mountLine(m: UrgentMark, cbs: { onrenew?: () => void; onclear?: () => void; onpromise?: () => void } = {}) {
		app = mount(UrgentLine, {
			target: document.body,
			props: {
				itemKey: 'ABC-1',
				mark: m,
				sources: [{ key: 'ABC-1', item: 'story' }],
				titleOf: () => undefined,
				onrenew: cbs.onrenew ?? (() => {}),
				onclear: cbs.onclear ?? (() => {}),
				...(cbs.onpromise ? { onpromise: cbs.onpromise } : {})
			}
		});
		flushSync();
		return document.body.querySelector<HTMLElement>('[data-testid="urgent-line"]')!;
	}
	const stale: UrgentMark = { ...mark, by: 'dan@example.com', stale: true, age_days: 16 };
	const labelled = (l: string) => document.body.querySelector<HTMLButtonElement>(`button[aria-label="${l}"]`);

	it('asks a stale own mark whether it is still urgent', () => {
		const calls: string[] = [];
		const line = mountLine(stale, {
			onrenew: () => calls.push('renew'),
			onclear: () => calls.push('clear'),
			onpromise: () => calls.push('promise')
		});
		expect(line.textContent).toContain('marked by dan, 16 d ago · stale. Still urgent?');
		const renew = labelled('Renew urgent mark on ABC-1')!;
		const clear = labelled('Clear urgent mark on ABC-1')!;
		const promise = labelled('Turn the urgent mark on ABC-1 into a promise')!;
		expect([renew.textContent, clear.textContent, promise.textContent]).toEqual(['Renew', 'Clear', 'Promise…']);
		renew.click();
		clear.click();
		promise.click();
		expect(calls).toEqual(['renew', 'clear', 'promise']);
	});

	it('offers no promise without onpromise (an initiative)', () => {
		mountLine(stale);
		expect(labelled('Renew urgent mark on ABC-1')).not.toBeNull();
		expect(labelled('Clear urgent mark on ABC-1')).not.toBeNull();
		expect(labelled('Turn the urgent mark on ABC-1 into a promise')).toBeNull();
		expect([...document.body.querySelectorAll('button')].map((b) => b.textContent)).toEqual(['Renew', 'Clear']);
	});

	it('asks nothing of a fresh mark', () => {
		const line = mountLine({ ...mark, age_days: 3 }, { onpromise: () => {} });
		expect(line.textContent).not.toContain('Still urgent?');
		expect(document.body.querySelectorAll('button')).toHaveLength(0);
	});
});
