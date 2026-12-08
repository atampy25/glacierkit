<script lang="ts">
	import { event } from "$lib/utils"
	import type { GameInstall, SettingsRequest } from "$lib/bindings"
	import { Checkbox, TooltipIcon, TileGroup, RadioTile, Button } from "carbon-components-svelte"
	import { onMount } from "svelte"
	import { Information, Close } from "carbon-icons-svelte"
	import { help } from "$lib/helpray"
	import { open } from "@tauri-apps/plugin-dialog"

	export async function handleRequest(request: SettingsRequest) {
		console.log("Settings tool handling request", request)

		switch (request.type) {
			case "initialise":
				gameInstalls = request.data.gameInstalls
				colourblind = request.data.settings.colourblindMode
				editorConnectionEnabled = request.data.settings.editorConnection
				smfIntegration = request.data.settings.smfIntegration
				selectedGameInstall = request.data.settings.gamePath
				customGamePaths = request.data.settings.customGamePaths
				additionalMods = request.data.settings.additionalMods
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
				type: "settings",
				data: {
					type: "initialise"
				}
			}
		})
	})

	async function changeColourblind({ target }: { target: EventTarget | null }) {
		if (target) {
			const _target = target as HTMLInputElement

			colourblind = _target.checked
			await event({
				type: "tool",
				data: {
					type: "settings",
					data: {
						type: "changeColourblindMode",
						data: { value: _target.checked }
					}
				}
			})
		}
	}

	async function changeEditorConnectionEnabled({ target }: { target: EventTarget | null }) {
		if (target) {
			const _target = target as HTMLInputElement

			editorConnectionEnabled = _target.checked
			await event({
				type: "tool",
				data: {
					type: "settings",
					data: {
						type: "changeEditorConnection",
						data: { value: _target.checked }
					}
				}
			})
		}
	}

	async function changeSMFIntegration({ target }: { target: EventTarget | null }) {
		if (target) {
			const _target = target as HTMLInputElement

			smfIntegration = _target.checked
			await event({
				type: "tool",
				data: {
					type: "settings",
					data: {
						type: "changeSMFIntegration",
						data: { value: _target.checked }
					}
				}
			})
		}
	}

	let colourblind = false
	let editorConnectionEnabled = true
	let smfIntegration = true

	let gameInstalls: GameInstall[] = []
	let selectedGameInstall: string | null = null
	let customGamePaths: string[] = []
	let additionalMods: string[] = []

	$: if (colourblind) {
		document.body.classList.add("colourblind-mode")
	} else {
		document.body.classList.remove("colourblind-mode")
	}
</script>

<div class="w-full h-full p-6 overflow-x-hidden overflow-y-auto" use:help={{ title: "GlacierKit settings", description: "This panel lets you modify GlacierKit's settings." }}>
	<h4>GlacierKit settings</h4>
	<div class="mt-2 flex items-center gap-2">
		<div class="flex-shrink">
			<Checkbox checked={colourblind} on:change={changeColourblind} labelText="Use non-colour contrast" />
		</div>
		<TooltipIcon icon={Information}>
			<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
				Will use text features like italics and strikethrough in addition to colour to mark contrast.
			</span>
		</TooltipIcon>
	</div>
	<div class="mt-1 flex items-center gap-2">
		<div class="flex-shrink">
			<Checkbox checked={editorConnectionEnabled} on:change={changeEditorConnectionEnabled} labelText="Enable editor connection" />
		</div>
		<TooltipIcon icon={Information}>
			<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
				By default, GlacierKit connects automatically to the SDK editor and syncs any changes you make. If you don't want this, you can disable the editor connection.
			</span>
		</TooltipIcon>
	</div>
	<div class="mt-1 flex items-center gap-2">
		<div class="flex-shrink">
			<Checkbox checked={smfIntegration} on:change={changeSMFIntegration} labelText="Enable SMF integration" />
		</div>
		<TooltipIcon icon={Information}>
			<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
				Deploys your mod internally to allow GlacierKit to read and understand your mod's files, enabling features like intellisense to work with custom resources.
			</span>
		</TooltipIcon>
	</div>

	<div class="mt-4 mb-1">
		<div class="flex items-center gap-2">
			<p>Additional mods</p>
			<TooltipIcon icon={Information}>
				<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
					Extra mod folders to include when deploying with the SMF integration. These mods are deployed before the current project.
				</span>
			</TooltipIcon>
		</div>
		<div class="flex flex-col gap-1 mt-1 mb-2">
			{#each additionalMods as modPath (modPath)}
				<div class="flex items-center gap-2">
					<div class="p-2 bg-[#393939] text-[#f4f4f4] flex-grow">
						<code style="font-size: 0.95em" class="break-all">{modPath}</code>
					</div>
					<Button
						kind="ghost"
						size="small"
						icon={Close}
						iconDescription="Remove"
						on:click={async () => {
							await event({
								type: "tool",
								data: {
									type: "settings",
									data: {
										type: "removeAdditionalMod",
										data: { path: modPath }
									}
								}
							})
						}}
					/>
				</div>
			{/each}
		</div>
		<Button
			size="small"
			kind="primary"
			on:click={async () => {
				const folder = await open({
					title: "Select mod folder",
					directory: true
				})

				if (folder) {
					await event({
						type: "tool",
						data: {
							type: "settings",
							data: {
								type: "addAdditionalMod",
								data: { path: folder as string }
							}
						}
					})
				}
			}}
		>
			Add mod folder
		</Button>
	</div>

	<p class="mt-4">Game</p>
	<div class="mt-2 flex flex-wrap gap-2">
		<TileGroup
			selected={selectedGameInstall || "null"}
			on:select={async ({ detail }) => {
				if (detail === "custom") return
				selectedGameInstall = detail === "null" ? null : detail
				await event({
					type: "tool",
					data: {
						type: "settings",
						data: {
							type: "changeGameInstall",
							data: { path: selectedGameInstall }
						}
					}
				})
			}}
		>
			{#each gameInstalls as install (install.path)}
				<RadioTile value={install.path}>
					<div class="relative">
						<div class="font-bold mb-2">
							{{
								h1: "HITMAN™",
								h2: "HITMAN 2",
								h3: "HITMAN 3",
								fl: "007 First Light"
							}[install.version]} ({{
								steam: "Steam",
								epic: "Epic Games",
								microsoft: "Microsoft",
								gog: "GOG"
							}[install.platform]})
						</div>
						<span class="break-all">{install.path}</span>

						<div class="absolute -bottom-1 -right-10">
							{#if customGamePaths.includes(install.path)}
								<Button
									size="small"
									kind="ghost"
									icon={Close}
									iconDescription="Remove"
									on:click={async () => {
										await event({
											type: "tool",
											data: {
												type: "settings",
												data: {
													type: "removeCustomGamePath",
													data: { path: install.path }
												}
											}
										})
									}}
								/>
							{/if}
						</div>
					</div>
				</RadioTile>
			{/each}
			<RadioTile
				value="custom"
				on:click={async () => {
					const folder = await open({
						title: "Select Retail folder",
						directory: true
					})

					if (folder) {
						await event({
							type: "tool",
							data: {
								type: "settings",
								data: {
									type: "changeGameInstall",
									data: { path: folder as string }
								}
							}
						})
					} else {
						selectedGameInstall = null
					}
				}}>Select game path</RadioTile
			>
			<RadioTile value="null">No game</RadioTile>
		</TileGroup>
	</div>
</div>
