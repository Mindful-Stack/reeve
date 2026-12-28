// web/src/lib/test/blankBriefTemplates.ts: the initiative and epic pages' shared suite for a blank brief's editor, which
// offers the level's brief templates (GRA-917). The picker's own wording and confirmation are TemplatePicker's suite.
import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import { briefTemplate } from './fixtures.ts';

type Level = 'initiative' | 'epic';
interface Net {
	templates: unknown[];
	templateLevels: (string | null)[];
	patches: unknown[];
	patchAnswer: null | { status: number; body: unknown };
}

const DEBT = '## Debt\n\nWhat it costs us today.\n';
const textarea = () => document.body.querySelector<HTMLTextAreaElement>('form.brief-edit > textarea')!;
const select = () => document.body.querySelector<HTMLSelectElement>('form.brief-edit select');
const save = () => document.body.querySelector<HTMLFormElement>('form.brief-edit')!.requestSubmit();
const notice = () => document.body.querySelector('.notice')?.textContent ?? '';

/** The suite for `level`'s page: `open` mounts it on item `key`; `setItem` changes the item the server answers. */
export function blankBriefTemplates(level: Level, key: string, net: Net, open: () => Promise<void>, setItem: (fields: { brief: string; version?: number }) => void) {
	async function editBrief(waitForPicker = true) {
		net.templates = [
			briefTemplate({ id: 1, level, is_default: true }),
			briefTemplate({ id: 2, level, name: 'Tech debt', body: DEBT })
		];
		await open();
		document.body.querySelector<HTMLButtonElement>(`button[aria-label="Actions for ${key}"]`)!.click();
		await vi.waitFor(() => {
			flushSync();
			expect(document.body.querySelector('[role="menuitem"]')).not.toBeNull();
		});
		[...document.body.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) => b.textContent?.trim() === 'Edit brief')!.click();
		flushSync();
		if (waitForPicker)
			await vi.waitFor(() => {
				flushSync();
				expect(select()).not.toBeNull();
			});
	}
	function choose(id: string) {
		select()!.value = id;
		select()!.dispatchEvent(new Event('change', { bubbles: true }));
		flushSync();
	}

	describe(`${level} page: a brief template for a blank brief`, () => {
		it('offers the templates without applying the default, fills the editor and saves only the brief', async () => {
			await editBrief();
			expect(net.templateLevels).toEqual([level]);
			expect(textarea().value).toBe('');
			choose('2');
			expect(textarea().value).toBe(DEBT);
			expect(net.patches).toHaveLength(0);
			save();
			await vi.waitFor(() => expect(net.patches).toHaveLength(1));
			expect(net.patches[0]).toMatchObject({ version: 3, brief: DEBT });
			expect(net.patches[0]).not.toHaveProperty('template');
		});

		it('asks before a brief template replaces text the author typed', async () => {
			await editBrief();
			textarea().value = 'Mine';
			textarea().dispatchEvent(new Event('input', { bubbles: true }));
			flushSync();
			choose('2');
			expect(textarea().value).toBe('Mine');
			expect(document.body.querySelector('form.brief-edit [role="alert"]')).not.toBeNull();
		});

		it('offers none to a brief that is not blank', async () => {
			setItem({ brief: 'Written' });
			await editBrief(false);
			expect(textarea().value).toBe('Written');
			expect(select()).toBeNull();
			expect(net.templateLevels).toEqual([]);
		});

		it('after a conflict keeps the draft, as every editor does, then saves on the new version', async () => {
			await editBrief();
			choose('2');
			setItem({ brief: 'Theirs', version: 4 });
			net.patchAnswer = { status: 409, body: { outcome: 'error', code: 'conflict', message: 'x', current: 4 } };
			save();
			await vi.waitFor(() => {
				flushSync();
				expect(notice()).toContain('Someone else changed');
			});
			expect(textarea().value).toBe(DEBT);
			net.patchAnswer = null;
			save();
			await vi.waitFor(() => expect(net.patches).toHaveLength(2));
			expect(net.patches[1]).toMatchObject({ version: 4, brief: DEBT });
		});
	});
}
