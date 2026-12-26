<script lang="ts">
	import { event } from "$lib/utils"
	import type { GitHistoryEntry, GitFileStatus, GitRequest } from "$lib/bindings"
	import { help } from "$lib/helpray"
	import { onMount } from "svelte"
	import { Checkbox, Dropdown, TextInput, TooltipIcon, Button, Tag, ButtonSet } from "carbon-components-svelte"
	import { ArrowsVertical, Checkmark, CloudUpload, Information } from "carbon-icons-svelte"

	export async function handleRequest(request: GitRequest) {
		console.log("Git tool handling request", request)

		switch (request.type) {
			case "setInformation":
				currentVersion = request.data.currentVersion
				modifiedFiles = request.data.modifiedFiles
				history = request.data.history
				remoteHead = request.data.remoteHead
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
				type: "git",
				data: {
					type: "initialise"
				}
			}
		})
	})

	function calculateNextVersion(currentVersion: string, pendingCommit: { type: string; breaking: boolean }) {
		const [major, minor, patch] = currentVersion.split(".").map(Number)

		if (pendingCommit.breaking) {
			return `${major + 1}.0.0`
		} else if (pendingCommit.type === "feat" || pendingCommit.type === "imp") {
			return `${major}.${minor + 1}.0`
		} else if (pendingCommit.type === "fix") {
			return `${major}.${minor}.${patch + 1}`
		} else {
			return currentVersion
		}
	}

	let remoteHead: string | null = $state(null)

	let currentVersion: string | null = $state(null)

	let modifiedFiles: [string, GitFileStatus][] = $state([])

	let pendingCommit = $state({
		type: "feat",
		message: "",
		breaking: false
	})

	let history: GitHistoryEntry[] = $state([])
</script>

<div class="w-full h-full p-6 overflow-x-hidden overflow-y-auto" use:help={{ title: "Git", description: "This panel lets you manage your project's version history." }}>
	{#if currentVersion !== null}
		<h4>Git</h4>
		<p class="mt-2 mb-2">Record changes</p>
		{#if modifiedFiles.length === 0}
			<p class="text-sm text-neutral-300">No changes to commit</p>
		{:else}
			<div class="text-xs text-neutral-300 mb-2">Changed files</div>
			<div class="flex flex-row flex-wrap gap-2">
				{#each modifiedFiles as [path, status] (path)}
					<Tag
						size="xs"
						type={(
							{
								added: "green",
								modified: "purple",
								removed: "red"
							} as const
						)[status.type]}
						class="file-{status.type}"
						style="font-size: 0.7rem">{path}</Tag
					>
				{/each}
			</div>
			<br />
			<Dropdown
				labelText="Type"
				items={[
					{
						id: "feat",
						text: "New feature",
						description: "A new feature for the mod."
					},
					{
						id: "imp",
						text: "Improvement",
						description: "An improvement to an existing feature."
					},
					{
						id: "fix",
						text: "Fix",
						description: "A bug fix for something that was broken in the mod."
					},
					{
						id: "refactor",
						text: "Refactor",
						description: "A change that doesn't affect the mod's functionality, but might shuffle things around."
					},
					{
						id: "chore",
						text: "Chore",
						description: "A maintenance or housekeeping change that doesn't affect the mod's functionality."
					}
				]}
				bind:selectedId={pendingCommit.type}
				wrapOptions={true}
				let:item
			>
				<div class="font-semibold mb-1">{item.text}</div>
				{item.description}
			</Dropdown>
			<br />
			<TextInput bind:value={pendingCommit.message} labelText="Message" placeholder="add box setpiece" />
			<br />
			<div class="flex items-center gap-2">
				<div class="flex-shrink">
					<Checkbox bind:checked={pendingCommit.breaking} labelText="Breaking change" />
				</div>
				<TooltipIcon icon={Information}>
					<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
						A change that affects the mod's ability to function with other mods or SMF. If you add or remove required/incompatible mods, you should check this.
					</span>
				</TooltipIcon>
			</div>
			<br />
			<div class="flex flex-row flex-wrap gap-2">
				{#if remoteHead !== null}
					<Button
						kind="primary"
						icon={CloudUpload}
						on:click={async () => {
							await event({
								type: "tool",
								data: {
									type: "git",
									data: {
										type: "commitAndSync",
										data: pendingCommit
									}
								}
							})

							pendingCommit = {
								type: "feat",
								message: "",
								breaking: false
							}
						}}>Commit and sync</Button
					>
				{/if}
				<Button
					kind={remoteHead !== null ? "secondary" : "primary"}
					icon={Checkmark}
					on:click={async () => {
						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "commit",
									data: pendingCommit
								}
							}
						})

						pendingCommit = {
							type: "feat",
							message: "",
							breaking: false
						}
					}}>Commit locally</Button
				>
			</div>
			{#if remoteHead !== null && calculateNextVersion(currentVersion, pendingCommit) !== currentVersion}
				<div class="mt-4 flex flex-row gap-2 items-center text-neutral-300">
					<TooltipIcon icon={Information}>
						<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
							The first number is for breaking changes, the second is for new features and improvements, and the third is for bug fixes.
						</span>
					</TooltipIcon>
					This commit will bump the version to v{calculateNextVersion(currentVersion, pendingCommit)}.
				</div>
			{/if}
		{/if}

		<p class="mt-8 mb-2">History</p>
		{#if remoteHead !== null && remoteHead !== history[0]?.hash}
			<div class="mb-4">
				<Button
					kind="primary"
					size="sm"
					icon={ArrowsVertical}
					on:click={async () => {
						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "sync"
								}
							}
						})
					}}>Sync with cloud repository</Button
				>
			</div>
		{/if}
		<div class="grid gap-4 items-center" style="grid-template-columns: min-content 1fr">
			{#each history as commit, idx (commit.hash)}
				{#if commit.tag}
					<span class="pl-1 text-neutral-300 font-normal justify-self-end">v{commit.tag}</span>
				{:else if idx === 0}
					<span class="pl-1 text-neutral-300 font-normal justify-self-end">Current</span>
				{:else}
					<div class="opacity-0" aria-hidden={true}>v1.0.0</div>
				{/if}
				<div class="flex flex-row gap-3 items-center text-xs">
					<div class="size-3 flex-shrink-0 rounded-full border-2 border-solid {commit.tag ? 'border-emerald-300' : commit.isLocalOnly ? 'border-neutral-500' : 'border-white'}"></div>
					<div>
						<div class="font-semibold">
							{commit.message}
							{#if commit.hash}
								<span class="pl-1 text-neutral-300 font-normal">{commit.hash}</span>
							{/if}
						</div>
						<div class="text-neutral-300"
							>by <span class="font-semibold">{commit.author}</span> on
							<span class="font-semibold"
								>{new Date(commit.time * 1000).toLocaleDateString(undefined, {
									day: "numeric",
									month: "long",
									year: "numeric"
								})}</span
							>
							{#if commit.isLocalOnly}
								(not yet synced)
							{/if}
						</div>
					</div>
				</div>
			{:else}
				<div class="text-neutral-300 col-span-2">No commits yet</div>
			{/each}
		</div>
	{:else}
		<p>You don't have a Git repository loaded.</p>
	{/if}
</div>

<style>
	:global(.colourblind-mode .file-modified) {
		@apply italic;
	}

	:global(.colourblind-mode .file-added) {
		@apply font-bold;
	}

	:global(.colourblind-mode .file-removed) {
		@apply line-through;
	}
</style>
