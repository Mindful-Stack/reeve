<!-- web/src/lib/ui/Picker.svelte: one searchable picker for epics, initiatives and labels (GRA-641), an editable combobox
     with list autocomplete (WAI-ARIA APG). It narrows the options it is given and never fetches; a host that fetches its
     options for the typed text passes `onquery` and gets them shown as they are (components/ItemSearch.svelte). Closed,
     Enter and Escape belong to the surrounding form or drawer; open, they belong to the picker. `value` may be bound (a
     form field) or passed one way with `onchange` (a URL filter: the pick shows until the URL answers, as a <select>
     does). -->
<script lang="ts">
	import { tick } from 'svelte';
	import { narrow, withCurrent, type PickerOption } from '#lib/picker.ts';

	let {
		label,
		options,
		value = $bindable(''),
		empty,
		placeholder,
		disabled = false,
		onchange,
		onquery,
		none = 'No match',
		more,
		kept
	}: {
		label: string;
		options: readonly PickerOption[];
		value?: string;
		empty?: string;
		/** Shown in the field while it is empty; never its name, which is `label`. */
		placeholder?: string;
		disabled?: boolean;
		/** The value's own option when it may stay but not be picked again (a story's closed epic, GRA-570): shown as
		 *  the field's text while it is the value, never listed. Without it, a value not in `options` is listed. */
		kept?: PickerOption;
		onchange?: (value: string) => void;
		/** Called with the text as it is typed. A host that passes it fetches the options for that text itself, so the
		 *  picker shows the options it is given and narrows nothing: the server may have matched what a label does not
		 *  show. */
		onquery?: (query: string) => void;
		/** What an open list with no option says, on screen and to a screen reader. */
		none?: string;
		/** What an open list with options says after its last one, on screen and to a screen reader: that the host shows
		 *  only the first of more. Not an option: it cannot be picked. */
		more?: string;
	} = $props();

	const id = $props.id();
	let input: HTMLInputElement;
	let open = $state(false);
	let query = $state('');
	let active = $state(-1);

	const all = $derived(kept?.value === value ? options : withCurrent(options, value));
	const shown = $derived<readonly PickerOption[]>([
		...(empty !== undefined && query.trim() === '' ? [{ value: '', label: empty }] : []),
		...(onquery ? all : narrow(all, query))
	]);
	// `withCurrent` holds every non-empty value but a kept one, so only '' falls through to the empty text.
	const text = $derived(
		open ? query : (all.find((o) => o.value === value)?.label ?? (kept?.value === value ? kept.label : undefined) ?? empty ?? '')
	);

	// The active option stays in sight in a scrolled list (jsdom has no scrollIntoView, hence the optional call).
	$effect(() => {
		if (open && active >= 0) document.getElementById(`${id}-opt-${active}`)?.scrollIntoView?.({ block: 'nearest' });
	});

	function show() {
		if (open) return;
		open = true;
		query = '';
		active = Math.max(0, shown.findIndex((o) => o.value === value));
	}
	async function hide() {
		open = false;
		query = '';
		active = -1;
		// Closed and still focused (Escape, a pick), the label is selected again, so the next key replaces it.
		await tick();
		if (document.activeElement === input) input.select();
	}
	function pick(o: PickerOption) {
		const changed = o.value !== value;
		value = o.value;
		void hide();
		if (!changed) return;
		// A <select> fires `change`; so does this, so a host listening for edits (lib/ui/Dialog.svelte) sees the pick.
		input.dispatchEvent(new Event('change', { bubbles: true }));
		onchange?.(o.value);
	}
	function keydown(e: KeyboardEvent) {
		const last = shown.length - 1;
		if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
			e.preventDefault();
			if (!open) return show();
			const step = e.key === 'ArrowDown' ? 1 : -1;
			active = Math.min(last, Math.max(0, Math.min(active, last) + step));
		} else if (e.key === 'Enter' && e.isComposing) {
			// Enter that commits an IME composition is the input method's: no pick, and the query stays.
		} else if (e.key === 'Enter' && open && (e.ctrlKey || e.metaKey || e.altKey)) {
			// Ctrl+Enter, say, is the page's (it places a story): the list closes without preventing the key, so the page
			// acts with the value bound and the list does not survive onto the next item.
			void hide();
		} else if (e.key === 'Enter' && open) {
			e.preventDefault();
			const o = shown[Math.min(active, last)];
			if (o) pick(o);
			else void hide();
		} else if (e.key === 'Escape' && open) {
			e.preventDefault();
			void hide();
		}
	}
