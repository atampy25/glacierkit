import * as monaco from "monaco-editor"
import { findNodeAtLocation, parseTree, type Node } from "jsonc-parser"

/// Resource Links

export type Dependency = [string, string | null, string | null, ...unknown[]]
export type Parser = (model: monaco.editor.ITextModel) => { range: monaco.Range; text: string }[]

export interface ResourceLinkOptions {
	dependencies: Dependency[]
	parse: Parser
	follow: (hash: string) => void
}

const scheme = "game-resource"

const attached = new Map<string, ResourceLinkOptions>()

// So we don't match hints.
const isRuntimeID = (text: string) => /^(\[.+|0[0x][0-9A-F]{14})$/i.test(text)

// Every JSON string value. I don't think we ever use dependencies as keys, if we do, we should not.
export const jsonParser: Parser = (model) => {
	const strings: ReturnType<Parser> = []

	const visit = (node: Node) => {
		if (node.type === "property") {
			if (node.children?.[1]) visit(node.children[1])
			return
		}

		if (node.type === "string" && isRuntimeID(node.value)) {
			strings.push({
				range: monaco.Range.fromPositions(model.getPositionAt(node.offset), model.getPositionAt(node.offset + node.length)),
				text: node.value
			})
		}

		node.children?.forEach(visit)
	}

	const root = parseTree(model.getValue())
	if (root) visit(root)
	return strings
}

function findResourceLinks(model: monaco.editor.ITextModel, { dependencies, parse }: ResourceLinkOptions): monaco.languages.ILink[] {
	const byText = new Map<string, { hash: string; type: string }>()
	for (const [hash, type, path] of dependencies) {
		// No type means the game files don't have it.
		if (type === null) continue

		byText.set(hash.toLowerCase(), { hash, type })
		if (path) byText.set(path.toLowerCase(), { hash, type })
	}

	if (byText.size === 0) return []

	return parse(model).flatMap(({ range, text }) => {
		const dependency = byText.get(text.toLowerCase())
		if (!dependency) return []

		return [
			{
				range,
				url: monaco.Uri.from({ scheme, path: `/${dependency.hash}`, query: model.uri.toString() }),
				tooltip: `Open **${dependency.type}** in new tab`
			}
		]
	})
}

// Creates links for resource references until disposed. Call before setting content.
export function attachResourceLinks(model: monaco.editor.ITextModel, options: ResourceLinkOptions): monaco.IDisposable {
	const key = model.uri.toString()
	attached.set(key, options)
	return { dispose: () => void attached.delete(key) }
}

// The link provider and opener are registered globally, however we need to dispose of old ones on HMR.
import.meta.hot?.data.registrations?.forEach((r: monaco.IDisposable) => r.dispose())

const registrations = [
	monaco.languages.registerLinkProvider("*", {
		provideLinks(model) {
			const options = attached.get(model.uri.toString())
			return { links: options ? findResourceLinks(model, options) : [] }
		}
	}),
	monaco.editor.registerLinkOpener({
		open(uri) {
			if (uri.scheme !== scheme) return false
			attached.get(uri.query)?.follow(uri.path.slice(1))
			return true
		}
	})
]

if (import.meta.hot) import.meta.hot.data.registrations = registrations

/// Sweet Decorations

export function switchGroupDecorations(model: monaco.editor.ITextModel, switchGroups: [string, string[]][]): monaco.editor.IModelDeltaDecoration[] {
	if (switchGroups.length === 0) return []

	const groups = new Map(switchGroups)
	const root = parseTree(model.getValue())
	const decorations: monaco.editor.IModelDeltaDecoration[] = []
	const range = (node: Node) => monaco.Range.fromPositions(model.getPositionAt(node.offset), model.getPositionAt(node.offset + node.length))

	const visit = (node: Node) => {
		if (node.type === "object") {
			const id = findNodeAtLocation(node, ["switchGroup", "id"])
			const names = id && groups.get(id.value)

			if (id && names) {
				const fallback = findNodeAtLocation(node, ["switchGroup", "default"])?.value
				decorations.push({
					range: range(id),
					options: { hoverMessage: { value: `**Switch group**\n\n${names.map((n) => (n === fallback ? `- **${n}** (default)` : `- ${n}`)).join("\n")}` } }
				})

				const width = Math.max(...names.map((n) => n.length))
				for (const language of findNodeAtLocation(node, ["languages"])?.children ?? []) {
					const wavs = language.children?.[1] && findNodeAtLocation(language.children[1], ["wavs"])
					wavs?.children?.forEach((wav, i) => {
						const name = names[i] ?? "?"
						decorations.push({
							range: range(wav),
							options: {
								before: {
									content: `${name.padEnd(width)} → `,
									inlineClassName: name === fallback ? "text-neutral-400 italic font-bold" : "text-neutral-400 italic",
									cursorStops: monaco.editor.InjectedTextCursorStops.None
								}
							}
						})
					})
				}
			}
		}

		node.children?.forEach(visit)
	}

	if (root) visit(root)
	return decorations
}
