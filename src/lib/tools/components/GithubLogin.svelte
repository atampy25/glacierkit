<script lang="ts">
	import { CodeSnippet, Modal } from "carbon-components-svelte"
	import { open } from "@tauri-apps/plugin-shell"
	import { fetch as tauriFetch } from "@tauri-apps/plugin-http"
	import { LogoGithub } from "carbon-icons-svelte"
	import { event } from "$lib/utils"

	let githubLoginModalOpen = $state(false)
	let githubLoginData = $state({
		device_code: "",
		user_code: "",
		verification_uri: "",
		expires_in: 0,
		interval: 0
	})
	let githubLoginStage: "initial" | "waiting" = $state("initial")
	let githubLoginInterval: any = $state(null)

	export async function startLogin() {
		githubLoginStage = "initial"
		githubLoginData = Object.fromEntries(
			new URLSearchParams(
				await (
					await tauriFetch("https://github.com/login/device/code", {
						method: "POST",
						body: new URLSearchParams({
							client_id: "Ov23liNkY9O32LDVwEvm",
							scope: "repo workflow"
						})
					})
				).text()
			)
		) as any

		githubLoginModalOpen = true
	}
</script>

<Modal
	bind:open={githubLoginModalOpen}
	modalHeading="Log in to GitHub"
	primaryButtonText="Log in"
	primaryButtonIcon={LogoGithub}
	secondaryButtonText="Cancel"
	on:submit={async () => {
		void open(githubLoginData.verification_uri).catch((err) => {
			console.error("Failed to open GitHub login page", err)
		})

		if (githubLoginStage === "initial") {
			githubLoginStage = "waiting"
			githubLoginInterval = setInterval(
				async () => {
					const response = await (
						await tauriFetch("https://github.com/login/oauth/access_token", {
							method: "POST",
							body: new URLSearchParams({
								client_id: "Ov23liNkY9O32LDVwEvm",
								device_code: githubLoginData.device_code,
								grant_type: "urn:ietf:params:oauth:grant-type:device_code"
							})
						})
					).text()

					console.log("Got response from GitHub", response)

					const token = Object.fromEntries(new URLSearchParams(response)).access_token
					if (token) {
						clearInterval(githubLoginInterval)
						githubLoginModalOpen = false

						await event({
							type: "tool",
							data: {
								type: "git",
								data: {
									type: "setGitHubToken",
									data: { token }
								}
							}
						})
					}
				},
				(githubLoginData.interval + 1) * 1000
			)
		}
	}}
	on:click:button--secondary={() => (githubLoginModalOpen = false)}
>
	{#if githubLoginStage === "initial"}
		<p>Logging in to GitHub will allow GlacierKit to automatically create new SMF mods using the GitHub template.</p><br />
		<p>On the next page, sign in to GitHub and enter the following code to authorise GlacierKit:</p><br />
		<div class="w-40 mb-4">
			<CodeSnippet>{githubLoginData.user_code}</CodeSnippet>
		</div>
		<p>GlacierKit won't make any changes to your account or repositories without your request. Your account credentials never leave your device.</p>
	{:else if githubLoginStage === "waiting"}
		<p>Sign in to GitHub and enter the following code to authorise GlacierKit:</p><br />
		<div class="w-40 mb-4">
			<CodeSnippet>{githubLoginData.user_code}</CodeSnippet>
		</div>
		<p>If you don't see the GitHub login page, click the link below to open it manually:</p>
		<p><a href={githubLoginData.verification_uri} target="_blank" rel="noopener noreferrer">{githubLoginData.verification_uri}</a></p>
		<br />
		<p>You will be logged in automatically once you enter the code.</p>
	{/if}
</Modal>
