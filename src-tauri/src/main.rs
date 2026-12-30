// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Specta creates non snake case functions
#![allow(non_snake_case)]
#![feature(try_blocks)]
#![allow(clippy::type_complexity)]

pub mod bin1;
pub mod biome;
pub mod editor_connection;
pub mod entity;
pub mod event_handling;
pub mod game;
pub mod general;
pub mod geometry;
pub mod git;
pub mod intellisense;
pub mod model;
pub mod ores_repo;
pub mod project;
pub mod render;

use std::{
	backtrace::{Backtrace, BacktraceStatus},
	cell::Cell,
	fmt::Write,
	fs,
	path::PathBuf,
	pin::pin,
	sync::Arc,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH}
};

use anyhow::{Context, Error, Result, anyhow, bail};
use ecow::EcoString;
use fn_error_context::context;
use futures_util::StreamExt;
use glacier_commons::{game_detection::detect_installs, hash_list::HASH_LIST};
use indexmap::IndexMap;
use itertools::Itertools;
use json_patch::Patch;
use log::{LevelFilter, debug, info};
use notify::RecursiveMode;
use notify_debouncer_full::FileIdMap;
use quickentity_rs::{entity::Property, generate_patch, variant::Variant};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};
use tauri::{AppHandle, Emitter, Manager, async_runtime};
use tauri_plugin_aptabase::{EventTracker, InitOptions};
use tauri_plugin_dialog::DialogExt;
use tonytools::sweet::hashlist::SweetHashList;
use tryvial::try_fn;
use uuid::Uuid;
use velcro::vec;
use walkdir::WalkDir;

use crate::{
	biome::{format_json, to_string_clear},
	editor_connection::EditorConnection,
	entity::get_diff_info,
	event_handling::{
		repository_patch::handle_repository_patch_event,
		resource_overview::{handle_resource_overview_event, open_resource_overview},
		tools::{FileAction, git::send_repository_info, handle_tool_event},
		unlockables_patch::handle_unlockables_patch_event
	},
	game::GameFiles,
	general::{REPO_ID, open_file},
	model::{
		AppSettings, AppState, ContentSearchResultsEvent, ContentSearchResultsRequest, EditorConnectionEvent,
		EditorData, EditorEventData, EditorRequest, EditorRequestData, EntityEditorRequest, EntityMetadataRequest,
		EntityMonacoRequest, EntityTreeRequest, Event, FileBrowserRequest, GlobalEvent, GlobalRequest, JsonPatchType,
		ProjectSettingsRequest, Request, SceneRendererEvent, TabRequest, TabRequestData, TextEditorEvent,
		TextEditorRequest, TextFileType, ToolRequest
	},
	project::Project
};

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub type HashMap<K, V, S = rapidhash::fast::RandomState> = std::collections::HashMap<K, V, S>;
pub type HashSet<K, S = rapidhash::fast::RandomState> = std::collections::HashSet<K, S>;
pub type PapayaMap<K, V, S = rapidhash::fast::RandomState> = papaya::HashMap<K, V, S>;
pub type PapayaSet<K, S = rapidhash::fast::RandomState> = papaya::HashSet<K, S>;
pub type ShardMap<K, V, S = rapidhash::fast::RandomState> = whirlwind::ShardMap<K, V, S>;
pub type ShardSet<K, S = rapidhash::fast::RandomState> = whirlwind::ShardSet<K, S>;

pub const TONYTOOLS_HASH_LIST_VERSION_ENDPOINT: &str =
	"https://github.com/glacier-modding/Game-l10n-Hashes/releases/latest/download/version.json";

pub const TONYTOOLS_HASH_LIST_ENDPOINT: &str =
	"https://github.com/glacier-modding/Game-l10n-Hashes/releases/latest/download/hash_list.g2sw";

thread_local!(static IS_MAIN_THREAD: Cell<bool> = const { Cell::new(false) });
thread_local!(static LOG_DIR: Cell<PathBuf> = Cell::new(Default::default()));

pub trait RunCommandExt {
	/// Run the command, returning its stdout. If the command fails (status code non-zero), an error is returned with the stderr output.
	fn run(&mut self) -> Result<String>;
}

impl RunCommandExt for std::process::Command {
	#[try_fn]
	#[context("Couldn't run command")]
	fn run(&mut self) -> Result<String> {
		#[cfg(windows)]
		{
			use std::os::windows::process::CommandExt;
			self.creation_flags(0x08000000); // CREATE_NO_WINDOW
		}

		self.env_remove("LD_LIBRARY_PATH");

		let output = self.output()?;

		if output.status.success() {
			String::from_utf8_lossy(&output.stdout).into()
		} else {
			bail!("Command failed: {}", String::from_utf8_lossy(&output.stderr));
		}
	}
}

