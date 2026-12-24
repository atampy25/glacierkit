<script lang="ts">
	import * as monaco from "monaco-editor"
	import { createEventDispatcher, onDestroy, onMount } from "svelte"
	import { attachResourceLinks, jsonParser, switchGroupDecorations, type Dependency, type Parser } from "$lib/editors/resourceoverview/decorations"

	let el: HTMLDivElement = null!
	let editor: monaco.editor.IStandaloneCodeEditor = null!
	let decorations: monaco.editor.IEditorDecorationsCollection = null!

	export let id: string
	export let filetype: string
	export let content: string
	// DLGE only
	export let switchGroups: [string, string[]][] = []

	export let dependencies: Dependency[] = []
	export let follow: (hash: string) => void = () => {}
	export let parse: Parser = jsonParser

	let linkHandle: monaco.IDisposable | undefined

	const dispatch = createEventDispatcher()

	let destroyFunc = { run: () => {} }

	onDestroy(() => {
		destroyFunc.run()
	})

	onMount(async () => {
		editor = monaco.editor.create(el, {
			model: monaco.editor.createModel("{}", filetype, monaco.Uri.parse(`monaco-model://${id}`)),
			roundedSelection: false,
			theme: "theme",
			minimap: {
				enabled: true
			},
			automaticLayout: true,
			fontFamily: "Fira Code Variable",
			fontLigatures: true,
			colorDecorators: true,
			readOnly: true,
			readOnlyMessage: {
				value: "Preview is read-only."
			}
		})

		decorations = editor.createDecorationsCollection()

		destroyFunc.run = () => {
			linkHandle?.dispose()
			editor.getModel()?.dispose()
			editor.dispose()
		}

		dispatch("ready")
	})

	$: if (editor) {
		const model = editor.getModel()!
		linkHandle?.dispose()
		linkHandle = attachResourceLinks(model, { dependencies, parse, follow })
		editor.setValue(content)
		decorations.set(switchGroupDecorations(model, switchGroups))
	}
</script>

<div bind:this={el} class="h-full w-full" />
