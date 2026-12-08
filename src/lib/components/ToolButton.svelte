<script lang="ts">
	import { help } from "$lib/helpray"
	import type { Component } from "svelte"

	let {
		tooltip = "",
		icon: Icon,
		selected = false,
		helptext = null
	}: {
		tooltip: string
		icon: Component
		selected: boolean
		helptext: string | null
	} = $props()

	const id = "tooltip-" + Math.random().toString(36)

	let hidden = $state(false)
</script>

<svelte:window
	on:keydown={({ key }) => {
		if (key === "Escape") {
			hidden = true
		}
	}}
/>

<div
	class="w-full justify-center py-4 bx--tooltip__trigger bx--tooltip--a11y bx--tooltip--right tool-button"
	class:tool-tab-selected={selected}
	class:bx--tooltip--hidden={hidden}
	on:click
	on:mouseover
	on:mouseenter
	on:mouseenter={() => {
		hidden = false
	}}
	on:mouseleave
	on:focus
	on:focus={() => {
		hidden = false
	}}
	use:help={{ title: tooltip, description: helptext || "A tool." }}
>
	<span {id} class="bx--assistive-text">{tooltip}</span>
	<Icon size={22} />
</div>

<style>
	.tool-tab-selected {
		box-shadow: inset 2px 0px 0px 0px white;
	}

	:global(.bx--tooltip__trigger.tool-button.tool-tab-selected svg) {
		fill: white !important;
	}

	.bx--tooltip__trigger.tool-button {
		display: flex !important;
		overflow: unset !important;
		align-items: unset !important;
		cursor: pointer !important;
		padding-top: 1rem !important;
		padding-bottom: 1rem !important;
		font-size: unset !important;
		width: unset !important;
	}

	.bx--tooltip__trigger.tool-button:hover {
		@apply bg-neutral-700;
	}
</style>
