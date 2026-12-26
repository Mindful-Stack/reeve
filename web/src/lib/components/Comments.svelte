<script lang="ts">
	import { api, ApiError, Conflict, Refused, unwrap } from '#lib/api/client.ts';
	import type { Comment } from '#lib/api/types.ts';
	import { fullLabel } from '#lib/board.ts';
	import { age, errorMessage, short } from '#lib/format.ts';
	import { draftKey, newDraftKey } from '#lib/idempotency.ts';
	import CommentBody from '#lib/components/CommentBody.svelte';
	import ImageUploadsRow from '#lib/components/ImageUploadsRow.svelte';
	import { ImageUploads, attachable } from '#lib/attach.svelte.ts';
	import { session } from '#lib/me.svelte.ts';

	// A story's comment thread, oldest first, and the form that adds to it. Posting replaces the thread with the one the
	// server returns, then tells the drawer (which reloads the activity).
	let {
		itemKey,
		comments,
		onposted
	}: {
		itemKey: string;
		comments: Comment[];
		/** Called with the thread the post returned. */
		onposted: (thread: Comment[]) => void;
	} = $props();

	let body = $state('');
	/** One idempotency key per comment being written; `draftKey` keeps it across retries of the same text only. */
	let draft = newDraftKey();
	let busy = $state(false);
	let error = $state<string | null>(null);
	let field = $state<HTMLTextAreaElement | null>(null);
	const uploads = new ImageUploads(
		() => body,
		(t) => (body = t)
	);

	/** GRA-1054: only a comment's author may edit or remove it (the server refuses anyone else, admins included), so
	 *  the controls show on the signed-in person's own comments only, and never on a removed one. An ask is never
	 *  edited (r124: an answer names the ask, not the words its person read): it can only be removed. */
	const mine = (c: Comment): boolean =>
		!c.removed_at && session.me != null && c.author.toLowerCase() === session.me.email.toLowerCase();
	const editable = (c: Comment): boolean => mine(c) && !c.ask;

	/** The comment being edited, and the revision the draft is saved over: the one it was opened at, or, after a
	 *  conflict, the newer one the person chose to overwrite by saving again. */
	let editing = $state<{ id: number; revision?: number } | null>(null);
	let editBody = $state('');
	let editError = $state<string | null>(null);
	/** After a conflict: the comment's current text, shown beside the draft. */
	let current = $state<string | null>(null);
	let changing = $state(false);

	// A live reload can remove the comment, make it no longer editable or take it away: the editor closes, so neither its
	// old text nor its Save outlives the comment it was for.
	$effect(() => {
		const e = editing;
		if (e && !comments.some((c) => c.id === e.id && editable(c))) editing = null;
	});

	function startEdit(c: Comment) {
		editing = { id: c.id, revision: c.revision };
		editBody = c.body;
		editError = null;
		current = null;
		error = null;
	}

	function saveEdit(e: SubmitEvent) {
		e.preventDefault();
		const text = editBody.trim();
		const at = editing;
		if (!text || changing || !at) return;
		changing = true;
		editError = null;
		unwrap(api.PATCH('/api/v1/comments/{id}', { params: { path: { id: at.id } }, body: { body: text, revision: at.revision } }))
			.then((thread) => {
				editing = null;
				onposted(thread);
			})
			.catch(async (err: unknown) => {
				if (err instanceof Conflict) await reloadAfterConflict(at.id);
				else editError = err instanceof ApiError ? err.message : errorMessage(err);
			})
			.finally(() => (changing = false));
	}

	/** A stale edit (409): the thread is reloaded and handed to the drawer, the draft stays, and the editor shows the
	 *  wording it would replace; saving again replaces that revision on purpose (lore/knowledge/general/architecture.md:
	 *  a 409 reloads, says so and keeps the user's text). A comment removed meanwhile closes the editor. */
	async function reloadAfterConflict(id: number) {
		try {
			const thread = await unwrap(api.GET('/api/v1/items/{key}/comments', { params: { path: { key: itemKey } } }));
			const now = thread.find((c) => c.id === id);
			if (editing?.id !== id) return; // the editor closed meanwhile (r124): nothing to show
			// A live refresh may have answered first with a newer revision: the older thread is not handed back, and the
			// conflict is shown against the newer comment the drawer already holds.
			const shown = comments.find((c) => c.id === id);
			const newer = shown != null && now != null && (shown.revision ?? 0) > (now.revision ?? 0);
			if (!newer) onposted(thread);
			const latest = newer ? shown : now;
			if (!latest || latest.removed_at) {
				editing = null;
				error = 'The comment was removed while you edited it; your text was not saved.';
				return;
			}
			editing = { id, revision: latest.revision };
			current = latest.body;
			editError = 'This comment changed since you opened it. Your text is kept; it now reads as shown. Save again to replace it.';
		} catch (e) {
			editError = `This comment changed since you opened it, and reloading it failed: ${errorMessage(e)}`;
		}
	}

	function remove(c: Comment) {
		if (changing) return;
		if (!confirm('Remove this comment? Its text leaves the thread for everyone, but earlier versions of it stay in the activity history.')) return;
		changing = true;
		error = null;
		unwrap(api.DELETE('/api/v1/comments/{id}', { params: { path: { id: c.id } } }))
			.then((thread) => onposted(thread))
			.catch((err: unknown) => (error = err instanceof ApiError ? err.message : errorMessage(err)))
			.finally(() => (changing = false));
	}

	async function post(e: SubmitEvent) {
		e.preventDefault();
		const text = body.trim();
		if (!text || busy || uploads.busy) return;
		busy = true;
		error = null;
		try {
			const thread = await unwrap(
				api.POST('/api/v1/items/{key}/comments', {
					params: { path: { key: itemKey } },
					body: { idempotency_key: draftKey(draft, text), body: text, ...uploads.body() }
				})
			);
			// Only if the composer still holds what was sent (it is disabled while posting, so this is a guard, not a race).
			if (body.trim() === text) {
				body = '';
				draft = newDraftKey();
				uploads.reset();
			}
			onposted(thread);
		} catch (err) {
			if (err instanceof Refused) error = err.reasons.map((r) => fullLabel(r)).join('; ');
			else if (err instanceof ApiError) error = err.message;
			else error = errorMessage(err);
		} finally {
			busy = false;
		}
	}