#[tokio::main]
async fn main() {
	IS_MAIN_THREAD.set(true);

	async_runtime::set(tokio::runtime::Handle::current());

	async_runtime::spawn(async {
		HASH_LIST.load_latest().await.unwrap();
	});

	let specta = tauri_specta::Builder::<tauri::Wry>::new()
		.commands(tauri_specta::collect_commands![event, show_in_folder])
		.typ::<Request>();

	#[cfg(debug_assertions)]
	if std::path::Path::new("../src/lib").is_dir() {
		specta
			.export(
				specta_typescript::Typescript::default().header("/* eslint-disable */"),
				"../src/lib/bindings.ts"
			)
			.expect("Failed to export bindings");

		fs::write(
			"../src/lib/entity-schema.json",
			to_string_clear(schemars::schema_for!(quickentity_rs::entity::Entity))
				.expect("Failed to serialize entity schema")
		)
		.expect("Failed to write entity schema");
	}

	tauri::Builder::default()
		.plugin(tauri_plugin_process::init())
		.plugin(tauri_plugin_dialog::init())
		.plugin(tauri_plugin_shell::init())
		.plugin(tauri_plugin_updater::Builder::new().build())
		.plugin(tauri_plugin_clipboard_manager::init())
		.plugin(tauri_plugin_http::init())
		.plugin(tauri_plugin_fs::init())
		.plugin(tauri_plugin_os::init())
		.plugin(
			tauri_plugin_aptabase::Builder::new("A-SH-1393169212")
				.with_options(InitOptions {
					host: Some("https://atampy26-aptabase.duckdns.org".into()),
					flush_interval: None
				})
				.with_crash_reporting()
				.with_panic_hook(Box::new(move |_, info, msg| {
					eprintln!("Panic: {msg}: {info:?}");
					if IS_MAIN_THREAD.get() {
						let location = info
							.location()
							.map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
							.unwrap_or_default();

						let mut panic_report = String::new();

						let _ = writeln!(&mut panic_report, "GlacierKit v{}", env!("CARGO_PKG_VERSION"));
						let _ = writeln!(&mut panic_report, "Panic in {} - {}", location, msg);
						let _ = writeln!(
							&mut panic_report,
							"Panic time: {}",
							SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
						);
						let _ = writeln!(&mut panic_report, "System information: {}", os_info::get());
						let _ = writeln!(&mut panic_report, "---");
						let backtrace = Backtrace::force_capture();
						match backtrace.status() {
							BacktraceStatus::Disabled => {
								let _ = writeln!(&mut panic_report, "Backtrace disabled");
							}

							BacktraceStatus::Unsupported => {
								let _ = writeln!(&mut panic_report, "Backtrace unsupported");
							}

							BacktraceStatus::Captured => {
								let _ = writeln!(&mut panic_report, "Backtrace:");
								let _ = writeln!(&mut panic_report, "{}", backtrace);
							}

							_ => {
								let _ = writeln!(&mut panic_report, "Backtrace unavailable");
							}
						}
						let _ = writeln!(&mut panic_report, "---");
						let log_dir = LOG_DIR.take();
						if let Ok(log_contents) = fs::read_to_string(log_dir.join("GlacierKit.log")) {
							let _ = writeln!(&mut panic_report, "Log:");
							let _ = write!(&mut panic_report, "{}", log_contents);
						} else {
							let _ = writeln!(&mut panic_report, "Log unavailable");
						}

						let _ = fs::write(log_dir.join("..").join("last_panic.txt"), panic_report);
					}
				}))
				.build()
		)
		.plugin(
			tauri_plugin_log::Builder::default()
				.targets([
					tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
						file_name: Some("logs".to_string())
					}),
					tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
					tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview)
				])
				.level_for("tauri_plugin_aptabase", LevelFilter::Off)
				.level_for("quickentity_rs", LevelFilter::Warn)
				.level_for("mio", LevelFilter::Warn)
				.level_for("optivorbis", LevelFilter::Warn)
				.level_for("reqwest", LevelFilter::Warn)
				.level_for("naga", LevelFilter::Warn)
				.level_for("naga_oil", LevelFilter::Warn)
				.level_for("wgpu_core", LevelFilter::Warn)
				.level_for("wgpu_hal", LevelFilter::Warn)
				.level_for("calloop", LevelFilter::Warn)
				.level_for("bevy_app", LevelFilter::Warn)
				.level_for("bevy_time", LevelFilter::Warn)
				.level_for("bevy_shader", LevelFilter::Warn)
				.level_for("offset_allocator", LevelFilter::Warn)
				.level_for("sctk", LevelFilter::Warn)
				.level_for("tracing", LevelFilter::Warn)
				.level_for("rustls", LevelFilter::Warn)
				.level_for("hyper_util", LevelFilter::Warn)
				.level_for("h2", LevelFilter::Warn)
				.level_for("rodio", LevelFilter::Off)
				.build()
		)
		.invoke_handler(specta.invoke_handler())
		.register_asynchronous_uri_scheme_protocol("editor-asset", |ctx, req, res| {
			let app = ctx.app_handle().to_owned();

			async_runtime::spawn(async move {
				let app_state = app.state::<AppState>();

				let path =
					percent_encoding::percent_decode_str(req.uri().path().trim_start_matches('/')).decode_utf8_lossy();

				if let Some(editor) = path.split('/').next().and_then(|s| s.parse::<Uuid>().ok())
					&& let Some(asset) = path.split('/').nth(1).and_then(|s| s.parse::<Uuid>().ok())
					&& let Some(editor) = app_state.editor_states.get(&editor).await
					&& let Some(asset) = editor.assets.get(&asset).await
				{
					let resp = tauri::http::Response::builder()
						.version(tauri::http::Version::HTTP_3)
						.header("Access-Control-Allow-Origin", "*")
						.header("Accept-Ranges", "bytes");

					let ranges = req
						.headers()
						.get("range")
						.and_then(|x| x.to_str().ok())
						.and_then(|x| x.strip_prefix("bytes="))
						.map(|x| {
							x.split(',')
								.filter_map(|part| {
									let mut split = part.trim().split('-');
									let start = split.next()?.parse::<usize>().ok()?;
									let end = split
										.next()
										.and_then(|x| x.parse::<usize>().ok())
										.unwrap_or(asset.1.len() - 1);
									if start > end || end >= asset.1.len() {
										return None;
									}
									Some((start, end))
								})
								.collect::<Vec<_>>()
						});

					match *req.method() {
						tauri::http::Method::HEAD => {
							if let Some(ranges) = ranges
								&& ranges.len() == 1
							{
								let (start, end) = ranges[0];
								res.respond(
									resp.status(206)
										.header("Content-Range", format!("bytes {}-{}/{}", start, end, asset.1.len()))
										.header("Content-Length", end - start + 1)
										.body(&[])
										.unwrap()
								)
							} else {
								res.respond(
									resp.header("Content-Type", asset.0.as_str())
										.header("Content-Length", asset.1.len())
										.body(&[])
										.unwrap()
								)
							}
						}

						tauri::http::Method::GET => {
							if let Some(ranges) = ranges
								&& ranges.len() == 1
							{
								let (start, end) = ranges[0];
								res.respond(
									resp.status(206)
										.header("Content-Range", format!("bytes {}-{}/{}", start, end, asset.1.len()))
										.header("Content-Length", end - start + 1)
										.body(asset.1[start..=end].to_vec())
										.unwrap()
								)
							} else {
								res.respond(
									resp.header("Content-Type", asset.0.as_str())
										.header("Content-Length", asset.1.len())
										.body(asset.1.to_vec())
										.unwrap()
								)
							}
						}

						tauri::http::Method::OPTIONS => res.respond(
							resp.header("Allow", "GET, HEAD, OPTIONS")
								.header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
								.body(&[])
								.unwrap()
						),

						_ => res.respond(
							tauri::http::Response::builder()
								.version(tauri::http::Version::HTTP_3)
								.header("Access-Control-Allow-Origin", "*")
								.status(405)
								.body(&[])
								.unwrap()
						)
					}
				} else {
					res.respond(
						tauri::http::Response::builder()
							.version(tauri::http::Version::HTTP_3)
							.header("Access-Control-Allow-Origin", "*")
							.status(404)
							.body(&[])
							.unwrap()
					);
				}
			});
		})
		.setup(|app| {
			LOG_DIR.set(app.path().app_log_dir().expect("Couldn't get log dir"));

			app.track_event("App started", None).unwrap();

			info!("Loading settings");

			let app_data_path = app.path().app_data_dir().expect("Couldn't get data dir");

			let game_installs = detect_installs().expect("Couldn't detect game installs");

			app.manage(AppSettings::load(&app_data_path).expect("Couldn't load app settings"));

			if app_data_path.join("tonytools_hash_list.hmla").exists() {
				fs::remove_file(app_data_path.join("tonytools_hash_list.hmla"))
					.expect("Couldn't remove old tonytools hash list");
			}

			info!("Loading state");

			app.manage(AppState {
				game_installs,
				project: None.into(),
				sweet_hash_list: fs::read(app_data_path.join("sweet_hash_list.g2sw"))
					.ok()
					.and_then(|x| SweetHashList::load(&x).ok().map(|x| x.into()))
					.into(),
				fs_watcher: None.into(),
				editor_states: Arc::new(ShardMap::with_hasher(Default::default())),
				editor_removal: Arc::new(ShardMap::with_hasher(Default::default())),
				game: None.into(),
				editor_connection: EditorConnection::new(app.handle().clone()),
				scene_renderer: Default::default()
			});

			info!("Starting app");

			Ok(())
		})
		.build(tauri::generate_context!())
		.expect("error while building tauri application")
		.run(|app, event| {
			if let tauri::RunEvent::Exit = event {
				app.track_event("App exited", None).unwrap();
				app.flush_events_blocking();

				let app_state = app.state::<AppState>();
				app_state.scene_renderer.exit();
			}
		});
}

pub fn handle_event(app: &AppHandle, evt: Event) {
	event(app.clone(), evt);
}

