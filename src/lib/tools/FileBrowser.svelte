<script lang="ts">
	import jQuery from "jquery"
	import "jstree"
	import { onMount } from "svelte"
	import { join, sep as getSep } from "@tauri-apps/api/path"
	import type { FileAction, FileBrowserRequest, FileDiagnostic } from "$lib/bindings"
	import { Button, ClickableTile, Modal, Search, TextInput } from "carbon-components-svelte"
	import { event, showInFolder } from "$lib/utils"
	import { open } from "@tauri-apps/plugin-dialog"
	import { FolderAdd, Filter, Add, LogoGithub } from "carbon-icons-svelte"
	import { v4 } from "uuid"
	import { trackEvent } from "$lib/utils"
	import { help } from "$lib/helpray"
	import * as clipboard from "@tauri-apps/plugin-clipboard-manager"
	import GithubLogin from "./components/GithubLogin.svelte"

	const sep = getSep()

	const elemID = "tree-" + Math.random().toString(36).replace(".", "")
	let tree: JSTree = null!

	function compareNodes(a: any, b: any) {
		if ((!(a.original ? a.original : a).folder && !(b.original ? b.original : b).folder) || ((a.original ? a.original : a).folder && (b.original ? b.original : b).folder)) {
			return a.text.localeCompare(b.text, undefined, { numeric: true, sensitivity: "base" }) > 0 ? 1 : -1
		} else {
			return (a.original ? a.original : a).folder ? -1 : 1
		}
	}

	function getPositionOfNode(parent: string, text: string, isFolder: boolean) {
		let indexOfNewNode = tree
			.settings!.core.data.filter((a: { parent: string }) => a.parent === parent)
			.sort(compareNodes)
			.findIndex((a: any) => compareNodes(a, { original: { folder: isFolder }, text, folder: isFolder }) > 0)

		if (indexOfNewNode === -1) {
			indexOfNewNode = "last"
		}

		return indexOfNewNode
	}

	const icons = Object.entries({
		".json": "fa-regular fa-file-code",
		".md": "fa-regular fa-file-lines",
		".txt": "fa-regular fa-file-lines",
		".jpeg": "fa-regular fa-file-image",
		".jpg": "fa-regular fa-file-image",
		".png": "fa-regular fa-file-image",
		".webp": "fa-regular fa-file-image"
	})

	onMount(async () => {
		jQuery("#" + elemID).jstree({
			core: {
				multiple: false,
				data: [],
				themes: {
					name: "default",
					dots: true,
					icons: true
				},
				check_callback: true,
				force_text: true,
				keyboard: {
					f2: () => {}
				}
			},
			search: {
				show_only_matches: true,
				close_opened_onclear: false
			},
			sort: function (a: any, b: any) {
				return compareNodes(this.get_node(a), this.get_node(b))
			},
			contextmenu: {
				select_node: false,
				items: (rightClickedNode: { id: string; original: { folder: boolean } }, c: any) => {
					return {
						...(!rightClickedNode.original.folder
							? {}
							: {
									newfile: {
										separator_before: false,
										separator_after: true,
										_disabled: false,
										label: "New File",
										icon: "fa fa-plus",
										action: async function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
											const tree = jQuery.jstree!.reference(b.reference)
											const selected_node = tree.get_node(b.reference)

											const id = v4()

											tree.create_node(
												selected_node,
												{
													id,
													parent: selected_node.id,
													icon: "fa-regular fa-file",
													text: "",
													folder: false
												},
												getPositionOfNode(selected_node.id, "", false),
												function (a: any) {
													tree.edit(a, undefined, async (node, status, _c) => {
														// Can't create patch files
														if (!status || !node.text || node.text.endsWith(".entity.patch.json")) {
															tree.delete_node(id)
															return
														}

														const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.id], node.text)

														node.original.source = "projectFiles"
														node.original.path = path

														tree.set_icon(id, icons.find((a) => path.endsWith(a[0])) ? icons.find((a) => path.endsWith(a[0]))![1] : "fa-regular fa-file")

														pathToID[path] = id

														await event({
															type: "tool",
															data: {
																type: "fileBrowser",
																data: {
																	type: "create",
																	data: {
																		path,
																		isFolder: false
																	}
																}
															}
														})
													})
												}
											)
										}
									},
									newfolder: {
										separator_before: false,
										separator_after: true,
										_disabled: false,
										label: "New Folder",
										icon: "fa fa-plus",
										action: async function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
											const tree = jQuery.jstree!.reference(b.reference)
											const selected_node = tree.get_node(b.reference)

											const id = v4()

											tree.create_node(
												selected_node,
												{
													id,
													parent: selected_node.id,
													icon: "fa-regular fa-folder",
													text: "",
													folder: true
												},
												getPositionOfNode(selected_node.id, "", true),
												function (a: any) {
													tree.edit(a, undefined, async (node, status, _c) => {
														if (!status || !node.text) {
															tree.delete_node(id)
															return
														}

														const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.id], node.text)

														node.original.source = "projectFiles"
														node.original.path = path

														pathToID[path] = id

														await event({
															type: "tool",
															data: {
																type: "fileBrowser",
																data: {
																	type: "create",
																	data: {
																		path,
																		isFolder: true
																	}
																}
															}
														})
													})
												}
											)
										}
									}
								}),
						showinexplorer: {
							separator_before: false,
							separator_after: false,
							_disabled: false,
							label: "Show in Explorer",
							icon: "fa-regular fa-folder",
							action: async function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
								const tree = jQuery.jstree!.reference(b.reference)
								const selected_node = tree.get_node(b.reference)

								const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.parent], selected_node.text)

								await showInFolder(path)
							}
						},
						rename: {
							separator_before: false,
							separator_after: false,
							_disabled: false,
							label: "Rename",
							icon: "fa-regular fa-pen-to-square",
							action: function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
								const tree = jQuery.jstree!.reference(b.reference)
								const selected_node = tree.get_node(b.reference)

								const oldName = selected_node.text

								tree.edit(selected_node, undefined, async (node, status, _cancelled) => {
									if (status) {
										tree.move_node(node, node.parent, getPositionOfNode(node.parent, node.text, node.original.folder))

										const oldPath = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[node.parent], oldName)
										const newPath = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[node.parent], node.text)

										delete pathToID[oldPath]
										pathToID[newPath] = node.id

										node.original.path = newPath

										tree.set_icon(node.id, icons.find((a) => newPath.endsWith(a[0])) ? icons.find((a) => newPath.endsWith(a[0]))![1] : "fa-regular fa-file")

										await event({
											type: "tool",
											data: {
												type: "fileBrowser",
												data: {
													type: "rename",
													data: {
														oldPath,
														newPath
													}
												}
											}
										})
									}
								})
							}
						},
						delete: {
							separator_before: false,
							separator_after: false,
							_disabled: false,
							label: "Delete",
							icon: "fa-regular fa-trash-can",
							action: async function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
								const tree = jQuery.jstree!.reference(b.reference)
								const selected_node = tree.get_node(b.reference)

								const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.parent], selected_node.text)

								tree.is_selected(selected_node) ? tree.delete_node(tree.get_selected()) : tree.delete_node(selected_node)

								await event({
									type: "tool",
									data: {
										type: "fileBrowser",
										data: {
											type: "delete",
											data: { path }
										}
									}
								})
							}
						},
						...Object.fromEntries(
							(fileActions[Object.fromEntries(Object.entries(pathToID).map(([a, b]) => [b, a]))[rightClickedNode.id]] || []).map(([label, icon, action]) => {
								return [
									action,
									{
										separator_before: false,
										separator_after: false,
										_disabled: false,
										label,
										icon,
										action: async function (b: { reference: string | HTMLElement | JQuery<HTMLElement> }) {
											trackEvent(`Perform ${action} action`)

											const tree = jQuery.jstree!.reference(b.reference)
											const selected_node = tree.get_node(b.reference)

											const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.parent], selected_node.text)

											await event({
												type: "tool",
												data: {
													type: "fileBrowser",
													data: {
														type: "performFileAction",
														data: {
															path,
															action
														}
													}
												}
											})
										}
									}
								]
							})
						),
						...Object.fromEntries(
							(fileIDs[Object.fromEntries(Object.entries(pathToID).map(([a, b]) => [b, a]))[rightClickedNode.id]] || []).map(([ty, id]) => {
								return [
									`copy-${ty}`,
									{
										separator_before: false,
										separator_after: false,
										_disabled: false,
										label: `Copy ${ty} ID`,
										icon: "far fa-copy",
										action: async function () {
											await clipboard.writeText(id)
										}
									}
								]
							})
						)
					}
				}
			},
			dnd: {
				copy: false
			},
			plugins: ["contextmenu", "unique", "dnd", "search", "sort"]
		})

		tree = jQuery("#" + elemID).jstree()

		jQuery("#" + elemID).on("context_parse.vakata", (_, { element }) => {
			// For some reason this tree and only this tree is broken and has a 22px gap before the context menu
			element.style.marginTop = "-22px"
		})

		jQuery("#" + elemID).on("changed.jstree", async (_, { selected }: { selected: string[] }) => {
			if (selected.length) {
				const selected_node = tree.get_node(selected[0])
				if (selected_node && !selected_node.original.folder) {
					const path = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[selected_node.parent], selected_node.text)

					selectedFile = path

					await event({
						type: "tool",
						data: {
							type: "fileBrowser",
							data: {
								type: "select",
								data: { path }
							}
						}
					})
				} else {
					fixSelection()
				}
			}
		})

		jQuery("#" + elemID).on("move_node.jstree", async (_, { node, parent, old_parent }: { node: any; parent: string; old_parent: string }) => {
			if (parent !== old_parent && tree.get_node(old_parent).original?.folder) {
				if (tree.get_node(parent).original?.folder) {
					tree.move_node(node, parent, getPositionOfNode(parent, node.text, node.original.folder))

					const oldPath = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[old_parent], node.text)
					const newPath = await join(Object.fromEntries(Object.entries(pathToID).map((a) => [a[1], a[0]]))[parent], node.text)

					delete pathToID[oldPath]
					pathToID[newPath] = node.id

					node.original.path = newPath

					await event({
						type: "tool",
						data: {
							type: "fileBrowser",
							data: {
								type: "rename",
								data: { oldPath, newPath }
							}
						}
					})
				} else {
					// Invalid move, reset the node
					tree.move_node(node, old_parent, getPositionOfNode(old_parent, node.text, node.original.folder))
				}
			}
		})
	})

	let inProgressRename: string | null = null

	export async function handleRequest(request: FileBrowserRequest) {
		console.log("File browser handling request", request)

		switch (request.type) {
			case "create":
				if (!request.data.path.endsWith("project.json") && !pathToID[request.data.path]) {
					pathToID[request.data.path] = v4()
					tree.create_node(
						pathToID[request.data.path.split(sep).slice(0, -1).join(sep)],
						{
							id: pathToID[request.data.path],
							parent: pathToID[request.data.path.split(sep).slice(0, -1).join(sep)],
							icon: request.data.isFolder
								? "fa-regular fa-folder"
								: icons.find((a) => request.data.path.endsWith(a[0]))
									? icons.find((a) => request.data.path.endsWith(a[0]))![1]
									: "fa-regular fa-file",
							text: request.data.path.split(sep).at(-1)!,
							folder: request.data.isFolder,
							source: "projectFiles",
							path: request.data.path
						},
						getPositionOfNode(pathToID[request.data.path.split(sep).slice(0, -1).join(sep)], request.data.path.split(sep).at(-1)!, request.data.isFolder)
					)

					fixSelection()
					applyDiagnosticsToNode(request.data.path)
				}
				break

			case "delete":
				if (!request.data.path.endsWith("project.json")) {
					tree.delete_node(pathToID[request.data.path])
					delete pathToID[request.data.path]
				}
				break

			case "rename":
				if (!(request.data.oldPath.endsWith("project.json") || request.data.newPath.endsWith("project.json")) && pathToID[request.data.oldPath]) {
					if (request.data.oldPath.split(sep).slice(0, -1).join(sep) === request.data.newPath.split(sep).slice(0, -1).join(sep)) {
						tree.rename_node(tree.get_node(pathToID[request.data.oldPath]), request.data.newPath.split(sep).at(-1)!)
						pathToID[request.data.newPath] = pathToID[request.data.oldPath]
						delete pathToID[request.data.oldPath]
						tree.get_node(pathToID[request.data.newPath]).original.path = request.data.newPath
						applyDiagnosticsToNode(request.data.newPath)
					} else {
						// To prevent uniqueness issues a UUID is generated and then the file is renamed back when it's done being moved
						tree.rename_node(tree.get_node(pathToID[request.data.oldPath]), v4())
						tree.move_node(
							tree.get_node(pathToID[request.data.oldPath]),
							pathToID[request.data.newPath.split(sep).slice(0, -1).join(sep)],
							getPositionOfNode(
								pathToID[request.data.newPath.split(sep).slice(0, -1).join(sep)],
								request.data.newPath.split(sep).at(-1)!,
								tree.get_node(pathToID[request.data.oldPath]).original.folder
							),
							() => {
								pathToID[request.data.newPath] = pathToID[request.data.oldPath]
								delete pathToID[request.data.oldPath]
								tree.rename_node(tree.get_node(pathToID[request.data.newPath]), request.data.newPath.split(sep).at(-1)!)
								tree.get_node(pathToID[request.data.newPath]).original.path = request.data.newPath
								applyDiagnosticsToNode(request.data.newPath)
							}
						)
					}
				}
				break

			case "beginRename":
				inProgressRename = request.data.oldPath
				break

			case "finishRename":
				while (typeof inProgressRename !== "string") {
					await new Promise((r) => setTimeout(r, 100))
				}

				if (typeof inProgressRename === "string") {
					if (!(inProgressRename.endsWith("project.json") || request.data.newPath.endsWith("project.json")) && pathToID[inProgressRename]) {
						if (inProgressRename.split(sep).slice(0, -1).join(sep) === request.data.newPath.split(sep).slice(0, -1).join(sep)) {
							tree.rename_node(tree.get_node(pathToID[inProgressRename]), request.data.newPath.split(sep).at(-1)!)
							pathToID[request.data.newPath] = pathToID[inProgressRename]
							delete pathToID[inProgressRename]
							tree.get_node(pathToID[request.data.newPath]).original.path = request.data.newPath
							applyDiagnosticsToNode(request.data.newPath)
						} else {
							// To prevent uniqueness issues a UUID is generated and then the file is renamed back when it's done being moved
							tree.rename_node(tree.get_node(pathToID[inProgressRename]), v4())
							tree.move_node(
								tree.get_node(pathToID[inProgressRename]),
								pathToID[request.data.newPath.split(sep).slice(0, -1).join(sep)],
								getPositionOfNode(
									pathToID[request.data.newPath.split(sep).slice(0, -1).join(sep)],
									request.data.newPath.split(sep).at(-1)!,
									tree.get_node(pathToID[inProgressRename]).original.folder
								),
								() => {
									if (typeof inProgressRename === "string") {
										pathToID[request.data.newPath] = pathToID[inProgressRename]
										tree.get_node(pathToID[request.data.newPath]).original.path = request.data.newPath
										delete pathToID[inProgressRename]
										tree.rename_node(tree.get_node(pathToID[request.data.newPath]), request.data.newPath.split(sep).at(-1)!)
										applyDiagnosticsToNode(request.data.newPath)
									}
								}
							)
						}
					}
				}

				inProgressRename = null
				break

			case "select":
				selectedFile = request.data.path && pathToID[request.data.path] ? request.data.path : null
				fixSelection()
				break

			case "newTree":
				path = request.data.basePath
				fileDiagnostics = {}
				await replaceTree(request.data.files)
				break

			case "setFileActions":
				Object.assign(fileActions, Object.fromEntries(request.data.files))
				break

			case "setFileDiagnostics":
				fileDiagnostics = Object.fromEntries(request.data.diagnostics)
				applyAllDiagnostics()
				break

			case "setFileIDs":
				fileIDs = Object.fromEntries(request.data.files)
				break

			case "setModsInfo":
				githubLoggedIn = request.data.githubLoggedIn
				mods = request.data.mods
				break

			default:
				request satisfies never
				break
		}
	}

	const pathToID: Record<string, string> = {}
	const fileActions: Record<string, [string, string, FileAction][]> = {}
	let fileDiagnostics: Record<string, FileDiagnostic[]> = {}
	let fileIDs: Record<string, [string, string][]> = {}

	function getDiagnosticClass(diags: FileDiagnostic[]) {
		if (diags.some((d) => d.severity === "error")) return "item-error"
		if (diags.some((d) => d.severity === "warning")) return "item-warning"
		return ""
	}

	function getNodeDiagnostics(path: string, isFolder: boolean) {
		if (!isFolder) return fileDiagnostics[path] || []

		const folderPrefix = path.endsWith(sep) ? path : `${path}${sep}`
		return Object.entries(fileDiagnostics)
			.filter(([diagnosticPath]) => diagnosticPath.startsWith(folderPrefix))
			.flatMap(([, diags]) => diags)
	}

	function getDiagnosticTitle(diags: FileDiagnostic[]) {
		return diags.map((d) => d.message).join("\n\n")
	}

	function applyDiagnosticsToNode(path: string) {
		const id = pathToID[path]
		if (!id || !tree) return
		const node = tree.get_node(id)
		if (!node) return

		const diags = fileDiagnostics[path] || []

		node.li_attr = node.li_attr || {}
		node.a_attr = node.a_attr || {}

		const cls = String(node.li_attr.class || "")
			.split(/\s+/)
			.filter((c) => c && c !== "item-warning" && c !== "item-error")

		const diagCls = getDiagnosticClass(getNodeDiagnostics(path, node.original.folder))
		if (diagCls) cls.push(diagCls)

		node.li_attr.class = cls.join(" ")
		if (diags.length) {
			node.a_attr.title = getDiagnosticTitle(diags)
		} else {
			delete node.a_attr.title
		}

		tree.redraw_node(id, false, false, false)
	}

	function applyAllDiagnostics() {
		for (const p of Object.keys(pathToID)) {
			applyDiagnosticsToNode(p)
		}
	}

	async function replaceTree(files: [string, boolean][]) {
		tree.settings!.core.data = []

		const rootNode = v4()

		const basePath = path

		tree.settings!.core.data.push({
			id: rootNode,
			parent: "#",
			icon: "fa-regular fa-folder",
			text: basePath.split(sep).at(-1),
			folder: true,
			source: "projectFiles",
			path: basePath
		})

		pathToID[basePath] = rootNode

		for (const [path, isFolder] of files.filter((a) => a[0] !== basePath)) {
			if (path.trim() && !path.endsWith("project.json")) {
				const id = v4()

				const diags = fileDiagnostics[path] || []
				const diagCls = getDiagnosticClass(getNodeDiagnostics(path, isFolder))
				tree.settings!.core.data.push({
					id,
					parent: pathToID[path.split(sep).slice(0, -1).join(sep)],
					icon: isFolder ? "fa-regular fa-folder" : icons.find((a) => path.endsWith(a[0])) ? icons.find((a) => path.endsWith(a[0]))![1] : "fa-regular fa-file",
					text: path.split(sep).at(-1),
					folder: isFolder,
					source: "projectFiles",
					path,
					li_attr: diagCls ? { class: diagCls } : {},
					a_attr: diags.length ? { title: getDiagnosticTitle(diags) } : {}
				})

				pathToID[path] = id
			}
		}

		tree.refresh()
	}

	function searchInput(event: any) {
		const _event = event as { target: HTMLInputElement }
		tree.search(_event.target.value.toLowerCase())
	}

	function fixSelection() {
		tree.deselect_all(true)

		if (selectedFile) {
			tree.select_node(pathToID[selectedFile], true)
		}
	}

	let path = ""
	let selectedFile: string | null = null

	$: if (selectedFile) {
		fixSelection()
	}

	let newModModalOpen = false
	let newModInfo = { id: "", name: "", authors: "" }
	let newModKind: "local" | "github" = "local"

	let githubLoggedIn = false
	let githubLogin: GithubLogin | null = null

	let mods: [string, string, string][] = []
