import { describe, expect, it } from 'vitest';
import type { ItemRef, UrgentMark } from '#lib/api/types.ts';
import { age, itemRoute, markedText, ownMarkText, urgentLine, via } from './urgency.ts';

// The age and staleness are the server's (`age_days`, `stale`): no test here passes a clock.
const mark = (over: Partial<UrgentMark> = {}): UrgentMark => ({
	at: '2026-11-08T12:00:00Z',
	by: 'dana@example.com',
	reason: null,
	stale_since: '2026-11-22T12:00:00Z',
	stale: false,
	age_days: 2,
	done: false,
	...over
});
const ref = (key: string, item: ItemRef['item'] = 'initiative'): ItemRef => ({ key, item });

describe('age', () => {
	it('says today or whole days, from the server', () => {
		expect([age(0), age(1), age(16)]).toEqual(['today', '1 d ago', '16 d ago']);
	});
});

describe('ownMarkText', () => {
	it('says who, how long ago and why, then stale', () => {
		expect(ownMarkText(mark({ reason: 'Customer X' }))).toBe("marked by dana, 2 d ago · 'Customer X'");
		expect(ownMarkText(mark({ stale: true, age_days: 16 }))).toBe('marked by dana, 16 d ago · stale');
		expect(ownMarkText(mark({ stale: true, done: true }))).not.toContain('stale');
	});
});

describe('markedText', () => {
	it('who, how long ago and why, never stale', () => {
		expect(markedText(mark({ stale: true, age_days: 16, reason: 'X' }))).toBe("marked by dana, 16 d ago · 'X'");
	});
});

describe('urgentLine', () => {
	const titles = (r: ItemRef) => (r.key === 'ABC-311' ? 'Payments outage' : undefined);
	it('describes an own mark', () => {
		expect(urgentLine(mark(), [ref('ABC-1')], 'ABC-1', titles)).toBe('Urgent · marked by dana, 2 d ago');
		expect(urgentLine(mark({ reason: 'Customer escalation' }), [ref('ABC-1')], 'ABC-1', titles)).toBe(
			"Urgent · marked by dana, 2 d ago · 'Customer escalation'"
		);
	});
	it('describes a derived urgency by its source', () => {
		expect(urgentLine(null, [ref('ABC-311', 'story')], 'ABC-1', titles)).toBe('Urgent · via story ABC-311 Payments outage');
	});
	it('describes own plus others', () => {
		expect(urgentLine(mark(), [ref('ABC-1'), ref('ABC-311', 'story'), ref('ABC-9', 'epic')], 'ABC-1', titles)).toBe(
			'Urgent · marked by dana, 2 d ago · via story ABC-311 Payments outage and 1 more'
		);
	});
	it("keeps a stale own mark's staleness out of the chip line", () => {
		const line = urgentLine(mark({ stale: true, age_days: 16 }), [ref('ABC-1')], 'ABC-1', titles);
		expect(line).toBe('Urgent · marked by dana, 16 d ago');
		expect(line).not.toContain('stale');
	});
	it('ignores an own mark that is not among the sources', () => {
		expect(urgentLine(mark({ done: true }), [ref('ABC-311', 'story')], 'ABC-1', titles)).toBe('Urgent · via story ABC-311 Payments outage');
	});
});

describe('via, itemRoute', () => {
	it('finds the first other source and counts the rest', () => {
		const t = (r: ItemRef) => (r.key === 'ABC-9' ? 'Nine' : undefined);
		expect(via([ref('ABC-1'), ref('ABC-9', 'story'), ref('ABC-2', 'epic')], 'ABC-1', t)).toEqual({ ref: ref('ABC-9', 'story'), title: 'Nine', more: 1 });
		expect(via([ref('ABC-1')], 'ABC-1', t)).toBeNull();
	});
	it('routes a story to its drawer and the others to their pages', () => {
		const url = { href: 'http://x/epics/ABC-5' };
		expect(itemRoute(ref('ABC-9', 'story'), url)).toBe('/epics/ABC-5?story=ABC-9');
		expect(itemRoute(ref('ABC-5', 'epic'), url)).toBe('/epics/ABC-5');
		expect(itemRoute(ref('ABC-1'), url)).toBe('/initiatives/ABC-1');
	});
	it('finds the own mark anywhere among the sources', () => {
		expect(urgentLine(mark(), [ref('ABC-9', 'story'), ref('ABC-1')], 'ABC-1', () => undefined)).toContain('marked by dana');
	});
});