#[try_fn]
async fn handle_event_logic(app: AppHandle, event: Event) -> Result<()> {
	let app_settings = app.state::<AppSettings>();
	let app_state = app.state::<AppState>();

	match event {
		Event::Tool(event) => {
			handle_tool_event(&app, event).await?;
		}

		Event::Editor(event) => {
			let lock = if let Some(lock) = app_state.editor_removal.get(&event.editor).await {
				lock
			} else if app_state.editor_states.contains_key(&event.editor).await {
				app_state
					.editor_removal
					.insert(event.editor.to_owned(), Default::default())
					.await;

				app_state.editor_removal.get(&event.editor).await.unwrap()
			} else {
				debug!("Received event for non-existent editor {}", event.editor);
				return Ok(());
			};

			let _guard = lock.read().await;
			match event.data {
				EditorEventData::Text(data) => match data {
					TextEditorEvent::Initialise => {
						let editor_state = app_state
							.editor_states
							.get(&event.editor)
							.await
							.context("No such editor")?;

						let EditorData::Text { content, file_type } = &editor_state.data else {
							Err(anyhow!("Editor {} is not a text editor", event.editor))?;
							panic!();
						};

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: event.editor,
								data: EditorRequestData::Text(TextEditorRequest::ReplaceContent {
									content: content.to_owned()
								})
							})
						)?;

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: event.editor,
								data: EditorRequestData::Text(TextEditorRequest::SetFileType {
									file_type: file_type.to_owned()
								})
							})
						)?;
					}

					TextEditorEvent::UpdateContent { content } => {
						let mut editor_state = app_state
							.editor_states
							.get_mut(&event.editor)
							.await
							.context("No such editor")?;

						let EditorData::Text {
							file_type,
							content: old_content
						} = &editor_state.data
						else {
							Err(anyhow!("Editor {} is not a text editor", event.editor))?;
							panic!();
						};

						if content != *old_content {
							editor_state.data = EditorData::Text {
								content: content.to_owned(),
								file_type: file_type.to_owned()
							};

							send_request(
								&app,
								Request::Tab(TabRequest {
									tab: event.editor,
									data: TabRequestData::SetUnsaved { unsaved: true }
								})
							)?;
						}
					}
				},

				EditorEventData::Entity(data) => {
					event_handling::entity::handle(&app, event.editor, data).await?;
				}

				EditorEventData::ResourceOverview(data) => {
					handle_resource_overview_event(&app, event.editor, data).await?;
				}

				EditorEventData::RepositoryPatch(data) => {
					handle_repository_patch_event(&app, event.editor, data).await?;
				}

				EditorEventData::UnlockablesPatch(data) => {
					handle_unlockables_patch_event(&app, event.editor, data).await?;
				}

				EditorEventData::ContentSearchResults(data) => match data {
					ContentSearchResultsEvent::Initialise => {
						let editor_state = app_state
							.editor_states
							.get(&event.editor)
							.await
							.context("No such editor")?;

						let EditorData::ContentSearchResults {
							ref query, ref results, ..
						} = editor_state.data
						else {
							Err(anyhow!("Editor {} is not a content search results page", event.editor))?;
							panic!();
						};

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: event.editor,
								data: EditorRequestData::ContentSearchResults(
									ContentSearchResultsRequest::Initialise {
										query: query.to_string(),
										results: results.to_owned()
									}
								)
							})
						)?;
					}

					ContentSearchResultsEvent::OpenResourceOverview { hash, .. } => {
						open_resource_overview(&app, hash.0).await?;
					}
				}
			}
		}

		Event::Global(event) => match event {
			GlobalEvent::SetSeenAnnouncements(seen_announcements) => {
				app_settings.set_seen_announcements(seen_announcements)?;
			}

			GlobalEvent::SelectAndOpenFile => {
				let mut dialog = app.dialog().file().set_title("Open file");

				if let Some(project) = app_state.project.load().as_ref() {
					dialog = dialog.set_directory(&project.path);
				}

				if let Some(path) = dialog.blocking_pick_file() {
					open_file(&app, path.into_path()?).await?;
				}
			}

			GlobalEvent::LoadWorkspace(path) => {
				app.track_event("Workspace loaded", None).unwrap();
				let task = start_task(&app, format!("Loading project {}", path.display()))?;

				let project = Arc::new(Project::load(path)?);
				let path = &project.path; // May be different

				let mut files = vec![];

				const IGNORED: &[&str] = &[".git", ".github", ".gitattributes", "COPYING", "COPYING.LESSER"];

				for entry in WalkDir::new(path)
					.sort_by_file_name()
					.into_iter()
					.filter_map(|x| x.ok())
				{
					if IGNORED.iter().any(|x| entry.path().trim_prefix(path).starts_with(x)) {
						continue;
					}

					files.push((
						entry.path().into(),
						entry.metadata().context("Couldn't get file metadata")?.is_dir()
					));
				}

				project.background_deploy(&app);

				app_state.project.store(Some(project.clone()));

				async_runtime::spawn_blocking({
					let app = app.clone();
					move || send_repository_info(&app).unwrap()
				});

				send_request(
					&app,
					Request::Global(GlobalRequest::SetWindowTitle {
						title: path.file_name().unwrap().to_string_lossy().into()
					})
				)?;

				send_request(
					&app,
					Request::Tool(ToolRequest::ProjectSettings(
						ProjectSettingsRequest::ChangeProjectSettings {
							settings: (*project.settings.load_full()).to_owned()
						}
					))
				)?;

				send_request(
					&app,
					Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::NewTree {
						base_path: path.to_owned(),
						files: files.to_owned()
					}))
				)?;

				send_request(
					&app,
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
					&app,
					Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetFileActions {
						files: files
							.iter()
							.filter(|(_, is_folder)| !is_folder)
							.map(|(path, _)| {
								Ok((
									path.to_owned(),
									FileAction::all_available(path)?
										.into_iter()
										.map(|x| (x.to_string(), x.icon(), x))
										.collect()
								))
							})
							.collect::<Result<Vec<_>>>()?
					}))
				)?;

				let notify_path = path.to_owned();
				let notify_app = app.to_owned();

				app_state.fs_watcher.store(Some({
					let mut watcher = notify_debouncer_full::new_debouncer_opt(
						notify_debouncer_full::Config::default().with_timeout(Duration::from_secs(2)),
						move |evts: notify_debouncer_full::DebounceEventResult| {
							let res: Result<()> = try {
								if let Ok(evts) = evts {
									let mut needs_redeploy = false;

									for evt in evts {
										if evt.need_rescan() {
											// Refresh the whole tree

											let mut files = vec![];

											for entry in WalkDir::new(&notify_path)
												.sort_by_file_name()
												.into_iter()
												.filter_map(|x| x.ok())
											{
												if IGNORED
													.iter()
													.any(|x| entry.path().trim_prefix(&notify_path).starts_with(x))
												{
													continue;
												}

												files.push((
													entry.path().into(),
													entry.metadata().context("Couldn't get file metadata")?.is_dir()
												));
											}

											send_request(
												&notify_app,
												Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::NewTree {
													base_path: notify_path.to_owned(),
													files: files.to_owned()
												}))
											)?;

											send_request(
												&notify_app,
												Request::Tool(ToolRequest::FileBrowser(
													FileBrowserRequest::SetFileActions {
														files: files
															.iter()
															.filter(|(_, is_folder)| !is_folder)
															.map(|(path, _)| {
																Ok((
																	path.to_owned(),
																	FileAction::all_available(path)?
																		.into_iter()
																		.map(|x| (x.to_string(), x.icon(), x))
																		.collect()
																))
															})
															.collect::<Result<Vec<_>>>()?
													}
												))
											)?;

											if let Some(project) =
												notify_app.state::<AppState>().project.load().as_ref()
											{
												async_runtime::spawn_blocking({
													let notify_app = notify_app.clone();
													move || send_repository_info(&notify_app).unwrap()
												});
												project.background_deploy(&notify_app);
											}

											return;
										}

										match evt.kind {
											notify::EventKind::Create(kind) => {
												needs_redeploy = true;
												match kind {
													notify::event::CreateKind::File => {
														let path =
															evt.paths.first().context("Create event had no paths")?;

														if IGNORED
															.iter()
															.any(|x| path.trim_prefix(&notify_path).starts_with(x))
														{
															return;
														}

														send_request(
															&notify_app,
															Request::Tool(ToolRequest::FileBrowser(
																FileBrowserRequest::Create {
																	path: path.to_owned(),
																	is_folder: false
																}
															))
														)?;

														send_request(
															&notify_app,
															Request::Tool(ToolRequest::FileBrowser(
																FileBrowserRequest::SetFileActions {
																	files: vec![(
																		path.to_owned(),
																		FileAction::all_available(path)?
																			.into_iter()
																			.map(|x| (x.to_string(), x.icon(), x))
																			.collect()
																	)]
																}
															))
														)?;
													}

													notify::event::CreateKind::Folder => {
														send_request(
															&notify_app,
															Request::Tool(ToolRequest::FileBrowser(
																FileBrowserRequest::Create {
																	path: evt
																		.paths
																		.first()
																		.context("Create event had no path")?
																		.to_owned(),
																	is_folder: true
																}
															))
														)?;
													}

													notify::event::CreateKind::Any
													| notify::event::CreateKind::Other => {
														let path =
															evt.paths.first().context("Create event had no paths")?;

														if IGNORED
															.iter()
															.any(|x| path.trim_prefix(&notify_path).starts_with(x))
														{
															return;
														}

														if let Ok(metadata) = fs::metadata(path) {
															send_request(
																&notify_app,
																Request::Tool(ToolRequest::FileBrowser(
																	FileBrowserRequest::Create {
																		path: path.to_owned(),
																		is_folder: metadata.is_dir()
																	}
																))
															)?;

															send_request(
																&notify_app,
																Request::Tool(ToolRequest::FileBrowser(
																	FileBrowserRequest::SetFileActions {
																		files: vec![(
																			path.to_owned(),
																			FileAction::all_available(path)?
																				.into_iter()
																				.map(|x| (x.to_string(), x.icon(), x))
																				.collect()
																		)]
																	}
																))
															)?;
														}
													}
												}
											}

											notify::EventKind::Modify(notify::event::ModifyKind::Name(
												notify::event::RenameMode::Both
											)) => {
												needs_redeploy = true;
												let old_path =
													evt.paths.first().context("Rename-both event had no first path")?;

												let new_path =
													evt.paths.get(1).context("Rename-both event had no second path")?;

												if IGNORED.iter().any(|x| {
													old_path.trim_prefix(&notify_path).starts_with(x)
														|| new_path.trim_prefix(&notify_path).starts_with(x)
												}) {
													return;
												}

												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::Rename {
															old_path: old_path.to_owned(),
															new_path: new_path.to_owned()
														}
													))
												)?;

												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::SetFileActions {
															files: vec![
																(
																	old_path.to_owned(),
																	FileAction::all_available(old_path)?
																		.into_iter()
																		.map(|x| (x.to_string(), x.icon(), x))
																		.collect()
																),
																(
																	new_path.to_owned(),
																	FileAction::all_available(new_path)?
																		.into_iter()
																		.map(|x| (x.to_string(), x.icon(), x))
																		.collect()
																),
															]
														}
													))
												)?;
											}

											notify::EventKind::Modify(notify::event::ModifyKind::Name(
												notify::event::RenameMode::From
											)) => {
												let old_path = evt
													.paths
													.first()
													.context("Rename-from event had no path")?
													.to_owned();

												if IGNORED
													.iter()
													.any(|x| old_path.trim_prefix(&notify_path).starts_with(x))
												{
													return;
												}

												needs_redeploy = true;
												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::BeginRename { old_path }
													))
												)?;
											}

											notify::EventKind::Modify(notify::event::ModifyKind::Name(
												notify::event::RenameMode::To
											)) => {
												needs_redeploy = true;
												let path = evt.paths.first().context("Rename-to event had no path")?;

												if IGNORED.iter().any(|x| path.trim_prefix(&notify_path).starts_with(x))
												{
													return;
												}

												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::FinishRename {
															new_path: path.to_owned()
														}
													))
												)?;

												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::SetFileActions {
															files: vec![(
																path.to_owned(),
																FileAction::all_available(path)?
																	.into_iter()
																	.map(|x| (x.to_string(), x.icon(), x))
																	.collect()
															)]
														}
													))
												)?;
											}

											notify::EventKind::Remove(_) => {
												needs_redeploy = true;
												let path =
													evt.paths.first().context("Remove event had no path")?.to_owned();
												if IGNORED.iter().any(|x| path.trim_prefix(&notify_path).starts_with(x))
												{
													return;
												}
												send_request(
													&notify_app,
													Request::Tool(ToolRequest::FileBrowser(
														FileBrowserRequest::Delete { path }
													))
												)?;
											}

											notify::EventKind::Modify(_) => {
												needs_redeploy = true;
											}

											_ => {}
										}
									}

									if needs_redeploy
										&& let Some(project) = notify_app.state::<AppState>().project.load().as_ref()
									{
										async_runtime::spawn_blocking({
											let notify_app = notify_app.clone();
											move || send_repository_info(&notify_app).unwrap()
										});
										project.background_deploy(&notify_app);
									}
								}
							};

							if let Err::<_, Error>(e) = res {
								send_request(
									&notify_app,
									Request::Global(GlobalRequest::ErrorReport {
										error: format!("{:?}", e.context("Notifier error"))
									})
								)
								.expect("Couldn't send error report to frontend");
							}
						},
						FileIdMap::new()
					)?;

					watcher.watch(path, RecursiveMode::Recursive)?;

					Arc::new(watcher)
				}));

				finish_task(&app, task)?;
			}

			GlobalEvent::SelectTab(tab) => {
				if let Some(tab) = tab {
					if let Some(file) = app_state
						.editor_states
						.get(&tab)
						.await
						.context("No such editor")?
						.file
						.as_ref()
					{
						send_request(
							&app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select {
								path: Some(file.to_owned())
							}))
						)?;
					}
				} else {
					send_request(
						&app,
						Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
					)?;
				}
			}

			GlobalEvent::RemoveTab(tab) => {
				let task = start_task(&app, "Closing tab")?;

				{
					debug!("Waiting to remove editor {}", tab);
					let lock = app_state.editor_removal.get(&tab).await;
					let _guard = if let Some(lock) = lock.as_ref() {
						Some(lock.write().await)
					} else {
						None
					};

					debug!("Removing editor {}", tab);
					let old = app_state.editor_states.remove(&tab).await.context("No such editor")?;

					if old.file.is_some() {
						send_request(
							&app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::Select { path: None }))
						)?;
					}

					send_request(
						&app,
						Request::Tab(TabRequest {
							tab: tab.to_owned(),
							data: TabRequestData::Remove
						})
					)?;
				}

				let _ = app_state.editor_removal.remove(&tab).await;

				finish_task(&app, task)?;
			}

			GlobalEvent::SaveTab(tab) => {
				let mut editor = app_state.editor_states.get_mut(&tab).await.context("No such editor")?;

				let task = start_task(
					&app,
					format!(
						"Saving {}",
						editor
							.file
							.as_ref()
							.and_then(|x| x.file_name())
							.map(|x| x.to_string_lossy().to_string())
							.unwrap_or("tab".into())
					)
				)?;

				let data_to_save = match &editor.data {
					EditorData::Nil => {
						Err(anyhow!("Editor is a nil editor"))?;
						panic!();
					}

					EditorData::ResourceOverview { .. } => {
						Err(anyhow!("Editor is a resource overview"))?;
						panic!();
					}

					EditorData::ContentSearchResults { .. } => {
						Err(anyhow!("Editor is a content search results page"))?;
						panic!();
					}

					EditorData::Text { content, file_type } => {
						app.track_event(
							"Editor saved",
							Some(json!({
								"file_type": file_type
							}))
						)
						.unwrap();

						content.as_bytes().to_owned()
					}

					EditorData::QNEntity { entity, settings, .. } => {
						app.track_event(
							"Editor saved",
							Some(json!({
								"file_type": "QNEntity",
								"show_reverse_parent_refs": settings.show_reverse_parent_refs
							}))
						)
						.unwrap();

						let unformatted = serde_json::to_string(&entity).context("Entity is invalid")?;

						format_json(unformatted)?.into_bytes()
					}

					EditorData::QNPatch {
						base,
						current,
						settings,
						..
					} => {
						app.track_event(
							"Editor saved",
							Some(json!({
								"file_type": "QNPatch",
								"show_reverse_parent_refs": settings.show_reverse_parent_refs
							}))
						)
						.unwrap();

						// Once a patch has been saved you can no longer modify the hashes without manually converting to entity.json
						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: tab.to_owned(),
								data: EditorRequestData::Entity(EntityEditorRequest::Metadata(
									EntityMetadataRequest::SetHashModificationAllowed {
										hash_modification_allowed: false
									}
								))
							})
						)?;

						let unformatted = serde_json::to_string(
							&generate_patch(base, current)
								.map_err(|x| anyhow!(x))
								.context("Couldn't generate patch")?
						)
						.context("Entity is invalid")?;

						format_json(unformatted)?.into_bytes()
					}

					EditorData::RepositoryPatch {
						base,
						current,
						patch_type
					} => {
						app.track_event(
							"Editor saved",
							Some(json!({
								"file_type": "RepositoryPatch",
								"json_patch_type": patch_type
							}))
						)
						.unwrap();

						match patch_type {
							JsonPatchType::MergePatch => {
								let base = to_value(
									base.iter()
										.map(|x| (x.id.to_owned(), x.data.to_owned()))
										.collect::<HashMap<_, _>>()
								)?;

								let current = to_value(
									current
										.iter()
										.map(|x| (x.id.to_owned(), x.data.to_owned()))
										.collect::<HashMap<_, _>>()
								)?;

								let patch = json_patch::diff(&base, &current);

								serde_json::to_vec(&convert_json_patch_to_merge_patch(&current, &patch)?)?
							}

							JsonPatchType::JsonPatch => {
								let base = to_value(
									base.iter()
										.map(|x| (x.id.to_owned(), x.to_owned()))
										.collect::<HashMap<_, _>>()
								)?;

								let current = to_value(
									current
										.iter()
										.map(|x| (x.id.to_owned(), x.to_owned()))
										.collect::<HashMap<_, _>>()
								)?;

								if let Some(file) = editor.file.as_ref() {
									send_request(
										&app,
										Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
											base,
											current,
											save_path: file.to_owned(),
											id: REPO_ID
										})
									)?;

									send_request(
										&app,
										Request::Tab(TabRequest {
											tab,
											data: TabRequestData::SetUnsaved { unsaved: false }
										})
									)?;
								} else {
									let mut dialog = app.dialog().file().set_title("Save file");

									if let Some(project) = app_state.project.load().as_ref() {
										dialog = dialog.set_directory(&project.path);
									}

									if let Some(path) = dialog
										.add_filter("Repository JSON patch", &["JSON.patch.json"])
										.blocking_save_file()
									{
										editor.file = Some(path.as_path().context("Invalid path")?.to_owned());

										send_request(
											&app,
											Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
												base,
												current,
												save_path: path.as_path().context("Invalid path")?.to_owned(),
												id: REPO_ID
											})
										)?;

										send_request(
											&app,
											Request::Tab(TabRequest {
												tab,
												data: TabRequestData::SetUnsaved { unsaved: false }
											})
										)?;
									}
								}

								finish_task(&app, task)?;

								return Ok(());
							}
						}
					}

					EditorData::UnlockablesPatch {
						base,
						current,
						patch_type
					} => {
						app.track_event(
							"Editor saved",
							Some(json!({
								"file_type": "UnlockablesPatch",
								"json_patch_type": patch_type
							}))
						)
						.unwrap();

						match patch_type {
							JsonPatchType::MergePatch => {
								let base = to_value(
									base.iter()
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
													y.extend(
														x.data
															.iter()
															.filter(|(key, _)| *key != "Id")
															.map(|(x, y)| (x.to_owned(), y.to_owned()))
													);
													y
												}
											)
										})
										.collect::<IndexMap<String, IndexMap<String, Value>>>()
								)?;

								let current = to_value(
									current
										.iter()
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
													y.extend(
														x.data
															.iter()
															.filter(|(key, _)| *key != "Id")
															.map(|(x, y)| (x.to_owned(), y.to_owned()))
													);
													y
												}
											)
										})
										.collect::<IndexMap<String, IndexMap<String, Value>>>()
								)?;

								let patch = json_patch::diff(&base, &current);

								serde_json::to_vec(&convert_json_patch_to_merge_patch(&current, &patch)?)?
							}

							JsonPatchType::JsonPatch => {
								if let Some(game) = app_state.game.load().as_ref() {
									let base = to_value(
										base.iter()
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
														y.extend(
															x.data
																.iter()
																.filter(|(key, _)| *key != "Id")
																.map(|(x, y)| (x.to_owned(), y.to_owned()))
														);
														y
													}
												)
											})
											.collect::<IndexMap<String, IndexMap<String, Value>>>()
									)?;

									let current = to_value(
										current
											.iter()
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
														y.extend(
															x.data
																.iter()
																.filter(|(key, _)| *key != "Id")
																.map(|(x, y)| (x.to_owned(), y.to_owned()))
														);
														y
													}
												)
											})
											.collect::<IndexMap<String, IndexMap<String, Value>>>()
									)?;

									if let Some(file) = editor.file.as_ref() {
										send_request(
											&app,
											Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
												base,
												current,
												save_path: file.to_owned(),
												id: game.unlockables_id()
											})
										)?;

										send_request(
											&app,
											Request::Tab(TabRequest {
												tab,
												data: TabRequestData::SetUnsaved { unsaved: false }
											})
										)?;
									} else {
										let mut dialog = app.dialog().file().set_title("Save file");

										if let Some(project) = app_state.project.load().as_ref() {
											dialog = dialog.set_directory(&project.path);
										}

										if let Some(path) = dialog
											.add_filter("Unlockables JSON patch", &["JSON.patch.json"])
											.blocking_save_file()
										{
											editor.file = Some(path.as_path().context("Invalid path")?.to_owned());

											send_request(
												&app,
												Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
													base,
													current,
													save_path: path.as_path().context("Invalid path")?.to_owned(),
													id: game.unlockables_id()
												})
											)?;

											send_request(
												&app,
												Request::Tab(TabRequest {
													tab,
													data: TabRequestData::SetUnsaved { unsaved: false }
												})
											)?;
										}
									}

									finish_task(&app, task)?;

									return Ok(());
								} else {
									Err(anyhow!("No game loaded"))?;
									panic!();
								}
							}
						}
					}
				};

				if let Some(file) = editor.file.as_ref() {
					fs::write(file, data_to_save).context("Couldn't write file")?;

					send_request(
						&app,
						Request::Tab(TabRequest {
							tab,
							data: TabRequestData::SetUnsaved { unsaved: false }
						})
					)?;
				} else {
					let mut dialog = app.dialog().file().set_title("Save file");

					if let Some(project) = app_state.project.load().as_ref() {
						dialog = dialog.set_directory(&project.path);
					}

					if let Some(path) = dialog
						.add_filter(
							match &editor.data {
								EditorData::Nil => {
									Err(anyhow!("Editor is a nil editor"))?;
									panic!();
								}

								EditorData::ResourceOverview { .. } => {
									Err(anyhow!("Editor is a resource overview"))?;
									panic!();
								}

								EditorData::ContentSearchResults { .. } => {
									Err(anyhow!("Editor is a content search results page"))?;
									panic!();
								}

								EditorData::Text {
									file_type: TextFileType::PlainText,
									..
								} => "Text file",

								EditorData::Text {
									file_type: TextFileType::Markdown,
									..
								} => "Markdown file",

								EditorData::Text {
									file_type: TextFileType::Json | TextFileType::ManifestJson,
									..
								} => "JSON file",

								EditorData::Text {
									file_type: TextFileType::Xml,
									..
								} => "XML file",

								EditorData::QNEntity { .. } => "QuickEntity entity",

								EditorData::QNPatch { .. } => "QuickEntity patch",

								EditorData::RepositoryPatch { patch_type, .. } => match patch_type {
									JsonPatchType::MergePatch => "Repository merge patch",
									JsonPatchType::JsonPatch => "Repository JSON patch"
								},

								EditorData::UnlockablesPatch { patch_type, .. } => match patch_type {
									JsonPatchType::MergePatch => "Unlockables merge patch",
									JsonPatchType::JsonPatch => "Unlockables JSON patch"
								}
							},
							&[match &editor.data {
								EditorData::Nil => {
									Err(anyhow!("Editor is a nil editor"))?;
									panic!();
								}

								EditorData::ResourceOverview { .. } => {
									Err(anyhow!("Editor is a resource overview"))?;
									panic!();
								}

								EditorData::ContentSearchResults { .. } => {
									Err(anyhow!("Editor is a content search results page"))?;
									panic!();
								}

								EditorData::Text {
									file_type: TextFileType::PlainText,
									..
								} => "txt",

								EditorData::Text {
									file_type: TextFileType::Markdown,
									..
								} => "md",

								EditorData::Text {
									file_type: TextFileType::Json | TextFileType::ManifestJson,
									..
								} => "json",

								EditorData::Text {
									file_type: TextFileType::Xml,
									..
								} => "xml",

								EditorData::QNEntity { .. } => "entity.json",

								EditorData::QNPatch { .. } => "entity.patch.json",

								EditorData::RepositoryPatch { patch_type, .. } => match patch_type {
									JsonPatchType::MergePatch => "repository.json",
									JsonPatchType::JsonPatch => "JSON.patch.json"
								},

								EditorData::UnlockablesPatch { patch_type, .. } => match patch_type {
									JsonPatchType::MergePatch => "unlockables.json",
									JsonPatchType::JsonPatch => "JSON.patch.json"
								}
							}]
						)
						.blocking_save_file()
					{
						let file = path.as_path().context("Invalid path")?;

						editor.file = Some(file.to_owned());
						fs::write(file, data_to_save).context("Couldn't write file")?;

						send_request(
							&app,
							Request::Tab(TabRequest {
								tab,
								data: TabRequestData::SetUnsaved { unsaved: false }
							})
						)?;
					}
				}

				finish_task(&app, task)?;
			}

			GlobalEvent::ClearLastPanic => {
				fs::rename(
					app.path()
						.app_log_dir()
						.context("Couldn't get log dir")?
						.join("..")
						.join("last_panic.txt"),
					app.path()
						.app_log_dir()
						.context("Couldn't get log dir")?
						.join("..")
						.join(format!("panic_{}.txt", rand::random::<u32>()))
				)?;
			}
		},

		Event::EditorConnection(event) => match event {
			EditorConnectionEvent::EntitySelected { id, tblu } => {
				let mut editor_states = pin!(app_state.editor_states.stream_shards());
				while let Some(shard) = editor_states.next().await {
					for (editor_id, editor) in shard.iter() {
						let entity = match editor.data {
							EditorData::QNEntity { ref entity, .. } => entity,
							EditorData::QNPatch { ref current, .. } => current,

							_ => continue
						};

						if entity.blueprint == tblu.0 {
							send_request(
								&app,
								Request::Editor(EditorRequest {
									editor: editor_id.to_owned(),
									data: EditorRequestData::Entity(EntityEditorRequest::Tree(
										EntityTreeRequest::Select {
											id: entity.sub_entities.contains_key(&id).then_some(id.to_owned())
										}
									))
								})
							)?;
						}
					}
				}
			}

			EditorConnectionEvent::EntityTransformUpdated { id, tblu, transform } => {
				let mut qn_editors = vec![];
				let mut editor_states = pin!(app_state.editor_states.stream_shards());
				while let Some(shard) = editor_states.next().await {
					for (id, editor) in shard.iter() {
						if let EditorData::QNEntity { .. } | EditorData::QNPatch { .. } = editor.data {
							qn_editors.push(id.to_owned());
						}
					}
				}

				for editor_id in qn_editors {
					let mut editor_state = app_state.editor_states.get_mut(&editor_id).await.unwrap();
					let entity = match editor_state.data {
						EditorData::QNEntity { ref mut entity, .. } => entity,
						EditorData::QNPatch { ref mut current, .. } => current,

						_ => continue
					};

					let entity = Arc::make_mut(entity);

					if entity.blueprint == tblu.0
						&& let Some(sub_entity) = entity.sub_entities.get_mut(&id)
					{
						sub_entity.properties.insert(
							"m_mTransform".into(),
							Property {
								value: Variant::Transform(transform.to_owned()),
								post_init: false
							}
						);

						send_request(
							&app,
							Request::Tab(TabRequest {
								tab: editor_id.to_owned(),
								data: TabRequestData::SetUnsaved { unsaved: true }
							})
						)?;

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: editor_id.to_owned(),
								data: EditorRequestData::Entity(EntityEditorRequest::Monaco(
									EntityMonacoRequest::ReplaceContentIfSameEntityID {
										entity_id: id.to_owned(),
										content: to_string_clear(
											entity.sub_entities.get(&id).context("No such entity")?
										)?
									}
								))
							})
						)?;

						if let EditorData::QNPatch {
							ref base, ref current, ..
						} = editor_state.data
						{
							send_request(
								&app,
								Request::Editor(EditorRequest {
									editor: editor_id.to_owned(),
									data: EditorRequestData::Entity(EntityEditorRequest::Tree({
										let (new, modified, removed) = get_diff_info(base, current);
										EntityTreeRequest::SetDiffInfo { new, modified, removed }
									}))
								})
							)?;
						}
					}
				}
			}

			EditorConnectionEvent::EntityPropertyChanged {
				id,
				tblu,
				property_name,
				property_value
			} => {
				let mut qn_editors = vec![];
				let mut editor_states = pin!(app_state.editor_states.stream_shards());
				while let Some(shard) = editor_states.next().await {
					for (id, editor) in shard.iter() {
						if let EditorData::QNEntity { .. } | EditorData::QNPatch { .. } = editor.data {
							qn_editors.push(id.to_owned());
						}
					}
				}

				for editor_id in qn_editors {
					let mut editor_state = app_state.editor_states.get_mut(&editor_id).await.unwrap();
					let entity = match editor_state.data {
						EditorData::QNEntity { ref mut entity, .. } => entity,
						EditorData::QNPatch { ref mut current, .. } => current,

						_ => continue
					};

					let entity = Arc::make_mut(entity);

					if entity.blueprint == tblu.0 && entity.sub_entities.contains_key(&id) {
						let post_init = if let Some(game) = app_state.game.load().as_ref() {
							let game = app_state.intellisense_game(game);
							if let Some((_, _, post_init)) = game
								.intellisense()
								.get_properties(&game, entity, id, true)?
								.into_iter()
								.find(|(name, _, _)| *name == property_name)
							{
								post_init
							} else {
								false
							}
						} else {
							false
						};

						let Some(sub_entity) = entity.sub_entities.get_mut(&id) else {
							unreachable!();
						};

						sub_entity.properties.insert(
							property_name.to_owned().into(),
							Property {
								value: property_value.to_owned(),
								post_init
							}
						);

						send_request(
							&app,
							Request::Tab(TabRequest {
								tab: editor_id.to_owned(),
								data: TabRequestData::SetUnsaved { unsaved: true }
							})
						)?;

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: editor_id.to_owned(),
								data: EditorRequestData::Entity(EntityEditorRequest::Monaco(
									EntityMonacoRequest::ReplaceContentIfSameEntityID {
										entity_id: id.to_owned(),
										content: to_string_clear(
											entity.sub_entities.get(&id).context("No such entity")?
										)?
									}
								))
							})
						)?;

						if let EditorData::QNPatch {
							ref base, ref current, ..
						} = editor_state.data
						{
							send_request(
								&app,
								Request::Editor(EditorRequest {
									editor: editor_id.to_owned(),
									data: EditorRequestData::Entity(EntityEditorRequest::Tree({
										let (new, modified, removed) = get_diff_info(base, current);
										EntityTreeRequest::SetDiffInfo { new, modified, removed }
									}))
								})
							)?;
						}
					}
				}
			}
		},

		Event::SceneRenderer(event) => match event {
			SceneRendererEvent::EntitiesSelected { entities } => {
				let mut editor_states = pin!(app_state.editor_states.stream_shards());
				while let Some(shard) = editor_states.next().await {
					for (editor_id, editor) in shard.iter() {
						let entity = match editor.data {
							EditorData::QNEntity { ref entity, .. } => entity,
							EditorData::QNPatch { ref current, .. } => current,

							_ => continue
						};

						if let Some(id) = entities.iter().find_map(|(factory, id)| {
							(entity.factory == *factory && entity.sub_entities.contains_key(id)).then_some(*id)
						}) {
							send_request(
								&app,
								Request::Editor(EditorRequest {
									editor: editor_id.to_owned(),
									data: EditorRequestData::Entity(EntityEditorRequest::Tree(
										EntityTreeRequest::Select { id: Some(id) }
									))
								})
							)?;
						}
					}
				}
			}

			SceneRendererEvent::EntityPropertyChanged {
				entity: (factory, id),
				property,
				value
			} => {
				let mut qn_editors = vec![];
				let mut editor_states = pin!(app_state.editor_states.stream_shards());
				while let Some(shard) = editor_states.next().await {
					for (id, editor) in shard.iter() {
						if let EditorData::QNEntity { .. } | EditorData::QNPatch { .. } = editor.data {
							qn_editors.push(id.to_owned());
						}
					}
				}

				for editor_id in qn_editors {
					let mut editor_state = app_state.editor_states.get_mut(&editor_id).await.unwrap();
					let entity = match editor_state.data {
						EditorData::QNEntity { ref mut entity, .. } => entity,
						EditorData::QNPatch { ref mut current, .. } => current,

						_ => continue
					};

					let entity = Arc::make_mut(entity);

					if entity.factory == factory && entity.sub_entities.contains_key(&id) {
						let post_init = if let Some(game) = app_state.game.load().as_ref() {
							let game = app_state.intellisense_game(game);
							if let Some((_, _, post_init)) = game
								.intellisense()
								.get_properties(&game, entity, id, true)?
								.into_iter()
								.find(|(name, _, _)| *name == property)
							{
								post_init
							} else {
								false
							}
						} else {
							false
						};

						let Some(sub_entity) = entity.sub_entities.get_mut(&id) else {
							unreachable!();
						};

						sub_entity.properties.insert(
							property.to_owned(),
							Property {
								value: value.to_owned(),
								post_init
							}
						);

						send_request(
							&app,
							Request::Tab(TabRequest {
								tab: editor_id.to_owned(),
								data: TabRequestData::SetUnsaved { unsaved: true }
							})
						)?;

						send_request(
							&app,
							Request::Editor(EditorRequest {
								editor: editor_id.to_owned(),
								data: EditorRequestData::Entity(EntityEditorRequest::Monaco(
									EntityMonacoRequest::ReplaceContentIfSameEntityID {
										entity_id: id.to_owned(),
										content: to_string_clear(
											entity.sub_entities.get(&id).context("No such entity")?
										)?
									}
								))
							})
						)?;

						if let EditorData::QNPatch {
							ref base, ref current, ..
						} = editor_state.data
						{
							send_request(
								&app,
								Request::Editor(EditorRequest {
									editor: editor_id.to_owned(),
									data: EditorRequestData::Entity(EntityEditorRequest::Tree({
										let (new, modified, removed) = get_diff_info(base, current);
										EntityTreeRequest::SetDiffInfo { new, modified, removed }
									}))
								})
							)?;
						}
					}
				}
			}
		}
	}
}

