<!-- web/src/lib/components/ResolutionHint.svelte: shown in the resolution dialog when the item is moving to done from
     todo, where only "dropped" is offered (kb/ADR-0002 R4: completed only from an active state). The rule is not
     bent here; this explains it and offers the move that makes "completed" available. -->
<script lang="ts">
	import { COLUMN_LABEL, type Column } from '#lib/board.ts';

	let { from, onprogress, disabled = false }: { from: Column; onprogress: () => void; disabled?: boolean } = $props();
</script>

{#if from === 'todo'}
	<p>
		Only an item {COLUMN_LABEL.in_progress}, {COLUMN_LABEL.in_review} or {COLUMN_LABEL.testing} can be completed. From {COLUMN_LABEL.todo}, only dropped is offered.
	</p>
	<p><button type="button" {disabled} onclick={onprogress}>Move to {COLUMN_LABEL.in_progress} instead</button></p>
{/if}