</script>

<ol class="thread">
	{#each comments as c (c.id)}
		<li>
			<span class="muted"
				><span title={c.author}>{short(c.author)}</span> ·
				<span title={new Date(c.at).toLocaleString()}>{age(c.at)}</span
				>{#if c.removed_at}
					· <span title={new Date(c.removed_at).toLocaleString()}>removed by its author {age(c.removed_at)}</span
					>{:else if c.edited_at}
					· <span title={new Date(c.edited_at).toLocaleString()}>edited</span>{/if}</span
			>
			{#if c.removed_at}
				<!-- A removed comment is its marker alone, whatever was open on it. -->
			{:else if editing?.id === c.id}
				<form class="edit" onsubmit={saveEdit}>
					<textarea rows="3" bind:value={editBody} disabled={changing} aria-label="edit comment {c.id}"></textarea>
					<p class="muted note">The earlier text stays in the activity history.</p>
					{#if current !== null}
						<div class="current"><span class="muted">It now reads:</span><CommentBody markdown={current} /></div>
					{/if}
					{#if editError}<p class="error" role="alert">{editError}</p>{/if}
					<div class="actions">
						<button type="button" disabled={changing} onclick={() => (editing = null)}>Cancel</button>
						<button type="submit" disabled={changing || !editBody.trim()}>Save</button>
					</div>
				</form>
			{:else}
				<CommentBody markdown={c.body} />
				{#if mine(c)}
					<div class="actions">
						{#if editable(c)}<button type="button" class="link" disabled={changing} onclick={() => startEdit(c)}>Edit</button>{/if}
						<button type="button" class="link" disabled={changing} onclick={() => remove(c)}>Remove</button>
					</div>
				{/if}
			{/if}
		</li>
	{:else}
		<li class="muted">No comments yet.</li>
	{/each}
</ol>
<form onsubmit={post}>
	<div class="compose">
		<textarea
			rows="3"
			bind:this={field}
			bind:value={body}
			disabled={busy}
			placeholder="Add a comment"
			aria-label="comment on {itemKey}"
			{@attach attachable(uploads)}
		></textarea>
		<ImageUploadsRow {uploads} {field} disabled={busy} />
	</div>
	<button type="submit" disabled={busy || uploads.busy || !body.trim()}>{uploads.busy ? 'Uploading…' : 'Comment'}</button>
</form>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
	.thread {
		display: grid;
		/* A column no wider than the thread: a comment's wide table scrolls in its own wrapper instead of widening it. */
		grid-template-columns: minmax(0, 1fr);
		gap: 0.5rem;
		margin: 0 0 0.5rem;
		padding: 0;
		list-style: none;
		font-size: 14px;
		/* The column is bounded, so a long unbroken author name breaks instead of crossing the edge. */
		overflow-wrap: anywhere;
	}
	form {
		display: grid;
		gap: 0.5rem;
	}
	.compose {
		display: grid;
	}
	form > button {
		justify-self: end;
		min-width: 7rem;
	}
	.actions {
		display: flex;
		gap: 0.5rem;
		justify-content: flex-end;
	}
	.current {
		border-left: 2px solid var(--muted);
		padding-left: 0.5rem;
	}
	.note {
		margin: 0;
		font-size: 12px;
	}
	.link {
		border: none;
		background: none;
		padding: 0;
		color: var(--muted);
		font-size: 12px;
		cursor: pointer;
	}
	textarea {
		font: inherit;
	}
	.muted {
		color: var(--muted);
	}
	.error {
		margin: 0.25rem 0 0;
		color: var(--danger);
	}
</style>
