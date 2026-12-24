<script lang="ts">
	import type { ReferenceFlags, ResourceChangelogEntry, ResourceOverviewData, ResourceOverviewRequest, ExtractKind } from "$lib/bindings"
	import { event } from "$lib/utils"
	import { Button, ClickableTile, DataTable, Search, Tab, Table, TableBody, TableCell, TableHead, TableHeader, TableRow, Tabs, Tile } from "carbon-components-svelte"
	import { onMount } from "svelte"
	import { trackEvent } from "$lib/utils"
	import WaveformPlayer from "$lib/components/WaveformPlayer.svelte"
	import MultiWaveformPlayer from "$lib/components/MultiWaveformPlayer.svelte"
	import Monaco from "./Monaco.svelte"
	import { v4 } from "uuid"
	import { help } from "$lib/helpray"
	import MeshPreview from "$lib/components/MeshPreview.svelte"
	import { Pane, Splitpanes } from "svelte-splitpanes"
	import { ColumnDependency, Cube, Filter, SoftwareResource, TrashCan } from "carbon-icons-svelte"
	import { Edit, DocumentExport, AddLarge } from "carbon-icons-svelte"
	import { VList } from "virtua/svelte"
	import { convertFileSrc } from "@tauri-apps/api/core"
	import HexViewer from "$lib/components/HexViewer.svelte"

	let { id }: { id: string } = $props()

	let hash = $state("")
	let filetype = $state("")
	let partition = $state("")
	let size = $state(0)
	let pathOrHint: string | null = $state(null)
	let dependencies: [string, string | null, string | null, ReferenceFlags][] = $state([])
	let reverseDependencies: [string, string, string | null][] = $state([])
	let changelog: ResourceChangelogEntry[] = $state([])
	let data: ResourceOverviewData | null = $state(null)
	let extractKinds: [string, ExtractKind][] = $state([])

	let previewImage: HTMLImageElement | null = $state(null)
	let referenceTab = $state(0)

	const typesWithPreview = [
		"genericData",
		"entity",
		"image",
		"mesh",
		"audio",
		"multiAudio",
		"genericRL",
		"json",
		"xml",
		"sweet",
		"localisedLine",
		"materialInstance",
		"materialEntity",
		"soundDefinitions",
		"behaviorTree",
		"error"
	]

	onMount(async () => {
		await event({
			type: "editor",
			data: {
				editor: id,
				data: {
					type: "resourceOverview",
					data: {
						type: "initialise"
					}
				}
			}
		})
	})

	export async function handleRequest(request: ResourceOverviewRequest) {
		console.log(`Resource overview ${id} handling request`, request)

		switch (request.type) {
			case "initialise":
				hash = request.data.hash
				filetype = request.data.filetype
				partition = request.data.chunkPatch.replace(/patch[0-9]+/, "")
				size = request.data.size
				pathOrHint = request.data.pathOrHint
				dependencies = request.data.dependencies
				reverseDependencies = request.data.reverseDependencies
				changelog = request.data.changelog
				data = request.data.data
				extractKinds = request.data.extractKinds
				break

			// No exhaustivity check, only one request type
			// default:
			// 	request satisfies never
			// 	break
		}
	}

	async function follow(hash: string, newTab: boolean) {
		trackEvent(`Follow reference ${newTab ? "in new tab " : "from resource overview"}`)

		await event({
			type: "editor",
			data: {
				editor: id,
				data: {
					type: "resourceOverview",
					data: newTab ? { type: "followDependencyInNewTab", data: { hash } } : { type: "followDependency", data: { newHash: hash } }
				}
			}
		})
	}

	let refSearch = $state("")
</script>

<div
	class="w-full h-full max-h-full flex flex-col p-4"
	use:help={{
		title: "Resource overview",
		description: "The resource overview shows basic information about (and potentially previews of) game resources, and lets you perform actions like extracting them in different formats."
	}}
