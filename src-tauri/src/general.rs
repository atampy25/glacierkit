use std::{fmt::Formatter, fs, path::Path, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use ecow::{EcoString, eco_format};
use fn_error_context::context;
use glacier_commons::{game::GlacierGame, metadata::RuntimeID, resource_type, rid};
use indexmap::IndexMap;
use itertools::Itertools;
use lazy_regex::regex_captures;
use quickentity_rs::{
	apply_patch,
	entity::{CommentEntity, Entity},
	patch::Patch
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use regex::Regex;
use regex_automata::dfa::Automaton;
use relative_path::PathExt;
use serde_json::{Value, from_slice, from_str, from_value, to_value};
use tauri::{AppHandle, Manager, async_runtime};
use tauri_plugin_aptabase::EventTracker;
use tokio::net::TcpStream;
use tonytools::sweet::hashlist::SweetHashList;
use tryvial::try_fn;
use uuid::Uuid;
use velcro::vec;

use crate::{
	HashMap, Notification, NotificationKind, TONYTOOLS_HASH_LIST_ENDPOINT, TONYTOOLS_HASH_LIST_VERSION_ENDPOINT,
	biome::format_json,
	event_handling::resource_overview::{get_extract_kinds, initialise_resource_overview},
	finish_task,
	game::{DynGameFiles, GameFiles, VanillaGame, custom_game_install},
	model::{
		AppSettings, AppState, ContentSearchRequest, EditorData, EditorRequest, EditorRequestData, EditorState,
		EditorType, FileBrowserRequest, GameBrowserRequest, GitHubSettings, GlobalRequest, Hash, JsonPatchType,
		Request, ResourceOverviewData, ResourceOverviewRequest, SearchQuery, SettingsRequest, TabRequest,
		TabRequestData, TextFileType, ToolRequest
	},
	ores_repo::{RepositoryItem, UnlockableItem},
	send_notification, send_request, start_task
};

pub const EMPTY_ID: RuntimeID = rid!("0000000000000000");

pub const REPO_ID: RuntimeID = rid!("[assembly:/repository/pro.repo].pc_repo");

/// Get a filename from a path as it would appear in the game file browser.
pub fn get_name(path: &str) -> String {
	if path.starts_with("[") {
		if let Some((_, inner, params, filetype)) = regex_captures!(r"^\[(.*)\](?:\((.*)\))?(\..*)?$", path) {
			let params = (!params.is_empty()).then_some(params);
			let filetype = (!filetype.is_empty()).then_some(filetype);

			let inner_name = get_name(inner);
			let type_str = filetype.map(|ft| ft.replace(".pc_", ".")).unwrap_or_default();
			let name = format!(
				"[{}]{}{}",
				inner_name,
				params.map(|p| format!("({})", p)).unwrap_or_default(),
				type_str
			);

			if name.ends_with(&format!("]{}{}", type_str, type_str)) {
				if let Some((_, name)) = regex_captures!(r"^\[(.*)\]\..*$", &name) {
					return name.into();
				}
			} else if Regex::new(&format!(
				r"^\[.*{}\]\(.*\){}$",
				regex::escape(&type_str),
				regex::escape(&type_str)
			))
			.unwrap()
			.is_match(&name)
			{
				if let Some((_, name)) = regex_captures!(r"^\[(.*)\]\(.*\)..*$", &name) {
					return format!("[{}]({})", name, params.unwrap_or(""));
				}
			} else if [".wwisebank", ".gfx", ".wes"]
				.iter()
				.any(|a| name.ends_with(&format!("]{})", a)))
			{
				if let Some((_, name)) = regex_captures!(r"^\[(.*)\]\..*$", &name) {
					return name.into();
				}
			} else if [".class", ".aspect", ".brick", ".entity", ".entitytemplate"]
				.iter()
				.any(|ty| name.ends_with(&format!("{}].entitytype", ty)))
			{
				if let Some((_, name)) = regex_captures!(r"^\[(.*)\]\..*$", &name) {
					return name.into();
				}
			} else if [".class", ".aspect", ".brick", ".entity", ".entitytemplate"]
				.iter()
				.any(|ty| name.ends_with(&format!("{}].entityblueprint", ty)))
				&& let Some((_, name)) = regex_captures!(r"^\[(.*)\]\..*$", &name)
			{
				return format!("{} (blueprint)", name);
			}

			name
		} else {
			path.into()
		}
	} else {
		path.split('/').next_back().unwrap_or("").into()
	}
}

impl std::fmt::Display for SearchQuery {
	fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Raw(query) => write!(f, "\"{query}\""),
			Self::Simple(query) => write!(f, "'{query}'"),
			Self::Regex(query) => write!(f, "/{query}/")
		}
	}
}

impl SearchQuery {
	#[try_fn]
	fn parse_simple(query: &str) -> Result<Vec<String>> {
		let mut needles = vec![String::new()];
		let mut quote = false;
		let mut escape = false;
		for chr in query.chars() {
			if chr == '\\' && !escape {
				escape = true;
			} else {
				match chr {
					'"' if !escape => {
						quote = !quote;
					}

					' ' if !quote => {
						if !needles.last().unwrap().is_empty() {
							needles.push(String::new());
						}
					}

					chr => {
						let last = needles.last_mut().unwrap();
						if escape && chr != '"' && chr != '\\' {
							last.push('\\');
						}
						last.push(chr);
					}
				}

				escape = false;
			}
		}

		if quote {
			bail!("Unclosed double-quoted query component");
		}

		if escape {
			needles.last_mut().unwrap().push('\\');
		}

		needles
	}

