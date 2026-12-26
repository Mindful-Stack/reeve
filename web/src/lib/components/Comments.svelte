<script lang="ts">
	import { api, ApiError, Refused, unwrap } from '#lib/api/client.ts';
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
	 *  the controls show on the signed-in person's own comments only, and never on a removed one. */
	const mine = (c: Comment): boolean =>
		!c.removed_at && session.me != null && c.author.toLowerCase() === session.me.email.toLowerCase();

	let editing = $state<number | null>(null);
	let editBody = $state('');
	let changing = $state(false);

	function startEdit(c: Comment) {
		editing = c.id;
		editBody = c.body;
		error = null;
	}

	/** Runs one edit or removal and hands the thread it answers to the drawer, as a post does. */
	async function change(send: () => Promise<Comment[]>) {
		changing = true;
		error = null;
		try {
			const thread = await send();
			editing = null;
			onposted(thread);
		} catch (err) {
			error = err instanceof ApiError ? err.message : errorMessage(err);
		} finally {
			changing = false;
		}
	}

	function saveEdit(e: SubmitEvent, c: Comment) {
		e.preventDefault();
		const text = editBody.trim();
		if (!text || changing) return;
		void change(() => unwrap(api.PATCH('/api/v1/comments/{id}', { params: { path: { id: c.id } }, body: { body: text } })));
	}

	function remove(c: Comment) {
		if (changing) return;
		if (!confirm('Remove this comment? Its text is removed for everyone; the thread keeps a note that you removed it.')) return;
		void change(() => unwrap(api.DELETE('/api/v1/comments/{id}', { params: { path: { id: c.id } } })));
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
			{#if editing === c.id}
				<form class="edit" onsubmit={(e) => saveEdit(e, c)}>
					<textarea rows="3" bind:value={editBody} disabled={changing} aria-label="edit comment {c.id}"></textarea>
					<div class="actions">
						<button type="button" disabled={changing} onclick={() => (editing = null)}>Cancel</button>
						<button type="submit" disabled={changing || !editBody.trim()}>Save</button>
					</div>
				</form>
			{:else if !c.removed_at}
				<CommentBody markdown={c.body} />
				{#if mine(c)}
					<div class="actions">
						<button type="button" class="link" disabled={changing} onclick={() => startEdit(c)}>Edit</button>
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
