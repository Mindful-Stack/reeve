<!-- The war room strip: every urgent mark on one line each, fresh, then stale, then done stories'; a stale row asks to be
     renewed, cleared or turned into a promise (kb/ADR-0024 R4). Loads its own data, so the planning page's "Mine" filter
     does not hide it. Clearing and renewing in bulk ask inline, never through a browser dialog. `filter`, `heading` and
     `label` let Home show the viewer's own stale marks with the same rows; every focus move stays inside this section. -->
<script lang="ts">
	import { tick } from 'svelte';
	import { page } from '$app/state';
	import { api, ApiError, Refused, unwrap } from '#lib/api/client.ts';
	import type { ItemRef, PromiseFact, SetPromise, Sprints, WarRoomEntry } from '#lib/api/types.ts';
	import { onLive } from '#lib/events.svelte.ts';
	import { errorMessage } from '#lib/format.ts';
	import { inheritedEpic } from '#lib/promise.ts';
	import { itemRoute, ownMarkText } from '#lib/urgency.ts';
	import Notice from '#lib/ui/Notice.svelte';
	import PromiseDialog from './PromiseDialog.svelte';

	let {
		filter = () => true,
		heading = 'War room',
		label = 'War room',
		bulk: offerBulk = true,
		sprints: hostSprints = null,
		keepOnFailure = true,
		onchange,
		onempty
	}: {
		/** Which rows this strip shows (Home shows the viewer's own stale marks). */
		filter?: (e: WarRoomEntry) => boolean;
		/** The section's heading and its accessible name. */
		heading?: string;
		label?: string;
		/** Offer "Renew all stale" and "End war room". */
		bulk?: boolean;
		/** The host's sprints, when it has them; without them the promise dialog reads `GET /sprints` (spec §7). */
		sprints?: Sprints | null;
		/** A failed read keeps the rows on screen (the planning page); false empties the strip, so it hides (Home, spec §7). */
		keepOnFailure?: boolean;
		/** Called after a write of the strip's own landed, so the page can refresh its cards. */
		onchange?: () => void;
		/** Called when a write of the strip's own emptied it, so the page can move focus out of the vanished strip. */
		onempty?: () => void;
	} = $props();

	let entries = $state<WarRoomEntry[]>([]);
	/** The bulk action being confirmed with the refs captured when it opened: what is confirmed is what is sent. */
	let confirm = $state<{ kind: 'clear' | 'renew'; items: ItemRef[] } | null>(null);
	let dialogError = $state<string | null>(null);
	let writeError = $state<string | null>(null);
	/** The read that settles a write failed: the rows may be the ones the write replaced, so none is shown, only this
	 *  error and its Retry, until a read succeeds. Home (`keepOnFailure` false) hides instead. */
	let readError = $state<string | null>(null);
	let busy = $state(false);
	let latest = 0;
	/** A write of the strip's own was reloaded and no read has succeeded since: any read that fails meanwhile, even a
	 *  live one that superseded the write's own, shows the read error. Cleared where a read is applied. */
	let settling = false;
	/** War room reads sent and not yet answered. */
	let reading = 0;
	let section: HTMLElement | undefined = $state();
	let headingEl: HTMLElement | undefined = $state();

	/** The server's cap on one bulk write. */
	const MAX_BULK = 100;
	const shown = $derived(entries.filter(filter));
	/** A stale mark that can be renewed: never a done story's (the drawer offers no mark on a done story either). */
	const renewable = (e: WarRoomEntry) => e.mark.stale && !e.mark.done;
	const renewables = $derived(shown.filter(renewable));
	/** A stale row that can be turned into a promise: a story or an epic (kb/ADR-0025 R1: initiatives are never promised). */
	const promisable = (e: WarRoomEntry) => renewable(e) && e.item.item !== 'initiative';
	const word = (n: number) => `${n} ${n === 1 ? 'mark' : 'marks'}`;
	const same = (a: ItemRef, b: ItemRef) => a.item === b.item && a.key === b.key;

	function show(e: unknown): string {
		if (e instanceof Refused) return `Refused: ${e.reasons.map((r) => r.reason.replaceAll('_', ' ')).join(', ')}`;
		if (e instanceof ApiError) return e.message;
		return errorMessage(e);
	}

	function apply(list: WarRoomEntry[]) {
		entries = list;
		if (confirm) {
			// Every confirmed ref must still be shown, and for a renewal still be renewable (renewed elsewhere otherwise).
			const pool = confirm.kind === 'renew' ? renewables : shown;
			if (!confirm.items.every((r) => pool.some((e) => same(e.item, r)))) confirm = null;
		}
	}

	/** Refetches the list. A failed load keeps what is shown on the planning page, whose own notice reports load
	 *  failures; with `keepOnFailure` false (Home) it empties the strip, so the section hides. A failed read that was to
	 *  settle a write of the strip's own (`afterWrite`) shows the read error with Retry in place of the rows instead,
	 *  since those rows may be what the write replaced. A successful read clears that error. */
	export async function reload(afterWrite = false) {
		const seq = ++latest;
		if (afterWrite) settling = true;
		reading++;
		try {
			const list = await unwrap(api.GET('/api/v1/war-room'));
			if (seq === latest) {
				readError = null;
				settling = false;
				apply(list);
			}
		} catch (e) {
			if (seq !== latest) return;
			if (!keepOnFailure) apply([]);
			else if (settling) {
				readError = show(e);
				confirm = null;
			}
		} finally {
			reading--;
		}
	}
	void reload();
	onLive(() => {
		// An open conversion without the host's sprints rereads its own: a sprint's end may have moved.
		if (promising && !hostSprints) readSprints(promiseSeq);
		return reload();
	});

	/** A write that answers with the refreshed list (or nothing). Returns the failure text, or null on success. A failed
	 *  write reloads too, since the list may have changed under it. `ran` is false when another write is in flight. */
	async function run(write: () => Promise<WarRoomEntry[] | unknown>): Promise<{ ran: boolean; error: string | null }> {
		if (busy) return { ran: false, error: null };
		busy = true;
		writeError = null;
		// A read out while the write was, whether sent before it or during it, may have answered with a snapshot taken
		// after the server took the write's answer, so the answer is applied only when no read was out at the start and
		// none started meanwhile; otherwise a fresh read settles it.
		const before = latest;
		const quiet = reading === 0;
		try {
			const answer = await write();
			if (Array.isArray(answer) && quiet && latest === before) {
				latest++;
				readError = null;
				settling = false;
				apply(answer as WarRoomEntry[]);
			} else await reload(true);
			onchange?.();
			return { ran: true, error: null };
		} catch (e) {
			await reload(true);
			return { ran: true, error: show(e) };
		} finally {
			busy = false;
		}
	}

	/** Moves focus after a row write: the same position's row, else the heading, else out of the vanished strip. */
	async function refocusRow(index: number) {
		await tick();
		const rows = [...(section?.querySelectorAll<HTMLElement>('li') ?? [])];
		const row = rows[Math.min(index, rows.length - 1)];
		if (row) row.querySelector<HTMLElement>('button')?.focus();
		else if (headingEl) headingEl.focus();
		else onempty?.();
	}

	function del(ref: ItemRef) {
		const params = { path: { key: ref.key } };
		if (ref.item === 'initiative') return unwrap(api.DELETE('/api/v1/initiatives/{key}/urgent', { params }));
		if (ref.item === 'epic') return unwrap(api.DELETE('/api/v1/epics/{key}/urgent', { params }));
		return unwrap(api.DELETE('/api/v1/stories/{key}/urgent', { params }));
	}

	async function ask(kind: 'clear' | 'renew') {
		confirm = { kind, items: (kind === 'clear' ? shown : renewables).map((e) => e.item) };
		await tick();
		section?.querySelector<HTMLElement>('[data-confirm]')?.focus();
	}

	async function cancel() {
		const kind = confirm?.kind;
		confirm = null;
		await tick();
		section?.querySelector<HTMLElement>(`[data-bulk="${kind}"]`)?.focus();
	}

	async function bulk() {
		const c = confirm;
		confirm = null;
		if (!c) return;
		const { ran, error } = await run(() =>
			unwrap(api.POST(c.kind === 'clear' ? '/api/v1/war-room/clear' : '/api/v1/war-room/renew', { body: { items: c.items } }))
		);
		if (!ran) return;
		if (error) writeError = error;
		await refocusRow(0);
	}

	async function clearRow(e: WarRoomEntry, index: number) {
		const { ran, error } = await run(() => del(e.item));
		if (!ran) return;
		if (error) writeError = error;
		await refocusRow(index);
	}

	/** Renews one stale row through the war room, which logs it as a renewal and keeps its reason. */
	async function renewRow(e: WarRoomEntry, index: number) {
		const { ran, error } = await run(() => unwrap(api.POST('/api/v1/war-room/renew', { body: { items: [e.item] } })));
		if (!ran) return;
		if (error) writeError = error;
		await refocusRow(index);
	}

	/** The open conversion: the row, the item's current promise and inherited epic promise (read when it opened), and
	 *  the sprints for the shortcuts when the host has none (reread on every live change while it is open). */
	let promising = $state<{
		entry: WarRoomEntry;
		index: number;
		current: PromiseFact | null;
		epic: { key: string; on: string } | null;
		sprints: Sprints | null;
		sprintsFailed: boolean;
	} | null>(null);
	/** The generation of the latest Promise… click: an item or sprints read answering for an older click is dropped. */
	let promiseSeq = 0;
	/** The generation of the latest sprints read: one click's dialog rereads them on every live change, and an older
	 *  read answering after a newer one must not bring back an older sprint end. */
	let sprintsSeq = 0;

	/** The shown row for `item` when it is still one the strip offers Promise… on (stale, not done, not an initiative);
	 *  null once a refresh made it fresh, done or absent. */
	const stillPromisable = (item: ItemRef) => {
		const r = shown.find((x) => same(x.item, item));
		return r && promisable(r) ? r : null;
	};

	/** Reads the item (its current promise and, for a story, the epic's), then opens the conversion dialog. */
	async function startPromise(e: WarRoomEntry, index: number) {
		if (busy || promising) return; // the dialog is modal; a second open waits for it to close
		const seq = ++promiseSeq; // taken before the item read, so a slower earlier read cannot open over a later click
		writeError = null;
		dialogError = null;
		const params = { path: { key: e.item.key } };
		let current: PromiseFact | null = null;
		let epic: { key: string; on: string } | null = null;
		try {
			if (e.item.item === 'story') {
				const s = await unwrap(api.GET('/api/v1/stories/{key}', { params }));
				current = s.promise?.own ?? null;
				epic = inheritedEpic(s.promise);
			} else {
				current = (await unwrap(api.GET('/api/v1/epics/{key}', { params }))).promise?.fact ?? null;
			}
		} catch (err) {
			if (seq === promiseSeq) writeError = show(err);
			return;
		}
		if (seq !== promiseSeq) return; // a later click superseded this one
		// A live refresh may have answered while the read was out: open only for a row still shown and still stale.
		if (!stillPromisable(e.item)) return;
		promising = { entry: e, index, current, epic, sprints: null, sprintsFailed: false };
		if (!hostSprints) readSprints(seq);
	}

	/** Reads the sprints for the open dialog of Promise… click `seq`; an answer for an older click, or older than the
	 *  latest sprints read, is dropped. */
	function readSprints(seq: number) {
		const read = ++sprintsSeq;
		const current = () => seq === promiseSeq && read === sprintsSeq && promising;
		unwrap(api.GET('/api/v1/sprints')).then(
			(sp) => {
				if (current() && promising) {
					promising.sprints = sp;
					promising.sprintsFailed = false;
				}
			},
			() => {
				if (current() && promising && !promising.sprints) promising.sprintsFailed = true;
			}
		);
	}

	async function savePromise(body: SetPromise) {
		const p = promising;
		if (!p) return;
		if (!stillPromisable(p.entry.item)) {
			// Renewed, done or cleared since the dialog opened, as a refresh showed: say so without a request.
			promising = null;
			promiseSeq++;
			writeError = `The urgent mark on ${p.entry.item.key} is no longer stale; nothing was saved.`;
			await refocusRow(p.index);
			return;
		}
		dialogError = null;
		// The mark the row showed when the dialog opened: one renewed elsewhere meanwhile is refused, not converted.
		const { ran, error } = await run(() =>
			unwrap(api.POST('/api/v1/war-room/promise', { body: { item: p.entry.item, ...body, mark_at: p.entry.mark.at } }))
		);
		if (!ran) return;
		if (error) dialogError = error;
		else {
			promising = null;
			promiseSeq++;
			await refocusRow(p.index);
		}
	}

	/** Cancel: the dialog returns the focus to the Promise… button that opened it. */
	function closePromise() {
		if (busy) return;
		promising = null;
		promiseSeq++;
	}

	/** "marked by dana, 2 d ago · 'reason' · stale · done: makes nothing urgent": the item pages' own-mark line. */
	const whyLine = (e: WarRoomEntry) => [ownMarkText(e.mark), ...(e.mark.done ? ['done: makes nothing urgent'] : [])].join(' · ');

	const route = (r: ItemRef) => itemRoute(r, page.url);
