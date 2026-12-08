<script lang="ts">
	import { event } from "$lib/utils"
	import type { ProjectSettings, ProjectSettingsRequest } from "$lib/bindings"
	import { Checkbox, TextInput } from "carbon-components-svelte"
	import { help } from "$lib/helpray"
	import { onMount } from "svelte"

	export async function handleRequest(request: ProjectSettingsRequest) {
		console.log("Project settings tool handling request", request)

		switch (request.type) {
			case "changeProjectSettings":
				projectSettings = request.data.settings
				break

			// default:
			// 	request satisfies never
			// 	break
		}
	}

	onMount(async () => {
		await event({
			type: "tool",
			data: {
				type: "projectSettings",
				data: {
					type: "initialise"
				}
			}
		})
	})

	let projectSettings: ProjectSettings | null = $state(null)
</script>

<div class="w-full h-full p-6 overflow-x-hidden overflow-y-auto" use:help={{ title: "Project settings", description: "This panel lets you modify settings for the currently loaded project." }}>
	{#if projectSettings}
		<h4>Project settings</h4>
		<p class="my-2">Mod options</p>
		<div class="flex flex-col gap-1">
			{#each Object.entries(projectSettings.modOptions).sort((a, b) => a[0].localeCompare(b[0], undefined, { numeric: true })) as [id, val] (id)}
				{#if val.type === "boolean"}
					<Checkbox
						checked={val.value}
						on:check={async ({ detail }) => {
							if (!projectSettings) return
							projectSettings.modOptions[id].value = detail
							await event({
								type: "tool",
								data: {
									type: "projectSettings",
									data: {
										type: "changeProjectSettings",
										data: { settings: projectSettings }
									}
								}
							})
						}}
						labelText={id}
					/>
				{:else if val.type === "string"}
					<div class="mb-2">
						<TextInput
							value={val.value}
							on:change={async ({ detail }) => {
								if (!projectSettings) return
								projectSettings.modOptions[id].value = String(detail)
								await event({
									type: "tool",
									data: {
										type: "projectSettings",
										data: {
											type: "changeProjectSettings",
											data: { settings: projectSettings }
										}
									}
								})
							}}
							labelText={id}
						/>
					</div>
				{:else if val.type === "selection"}
					<div class="mb-2">
						<TextInput
							value={val.value}
							on:change={async ({ detail }) => {
								if (!projectSettings) return
								projectSettings.modOptions[id].value = String(detail)
								await event({
									type: "tool",
									data: {
										type: "projectSettings",
										data: {
											type: "changeProjectSettings",
											data: { settings: projectSettings }
										}
									}
								})
							}}
							labelText={id}
						/>
					</div>
				{:else if val.type === "number"}
					<div class="mb-2">
						<TextInput
							type="number"
							value={val.value}
							on:change={async ({ detail }) => {
								if (!projectSettings) return
								projectSettings.modOptions[id].value = Number(detail)
								await event({
									type: "tool",
									data: {
										type: "projectSettings",
										data: {
											type: "changeProjectSettings",
											data: { settings: projectSettings }
										}
									}
								})
							}}
							labelText={id}
						/>
					</div>
				{:else if val.type === "color"}
					<div class="mb-2">
						<TextInput
							value={val.value}
							on:change={async ({ detail }) => {
								if (!projectSettings) return
								projectSettings.modOptions[id].value = String(detail)
								await event({
									type: "tool",
									data: {
										type: "projectSettings",
										data: {
											type: "changeProjectSettings",
											data: { settings: projectSettings }
										}
									}
								})
							}}
							labelText={id}
						/>
					</div>
				{/if}
			{:else}
				<p class="text-sm">This mod has no options.</p>
			{/each}
		</div>
	{:else}
		<p>You don't have a project loaded. Select a folder in the Files panel to get started!</p>
	{/if}
</div>