	/// Compile the search query to a [`CompiledSearchQuery`] capable of testing strings for matches.
	#[try_fn]
	pub fn compile(&self) -> Result<CompiledSearchQuery> {
		match self {
			Self::Raw(needle) => CompiledSearchQuery(CompiledSearchQueryInner::Raw(
				memchr::memmem::Finder::new(needle).into_owned()
			)),

			Self::Simple(query) => CompiledSearchQuery(CompiledSearchQueryInner::Simple(
				aho_corasick::AhoCorasick::new(Self::parse_simple(query)?)?
			)),

			Self::Regex(pattern) => {
				CompiledSearchQuery(CompiledSearchQueryInner::Regex(regex::bytes::Regex::new(pattern)?))
			}
		}
	}

	/// Compile the search query to a [`SearchQueryPattern`] capable of creating [`SearchQueryMatcher`]s to test streams for matches.
	#[try_fn]
	pub fn pattern(&self) -> Result<SearchQueryPattern> {
		match self {
			Self::Raw(needle) => SearchQueryPattern(SearchQueryPatternInner::Regex(
				regex_automata::dfa::dense::DFA::new(&regex::escape(needle))?
			)),

			Self::Simple(query) => SearchQueryPattern(SearchQueryPatternInner::MultiRegex(
				Self::parse_simple(query)?
					.into_iter()
					.map(|needle| regex_automata::dfa::dense::DFA::new(&regex::escape(&needle)).map_err(Box::new))
					.collect::<Result<_, _>>()?
			)),

			Self::Regex(pattern) => SearchQueryPattern(SearchQueryPatternInner::Regex(
				regex_automata::dfa::dense::DFA::new(pattern)?
			))
		}
	}
}

pub struct CompiledSearchQuery(CompiledSearchQueryInner);

enum CompiledSearchQueryInner {
	Raw(memchr::memmem::Finder<'static>),
	Simple(aho_corasick::AhoCorasick),
	Regex(regex::bytes::Regex)
}

impl CompiledSearchQueryInner {
	pub fn is_match(&self, haystack: impl AsRef<[u8]>) -> bool {
		let haystack = haystack.as_ref();
		match self {
			Self::Raw(finder) => finder.find(haystack).is_some(),

			Self::Simple(searcher) => {
				let mut matched = vec![false; searcher.patterns_len()];
				for mat in searcher.find_iter(haystack) {
					matched[mat.pattern()] = true;
				}
				matched.into_iter().all(|x| x)
			}

			Self::Regex(regex) => regex.is_match(haystack)
		}
	}
}

impl CompiledSearchQuery {
	/// Test if the query matches the given haystack.
	pub fn is_match(&self, haystack: impl AsRef<[u8]>) -> bool {
		self.0.is_match(haystack)
	}
}

pub struct SearchQueryPattern(SearchQueryPatternInner);

enum SearchQueryPatternInner {
	Regex(regex_automata::dfa::dense::DFA<Vec<u32>>),
	MultiRegex(Vec<regex_automata::dfa::dense::DFA<Vec<u32>>>)
}

impl SearchQueryPattern {
	pub fn matcher<'a>(&'a self) -> Result<SearchQueryMatcher<'a>> {
		Ok(SearchQueryMatcher(match &self.0 {
			SearchQueryPatternInner::Regex(automaton) => SearchQueryMatcherInner::Regex {
				automaton,
				state: automaton.start_state_forward(&regex_automata::Input::new(""))?,
				matched: false
			},

			SearchQueryPatternInner::MultiRegex(automata) => SearchQueryMatcherInner::And {
				matchers: automata
					.iter()
					.map(|automaton| {
						anyhow::Ok((
							SearchQueryMatcherInner::Regex {
								automaton,
								state: automaton.start_state_forward(&regex_automata::Input::new(""))?,
								matched: false
							},
							false
						))
					})
					.collect::<Result<_>>()?
			}
		}))
	}
}

/// A matcher for testing whether an arbitrary stream of input matches a query.
/// Implements std::io::Write to allow feeding input to the matcher; you can test at any point whether the query has matched with [`Self::matched`].
/// Will throw an I/O error from Write upon matching (or failing to match, if the query can reach a dead state) the query, to allow short-circuiting.
pub struct SearchQueryMatcher<'a>(SearchQueryMatcherInner<'a>);

enum SearchQueryMatcherInner<'a> {
	Regex {
		automaton: &'a regex_automata::dfa::dense::DFA<Vec<u32>>,
		state: regex_automata::util::primitives::StateID,
		matched: bool
	},

	And {
		matchers: Vec<(SearchQueryMatcherInner<'a>, bool)>
	}
}

impl<'a> SearchQueryMatcher<'a> {
	pub fn matched(&self) -> bool {
		self.0.matched()
	}
}

impl<'a> std::io::Write for SearchQueryMatcher<'a> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		self.0.write(buf)
	}

	fn flush(&mut self) -> std::io::Result<()> {
		self.0.flush()
	}
}

impl<'a> SearchQueryMatcherInner<'a> {
	pub fn matched(&self) -> bool {
		match self {
			Self::Regex { matched, .. } => *matched,
			Self::And { matchers } => matchers.iter().all(|(x, _)| x.matched())
		}
	}
}

impl<'a> std::io::Write for SearchQueryMatcherInner<'a> {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		match self {
			Self::Regex {
				automaton,
				state,
				matched
			} => {
				for &byte in buf {
					// SAFETY: The state is initialized to a valid start state by SearchQueryPattern::matcher and only ever updated using the automaton's transition function.
					*state = unsafe { automaton.next_state_unchecked(*state, byte) };
					if automaton.is_match_state(*state) {
						*matched = true;
						return Err(std::io::Error::other("pattern matched"));
					} else if automaton.is_dead_state(*state) {
						return Err(std::io::Error::other("pattern not matched"));
					}
				}

				Ok(buf.len())
			}

