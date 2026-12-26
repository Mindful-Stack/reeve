// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { renderMarkdown } from './markdown.ts';

function parse(md: string): HTMLElement {
	const el = document.createElement('div');
	el.innerHTML = renderMarkdown(md);
	return el;
}

describe('renderMarkdown', () => {
	it('renders plain Markdown', () => {
		expect(parse('**bold**').querySelector('strong')?.textContent).toBe('bold');
	});

	it('keeps escaped entity text literal, as the Jira import writes it', () => {
		expect(parse('a &amp;lt;b&amp;gt; &amp; c').textContent?.trim()).toBe('a &lt;b&gt; & c');
	});

	// The destinations below are what the Jira import writes for hostile hrefs (crates/reeve/src/jira/adf.rs,
	// `link_destination`): each must parse as one link whose href is the whole escaped URL, with nothing after it.
	it('keeps an escaped import link destination whole', () => {
		const one = (md: string) => {
			const el = parse(md);
			expect(el.querySelectorAll('a')).toHaveLength(1);
			expect(el.querySelector('img, b')).toBeNull();
			expect(el.textContent?.trim()).toBe('click');
			return el.querySelector('a')!;
		};
		expect(one('[click](https://a.example/x\\)%20%3Cimg%20src=x%20onerror=alert\\(1\\)%3E)').getAttribute('href')).toBe(
			'https://a.example/x)%20%3Cimg%20src=x%20onerror=alert(1)%3E'
		);
		const quoted = one('[click](https://a.example/%22onmouseover=%22alert\\(1\\))');
		expect(quoted.getAttribute('href')).toBe('https://a.example/%22onmouseover=%22alert(1)');
		expect(quoted.hasAttribute('onmouseover')).toBe(false);
		expect(one('[click](https://a.example/a%0A%0A%3Cb%3Ex%3C/b%3E\\\\)').getAttribute('href')).toBe(
			'https://a.example/a%0A%0A%3Cb%3Ex%3C/b%3E%5C'
		);
		expect(one('[click](https://a.example/?a=1&amp;amp;b=2)').getAttribute('href')).toBe('https://a.example/?a=1&amp;b=2');
	});

	it('removes script elements', () => {
		const el = parse('hi <script>alert(1)</script>');
		expect(el.querySelector('script')).toBeNull();
		expect(el.innerHTML).not.toContain('alert');
	});

	it('removes inline event handlers', () => {
		const el = parse('<img src="/x.png" onerror="alert(1)"><p onclick="alert(1)">x</p>');
		expect(el.querySelector('[onerror]')).toBeNull();
		expect(el.querySelector('[onclick]')).toBeNull();
	});

	it('removes style attributes', () => {
		const el = parse('<div style="position:fixed;inset:0">overlay</div>');
		expect(el.querySelector('[style]')).toBeNull();
		expect(el.textContent).toContain('overlay');
	});

	it('removes style elements', () => {
		const el = parse('<style>body *{visibility:hidden}</style>text');
		expect(el.querySelector('style')).toBeNull();
		expect(el.innerHTML).not.toContain('visibility');
	});

	it('removes forms and their controls', () => {
		const el = parse('<form action="/api/v1/x" method="post"><input name="a"><button>go</button></form>');
		expect(el.querySelector('form, input, button')).toBeNull();
	});

	it('removes javascript: and data: hrefs', () => {
		const el = parse('[a](javascript:alert(1)) <a href="data:text/html,x">b</a> <a href=" JaVa\nscript:alert(1)">c</a>');
		for (const a of el.querySelectorAll('a')) expect(a.hasAttribute('href')).toBe(false);
	});

	it('opens https links in a new tab without opener', () => {
		const a = parse('[x](https://example.com/p)').querySelector('a');
		expect(a?.getAttribute('href')).toBe('https://example.com/p');
		expect(a?.getAttribute('target')).toBe('_blank');
		expect(a?.getAttribute('rel')).toBe('noopener noreferrer');
	});

	it('keeps relative and mailto links', () => {
		const el = parse('[a](/epics/E-1) [b](mailto:a@x.se)');
		expect([...el.querySelectorAll('a')].map((a) => a.getAttribute('href'))).toEqual(['/epics/E-1', 'mailto:a@x.se']);
	});
});