>
	{#if data}
		<div class="text-2xl mb-3 font-bold break-all">
			{pathOrHint || "No path"}
		</div>
		<div class="flex flex-wrap gap-8 items-center mb-4">
			<div>
				<div>Hash</div>
				<div class="text-xl">{hash}</div>
			</div>
			<div>
				<div>Type</div>
				<div class="text-xl">{filetype}</div>
			</div>
			<div>
				<div>Partition</div>
				<div class="text-xl">{partition}</div>
			</div>
			<div>
				<div>Size</div>
				<div class="text-xl">{size} byte{size !== 1 ? "s" : ""}</div>
			</div>
		</div>

		<div style="height: calc(100vh - 18rem)">
			<Splitpanes theme="">
				<Pane minSize={50} class="h-full">
					<div class="h-full overflow-y-auto pr-2">
						{#if typesWithPreview.includes(data.type)}
							<div
								class="mb-2"
								use:help={{
									title: "Preview",
									description: "A preview of the resource."
								}}
							>
								<Tile>
									<h4 class="mb-1">Preview</h4>
									{#if data.type === "genericData"}
										<div class="h-[30vh] pt-2">
											<HexViewer src={convertFileSrc(`${id}/${data.data.assetId}`, "editor-asset")} />
										</div>
									{:else if data.type === "entity"}
										<div class="text-lg">Root entity</div>
										<div class="text-base font-semibold mb-2">{data.data.rootEntityName}</div>
										<div class="text-lg mb-1">Blueprint</div>
										<ClickableTile
											style="min-height: unset"
											light
											on:click={async (e) => {
												if (data?.type !== "entity") return

												trackEvent(`Follow blueprint reference ${e.ctrlKey ? "in new tab " : "from resource overview"}`)

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: !e.ctrlKey
																? {
																		type: "followDependency",
																		data: {
																			newHash: data.data.blueprintHash
																		}
																	}
																: {
																		type: "followDependencyInNewTab",
																		data: {
																			hash: data.data.blueprintHash
																		}
																	}
														}
													}
												})
											}}
										>
											<div class="text-base -mt-1"
												><span class="font-bold">{data.data.blueprintHash}.TBLU</span>
												Install
											</div>
											<div class="break-all">{data.data.blueprintPathOrHint || "No path"}</div>
										</ClickableTile>
										{#if data.data.preview}
											<div class="mt-4 h-[30vh]">
												<MeshPreview src={convertFileSrc(`${id}/${data.data.preview}`, "editor-asset")} />
											</div>
										{:else}
											<div class="mt-4">
												<Button
													icon={Cube}
													on:click={async () => {
														trackEvent("Show entity preview")

														await event({
															type: "editor",
															data: {
																editor: id,
																data: {
																	type: "resourceOverview",
																	data: {
																		type: "showEntityPreview"
																	}
																}
															}
														})
													}}
													>Show 3D preview
												</Button>
											</div>
										{/if}
									{:else if data.type === "image"}
										{#if previewImage}
											<div class="text-neutral-400 mb-2 flex items-center gap-4">
												<span>Resolution: {previewImage.naturalWidth}x{previewImage.naturalHeight}</span>
												{#if data.data.textureData}
													<span>Type: {data.data.textureData[0]}</span>
													<span>Format: {data.data.textureData[1]}</span>
													{#if data.data.textureData[2]}<span>Interpret As: {data.data.textureData[2]}</span>{/if}
												{/if}
											</div>
										{/if}

										<img
											class="h-[30vh] bg-[#7f7f7f]"
											style="image-rendering: pixelated"
											onload={(evt) => {
												previewImage = evt.target as HTMLImageElement
											}}
											src={convertFileSrc(`${id}/${data.data.assetId}`, "editor-asset")}
											alt="Resource preview"
										/>
									{:else if data.type === "mesh"}
										<div class="h-[30vh]">
											<MeshPreview src={convertFileSrc(`${id}/${data.data.assetId}`, "editor-asset")} />
										</div>
									{:else if data.type === "audio"}
										{#if data.data.assetId}
											<WaveformPlayer src={convertFileSrc(`${id}/${data.data.assetId}`, "editor-asset")} />
										{:else}
											<div class="text-lg">This audio object is in an unsupported format (likely MIDI).</div>
										{/if}
									{:else if data.type === "multiAudio"}
										<div class="text-neutral-400 mb-2">{data.data.name}</div>
										{#if data.data.audios.length}
											<MultiWaveformPlayer
												src={data.data.audios.map((a) => [a[0], a[1] ? convertFileSrc(`${id}/${a[1]}`, "editor-asset") : null])}
												on:download={async ({ detail }) => {
													trackEvent("Extract specific audio from WWEV file")

													await event({
														type: "editor",
														data: {
															editor: id,
															data: {
																type: "resourceOverview",
																data: {
																	type: "extractSpecificMultiOgg",
																	data: {
																		index: detail
																	}
																}
															}
														}
													})
												}}
											/>
										{:else}
											<div class="-mt-1 text-lg">No linked audio</div>
										{/if}
									{:else if data.type === "sweet"}
										<div class="h-[30vh]">
											<Monaco id={v4()} filetype="json" content={data.data.json} switchGroups={data.data.switchGroups} {dependencies} follow={(hash) => follow(hash, true)} />
										</div>
									{:else if data.type === "genericRL" || data.type === "json" || data.type === "materialInstance" || data.type === "materialEntity" || data.type === "soundDefinitions"}
										<div class="h-[30vh]">
											<Monaco id={v4()} filetype="json" content={data.data.json} {dependencies} follow={(hash) => follow(hash, true)} />
										</div>
									{:else if data.type === "xml"}
										<div class="h-[30vh]">
											<Monaco id={v4()} filetype="xml" content={data.data.xml} />
										</div>
									{:else if data.type === "behaviorTree"}
										<div class="h-[30vh]">
											<Monaco id={v4()} filetype="json" content={data.data.pseudocode} />
										</div>
									{:else if data.type === "localisedLine"}
										<div class="max-h-[30vh] overflow-y-auto">
											<DataTable
												headers={[
													{ key: "lang", value: "Language", width: "8rem" },
													{ key: "val", value: `String (${data.data.key})` }
												]}
												rows={data.data.languages.map(([lang, val], ind) => ({ id: ind, lang, val }))}
											/>
										</div>
									{:else if data.type === "error"}
										<div class="max-h-[30vh] overflow-y-auto">
											<pre><code>{data.data.message}</code></pre>
										</div>
									{/if}
								</Tile>
							</div>
						{/if}
						<div
							class="mb-2"
							use:help={{
								title: "Actions",
								description: "Actions you can perform on the resource."
							}}
						>
							<Tile>
								<h4 class="mb-2">Actions</h4>
								<div class="flex flex-wrap gap-2">
									{#if data.type === "entity"}
										<Button
											icon={Edit}
											on:click={async () => {
												trackEvent("Open QN entity in editor from resource overview")

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: {
																type: "openInEditor"
															}
														}
													}
												})
											}}
											>Open in editor
										</Button>
									{:else if data.type === "repository"}
										<Button
											icon={Edit}
											on:click={async () => {
												trackEvent("Open repository in editor from resource overview")

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: {
																type: "openInEditor"
															}
														}
													}
												})
											}}
											>Open in editor
										</Button>
									{:else if data.type === "unlockables"}
										<Button
											icon={Edit}
											on:click={async () => {
												trackEvent("Open unlockables in editor from resource overview")

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: {
																type: "openInEditor"
															}
														}
													}
												})
											}}
											>Open in editor
										</Button>
									{/if}
									{#each extractKinds as [name, kind]}
										<Button
											icon={DocumentExport}
											on:click={async () => {
												trackEvent(`Extract ${name}`, { hash, filetype })

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: {
																type: "extract",
																data: {
																	kind
																}
															}
														}
													}
												})
											}}
											>Extract {name}
										</Button>
									{/each}
								</div>
							</Tile>
						</div>
						<div
							use:help={{
								title: "History",
								description: "A log of changes made to the resource in each patch, in chronological order from top to bottom."
							}}
						>
							<Tile>
								<h4 class="mb-2">History</h4>
								<Table size="medium">
									<TableHead>
										<TableRow>
											<TableHeader class="w-5"></TableHeader>
											<TableHeader>Partition</TableHeader>
											<TableHeader class="w-15">Patch</TableHeader>
											<TableHeader>Action</TableHeader>
										</TableRow>
									</TableHead>
									<TableBody>
										{#each changelog as event}
											<TableRow>
												<TableCell>
													{#if event.operation == "Init"}
														<AddLarge title="Added" />
													{:else if event.operation == "Edit"}
														<SoftwareResource title="Modified" />
													{:else if event.operation == "Delete"}
														<TrashCan title="Removed" />
													{/if}
												</TableCell>
												<TableCell>{event.partition}</TableCell>
												<TableCell>{event.patch}</TableCell>
												<TableCell>{event.description}</TableCell>
											</TableRow>
										{/each}
									</TableBody>
								</Table>
							</Tile>
						</div>
					</div>
				</Pane>
				<Pane size={45} class="h-full flex flex-col">
					<Tabs autoWidth class="mb-2" bind:selected={referenceTab}>
						<Tab>
							<div class="flex items-center gap-2">
								<ColumnDependency class="flex-shrink-0" />
								<div>References</div>
							</div>
						</Tab>
						<Tab>
							<div class="flex items-center gap-2">
								<ColumnDependency class="flex-shrink-0 -scale-x-100" />
								<div>Reverse references</div>
							</div>
						</Tab>
					</Tabs>
					<div class="mb-2 pr-2">
						<Search placeholder="Filter..." icon={Filter} size="lg" bind:value={refSearch} />
					</div>
					{#if referenceTab == 0}
						<div
							class="h-full overflow-y-auto pr-2"
							use:help={{ title: "References", description: "Other resources that this resource depends on, listed in the order stored in the game files." }}
						>
							<VList data={dependencies.filter((a) => `${a[0]}.${a[1]}|${a[2]}`.toLowerCase().includes(refSearch.toLowerCase()))} getKey={(a) => a[0]}>
								{#snippet children([hash, type, path, flags])}
									{#if type}
										<ClickableTile
											style="min-height: unset"
											class="mb-2"
											on:click={async (e) => {
												trackEvent(`Follow reference ${e.ctrlKey ? "in new tab " : "from resource overview"}`)

												await event({
													type: "editor",
													data: {
														editor: id,
														data: {
															type: "resourceOverview",
															data: !e.ctrlKey
																? {
																		type: "followDependency",
																		data: {
																			newHash: hash
																		}
																	}
																: {
																		type: "followDependencyInNewTab",
																		data: {
																			hash
																		}
																	}
														}
													}
												})
											}}
										>
											<div class="text-base -mt-1"
												><span class="font-bold">{hash}.{type}</span>
												{flags.type ? flags.type[0].toUpperCase() + flags.type.slice(1) : "Install"}{flags.acquired ? ", acquired" : ""}{flags.language
													? `, language ${flags.language}`
													: ""}</div
											>
											<div class="break-all">{path || "No path"}</div>
										</ClickableTile>
									{:else}
										<div class="bg-[#303030] p-4 mb-2">
											<div class="text-base -mt-1 mb-0.5"
												><span class="font-bold">{hash}</span>
												{flags.type ? flags.type[0].toUpperCase() + flags.type.slice(1) : "Install"}{flags.acquired ? ", acquired" : ""}{flags.language
													? `, language ${flags.language}`
													: ""}</div
											>
											<div class="break-all">{path || "No path"}</div>
										</div>
									{/if}
								{/snippet}
							</VList>
						</div>
					{/if}
					{#if referenceTab == 1}
						<div class="h-full overflow-y-auto pr-2" use:help={{ title: "Reverse references", description: "Other resources that depend upon this resource, sorted alphabetically." }}>
							<VList data={reverseDependencies.filter((a) => `${a[0]}.${a[1]}|${a[2]}`.toLowerCase().includes(refSearch.toLowerCase()))}>
								{#snippet children([hash, type, path])}
									<ClickableTile
										style="min-height: unset"
										class="mb-2"
										on:click={async (e) => {
											trackEvent(`Follow reverse reference ${e.ctrlKey ? "in new tab " : "from resource overview"}`)

											await event({
												type: "editor",
												data: {
													editor: id,
													data: {
														type: "resourceOverview",
														data: !e.ctrlKey
															? {
																	type: "followDependency",
																	data: {
																		newHash: hash
																	}
																}
															: {
																	type: "followDependencyInNewTab",
																	data: {
																		hash
																	}
																}
													}
												}
											})
										}}
									>
										<div class="font-bold text-base -mt-1"
											>{hash}{#if type}.{type}{/if}</div
										>
										<div class="break-all">{path || "No path"}</div>
									</ClickableTile>
								{/snippet}
							</VList>
						</div>
					{/if}
				</Pane>
			</Splitpanes>
		</div>
	{:else}
		Loading...
	{/if}
</div>