			Self::And { matchers } => {
				for (matcher, finished) in matchers.iter_mut() {
					if !*finished && matcher.write(buf).is_err() {
						*finished = true;
					}
				}

				if matchers.iter().all(|(matcher, _)| matcher.matched()) {
					return Err(std::io::Error::other("pattern matched"));
				}

				if matchers
					.iter()
					.any(|(matcher, finished)| *finished && !matcher.matched())
				{
					return Err(std::io::Error::other("pattern not matched"));
				}

				Ok(buf.len())
			}
		}
	}

	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

#[try_fn]
pub async fn open_file(app: &AppHandle, path: impl AsRef<Path>) -> Result<()> {
	let path = path.as_ref();

	let task = start_task(
		app,
		format!(
			"Opening {}",
			path.file_name().context("No file name")?.to_string_lossy()
		)
	)?;

	#[try_fn]
	async fn open_file_inner(app: &AppHandle, path: &Path) -> Result<()> {
		let app_state = app.state::<AppState>();

		let mut existing = None;
		for id in app_state.editor_states.keys().await {
			if let Some(editor) = app_state.editor_states.get(&id).await
				&& let Some(file) = editor.file.as_ref()
				&& file == path
			{
				existing = Some(id);
			}
		}

		if let Some(existing) = existing {
			send_request(
				app,
				Request::Tab(TabRequest {
					tab: existing,
					data: TabRequestData::Select
				})
			)?;
		} else {
			let extension = path
				.file_name()
				.context("No file name")?
				.to_string_lossy()
				.split('.')
				.skip(1)
				.collect_vec()
				.join(".");

			match extension.as_ref() {
				"entity.json" => {
					let id = Uuid::new_v4();

					let mut entity: Entity =
						from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity")?;

					// Normalise comments to form used by GlacierKit (single comment for each entity)
					let mut comments: Vec<CommentEntity> = vec![];
					for comment in entity.comments {
						if let Some(x) = comments.iter_mut().find(|x| x.parent == comment.parent) {
							x.text = eco_format!("{}\n\n{}", x.text, comment.text);
						} else {
							comments.push(CommentEntity {
								parent: comment.parent,
								name: "Notes".into(),
								text: comment.text
							});
						}
					}
					entity.comments = comments;

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::QNEntity {
									entity: entity.into(),
									settings: Default::default()
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::QNEntity
							}
						})
					)?;
				}

				"entity.patch.json" => {
					let id = Uuid::new_v4();

					if let Some(game) = app_state.game.load().as_ref() {
						let patch: Patch =
							from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity")?;

						let base = if let Some(project) = app_state.project.load().as_ref()
							&& let Ok(relative_file) = path.relative_to(&project.path)
							&& let Some(deploy_result) = project.deploy.result.read().as_ref()
						{
							if let Some(temp_states) =
								deploy_result.resource_states.get(&patch.factory).filter(|states| {
									states.iter().any(|(attribution, _)| {
										attribution.as_ref().is_some_and(|attribution| {
											attribution.source == relative_file
												&& attribution.script_identifier.is_none()
										})
									})
								})
								&& let Some(tblu_states) =
									deploy_result.resource_states.get(&patch.blueprint).filter(|states| {
										states.iter().any(|(attribution, _)| {
											attribution.as_ref().is_some_and(|attribution| {
												attribution.source == relative_file
													&& attribution.script_identifier.is_none()
											})
										})
									})
								&& let Some(temp_pos) = temp_states.iter().position(|(attribution, _)| {
									attribution.as_ref().is_some_and(|attribution| {
										attribution.source == relative_file && attribution.script_identifier.is_none()
									})
								})
								&& let Some(tblu_pos) = tblu_states.iter().position(|(attribution, _)| {
									attribution.as_ref().is_some_and(|attribution| {
										attribution.source == relative_file && attribution.script_identifier.is_none()
									})
								})
								&& temp_pos > 0
								&& let Some((Some(_), temp_prev)) = temp_states.get(temp_pos - 1)
								&& tblu_pos > 0
								&& let Some((Some(_), tblu_prev)) = tblu_states.get(tblu_pos - 1)
							{
								macro_rules! impl_game {
									($ty:ty) => {{
										let factory = glacier_bin1::deserialize::<$ty>(&temp_prev.data)?;
										let blueprint = glacier_bin1::deserialize(&tblu_prev.data)?;

										Entity::from_game(
											&factory,
											&temp_prev.metadata,
											&blueprint,
											&tblu_prev.metadata,
											false
										)
										.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
									}};
								}

								let entity = match game.version() {
									GlacierGame::H1 => impl_game!(glacier_bin1::game::h1::STemplateEntity),
									GlacierGame::H2 => impl_game!(glacier_bin1::game::h2::STemplateEntityFactory),
									GlacierGame::H3 => impl_game!(glacier_bin1::game::h3::STemplateEntityFactory),
									GlacierGame::FL => impl_game!(glacier_bin1::game::fl::STemplateEntityFactory)
								};

								entity.into()
							} else if game.resource_exists(patch.factory) {
								game.extract_entity(patch.factory)?
							} else {
								send_request(
									app,
									Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
								)?;

								send_notification(
									app,
									Notification {
										kind: NotificationKind::Error,
										title: "Unknown resource".into(),
										subtitle: "The patch is for a custom entity but is not included in the \
										           current deploy configuration."
											.into()
									}
								)?;

								return Ok(());
							}
						} else {
							if game.resource_exists(patch.factory) {
								game.extract_entity(patch.factory)?
							} else {
								send_request(
									app,
									Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
								)?;

								send_notification(
									app,
									Notification {
										kind: NotificationKind::Error,
										title: "Unknown resource".into(),
										subtitle: "SMF integration is disabled and the entity to patch can't be found \
										           in the game files."
											.into()
									}
								)?;

								return Ok(());
							}
						};

						let mut entity = (*base).to_owned();

						apply_patch(&mut entity, patch, |_| {}).map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;

						// Normalise comments to form used by GlacierKit (single comment for each entity)
						let mut comments: Vec<CommentEntity> = vec![];
						for comment in entity.comments {
							if let Some(x) = comments.iter_mut().find(|x| x.parent == comment.parent) {
								x.text = eco_format!("{}\n\n{}", x.text, comment.text);
							} else {
								comments.push(CommentEntity {
									parent: comment.parent,
									name: "Notes".into(),
									text: comment.text
								});
							}
						}
						entity.comments = comments;

						app_state
							.editor_states
							.insert(
								id.to_owned(),
								EditorState {
									file: Some(path.to_owned()),
									data: EditorData::QNPatch {
										base,
										current: entity.into(),
										settings: Default::default()
									},
									..Default::default()
								}
							)
							.await;

						send_request(
							app,
							Request::Tab(TabRequest {
								tab: id,
								data: TabRequestData::Create {
									name: path.file_name().context("No file name")?.to_string_lossy().into(),
									editor_type: EditorType::QNPatch
								}
							})
						)?;
					} else {
						send_request(
							app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
						)?;

						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "No game selected".into(),
								subtitle: "You can't open patch files without a copy of the game selected.".into()
							}
						)?;
					}
				}

				"json" | "JSON" => {
					let id = Uuid::new_v4();

					let file_type = if path.file_name().context("No file name")?.to_string_lossy() == "manifest.json" {
						TextFileType::ManifestJson
					} else {
						TextFileType::Json
					};

					let content = fs::read_to_string(path)
						.context("Couldn't read file")?
						.replace("\r\n", "\n");

					let content = format_json(content.to_owned()).unwrap_or(content);

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Text {
									content,
									file_type: file_type.to_owned()
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Text { file_type }
							}
						})
					)?;
				}

				"xml" | "XMLB.patch.xml" => {
					let id = Uuid::new_v4();

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Text {
									content: fs::read_to_string(path)
										.context("Couldn't read file")?
										.replace("\r\n", "\n"),
									file_type: TextFileType::Xml
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Text {
									file_type: TextFileType::Xml
								}
							}
						})
					)?;
				}

				"behavior.txt" | "txt" => {
					let id = Uuid::new_v4();

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Text {
									content: fs::read_to_string(path)
										.context("Couldn't read file")?
										.replace("\r\n", "\n"),
									file_type: TextFileType::PlainText
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Text {
									file_type: TextFileType::PlainText
								}
							}
						})
					)?;
				}

				"md" => {
					let id = Uuid::new_v4();

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Text {
									content: fs::read_to_string(path)
										.context("Couldn't read file")?
										.replace("\r\n", "\n"),
									file_type: TextFileType::Markdown
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Text {
									file_type: TextFileType::Markdown
								}
							}
						})
					)?;
				}

				"repository.json" => {
					let id = Uuid::new_v4();

					if let Some(game) = app_state.game.load().as_ref()
						&& let Some(repo) = game.repository()
					{
						let mut repository = to_value(
							repo.iter()
								.cloned()
								.map(|x| (x.id, x.data))
								.collect::<IndexMap<Uuid, IndexMap<String, Value>>>()
						)?;

						let base = to_value(game.repository())?;

						let patch: Value =
							from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid JSON")?;

						json_patch::merge(&mut repository, &patch);

						let repository = from_value::<IndexMap<Uuid, IndexMap<String, Value>>>(repository)?
							.into_iter()
							.map(|(id, data)| RepositoryItem { id, data })
							.collect();

						app_state
							.editor_states
							.insert(
								id.to_owned(),
								EditorState {
									file: Some(path.to_owned()),
									data: EditorData::RepositoryPatch {
										base: from_value(base)?,
										current: repository,
										patch_type: JsonPatchType::MergePatch
									},
									..Default::default()
								}
							)
							.await;

						send_request(
							app,
							Request::Tab(TabRequest {
								tab: id,
								data: TabRequestData::Create {
									name: path.file_name().context("No file name")?.to_string_lossy().into(),
									editor_type: EditorType::RepositoryPatch {
										patch_type: JsonPatchType::MergePatch
									}
								}
							})
						)?;
					} else {
						send_request(
							app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
						)?;

						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "No game selected".into(),
								subtitle: "You can't open repository patch files without a copy of a supported game \
								           selected."
									.into()
							}
						)?;
					}
				}

				"unlockables.json" => {
					let id = Uuid::new_v4();

					if let Some(game) = app_state.game.load().as_ref() {
						let mut unlockables = to_value(
							from_str::<Vec<UnlockableItem>>(&glacier_bin1::deserialize::<EcoString>(
								&game.extract_latest_resource(game.unlockables_id())?.1
							)?)?
							.into_iter()
							.map(|x| {
								(
									x.data
										.get("Id")
										.expect("Unlockable did not have Id")
										.as_str()
										.expect("Id was not string")
										.to_owned(),
									{
										let mut y = IndexMap::new();
										y.insert("Guid".into(), to_value(x.id).unwrap());
										y.extend(x.data.into_iter().filter(|(key, _)| key != "Id"));
										y
									}
								)
							})
							.collect::<IndexMap<String, IndexMap<String, Value>>>()
						)?;

						let base = from_str::<Value>(&glacier_bin1::deserialize::<EcoString>(
							&game.extract_latest_resource(game.unlockables_id())?.1
						)?)?;

						let patch: Value =
							from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid JSON")?;

						json_patch::merge(&mut unlockables, &patch);

						let unlockables = from_value::<IndexMap<String, IndexMap<String, Value>>>(unlockables)?
							.into_iter()
							.map(|(id, data)| UnlockableItem {
								id: data
									.get("Guid")
									.expect("No Guid on unlockable item")
									.as_str()
									.expect("Guid was not string")
									.try_into()
									.expect("Guid was not valid UUID"),
								data: {
									let mut y = IndexMap::new();
									y.insert("Id".into(), Value::String(id));
									y.extend(data.into_iter().filter(|(key, _)| key != "Guid"));
									y
								}
							})
							.collect();

						app_state
							.editor_states
							.insert(
								id.to_owned(),
								EditorState {
									file: Some(path.to_owned()),
									data: EditorData::UnlockablesPatch {
										base: from_value(base)?,
										current: unlockables,
										patch_type: JsonPatchType::MergePatch
									},
									..Default::default()
								}
							)
							.await;

						send_request(
							app,
							Request::Tab(TabRequest {
								tab: id,
								data: TabRequestData::Create {
									name: path.file_name().context("No file name")?.to_string_lossy().into(),
									editor_type: EditorType::UnlockablesPatch {
										patch_type: JsonPatchType::MergePatch
									}
								}
							})
						)?;
					} else {
						send_request(
							app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
						)?;

						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "No game selected".into(),
								subtitle: "You can't open patch files without a copy of the game selected.".into()
							}
						)?;
					}
				}

				"JSON.patch.json" => {
					let id = Uuid::new_v4();

					let file: Value =
						from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid patch")?;

					if let Some(game) = app_state.game.load().as_ref() {
						match game.resource_type(
							file.get("id")
								.context("Patch had no id key")?
								.as_str()
								.context("id key was not string")?
								.parse::<RuntimeID>()
								.context("id key was invalid")?
						) {
							Some(ty) if ty == resource_type!("REPO") => {
								if let Some(repo) = game.repository() {
									let mut repository =
										to_value(repo.iter().cloned().map(|x| (x.id, x.data)).collect::<IndexMap<
											Uuid,
											IndexMap<String, Value>
										>>(
										))?;

									let base = to_value(repo)?;

									let patch = from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
										.context("Invalid JSON")?;

									let patch = patch.get("patch").context("Patch had no patch key")?;

									json_patch::patch(
										&mut repository,
										&from_value::<Vec<json_patch::PatchOperation>>(patch.to_owned())
											.context("Invalid JSON patch")?
									)?;

									let repository = from_value::<IndexMap<Uuid, IndexMap<String, Value>>>(repository)?
										.into_iter()
										.map(|(id, data)| RepositoryItem { id, data })
										.collect();

									app_state
										.editor_states
										.insert(
											id.to_owned(),
											EditorState {
												file: Some(path.to_owned()),
												data: EditorData::RepositoryPatch {
													base: from_value(base)?,
													current: repository,
													patch_type: JsonPatchType::JsonPatch
												},
												..Default::default()
											}
										)
										.await;

									send_request(
										app,
										Request::Tab(TabRequest {
											tab: id,
											data: TabRequestData::Create {
												name: path
													.file_name()
													.context("No file name")?
													.to_string_lossy()
													.into(),
												editor_type: EditorType::RepositoryPatch {
													patch_type: JsonPatchType::JsonPatch
												}
											}
										})
									)?;
								} else {
									send_request(
										app,
										Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select {
											path: None
										}))
									)?;

									send_notification(
										app,
										Notification {
											kind: NotificationKind::Error,
											title: "No game selected".into(),
											subtitle: "You can't open repository patch files without a copy of a \
											           supported game selected."
												.into()
										}
									)?;
								}
							}

							Some(ty) if ty == resource_type!("ORES") => {
								let id = Uuid::new_v4();

								let mut unlockables = to_value(
									from_str::<Vec<UnlockableItem>>(&glacier_bin1::deserialize::<EcoString>(
										&game.extract_latest_resource(game.unlockables_id())?.1
									)?)?
									.into_iter()
									.map(|x| {
										(
											x.data
												.get("Id")
												.expect("Unlockable did not have Id")
												.as_str()
												.expect("Id was not string")
												.to_owned(),
											{
												let mut y = IndexMap::new();
												y.insert("Guid".into(), to_value(x.id).unwrap());
												y.extend(x.data.into_iter().filter(|(key, _)| key != "Id"));
												y
											}
										)
									})
									.collect::<IndexMap<String, IndexMap<String, Value>>>()
								)?;

								let base = from_str::<Value>(&glacier_bin1::deserialize::<EcoString>(
									&game.extract_latest_resource(game.unlockables_id())?.1
								)?)?;

								let patch = from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
									.context("Invalid JSON")?;

								let patch = patch.get("patch").context("Patch had no patch key")?;

								json_patch::patch(
									&mut unlockables,
									&from_value::<Vec<json_patch::PatchOperation>>(patch.to_owned())
										.context("Invalid JSON patch")?
								)?;

								let unlockables = from_value::<IndexMap<String, IndexMap<String, Value>>>(unlockables)?
									.into_iter()
									.map(|(id, data)| UnlockableItem {
										id: data
											.get("Guid")
											.expect("No Guid on unlockable item")
											.as_str()
											.expect("Guid was not string")
											.try_into()
											.expect("Guid was not valid UUID"),
										data: {
											let mut y = IndexMap::new();
											y.insert("Id".into(), Value::String(id));
											y.extend(data.into_iter().filter(|(key, _)| key != "Guid"));
											y
										}
									})
									.collect();

								app_state
									.editor_states
									.insert(
										id.to_owned(),
										EditorState {
											file: Some(path.to_owned()),
											data: EditorData::UnlockablesPatch {
												base: from_value(base)?,
												current: unlockables,
												patch_type: JsonPatchType::JsonPatch
											},
											..Default::default()
										}
									)
									.await;

								send_request(
									app,
									Request::Tab(TabRequest {
										tab: id,
										data: TabRequestData::Create {
											name: path.file_name().context("No file name")?.to_string_lossy().into(),
											editor_type: EditorType::UnlockablesPatch {
												patch_type: JsonPatchType::JsonPatch
											}
										}
									})
								)?;
							}

							_ => {
								let content = fs::read_to_string(path)
									.context("Couldn't read file")?
									.replace("\r\n", "\n");

								let content = format_json(content.to_owned()).unwrap_or(content);

								app_state
									.editor_states
									.insert(
										id.to_owned(),
										EditorState {
											file: Some(path.to_owned()),
											data: EditorData::Text {
												content,
												file_type: TextFileType::Json
											},
											..Default::default()
										}
									)
									.await;

								send_request(
									app,
									Request::Tab(TabRequest {
										tab: id,
										data: TabRequestData::Create {
											name: path.file_name().context("No file name")?.to_string_lossy().into(),
											editor_type: EditorType::Text {
												file_type: TextFileType::Json
											}
										}
									})
								)?;
							}
						}
					} else {
						send_request(
							app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
						)?;

						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "No game selected".into(),
								subtitle: "You can't open patch files without a copy of the game selected.".into()
							}
						)?;
					}
				}

				extension if extension.ends_with(".json") => {
					let id = Uuid::new_v4();

					let content = fs::read_to_string(path)
						.context("Couldn't read file")?
						.replace("\r\n", "\n");

					let content = format_json(content.to_owned()).unwrap_or(content);

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Text {
									content,
									file_type: TextFileType::Json
								},
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Text {
									file_type: TextFileType::Json
								}
							}
						})
					)?;
				}

				_ => {
					// Unsupported extension

					let id = Uuid::new_v4();

					app_state
						.editor_states
						.insert(
							id.to_owned(),
							EditorState {
								file: Some(path.to_owned()),
								data: EditorData::Nil,
								..Default::default()
							}
						)
						.await;

					send_request(
						app,
						Request::Tab(TabRequest {
							tab: id,
							data: TabRequestData::Create {
								name: path.file_name().context("No file name")?.to_string_lossy().into(),
								editor_type: EditorType::Nil
							}
						})
					)?;
				}
			}
		}
	}

	if let Err(e) = open_file_inner(app, path).await {
		send_request(
			app,
			Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
		)?;

		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "Couldn't open file".into(),
				subtitle: format!("{e:#}")
			}
		)?;
	}

	finish_task(app, task)?;
}

