// @vitest-environment jsdom
// GRA-1058: done straight from todo offers only "dropped" (kb/ADR-0002 R4); the dialog says why and offers in progress.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import ResolutionHint from './ResolutionHint.svelte';

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	document.body.innerHTML = '';
});

function open(from: 'todo' | 'in_progress' | 'in_review' | 'testing' | 'done') {
	let moved = 0;
	app = mount(ResolutionHint, { target: document.body, props: { from, onprogress: () => moved++ } });
	flushSync();
	return () => moved;
}

describe('ResolutionHint', () => {
	it('from todo, explains why completed is missing and moves to in progress on click', () => {
		const moved = open('todo');
		expect(document.body.textContent).toContain('Only an item in progress, in review or testing can be completed. From todo, only dropped is offered.');
		const b = document.body.querySelector('button')!;
		expect(b.textContent?.trim()).toBe('Move to in progress instead');
		b.click();
		expect(moved()).toBe(1);
	});

	it('says nothing from an active column or from done, where completed is offered or the rule does not apply', () => {
		for (const from of ['in_progress', 'in_review', 'testing', 'done'] as const) {
			document.body.innerHTML = '';
			if (app) unmount(app);
			open(from);
			expect(document.body.textContent?.trim()).toBe('');
			expect(document.body.querySelector('button')).toBeNull();
		}
	});
});