</script>

<GithubLogin bind:this={githubLogin} />

<Modal
	bind:open={newModModalOpen}
	modalHeading="Create a new mod"
	primaryButtonText="Create"
	secondaryButtonText="Cancel"
	on:submit={async () => {
		await event({
			type: "tool",
			data: {
				type: "fileBrowser",
				data: {
					type: newModKind === "local" ? "newLocalMod" : "newGithubMod",
					data: newModInfo
				}
			}
		})

		newModModalOpen = false
	}}
	on:click:button--secondary={() => (newModModalOpen = false)}
>
	<TextInput
		bind:value={newModInfo.id}
		labelText="Mod ID"
		placeholder="Author.NewMod"
		pattern="^[a-zA-Z0-9]+\.[A-Z0-9][a-zA-Z0-9]*$"
		invalid={!/^[a-zA-Z0-9]+\.[A-Z0-9][a-zA-Z0-9]*$/.test(newModInfo.id)}
		invalidText="Mod ID must be in the format Author.Mod"
	/><br />
	<TextInput bind:value={newModInfo.name} labelText="Mod name" placeholder="New Mod" minlength={1} invalid={newModInfo.name.length < 1} invalidText="Mod name is required" /><br />
	<TextInput bind:value={newModInfo.authors} labelText="Author(s)" placeholder="Author 1, Author 2" minlength={1} invalid={newModInfo.authors.length < 1} invalidText="Author(s) are required" />