</script>

{#if shown.length || readError}
	<section aria-label={label} class="war-room" bind:this={section}>
		<div class="head">
			<h2 tabindex="-1" bind:this={headingEl}>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"
					><path d="M5 2h2v20H5zM8 3h12l-3 5 3 5H8z" /></svg
				>{heading}
			</h2>
			{#if offerBulk && !readError}
				{#if confirm}
					{@const n = confirm.items.length}
					<span class="ask">
						{confirm.kind === 'clear' ? `Clear ${word(n)}?` : `Renew ${n} stale ${n === 1 ? 'mark' : 'marks'}?`}
						<button
							type="button"
							class="primary"
							data-confirm
							aria-label={confirm.kind === 'clear' ? `Clear ${word(n)}` : `Renew ${word(n)}`}
							onclick={bulk}
							disabled={busy}>{confirm.kind === 'clear' ? 'Clear' : 'Renew'}</button
						>
						<button type="button" onclick={cancel}>Cancel</button>
					</span>
				{:else}
					<span class="bulk">
						{#if renewables.length}<button
								type="button"
								data-bulk="renew"
								onclick={() => ask('renew')}
								disabled={busy || renewables.length > MAX_BULK}>Renew all stale</button
							>{#if renewables.length > MAX_BULK}<span class="muted">More than 100 stale marks: renew them row by row</span>{/if}{/if}
						<button type="button" data-bulk="clear" onclick={() => ask('clear')} disabled={busy || shown.length > MAX_BULK}
							>End war room</button
						>{#if shown.length > MAX_BULK}<span class="muted">More than 100 marks: clear them row by row</span>{/if}
					</span>
				{/if}
			{/if}
		</div>
		{#if writeError}<p class="error" role="alert">{writeError}</p>{/if}
		{#if readError}
			<Notice tone="error" onretry={() => void reload(true)}>Could not refresh the war room: {readError}</Notice>
		{:else}
			<ul>
				{#each shown as e, i (e.item.item + e.item.key)}
					<li class:done={e.mark.done}>
						<span class="what">
							<a href={route(e.item)}>{e.title}</a>
							<span class="key">{e.item.item} {e.item.key}</span>
						</span>
						<span class="where">
							{#if e.initiative && e.item.item !== 'initiative'}in {e.initiative.title} · {e.initiative.horizon}
							{:else if e.initiative}{e.initiative.horizon}{/if}
						</span>
						<span class="why">{whyLine(e)}</span>
						<span class="row-actions">
							{#if renewable(e)}<button
									type="button"
									class="ghost"
									aria-label="Renew urgent mark on {e.item.key} {e.title}"
									onclick={() => renewRow(e, i)}
									disabled={busy}>Renew</button
								>{/if}
							<button
								type="button"
								class="ghost"
								aria-label="Clear urgent mark on {e.item.key} {e.title}"
								onclick={() => clearRow(e, i)}
								disabled={busy}>Clear</button
							>
							{#if promisable(e)}<button
									type="button"
									class="ghost"
									aria-label="Promise {e.item.key} {e.title}…"
									onclick={() => startPromise(e, i)}
									disabled={busy}>Promise…</button
								>{/if}
						</span>
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/if}

{#if promising}
	<!-- The dialog captures its starting date and recipient once, at mount: the key remounts it if the item ever changes
	     under it, so what it shows and sends always belong to the item `savePromise` posts. -->
	{#key promising.entry.item.key}
		<PromiseDialog
			key={promising.entry.item.key}
			convert
			sprints={hostSprints ?? promising.sprints}
			sprintsFailed={promising.sprintsFailed}
			current={promising.current}
			epic={promising.epic}
			{busy}
			error={dialogError}
			onsave={(b) => void savePromise(b)}
			onclose={closePromise}
		/>
	{/key}
{/if}

<style>
	.war-room {
		margin-bottom: 16px;
		padding: 8px 12px;
		border-left: 3px solid var(--danger);
		background: var(--danger-soft);
		border-radius: 4px;
	}
	.head {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 16px;
	}
	h2 {
		display: flex;
		align-items: center;
		gap: 6px;
		margin: 0;
		font-size: 15px;
		color: var(--danger);
	}
	.bulk,
	.ask {
		margin-left: auto;
		display: inline-flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	ul {
		display: grid;
		gap: 4px;
		margin: 8px 0 0;
		padding: 0;
		list-style: none;
	}
	li {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 2px 12px;
		font-size: 14px;
	}
	li.done {
		color: var(--muted);
	}
	li.done a {
		color: var(--muted);
	}
	.what a {
		font-weight: 600;
	}
	.key,
	.where,
	.why {
		color: var(--muted);
		font-size: 13px;
	}
	.row-actions {
		margin-left: auto;
		display: inline-flex;
		gap: 4px;
	}
	.muted {
		color: var(--muted);
		font-size: 13px;
	}
	.error {
		margin: 4px 0 0;
		color: var(--danger);
	}
</style>
