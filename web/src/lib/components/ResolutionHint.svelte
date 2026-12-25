<!-- web/src/lib/components/ResolutionHint.svelte: shown in the resolution dialog when the item is moving to done from
     todo, where only "dropped" is offered (kb/ADR-0002 R4: completed only from an active state). The rule is not
     bent here; this explains it and offers the move that makes "completed" available. -->
<script lang="ts">
	import type { Column } from '#lib/board.ts';

	let { from, onprogress }: { from: Column; onprogress: () => void } = $props();
</script>

{#if from === 'todo'}
	<p>Completed needs the item to have been in active work, so only dropped is offered from To do.</p>
	<p><button type="button" onclick={onprogress}>Move to In progress instead</button></p>
{/if}
