// web/src/lib/promiseControl.svelte.ts: the promise items of an item's actions menu and the state behind them (the
// dialog, the clear confirmation of a done story or an epic, the sprints the epic page fetches for the shortcuts),
// shared by the story drawer and the epic page (kb/ADR-0025). The same dialog turns a stale urgent mark into a promise
// (`startConvert`, `POST /war-room/promise`, kb/ADR-0024 R4). The host owns the write (its busy flag, notice and
// reload); this only says what is written where.
import { api, unwrap } from '#lib/api/client.ts';
import type { SetPromise, Sprints } from '#lib/api/types.ts';
import { promiseActions } from '#lib/promise.ts';
import type { MenuItem } from '#lib/ui/ActionsMenu.svelte';

export type PromiseHost = {
	/** Where the item's promise lives: `/api/v1/{path}/{key}/promise`. */
	path: 'stories' | 'epics';
	/** The item's key, once loaded. */
	key: () => string | undefined;
	/** The host's write: runs the action, reloads on success, leaves a failure's reason in the host's notice; true on
	 *  success. */
	write: (action: () => Promise<unknown>) => Promise<boolean>;
	/** The reason the last failed write left in the host's notice, taken out of it (the dialog shows it instead). */
	takeNotice: () => string | null;
	/** Focus back to the actions menu: the control that opened the write is gone. */
	refocus: () => Promise<void>;
	/** Whether the item's own urgent mark is still stale and not a done story's: a conversion is posted only then. A
	 *  mark renewed elsewhere before the live reload lands is refused by the server (`mark_at`). */
	convertible: () => boolean;
	/** Shows `text` in the host's notice. */
	notify: (text: string) => void;
	/** Fetch `GET /sprints` each time the dialog opens (the epic page); a host that holds the sprints already leaves it
	 *  off and passes its own to the dialog. */
	fetchSprints?: boolean;
};

export class PromiseControl {
	/** Whether the promise dialog is open, and the reason a failed save left in it. */
	open = $state(false);
	error = $state<string | null>(null);
	/** Whether a done story's or an epic's clear is awaiting its confirmation, and the reason a failed clear left in it. */
	confirming = $state(false);
	confirmError = $state<string | null>(null);
	/** With `fetchSprints`: the sprints read when the dialog opened, null until they answer; `sprintsFailed` once the read
	 *  failed (the dialog then says shortcuts are unavailable instead of waiting). */
	sprints = $state<Sprints | null>(null);
	sprintsFailed = $state(false);
	/** The open dialog turns the item's urgent mark into a promise (`startConvert`) instead of setting one. */
	converting = $state(false);
	/** The `at` of the mark the conversion was opened on, sent as `mark_at`: the server refuses, and saves nothing, when
	 *  the item's mark is no longer that one (renewed in another tab before this page's live reload landed). */
	#markAt: string | null = null;

	#host: PromiseHost;
	/** Bumped whenever a sprints read in flight goes stale (closed, saved, another item). */
	#sprintsSeq = 0;

	constructor(host: PromiseHost) {
		this.#host = host;
	}

	/** The menu items for an item with (`hasOwn`) or without its own promise; a done story offers only Clear. A done
	 *  story's clear and every epic's clear ask first: neither can be put back as it was. An epic passes `done = false`. */
	items(hasOwn: boolean, done: boolean, busy: boolean): MenuItem[] {
		const ask = done || this.#host.path === 'epics';
		return promiseActions(hasOwn, done).map((a) => ({
			label: a.label,
			disabled: busy,
			onselect:
				a.kind === 'set'
					? () => {
							this.converting = false;
							this.start();
						}
					: ask ? () => this.askClear() : () => void this.clear()
		}));
	}

	/** Opens the dialog to turn the item's urgent mark, the one with `markAt` as shown, into a promise
	 *  (`POST /war-room/promise`). */
	startConvert(markAt: string) {
		this.#markAt = markAt;
		this.converting = true;
		this.start();
	}

	start() {
		this.error = null;
		this.open = true;
		if (!this.#host.fetchSprints) return;
		this.sprints = null;
		this.sprintsFailed = false;
		const seq = ++this.#sprintsSeq;
		unwrap(api.GET('/api/v1/sprints')).then(
			(sp) => {
				if (seq === this.#sprintsSeq && this.open) this.sprints = sp;
			},
			() => {
				if (seq === this.#sprintsSeq && this.open) this.sprintsFailed = true;
			}
		);
	}

	/** Closes the dialog, unless a save is in flight. */
	close(busy: boolean) {
		if (busy) return;
		this.open = false;
		this.converting = false;
		this.#sprintsSeq++;
	}

	/** Everything closed, as when the host shows another item. */
	reset() {
		this.open = false;
		this.converting = false;
		this.confirming = false;
		this.#sprintsSeq++;
	}

	async save(body: SetPromise) {
		const key = this.#host.key();
		if (!key) return;
		const params = { path: { key } };
		const item = this.#host.path === 'stories' ? 'story' : 'epic';
		if (this.converting && !this.#host.convertible()) {
			// Renewed, cleared or finished since the dialog opened: the war room's rule (`stillPromisable`).
			this.open = false;
			this.converting = false;
			this.#sprintsSeq++;
			this.#host.notify(`The urgent mark on ${key} is no longer stale; nothing was saved.`);
			await this.#host.refocus();
			return;
		}
		const ok = await this.#host.write(() =>
			this.converting
				? unwrap(api.POST('/api/v1/war-room/promise', { body: { item: { key, item }, ...body, mark_at: this.#markAt } }))
				: this.#host.path === 'stories'
					? unwrap(api.POST('/api/v1/stories/{key}/promise', { params, body }))
					: unwrap(api.POST('/api/v1/epics/{key}/promise', { params, body }))
		);
		if (ok) {
			this.open = false;
			this.converting = false;
			this.#sprintsSeq++;
			await this.#host.refocus();
		} else this.error = this.#host.takeNotice();
	}

	askClear() {
		this.confirmError = null;
		this.confirming = true;
	}

	cancelClear(busy: boolean) {
		if (!busy) this.confirming = false;
	}

	/** Clears the item's own promise; from the confirmation, a failure stays in it. */
	async clear() {
		const key = this.#host.key();
		if (!key) return;
		const params = { path: { key } };
		const ok = await this.#host.write(() =>
			this.#host.path === 'stories'
				? unwrap(api.DELETE('/api/v1/stories/{key}/promise', { params }))
				: unwrap(api.DELETE('/api/v1/epics/{key}/promise', { params }))
		);
		if (ok) {
			this.confirming = false;
			await this.#host.refocus();
		} else if (this.confirming) this.confirmError = this.#host.takeNotice();
	}
}