describe('tables', () => {
	const table = '| # | What | Priority |\n|---|:---|:---:|\n| 1 | See each other | High |\n| 2 | Regroup | |';

	it('renders a pipe table with its header, rows and column alignment', () => {
		const el = parse(table);
		expect([...el.querySelectorAll('thead th')].map((th) => th.textContent)).toEqual(['#', 'What', 'Priority']);
		expect(el.querySelectorAll('tbody tr')).toHaveLength(2);
		expect([...el.querySelectorAll('thead th')].map((th) => th.getAttribute('align'))).toEqual([null, 'left', 'center']);
	});

	it('puts each table in a wrapper that scrolls, so a wide table never widens the page', () => {
		const el = parse(`before\n\n${table}\n\nafter`);
		const wrap = el.querySelector('div[data-table-scroll]');
		expect(wrap?.children).toHaveLength(1);
		expect(wrap?.firstElementChild?.tagName).toBe('TABLE');
		// Not a tab stop by itself: `rendered` (#lib/rendered.ts) makes it one only while it really scrolls.
		expect(wrap?.hasAttribute('tabindex')).toBe(false);
	});

	it('marks the wrapper it made with an attribute no author can write', () => {
		const el = parse(`<div data-table-scroll class="table-scroll">mine</div>\n\n<table class="table-scroll" data-table-scroll><tr><td>1</td></tr></table>`);
		const marked = el.querySelectorAll('[data-table-scroll]');
		expect(marked).toHaveLength(1);
		expect(marked[0].tagName).toBe('DIV');
		expect(marked[0].firstElementChild?.tagName).toBe('TABLE');
	});

	it('marks a header cell that holds a word too long to keep whole on paper, and no other cell', () => {
		const twenty = 'x'.repeat(20);
		const el = parse(
			`| Step | Acceptance criteria | ${twenty} | see ${twenty}y here | ${'x'.repeat(19)} |\n|---|---|---|---|---|\n| ${twenty} | 2 | 3 | 4 | 5 |\n\n<table><tr><th data-long-word>Mine</th></tr></table>`
		);
		expect([...el.querySelectorAll('th')].map((th) => th.hasAttribute('data-long-word'))).toEqual([false, false, true, true, false, false]);
		expect(el.querySelectorAll('td[data-long-word]')).toHaveLength(0);
	});
});

describe('merged cells', () => {
	// A first cell in the markup is not always in the first column once a cell spans rows; the sticky column is then off.
	it('marks the wrapper of a table with a rowspan or colspan, and no other', () => {
		const merged = (md: string) => parse(md).querySelector('[data-table-scroll]')!.hasAttribute('data-table-merged');
		expect(merged('<table><tr><td rowspan="2">a</td><td>b</td></tr><tr><td>c</td></tr></table>')).toBe(true);
		expect(merged('<table><tr><td colspan="2">a</td></tr><tr><td>b</td><td>c</td></tr></table>')).toBe(true);
		expect(merged('<table><tr><td rowspan="0">a</td><td>b</td></tr><tr><td>c</td></tr></table>')).toBe(true);
		expect(merged('<table><tr><td rowspan="1" colspan="1">a</td></tr></table>')).toBe(false);
		expect(merged('| a | b |\n|---|---|\n| 1 | 2 |')).toBe(false);
	});

	it('does not let an author mark a plain table as merged', () => {
		expect(parse('<table data-table-merged><tr><td>1</td></tr></table>').querySelector('[data-table-scroll]')!.hasAttribute('data-table-merged')).toBe(false);
		expect(parse('<div data-table-merged>x</div>\n\n| a |\n|---|\n| 1 |').querySelectorAll('[data-table-merged]')).toHaveLength(0);
	});
});

describe('images', () => {
	const id = '0f8b2c3e-1a2b-4c3d-8e9f-0a1b2c3d4e5f';
	it('loads lazily and links an attachment image to its full size', () => {
		const html = renderMarkdown(`![shot](/api/v1/attachments/${id})`);
		const box = document.createElement('div');
		box.innerHTML = html;
		const img = box.querySelector('img')!;
		expect(img.getAttribute('loading')).toBe('lazy');
		expect(img.getAttribute('decoding')).toBe('async');
		const a = img.closest('a')!;
		expect(a.getAttribute('href')).toBe(`/api/v1/attachments/${id}`);
		expect(a.getAttribute('target')).toBe('_blank');
	});

	it('leaves an image already inside a link alone, and does not wrap an external one', () => {
		const box = document.createElement('div');
		box.innerHTML = renderMarkdown(`[![shot](/api/v1/attachments/${id})](https://example.com)`);
		expect(box.querySelectorAll('a')).toHaveLength(1);
		expect(box.querySelector('a')!.getAttribute('href')).toBe('https://example.com');
		box.innerHTML = renderMarkdown('![x](https://example.com/x.png)');
		expect(box.querySelector('a')).toBeNull();
		expect(box.querySelector('img')!.getAttribute('loading')).toBe('lazy');
	});
});

describe('line breaks', () => {
	// GRA-925: a line break typed in a description, brief or comment is a line break on screen (marked `breaks`).
	it('shows a single typed line break as a <br>, and still splits paragraphs on a blank line', () => {
		const el = parse('first\nsecond\n\nthird');
		expect(el.querySelectorAll('p')).toHaveLength(2);
		expect(el.querySelector('p')?.innerHTML).toBe('first<br>second');
	});

	it('adds no line break to table rows or headings, keeps the break inside a list item, and still sanitises hostile HTML', () => {
		const t = parse('| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |');
		expect(t.querySelectorAll('br')).toHaveLength(0);
		expect(t.querySelectorAll('tbody tr')).toHaveLength(2);
		const l = parse('- one\n- two\n  more\n\n# Head');
		expect(l.querySelectorAll('li')).toHaveLength(2);
		expect(l.querySelectorAll('li')[1].querySelectorAll('br')).toHaveLength(1);
		expect(l.querySelector('h1')?.textContent).toBe('Head');
		const h = parse('a\n<img src=x onerror=alert(1)>\n<style>x{}</style>b');
		expect(h.querySelector('[onerror]')).toBeNull();
		expect(h.querySelector('style')).toBeNull();
	});
});
