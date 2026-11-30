<!-- The urgent line on an epic or initiative page and in the story drawer: the chip, the own mark ("marked by …",
     "· stale" once stale), where it is derived from ("via story ABC-9 …" as a link). Writes belong to the page. -->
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
		onclear
	}: {
		itemKey: string;
		mark: UrgentMark | null;
		sources: ItemRef[];
		/** The title of a source, when the page has it loaded. */
		titleOf: (r: ItemRef) => string | undefined;
		busy?: boolean;
		onclear: () => void;
	} = $props();

	const own = $derived(sources.some((s) => s.key === itemKey) ? mark : null);
	const v = $derived(via(sources, itemKey, titleOf));
	const full = $derived(urgentLine(own, sources, itemKey, titleOf));
</script>

{#if sources.length > 0}
	<p class="urgent-line" data-testid="urgent-line">
		<UrgentChip line={full} />
		{#if own}<span>{ownMarkText(own)}</span>{/if}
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
