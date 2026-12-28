import { describe, expect, it } from 'vitest';
import type { ActivityEntry } from '#lib/api/types.ts';
import { freshNote, RECENT_MS, type Arrival } from './events.svelte.ts';

const entry = (key: string, actor: string, text = 'moved to in review') =>
	({ id: 1, at: '2026-11-01T10:00:00Z', entity_key: key, entity_type: 'story', actor, action: 'moved', via: 'interactive', payload: {}, text }) satisfies ActivityEntry;

describe('freshNote', () => {
	const now = 1_000_000;
	const recent: Arrival[] = [{ entry: entry('ABC-1', 'erik@example.com'), arrived: now - 2_000 }];

	it("names another actor and the entry's words for a key changed in the window", () => {
		expect(freshNote(recent, 'ABC-1', 'anna@example.com', now)).toBe('erik moved to in review · just now');
	});
	it('says nothing for my own change, another key, or after the window', () => {
		expect(freshNote(recent, 'ABC-1', 'erik@example.com', now)).toBeNull();
		expect(freshNote(recent, 'ABC-2', 'anna@example.com', now)).toBeNull();
		expect(freshNote(recent, 'ABC-1', 'anna@example.com', now - 2_000 + RECENT_MS)).toBeNull();
	});
	it('uses the latest arrival for a key', () => {
		const two: Arrival[] = [...recent, { entry: entry('ABC-1', 'sara@example.com', 'cleared the promise via claude.ai'), arrived: now - 1_000 }];
		expect(freshNote(two, 'ABC-1', 'anna@example.com', now)).toBe('sara cleared the promise via claude.ai · just now');
	});
});