</Modal>

<div
	class="w-full h-full p-2 flex flex-col overflow-y-auto"
	use:help={{
		title: "Files",
		description: "This panel shows your currently loaded project. You can click a file to open it in the editor, right-click it to see options or drag it around to move it."
	}}
>
	{#if !path}
		<div class="p-4">
			<p class="mb-4">You don't have a project loaded. Select a folder to get started!</p>
			<Button
				on:click={async () => {
					trackEvent("Load workspace using button")

					const path = await open({
						title: "Select the project folder",
						directory: true
					})

					if (typeof path === "string") {
						await event({ type: "global", data: { type: "loadWorkspace", data: path } })
					}
				}}
				icon={FolderAdd}
			>
				Select a project
			</Button>
			{#if mods.length}
				<div class="mt-4">
					<p>Recent mods</p>
					<div class="mt-2 flex flex-col gap-2">
						{#each mods as [id, name, path]}
							<ClickableTile
								class="!min-h-0"
								on:click={async () => {
									trackEvent("Load workspace from recent mods list")

									await event({ type: "global", data: { type: "loadWorkspace", data: path } })
								}}
							>
								<div class="-mx-1 -my-2 text-xs">
									<div class="font-bold">{name}</div>
									<div class="text-neutral-300">{id}</div>
								</div>
							</ClickableTile>
						{/each}
					</div>
				</div>
			{/if}
			<p class="my-4">You can also create a new mod easily with the GitHub template.</p>
			{#if githubLoggedIn}
				<Button
					kind="primary"
					on:click={() => {
						newModKind = "github"
						newModModalOpen = true
					}}
					icon={LogoGithub}
				>
					Create a GitHub mod
				</Button>
			{:else}
				<Button
					kind="primary"
					on:click={async () => {
						await githubLogin?.startLogin()
					}}
					icon={LogoGithub}
				>
					Set up GitHub
				</Button>
			{/if}
			<p class="my-4">Or create a new local mod, saved to your current game's SMF Mods folder.</p>
			<Button
				kind="secondary"
				on:click={() => {
					newModKind = "local"
					newModModalOpen = true
				}}
				icon={Add}
			>
				Create a local mod
			</Button>
		</div>
	{:else}
		<div class="pt-2 pb-1 px-2 leading-tight text-base">
			<div class="mb-4"><Search placeholder="Filter..." icon={Filter} size="lg" on:input={searchInput} /></div>
			<span
				class="text-neutral-400 cursor-pointer"
				use:help={{ title: "Project path", description: "You can click this to change the loaded project." }}
				on:click={async () => {
					trackEvent("Load workspace using text link")

					const path = await open({
						title: "Select the project folder",
						directory: true
					})

					if (typeof path === "string") {
						await event({ type: "global", data: { type: "loadWorkspace", data: path } })
					}
				}}>{path}</span
			>
		</div>
	{/if}

	<div class="flex-grow overflow-y-auto">
		<div class="w-full h-full" id={elemID}></div>
	</div>
</div>
