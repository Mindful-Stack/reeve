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
});
