<script lang="ts">
	import { event } from "$lib/utils"
	import type { GitRequest, GitInformation } from "$lib/bindings"
	import { help } from "$lib/helpray"
	import { onMount } from "svelte"
	import { Checkbox, Dropdown, TextInput, TooltipIcon, Button, Tag, Modal } from "carbon-components-svelte"
	import { ArrowsVertical, Checkmark, CloudUpload, Information, LogoGithub, Merge } from "carbon-icons-svelte"
	import GithubLogin from "./components/GithubLogin.svelte"

	export async function handleRequest(request: GitRequest) {
		console.log("Git tool handling request", request)

		switch (request.type) {
			case "setInformation":
				info = request.data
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

	let info: GitInformation = $state({
		type: "noWorkspace"
	})

	let pendingCommit = $state({
		type: "feat",
		message: "",
		breaking: false
	})

	let newBranchModalOpen = $state(false)
	let newBranchName = $state("")

	let githubLogin: GithubLogin | null = $state(null)
</script>

<Modal
	bind:open={newBranchModalOpen}
	modalHeading="Create a new branch"
	primaryButtonText="Create"
	secondaryButtonText="Cancel"
	on:submit={async () => {
		await event({
			type: "tool",
			data: {
				type: "git",
				data: {
					type: "switchBranch",
					data: { branch: newBranchName }
				}
			}
		})

		newBranchModalOpen = false
	}}
	on:click:button--secondary={() => (newBranchModalOpen = false)}
>
	<p
		>This will bring over any current changes you have to a fresh branch, forked from <code>{info.type === "git" ? (info.data.currentBranch ?? "your current branch") : "your current branch"}</code
		>.</p
	>
	<br />
	<TextInput
		bind:value={newBranchName}
		labelText="Branch name"
		placeholder="new-feature"
		pattern="^[a-zA-Z\-_0-9]+$"
		invalid={!/^[a-zA-Z\-_0-9]+$/.test(newBranchName)}
		invalidText="Branch name should only contain letters, numbers, dashes and underscores"
	/>
</Modal>

<GithubLogin bind:this={githubLogin} />

<div class="w-full h-full p-6 overflow-x-hidden overflow-y-auto" use:help={{ title: "Git", description: "This panel lets you manage your project's version history." }}>
	{#if info.type === "git"}
		<h4>Git</h4>
		<p class="mt-2 mb-2">Record changes</p>
		{#if info.data.modifiedFiles.length === 0}
			<p class="text-sm text-neutral-300">No changes to commit</p>
		{:else}
			<div class="text-xs text-neutral-300 mb-2">Changed files</div>
			<div class="flex flex-row flex-wrap gap-2">
				{#each info.data.modifiedFiles as [path, status] (path)}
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
				{#if info.data.anyRemote}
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
										data: { message: `${pendingCommit.type}${pendingCommit.breaking ? "!" : ""}: ${pendingCommit.message}` }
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
					kind={info.data.anyRemote ? "secondary" : "primary"}
					icon={Checkmark}
					on:click={async () => {
						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "commit",
									data: { message: `${pendingCommit.type}${pendingCommit.breaking ? "!" : ""}: ${pendingCommit.message}` }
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
			{#if info.data.anyRemote && calculateNextVersion(info.data.currentVersion, pendingCommit) !== info.data.currentVersion}
				<div class="mt-4 flex flex-row gap-2 items-center text-neutral-300">
					<TooltipIcon icon={Information}>
						<span slot="tooltipChildren" style="font-size: 0.875rem; margin-top: 0.5rem; margin-bottom: 0.5rem">
							The first number is for breaking changes, the second is for new features and improvements, and the third is for bug fixes.
						</span>
					</TooltipIcon>
					This commit will bump the version to v{calculateNextVersion(info.data.currentVersion, pendingCommit)}.
				</div>
			{/if}
		{/if}

		<p class="mt-8 mb-2">History</p>
		{#if info.data.anyRemote && info.data.remoteHead !== info.data.history[0]?.hash}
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
		<Dropdown
			class="mb-4"
			labelText="Branch"
			items={[
				...info.data.branches.map((a) => ({ id: a, text: a })),
				...(info.data.currentBranch === null ? [{ id: "__nullBranch", text: "No branch selected" }] : []),
				{ id: "__newBranch", text: "Create new branch" }
			]}
			selectedId={info.data.currentBranch ?? "__nullBranch"}
			wrapOptions={true}
			on:select={async ({ detail }) => {
				if (info.type !== "git") return

				if (detail.selectedId === "__newBranch") {
					newBranchName = ""
					newBranchModalOpen = true
				} else if (detail.selectedId !== "__nullBranch" && detail.selectedId !== info.data.currentBranch) {
					await event({
						type: "tool",
						data: {
							type: "git",
							data: {
								type: "switchBranch",
								data: { branch: detail.selectedId }
							}
						}
					})
				}
			}}
		/>
		{#if info.data.anyRemote && info.data.remoteHead === null}
			<p class="text-sm text-neutral-300 mb-4">This branch has not been pushed to the cloud repository yet.</p>
		{/if}
		<div class="grid gap-4 items-center" style="grid-template-columns: min-content 1fr">
			{#each info.data.history as commit, idx (commit.hash)}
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

		{#if !info.data.anyRemote}
			<p class="mt-4">GlacierKit can automatically create a private GitHub repository for your project using the SMF mod template.</p>
			<div class="mt-4 flex flex-wrap gap-2">
				{#if !info.data.githubLoggedIn}
					<Button
						kind="primary"
						icon={LogoGithub}
						on:click={async () => {
							await githubLogin?.startLogin()
						}}>Set up GitHub</Button
					>
				{:else}
					<Button
						kind="primary"
						icon={LogoGithub}
						on:click={async () => {
							await event({
								type: "tool",
								data: {
									type: "git",
									data: {
										type: "uploadToGithub"
									}
								}
							})
						}}>Upload to GitHub</Button
					>
				{/if}
			</div>
		{/if}

		<p class="my-4">If your version of the mod template is out of date, you can update it automatically.</p>
		<Button
			kind="primary"
			icon={Merge}
			on:click={async () => {
				await event({
					type: "tool",
					data: {
						type: "git",
						data: {
							type: "updateTemplate"
						}
					}
				})
			}}>Update mod template</Button
		>
	{:else if info.type === "gitNoTemplate"}
		<p>You don't yet have the SMF mod template set up for your project.</p><br />
		<p>The SMF mod template on GitHub is the best way to make SMF mods, and gives users fully automatic updates with changelogs as well as making packaging and versioning your mod easier.</p><br
		/>
		<p>GlacierKit can automatically create a private GitHub repository for your project using the SMF mod template.</p>
		<div class="mt-4 flex flex-wrap gap-2">
			{#if !info.data.githubLoggedIn}
				<Button
					kind="primary"
					icon={LogoGithub}
					on:click={async () => {
						await githubLogin?.startLogin()
					}}>Set up GitHub</Button
				>
			{:else}
				<Button
					kind="primary"
					icon={LogoGithub}
					on:click={async () => {
						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "uploadToGithub"
								}
							}
						})
					}}>Upload to GitHub</Button
				>
			{/if}
			<Button
				kind="secondary"
				icon={Merge}
				on:click={async () => {
					await event({
						type: "tool",
						data: {
							type: "git",
							data: {
								type: "initMod"
							}
						}
					})
				}}>Use template locally</Button
			>
		</div>
	{:else if info.type === "noGit"}
		<p>You don't yet have Git version control set up for the current project.</p><br />
		<p
			>Git allows you to track changes to your mod and collaborate with others. The SMF mod template on GitHub is the best way to make SMF mods, and gives users fully automatic updates with
			changelogs as well as making packaging and versioning your mod easier.</p
		><br />
		<p>GlacierKit can automatically create a private GitHub repository for your project using the SMF mod template.</p>
		<div class="mt-4 flex flex-wrap gap-2">
			{#if !info.data.githubLoggedIn}
				<Button
					kind="primary"
					icon={LogoGithub}
					on:click={async () => {
						await githubLogin?.startLogin()
					}}>Set up GitHub</Button
				>
			{:else}
				<Button
					kind="primary"
					icon={LogoGithub}
					on:click={async () => {
						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "uploadToGithub"
								}
							}
						})
					}}>Upload to GitHub</Button
				>
			{/if}
			<Button
				kind="secondary"
				icon={Merge}
				on:click={async () => {
					await event({
						type: "tool",
						data: {
							type: "git",
							data: {
								type: "initMod"
							}
						}
					})
				}}>Use Git locally</Button
			>
		</div>
	{:else if info.type === "noWorkspace"}
		<p>You don't have a project loaded. Select a folder in the Files panel to get started!</p>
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
