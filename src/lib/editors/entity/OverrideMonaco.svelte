<script lang="ts">
	import * as monaco from "monaco-editor"
	import { onDestroy, onMount } from "svelte"
	import { debounce, escapeRegExp, merge } from "lodash"
	import { entitySchema, event } from "$lib/utils"

	let el: HTMLDivElement = null!
	let editor: monaco.editor.IStandaloneCodeEditor = null!

	export let editorID: string

	export let mode: "propertyOverrides" | "overrideDeletes" | "pinConnectionOverrides" | "pinConnectionOverrideDeletes"

	let destroyFunc = { run: () => {} }

	let decorations: monaco.editor.IEditorDecorationsCollection
	let decorationsToCheck: [string, string][] = []

	const baseOverrideSchema = { $defs: { ...structuredClone(entitySchema.schema).$defs, Entity: { properties: structuredClone(entitySchema.schema).properties } } }

	onDestroy(() => {
		destroyFunc.run()
	})

	onMount(async () => {
		editor = monaco.editor.create(el, {
			model: monaco.editor.createModel("Select an entity in the tree to edit it here.", "json", monaco.Uri.parse(`monaco-model://qn-override-${mode}-${editorID}`)),
			roundedSelection: false,
			theme: "theme",
			minimap: {
				enabled: true
			},
			automaticLayout: true,
			fontFamily: "Fira Code Variable",
			fontLigatures: true,
			colorDecorators: true
		})

		destroyFunc.run = () => {
			editor.dispose()
			editor.getModel()?.dispose()
		}

		monaco.languages.json.jsonDefaults.setDiagnosticsOptions({
			...monaco.languages.json.jsonDefaults.diagnosticsOptions,
			schemas: [
				...monaco.languages.json.jsonDefaults.diagnosticsOptions.schemas!.filter((a) => !a.uri.startsWith("monaco-schema://qn-override-")),
				{
					uri: "monaco-schema://qn-override-propertyOverrides",
					fileMatch: ["*-propertyoverrides*"],
					schema: merge(structuredClone(baseOverrideSchema), {
						$ref: "#/$defs/Entity/properties/propertyOverrides"
					})
				},
				{
					uri: "monaco-schema://qn-override-overrideDeletes",
					fileMatch: ["*-overridedeletes*"],
					schema: merge(structuredClone(baseOverrideSchema), {
						$ref: "#/$defs/Entity/properties/overrideDeletes"
					})
				},
				{
					uri: "monaco-schema://qn-override-pinConnectionOverrides",
					fileMatch: ["*-pinconnectionoverrides*"],
					schema: merge(structuredClone(baseOverrideSchema), {
						$ref: "#/$defs/Entity/properties/pinConnectionOverrides"
					})
				},
				{
					uri: "monaco-schema://qn-override-pinConnectionOverrideDeletes",
					fileMatch: ["*-pinconnectionoverridedeletes*"],
					schema: merge(structuredClone(baseOverrideSchema), {
						$ref: "#/$defs/Entity/properties/pinConnectionOverrideDeletes"
					})
				}
			]
		})

		decorations = editor.createDecorationsCollection([])

		const debounced = debounce(async (content) => {
			await event({
				type: "editor",
				data: {
					editor: editorID,
					data: {
						type: "entity",
						data: {
							type: "overrides",
							data: {
								type: ("update" + mode[0].toUpperCase() + mode.slice(1)) as any,
								data: {
									content
								}
							}
						}
					}
				}
			})

			updateDecorations()
		}, 1000)

		editor.onDidChangeModelContent(() => {
			debounced(editor.getValue({ preserveBOM: true, lineEnding: "\n" }))
		})
	})

	function updateDecorations() {
		const newDecorations: monaco.editor.IModelDeltaDecoration[] = []

		const searcher = new RegExp(decorationsToCheck.map((a) => `(${escapeRegExp(a[0])})`).join("|"), "g")
		const decoText = Object.fromEntries(decorationsToCheck)

		for (const [no, line] of editor.getValue().split("\n").entries()) {
			for (const check of line.matchAll(searcher)) {
				if (decoText[check[0]]) {
					newDecorations.push({
						options: {
							isWholeLine: true,
							after: {
								content: " " + decoText[check[0]],
								cursorStops: monaco.editor.InjectedTextCursorStops.Left,
								inlineClassName: "monacoDecorationGray"
							}
						},
						range: new monaco.Range(no + 1, 0, no + 1, line.length + 1)
					})
				}
			}
		}

		decorations.set(newDecorations)
	}

	export function setDecorations(decorations: [string, string][]) {
		decorationsToCheck = decorations
		updateDecorations()
	}

	export function setContent(content: string) {
		editor.setValue(content)
	}
</script>

<div bind:this={el} class="overflow-hidden h-full"></div>