</script>

<span class="picker">
	<input
		bind:this={input}
		type="text"
		role="combobox"
		aria-label={label}
		aria-expanded={open}
		aria-controls="{id}-list"
		aria-autocomplete="list"
		aria-activedescendant={open && active >= 0 && active < shown.length ? `${id}-opt-${active}` : undefined}
		autocomplete="off"
		spellcheck="false"
		{placeholder}
		{disabled}
		value={text}
		onfocus={(e) => e.currentTarget.select()}
		oninput={(e) => {
			if (!open) show();
			query = e.currentTarget.value;
			active = 0;
			onquery?.(query);
		}}
		onclick={show}
		onkeydown={keydown}
		onblur={hide}
	/>
	{#if open && shown.length}
		<!-- One mousedown handler keeps focus in the input for a press anywhere on the list, its padding and scrollbar
		     included; otherwise the input blurs and the list closes before the click lands. -->
		<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
		<ul class="list" id="{id}-list" role="listbox" aria-label={label} data-more={more} onmousedown={(e) => e.preventDefault()}>
			{#each shown as o, i}
				<!-- svelte-ignore a11y_click_events_have_key_events (the input owns the keyboard: APG combobox) -->
				<li
					id="{id}-opt-{i}"
					role="option"
					aria-selected={i === active}
					class:current={o.value === value}
					onclick={(e) => {
						e.preventDefault(); // inside a wrapping <label> the click would otherwise reach the input and reopen the list
						pick(o);
					}}
				>
					{o.label}
				</li>
			{/each}
		</ul>
	{:else if open}
		<p class="none" aria-hidden="true">{none}</p>
	{/if}
	<!-- Always present, so a screen reader hears the text change; a live region inserted with its text is skipped. -->
	<span class="visually-hidden" role="status">{!open ? '' : shown.length ? (more ?? '') : none}</span>
</span>

<style>
	.picker {
		position: relative;
		display: inline-block;
		min-width: 12rem;
		max-width: 100%;
		vertical-align: top;
	}
	input {
		width: 100%;
		box-sizing: border-box;
		padding-right: 26px; /* room for the chevron */
		text-overflow: ellipsis;
	}
	/* A chevron, as the <select> it replaced had one: the closed picker shows it opens a list. */
	.picker::after {
		content: '';
		position: absolute;
		top: 50%;
		right: 11px;
		width: 6px;
		height: 6px;
		border-right: 2px solid var(--muted);
		border-bottom: 2px solid var(--muted);
		transform: translateY(-75%) rotate(45deg);
		pointer-events: none;
	}
	/* Floating under the input, so opening it moves nothing (a press beside it lands where it was aimed). z-index 15:
	   over the drawer (10), under the sticky top bar (20) and ActionsMenu (30), so it slides under the bar on scroll.
	   A <dialog> lets it out while it is open (app.css). `width: 0; min-width: 100%` makes it exactly as wide as the
	   picker without letting a long option widen it. */
	.list,
	.none {
		position: absolute;
		top: 100%;
		left: 0;
		z-index: 15;
		box-sizing: border-box;
		width: 0;
		min-width: 100%;
		margin: 2px 0 0;
		border: 1px solid var(--line);
		border-radius: 6px;
		background: var(--raised);
	}
	.list {
		max-height: min(16rem, 40dvh); /* fits a short viewport; the dialog lets the list out (app.css) */
		padding: 4px 0;
		overflow-y: auto;
		list-style: none;
	}
	/* The host's "there are more" line, after the last option. Drawn from the attribute, so the listbox still holds
	   options only; a screen reader hears the same words from the status region. */
	.list[data-more]::after {
		content: attr(data-more);
		display: block;
		padding: 6px 10px;
		color: var(--muted);
		font-size: 13px;
	}
	li {
		padding: 6px 10px;
		overflow-wrap: anywhere;
		cursor: pointer;
	}
	li:hover,
	li[aria-selected='true'] {
		background: var(--selection);
	}
	li.current {
		font-weight: 600;
	}
	.none {
		padding: 6px 10px;
		color: var(--muted);
	}
</style>