#[try_fn]
#[context("Couldn't initialise app")]
pub async fn initialise_app(app: &AppHandle) -> Result<()> {
	let app_settings = app.state::<AppSettings>();
	let app_state = app.state::<AppState>();

	send_request(
		app,
		Request::Tool(ToolRequest::Settings(SettingsRequest::Initialise {
			game_installs: app_state
				.game_installs
				.iter()
				.cloned()
				.map(Ok)
				.chain(
					app_settings
						.settings()
						.custom_game_paths
						.iter()
						.map(custom_game_install)
				)
				.collect::<Result<_>>()?,
			settings: (**app_settings.settings()).to_owned()
		}))
	)?;

	let res = tokio::spawn({
		let app = app.clone();
		async move {
			let task = start_task(&app, "Acquiring latest hash list")?;

			let app_data_dir = app.path().app_data_dir().context("Couldn't get data dir")?;

			let app_state = app.state::<AppState>();
			let current_version = app_state
				.sweet_hash_list
				.load()
				.as_ref()
				.and_then(|x| x.version)
				.unwrap_or(0);

			if let Ok(data) = reqwest::get(TONYTOOLS_HASH_LIST_VERSION_ENDPOINT).await
				&& let Ok(data) = data.text().await
				&& let Ok(data) = from_str::<Value>(&data)
			{
				let new_version = data
					.get("version")
					.context("No version key in online version data")?
					.as_u64()
					.context("Online hash list version wasn't a number")? as u32;

				if current_version < new_version
					&& let Ok(data) = reqwest::get(TONYTOOLS_HASH_LIST_ENDPOINT).await
					&& let Ok(data) = data.bytes().await
				{
					let sweet_hash_list = SweetHashList::load(&data).map_err(|x| anyhow!("TonyTools error: {x:?}"))?;

					fs::write(app_data_dir.join("sweet_hash_list.g2sw"), data)?;

					app_state.sweet_hash_list.store(Some(sweet_hash_list.into()));
				}
			}

			finish_task(&app, task)?;

			anyhow::Ok(())
		}
	});

	load_game_files(app).await?;
	res.await??;

	let token_invalid = if let Some(token) = &app_settings.settings().github.token
		&& let Ok(res) = octocrab::OctocrabBuilder::new()
			.oauth(octocrab::auth::OAuth {
				access_token: token.to_owned().into(),
				token_type: "bearer".into(),
				expires_in: None,
				refresh_token: None,
				refresh_token_expires_in: None,
				scope: vec!["repo".into(), "workflow".into()]
			})
			.build()?
			._get("/user")
			.await
	{
		let scopes: Vec<String> = res
			.headers()
			.get("x-oauth-scopes")
			.and_then(|val| val.to_str().ok())
			.map(|s| {
				s.split(',')
					.map(|scope| scope.trim().to_string())
					.filter(|scope| !scope.is_empty())
					.collect()
			})
			.unwrap_or_default();

		!["repo", "workflow"].iter().all(|x| scopes.iter().any(|y| y == x))
	} else {
		false
	};

	if token_invalid {
		app_settings.set_github(GitHubSettings { token: None })?;
	}

	let selected_install_info = app_state
		.game
		.load()
		.as_ref()
		.map(|x| {
			let install = x.install();
			format!("{:?}-{:?}", install.version, install.platform)
		})
		.unwrap_or("None".into());

	app.track_event(
		"App initialised",
		Some(serde_json::json!({
			"game_installs": app_state.game_installs.len(),
			"colourblind_mode": app_settings.settings().colourblind_mode,
			"editor_connection": app_settings.settings().editor_connection,
			"smf_integration": app_settings.settings().smf_integration,
			"selected_install": selected_install_info
		}))
	)
	.unwrap();

	if app
		.path()
		.app_log_dir()
		.context("Couldn't get log dir")?
		.join("..")
		.join("last_panic.txt")
		.exists()
	{
		send_request(app, Request::Global(GlobalRequest::NotifyLastPanic))?;
	}

	if let Ok(req) = reqwest::get("https://hitman-resources.atampy25.workers.dev/glacierkit/dynamics.json").await {
		send_request(
			app,
			Request::Global(GlobalRequest::InitialiseDynamics {
				dynamics: req.json().await.context("Couldn't deserialise dynamics response")?,
				seen_announcements: app_settings.settings().seen_announcements.to_owned()
			})
		)?;
	}

	let app = app.clone();
	async_runtime::spawn(async move {
		let mut interval = tokio::time::interval(Duration::from_secs(10));

		loop {
			interval.tick().await;

			// Attempt to connect every 10 seconds
			if app.state::<AppSettings>().settings().editor_connection
				&& !app.state::<AppState>().editor_connection.is_connected().await
				&& TcpStream::connect("localhost:46735").await.is_ok()
			{
				let _ = app.state::<AppState>().editor_connection.connect().await;
			}
		}
	});
}

