<!-- web/src/lib/components/PromiseRows.svelte: a sprint's promise rows (kb/ADR-0025 R8), one per story: its key and
     title linking the story, then the recipient and the state words (`sprintRowParts`). The host gives the heading and
     the rule that a promise is to a date. -->
<script lang="ts">
	import type { SprintPromise } from '#lib/api/types.ts';
	import { sprintRowParts } from '#lib/promise.ts';

	let { promises }: { promises: SprintPromise[] } = $props();
</script>

<ul>
	{#each promises as x (x.key)}
		<li>
			<a href="?story={x.key}"><span class="key">{x.key}</span> {x.title}</a>
			· {#each sprintRowParts(x) as part, i (i)}{'epic' in part ? part.epic : part.text}{/each}
		</li>
	{/each}
</ul>

<style>
	ul {
		margin: 0;
		padding-left: 18px;
	}
	.key {
		font-family: var(--mono);
		font-size: 13px;
	}
</style>