#[tauri::command]
#[specta::specta]
fn event(app: AppHandle, event: Event) {
	async_runtime::spawn(async move {
		debug!("Handling event: {:?}", event);

		let cloned_app = app.clone();

		if let Err(e) = async_runtime::spawn(async move {
			if let Err::<_, Error>(e) = handle_event_logic(app.clone(), event).await {
				send_request(
					&app,
					Request::Global(GlobalRequest::ErrorReport {
						error: format!("{:?}", e)
					})
				)
				.expect("Couldn't send error report to frontend");
			}
		})
		.await
		{
			let error = match e {
				tauri::Error::JoinError(x) if x.is_panic() => {
					let x = x.into_panic();
					let payload = x
						.downcast_ref::<String>()
						.map(String::as_str)
						.or_else(|| x.downcast_ref::<&str>().cloned())
						.unwrap_or("<non string panic payload>");

					format!("Thread panic: {}", payload)
				}

				_ => format!("{:?}", e)
			};

			send_request(&cloned_app, Request::Global(GlobalRequest::ErrorReport { error }))
				.expect("Couldn't send error report to frontend");
		}
	});
}

#[try_fn]
#[context("Couldn't convert JSON patch to merge patch")]
pub fn convert_json_patch_to_merge_patch(new: &Value, patch: &Patch) -> Result<Value> {
	let mut merge_patch = json!({});

	for operation in &patch.0 {
		match operation {
			json_patch::PatchOperation::Add(json_patch::AddOperation { path, value }) => {
				let path_str = path.to_string();
				let mut view = &mut merge_patch;

				if path_str
					.chars()
					.skip(1)
					.collect::<String>()
					.split('/')
					.next_back()
					.unwrap()
					.parse::<usize>()
					.is_err()
				{
					for component in path_str.chars().skip(1).collect::<String>().split('/') {
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = value.to_owned();
				} else {
					// If the last component is a number we assume it's an array operation, so we replace the whole array with the correct data
					for component in path_str
						.chars()
						.skip(1)
						.collect::<String>()
						.split('/')
						.collect::<Vec<_>>()
						.into_iter()
						.rev()
						.skip(1)
						.rev()
					{
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = new
						.pointer(&format!(
							"/{}",
							path_str
								.chars()
								.skip(1)
								.collect::<String>()
								.split('/')
								.collect::<Vec<_>>()
								.into_iter()
								.rev()
								.skip(1)
								.rev()
								.collect::<Vec<_>>()
								.join("/")
						))
						.unwrap()
						.to_owned();
				}
			}

			json_patch::PatchOperation::Remove(json_patch::RemoveOperation { path }) => {
				let path_str = path.to_string();
				let mut view = &mut merge_patch;

				if path_str
					.chars()
					.skip(1)
					.collect::<String>()
					.split('/')
					.next_back()
					.unwrap()
					.parse::<usize>()
					.is_err()
				{
					for component in path_str.chars().skip(1).collect::<String>().split('/') {
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = Value::Null;
				} else {
					// If the last component is a number we assume it's an array operation, so we replace the whole array with the correct data
					for component in path_str
						.chars()
						.skip(1)
						.collect::<String>()
						.split('/')
						.collect::<Vec<_>>()
						.into_iter()
						.rev()
						.skip(1)
						.rev()
					{
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = new
						.pointer(&format!(
							"/{}",
							path_str
								.chars()
								.skip(1)
								.collect::<String>()
								.split('/')
								.collect::<Vec<_>>()
								.into_iter()
								.rev()
								.skip(1)
								.rev()
								.collect::<Vec<_>>()
								.join("/")
						))
						.unwrap()
						.to_owned();
				}
			}

			json_patch::PatchOperation::Replace(json_patch::ReplaceOperation { path, value }) => {
				let path_str = path.to_string();
				let mut view = &mut merge_patch;

				if path_str
					.chars()
					.skip(1)
					.collect::<String>()
					.split('/')
					.next_back()
					.unwrap()
					.parse::<usize>()
					.is_err()
				{
					for component in path_str.chars().skip(1).collect::<String>().split('/') {
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = value.to_owned();
				} else {
					// If the last component is a number we assume it's an array operation, so we replace the whole array with the correct data
					for component in path_str
						.chars()
						.skip(1)
						.collect::<String>()
						.split('/')
						.collect::<Vec<_>>()
						.into_iter()
						.rev()
						.skip(1)
						.rev()
					{
						view = view.as_object_mut().unwrap().entry(component).or_insert(json!({}));
					}

					*view = new
						.pointer(&format!(
							"/{}",
							path_str
								.split('/')
								.collect::<Vec<_>>()
								.into_iter()
								.rev()
								.skip(1)
								.rev()
								.collect::<Vec<_>>()
								.join("/")
								.trim_start_matches('/')
						))
						.unwrap()
						.to_owned();
				}
			}

			json_patch::PatchOperation::Move(_) => {
				unreachable!("Calculation of JSON patch does not emit Move operations")
			}

			json_patch::PatchOperation::Copy(_) => {
				unreachable!("Calculation of JSON patch does not emit Copy operations")
			}

			json_patch::PatchOperation::Test(_) => {
				unreachable!("Calculation of JSON patch does not emit Test operations")
			}
		}
	}

	merge_patch
}

#[try_fn]
#[context("Couldn't send task start event for {:?} to frontend", name.as_ref())]
pub fn start_task(app: &AppHandle, name: impl AsRef<str>) -> Result<Uuid> {
	let task_id = Uuid::new_v4();
	debug!("Starting task {}: {}", task_id, name.as_ref());
	app.emit("start-task", (&task_id, name.as_ref()))?;
	task_id
}

#[static_init::dynamic]
static PROGRESSES: PapayaMap<Uuid, (Instant, f32)> = Default::default();

#[try_fn]
#[context("Couldn't send progress task start event for {:?} to frontend", name.as_ref())]
pub fn start_progress(app: &AppHandle, name: impl AsRef<str>) -> Result<Uuid> {
	let task_id = Uuid::new_v4();
	debug!("Starting progress task {}: {}", task_id, name.as_ref());
	PROGRESSES.pin().insert(task_id, (Instant::now(), 0.0));
	app.emit("start-progress-task", (&task_id, name.as_ref()))?;
	task_id
}

#[try_fn]
#[context("Couldn't send task progress event for {:?} to frontend", task)]
pub fn task_progress(app: &AppHandle, task: Uuid, progress: f32) -> Result<()> {
	if let Some((last_emit, last_progress)) = PROGRESSES.pin().get(&task)
		&& progress > *last_progress
		&& (last_emit.elapsed().as_secs() > 1 || (progress * 100.0).round() != (last_progress * 100.0).round())
	{
		debug!("Updating progress for task {}: {}", task, progress);
		PROGRESSES.pin().insert(task, (Instant::now(), progress));
		app.emit("task-progress", (&task, progress))?;
	}
}

#[try_fn]
#[context("Couldn't send task finish event for {:?} to frontend", task)]
pub fn finish_task(app: &AppHandle, task: Uuid) -> Result<()> {
	debug!("Ending task {}", task);
	PROGRESSES.pin().remove(&task);
	app.emit("finish-task", &task)?;
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub enum NotificationKind {
	Error,
	Info,
	Success,
	Warning
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Notification {
	pub kind: NotificationKind,
	pub title: String,
	pub subtitle: String
}

#[try_fn]
#[context("Couldn't send notification {:?} to frontend", notification)]
pub fn send_notification(app: &AppHandle, notification: Notification) -> Result<()> {
	debug!("Sending notification: {:?}", notification);
	app.emit("send-notification", (Uuid::new_v4(), &notification))?;
}

#[try_fn]
#[context("Couldn't send request {:?} to frontend", request)]
pub fn send_request(app: &AppHandle, request: Request) -> Result<()> {
	debug!("Sending request: {:?}", request);
	app.emit("request", &request)?;
}

#[tauri::command(async)]
#[specta::specta]
fn show_in_folder(app: AppHandle, path: PathBuf) {
	app.track_event("Show in folder", None).unwrap();

	showfile::show_path_in_file_manager(path);
}