#[try_fn]
#[context("Couldn't load game files")]
pub async fn load_game_files(app: &AppHandle) -> Result<()> {
	let app_state = app.state::<AppState>();
	let app_settings = app.state::<AppSettings>();

	if let Some(path) = app_settings.settings().game_path.as_ref() {
		app_state
			.game
			.store(Some(DynGameFiles::new_arc(VanillaGame::load(app, path)?).into()));
	} else {
		app_state.game.store(None);
	}

	send_request(
		app,
		Request::Tool(ToolRequest::GameBrowser(GameBrowserRequest::SetEnabled {
			enabled: app_state.game.load().is_some()
		}))
	)?;

	send_request(
		app,
		Request::Tool(ToolRequest::ContentSearch(ContentSearchRequest::SetEnabled {
			enabled: app_state.game.load().is_some()
		}))
	)?;

	send_request(
		app,
		Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetModsInfo {
			github_logged_in: app_settings.settings().github.token.is_some(),
			mods: if let Some(game) = app_state.game.load().as_ref()
				&& let Some(smf_path) = crate::git::get_smf_path(game.install())?
			{
				fs::read_dir(smf_path.join("Mods"))?
					.into_iter()
					.filter_map(|x| x.ok())
					.filter(|x| x.file_type().is_ok_and(|x| x.is_dir()))
					.map(|x| {
						Ok((
							EcoString::from(x.file_name().to_string_lossy())
								.try_into()
								.map_err(|e: &str| anyhow!(e))?,
							serde_json::from_slice::<simple_mod_framework_types::Manifest>(&fs::read(
								x.path().join("manifest.json")
							)?)?
							.name
							.loc("en")
							.to_string(),
							x.path().to_owned()
						))
					})
					.collect::<Result<Vec<_>>>()?
					.into_iter()
					.sorted_by_key(|(_, _, path)| {
						path.metadata()
							.and_then(|x| x.modified())
							.unwrap_or(std::time::SystemTime::UNIX_EPOCH)
					})
					.rev()
					.take(5)
					.collect()
			} else {
				vec![]
			}
		}))
	)?;

	send_request(
		app,
		Request::Global(GlobalRequest::SetGameVersion {
			version: app_state.game.load().as_ref().map(|x| x.version()),
			enums: {
				let empty = HashMap::<_, _, rapidhash::fast::RandomState>::default();
				match app_state.game.load().as_ref().map(|x| x.version()) {
					Some(GlacierGame::H1) => glacier_bin1::game::h1::VARIANT_TYPES.values(),
					Some(GlacierGame::H2) => glacier_bin1::game::h2::VARIANT_TYPES.values(),
					Some(GlacierGame::H3) => glacier_bin1::game::h3::VARIANT_TYPES.values(),
					Some(GlacierGame::FL) => glacier_bin1::game::fl::VARIANT_TYPES.values(),
					None => empty.values()
				}
				.filter_map(|(ty, _, variants)| {
					variants.map(|variants| {
						(
							(*ty).to_owned(),
							variants
								.iter()
								.map(|(_, variant_name, _)| (*variant_name).to_owned())
								.collect::<Vec<_>>()
						)
					})
				})
				.collect()
			},
			classes: {
				let empty = HashMap::<_, _, rapidhash::fast::RandomState>::default();
				match app_state.game.load().as_ref().map(|x| x.version()) {
					Some(GlacierGame::H1) => glacier_bin1::game::h1::VARIANT_TYPES.values(),
					Some(GlacierGame::H2) => glacier_bin1::game::h2::VARIANT_TYPES.values(),
					Some(GlacierGame::H3) => glacier_bin1::game::h3::VARIANT_TYPES.values(),
					Some(GlacierGame::FL) => glacier_bin1::game::fl::VARIANT_TYPES.values(),
					None => empty.values()
				}
				.filter(|(_, _, enum_variants)| enum_variants.is_none())
				.filter_map(|(ty, shape, _)| {
					shape
						.and_then(|shape| {
							serde_json::from_str::<Value>(&facet_json_schema::schema_for_shape(shape)).ok()
						})
						.map(|schema| ((*ty).to_owned(), schema))
				})
				.collect()
			}
		})
	)?;

	if let Some(game) = app_state.game.load().as_ref() {
		let task = start_task(app, "Refreshing editors")?;

		for editor in app_state.editor_states.keys().await {
			if let Some(editor) = app_state.editor_states.get(&editor).await
				&& let EditorData::ResourceOverview { hash } = editor.data
			{
				let task = start_task(app, format!("Refreshing resource overview for {}", hash))?;

				match initialise_resource_overview(app, &app_state, editor.key().to_owned(), hash, game).await {
					Ok(_) => {}
					Err(e) => {
						let (filetype, size, chunk_patch, deps) = game.extract_latest_overview_info(hash)?;

						send_request(
							app,
							Request::Editor(EditorRequest {
								editor: editor.key().to_owned(),
								data: EditorRequestData::ResourceOverview(ResourceOverviewRequest::Initialise {
									hash: Hash(hash),
									filetype: filetype.into(),
									chunk_patch,
									size,
									path_or_hint: hash.get_path_or_hint(),
									dependencies: deps
										.into_par_iter()
										.map(|dep| {
											(
												Hash(dep.id),
												game.resource_type(dep.id),
												dep.id.get_path_or_hint(),
												dep.flags
											)
										})
										.collect(),
									reverse_dependencies: game
										.resource_reverse_references(hash)
										.map(|hashes| {
											hashes
												.iter()
												.map(|&hash| {
													(
														Hash(hash),
														game.resource_type(hash).unwrap(),
														hash.get_path_or_hint()
													)
												})
												.collect()
										})
										.unwrap_or_default(),
									changelog: game.extract_resource_changelog(hash),
									data: ResourceOverviewData::Error {
										message: format!("{e:?}")
									},
									extract_kinds: get_extract_kinds(game, hash)?
										.into_iter()
										.map(|x| (x.to_string(), x))
										.collect()
								})
							})
						)?;
					}
				}

				finish_task(app, task)?;
			}
		}

		finish_task(app, task)?;
	}
}

