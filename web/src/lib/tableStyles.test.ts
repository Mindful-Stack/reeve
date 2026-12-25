// GRA-906: the first column of a table that scrolls sideways stays in view, on an opaque surface that follows the theme.
// The cascade is not computed by jsdom, so this reads the rule out of app.css (as tokens.contrast.test.ts reads tokens).
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync(new URL('../app.css', import.meta.url), 'utf8');

/** The declarations of the first rule whose selector list contains `selector`, outside any @media block. */
function rule(selector: string): string {
	const stripped = css.replace(/\/\*[\s\S]*?\*\//g, '').replace(/@media[^{]*\{(?:[^{}]*\{[^{}]*\})*[^{}]*\}/g, '');
	for (const m of stripped.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
		if (m[1].split(/,(?![^(]*\))/).some((sel) => sel.replace(/\s+/g, ' ').trim() === selector)) return m[2];
	}
	return '';
}

describe('wide tables keep their first column in view', () => {
	it('sticks the first cell of every row to the left edge of the scrolling wrapper', () => {
		const body = rule('[data-table-scroll] :is(th, td):first-child');
		expect(body).toMatch(/position:\s*sticky/);
		expect(body).toMatch(/left:\s*0/);
	});

	it('paints it with the surface variable (so light, dark and a raised container each get their own colour), never transparent', () => {
		const body = rule('[data-table-scroll] :is(th, td):first-child');
		expect(body).toMatch(/background-color:\s*var\(--table-surface,\s*var\(--background\)\)/);
		// The header's wash lies on top of the surface, not instead of it.
		expect(rule('[data-table-scroll] th:first-child')).toMatch(/background-image:/);
	});

	it('is switched off on paper, where nothing scrolls', () => {
		expect(css).toMatch(/@media print\s*\{[\s\S]*:first-child\s*\{[^}]*position:\s*static/);
	});
});
