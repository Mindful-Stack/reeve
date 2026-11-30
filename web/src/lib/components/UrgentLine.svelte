<!-- The urgent line on an epic or initiative page and in the story drawer: the chip, the own mark ("marked by …",
     "· stale" once stale), where it is derived from ("via story ABC-9 …" as a link) and, for a stale own mark, the
     question with Renew, Clear and (story, epic) Promise… (kb/ADR-0024 R4). Writes belong to the page. -->
<script lang="ts">
	import { page } from '$app/state';
	import type { ItemRef, UrgentMark } from '#lib/api/types.ts';
	import { itemRoute, ownMarkText, urgentLine, via } from '#lib/urgency.ts';
	import UrgentChip from './UrgentChip.svelte';

	let {
		itemKey,
		mark,
		sources,
		titleOf,
		busy = false,
		onrenew,
		onclear,
		onpromise
	}: {
		itemKey: string;
		mark: UrgentMark | null;
		sources: ItemRef[];
		/** The title of a source, when the page has it loaded. */
		titleOf: (r: ItemRef) => string | undefined;
		busy?: boolean;
		/** Renew the stale own mark (`POST /war-room/renew`). */
		onrenew: () => void;
		onclear: () => void;
		/** Turn the mark into a promise; left out for an initiative (kb/ADR-0025 R1). */
		onpromise?: () => void;
	} = $props();

	const own = $derived(sources.some((s) => s.key === itemKey) ? mark : null);
	const v = $derived(via(sources, itemKey, titleOf));
	const full = $derived(urgentLine(own, sources, itemKey, titleOf));
	/** The own mark when it asks to be renewed, cleared or promised: stale, and not a done story's. */
	const stale = $derived(own?.stale && !own.done ? own : null);
</script>

{#if sources.length > 0}
	<p class="urgent-line" data-testid="urgent-line">
		<UrgentChip line={full} />
		{#if own}<span>{ownMarkText(own)}{stale ? '. Still urgent?' : ''}</span>{/if}
		{#if stale}
			<button type="button" class="ghost" aria-label="Renew urgent mark on {itemKey}" onclick={onrenew} disabled={busy}>Renew</button>
			<button type="button" class="ghost" aria-label="Clear urgent mark on {itemKey}" onclick={onclear} disabled={busy}>Clear</button>
			{#if onpromise}<button
					type="button"
					class="ghost"
					aria-label="Turn the urgent mark on {itemKey} into a promise"
					onclick={onpromise}
					disabled={busy}>Promise…</button
				>{/if}
		{/if}
		{#if own && v}<span aria-hidden="true">·</span>{/if}
		{#if v}
			<span
				>via {v.ref.item} <a href={itemRoute(v.ref, page.url)}>{v.ref.key}</a>{v.title ? ` ${v.title}` : ''}{v.more > 0
					? ` and ${v.more} more`
					: ''}</span
			>
		{/if}
	</p>
{/if}

<style>
	.urgent-line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 10px;
		margin: 0;
		font-size: 14px;
	}
</style>