/// Only available for entities, the repository and unlockables currently
#[try_fn]
#[context("Couldn't open {hash} in editor")]
pub async fn open_in_editor(app: &AppHandle, game: &impl GameFiles, hash: RuntimeID) -> Result<()> {
	let app_state = app.state::<AppState>();

	match game.resource_type(hash).context("Nonexistent resource")?.as_ref() {
		"TEMP" => {
			let task = start_task(app, format!("Loading entity {}", hash))?;

			let entity = game.extract_entity(hash)?.to_owned();

			let default_tab_name = format!(
				"{} ({})",
				entity
					.sub_entities
					.get(&entity.root_entity)
					.context("Root entity doesn't exist")?
					.name,
				hash.to_hash()
			);

			let tab_name = if let Some(path) = hash.get_path() {
				get_name(&path)
			} else if let Some(entry) = hash.get_info()
				&& let Some(hint) = entry.hint
			{
				format!("{} ({})", hint, hash.to_hash())
			} else {
				default_tab_name
			};

			let id = Uuid::new_v4();

			app_state
				.editor_states
				.insert(
					id.to_owned(),
					EditorState {
						file: None,
						data: EditorData::QNPatch {
							base: entity.clone(),
							current: entity,
							settings: Default::default()
						},
						..Default::default()
					}
				)
				.await;

			send_request(
				app,
				Request::Tab(TabRequest {
					tab: id,
					data: TabRequestData::Create {
						name: tab_name,
						editor_type: EditorType::QNPatch
					}
				})
			)?;

			finish_task(app, task)?;
		}

		"REPO" => {
			let task = start_task(app, "Loading repository")?;

			let id = Uuid::new_v4();

			let repository: Vec<RepositoryItem> =
				game.repository().to_owned().context("No repository present in game")?;

			app_state
				.editor_states
				.insert(
					id.to_owned(),
					EditorState {
						file: None,
						data: EditorData::RepositoryPatch {
							base: repository.to_owned(),
							current: repository,
							patch_type: JsonPatchType::MergePatch
						},
						..Default::default()
					}
				)
				.await;

			send_request(
				app,
				Request::Tab(TabRequest {
					tab: id,
					data: TabRequestData::Create {
						name: "pro.repo".into(),
						editor_type: EditorType::RepositoryPatch {
							patch_type: JsonPatchType::MergePatch
						}
					}
				})
			)?;

			finish_task(app, task)?;
		}

		"ORES" if hash == game.unlockables_id() => {
			let task = start_task(app, "Loading unlockables")?;

			let id = Uuid::new_v4();

			let unlockables: Vec<UnlockableItem> = from_str(&glacier_bin1::deserialize::<EcoString>(
				&game.extract_latest_resource(game.unlockables_id())?.1
			)?)?;

			app_state
				.editor_states
				.insert(
					id.to_owned(),
					EditorState {
						file: None,
						data: EditorData::UnlockablesPatch {
							base: unlockables.to_owned(),
							current: unlockables,
							patch_type: JsonPatchType::MergePatch
						},
						..Default::default()
					}
				)
				.await;

			send_request(
				app,
				Request::Tab(TabRequest {
					tab: id,
					data: TabRequestData::Create {
						name: "config.unlockables".into(),
						editor_type: EditorType::UnlockablesPatch {
							patch_type: JsonPatchType::MergePatch
						}
					}
				})
			)?;

			finish_task(app, task)?;
		}

		x => panic!("Opening {x} files in editor is not supported")
	}
}
