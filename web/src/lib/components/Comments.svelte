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
		/** Called with the thread a write returned and the item it was sent from: a page that moved on ignores it. */
		onposted: (thread: Comment[], itemKey: string) => void;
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

	/** The comment being edited, by whom (the signed-in email when opened), and the version the draft is saved over: the
	 *  one it was opened at, or after a 409 the current one, so a second Save overwrites on purpose. One editor at a time:
	 *  the other Edit buttons wait. */
	let editing = $state<{ id: number; by: string; version?: number } | null>(null);
	let editBody = $state('');
	let editError = $state<string | null>(null);
	let changing = $state(false);

	// The editor closes, dropping its draft, when a live reload brings the comment's removal or another person signs in.
	// A reload that failed or left the comment out keeps the draft.
	$effect(() => {
		const e = editing;
		if (!e) return;
		if (comments.find((c) => c.id === e.id)?.removed_at || session.me?.email.toLowerCase() !== e.by) {
			editing = null;
			editBody = '';
		}
	});

	function startEdit(c: Comment) {
		if (editing || !session.me) return;
		editing = { id: c.id, by: session.me.email.toLowerCase(), version: c.version };
		editBody = c.body;
		editError = null;
		error = null;
	}

	function saveEdit(e: SubmitEvent) {
		e.preventDefault();
		const text = editBody.trim();
		const at = editing;
		const k = itemKey;
		if (!text || changing || !at) return;
		changing = true;
		editError = null;
		unwrap(api.PATCH('/api/v1/comments/{id}', { params: { path: { id: at.id } }, body: { body: text, version: at.version } }))
			.then((thread) => {
				editing = null;
				onposted(thread, k);
			})
			.catch((err: unknown) => {
				if (err instanceof Conflict) {
					// The draft stays; the next Save replaces the current version on purpose.
					if (editing?.id === at.id) editing = { ...at, version: err.current };
					editError = 'This comment changed meanwhile. Save again to replace it with your text.';
				} else editError = err instanceof ApiError ? err.message : errorMessage(err);
			})
			.finally(() => (changing = false));
	}

	function remove(c: Comment) {
		if (changing) return;
		if (!confirm('Remove this comment? Its text leaves the thread for everyone. Images pasted into it stay on the item.')) return;
		const k = itemKey;
		changing = true;
		error = null;
		unwrap(api.DELETE('/api/v1/comments/{id}', { params: { path: { id: c.id } } }))
			.then((thread) => onposted(thread, k))
			.catch((err: unknown) => (error = err instanceof ApiError ? err.message : errorMessage(err)))
			.finally(() => (changing = false));
	}

	async function post(e: SubmitEvent) {
		e.preventDefault();
		const text = body.trim();
		const k = itemKey;
		if (!text || busy || uploads.busy) return;
		busy = true;
		error = null;
		try {
			const thread = await unwrap(
				api.POST('/api/v1/items/{key}/comments', {
					params: { path: { key: k } },
					body: { idempotency_key: draftKey(draft, text), body: text, ...uploads.body() }
				})
			);
			// Only if the composer still holds what was sent (it is disabled while posting, so this is a guard, not a race).
			if (body.trim() === text) {
				body = '';
				draft = newDraftKey();
				uploads.reset();
			}
			onposted(thread, k);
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
						{#if editable(c)}<button type="button" class="link" disabled={changing || !!editing} onclick={() => startEdit(c)}>Edit</button>{/if}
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
