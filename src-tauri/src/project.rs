use std::{
	collections::HashMap,
	fs,
	path::{Path, PathBuf},
	sync::Arc
};

use anyhow::{Context, Result};
use arc_swap::ArcSwap;
use eyre::OptionExt;
use futures::{StreamExt, stream::FuturesUnordered};
use glacier_commons::metadata::RuntimeID;
use indexmap::IndexMap;
use itertools::Itertools;
use parking_lot::{Mutex, RwLock};
use relative_path::{PathExt, RelativePath, RelativePathBuf};
use serde::{Deserialize, Serialize};
use simple_mod_framework::{
	analysis::{analyse, get_effective_option_values},
	cache::Cache,
	state::{DeployContext, ResourceStates, State}
};
use simple_mod_framework_core::{
	game::GameContext,
	world::{Diagnostics, Mods, Output, Progress}
};
use specta::Type;
use tauri::{AppHandle, Manager};
use tryvial::try_fn;

use crate::{
	Notification, NotificationKind,
	entity::is_valid_entity_factory,
	finish_task,
	game::{GameFiles, NotificationDiagnostics},
	model::{
		AppSettings, FileBrowserRequest, FileDiagnostic, FileDiagnosticSeverity, ProjectSettingsRequest, Request,
		ToolRequest
	},
	send_notification, send_request, start_task
};

pub struct Project {
	pub path: PathBuf,
	pub settings: ArcSwap<ProjectSettings>,
	pub deploy: Deploy
}

#[derive(Type, Serialize, Deserialize, Clone, derive_more::Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
	#[debug(skip)]
	pub mod_options: HashMap<simple_mod_framework_types::ModOptionID, simple_mod_framework_types::ModOptionValue>
}

impl Project {
	#[try_fn]
	pub fn load(path: impl AsRef<Path>) -> Result<Self> {
		let mut path = path.as_ref().to_owned();

		// Open any parent with a project.json or manifest.json instead
		if !path.join("project.json").exists() && !path.join("manifest.json").exists() {
			let mut check = path.to_owned();
			while !check.join("project.json").exists() && !check.join("manifest.json").exists() {
				if !check.pop() {
					break;
				}
			}
			if check.join("project.json").exists() || check.join("manifest.json").exists() {
				path = check;
			}
		}

		let settings;
		if let Ok(read) = fs::read(path.join("project.json"))
			&& let Ok(read_settings) = serde_json::from_slice::<ProjectSettings>(&read)
		{
			settings = read_settings;
		} else {
			settings = ProjectSettings::default();
			fs::write(path.join("project.json"), serde_json::to_vec(&settings)?)?;
		}

		Self {
			path,
			settings: Arc::new(settings.to_owned()).into(),
			deploy: Default::default()
		}
	}

	#[try_fn]
	pub fn save(&self) -> Result<()> {
		fs::write(
			self.path.join("project.json"),
			serde_json::to_vec(&*self.settings.load()).context("Couldn't serialize project settings")?
		)
		.context("Couldn't write project.json")?;
	}
}

pub struct Deploy {
	sync: tokio::sync::RwLock<()>,
	pub result: RwLock<Option<Arc<SMFResult>>>,
	pub file_diagnostics: Arc<Mutex<Vec<(PathBuf, FileDiagnostic)>>>
}

impl Default for Deploy {
	fn default() -> Self {
		Self {
			sync: ().into(),
			result: None.into(),
			file_diagnostics: Arc::new(Mutex::new(vec![]))
		}
	}
}

pub struct SMFResult {
	pub resource_states: HashMap<RuntimeID, ResourceStates>,
	pub entity_cache:
		crate::PapayaMap<RuntimeID, Arc<quickentity_rs::entity::Entity>, identity_hash::BuildIdentityHasher<u64>>,
	pub reverse_references:
		std::sync::OnceLock<HashMap<RuntimeID, Vec<RuntimeID>, identity_hash::BuildIdentityHasher<u64>>>,
	pub repository: std::sync::OnceLock<Option<Vec<crate::ores_repo::RepositoryItem>>>
}

struct ProjectWorld {
	mods: HashMap<simple_mod_framework_types::ModID, (PathBuf, Arc<simple_mod_framework_types::Manifest>)>,
	mod_order: Vec<simple_mod_framework_types::ModID>,
	project_mod_id: simple_mod_framework_types::ModID,

	diagnostics: NotificationDiagnostics,
	file_diagnostics: Arc<Mutex<Vec<(PathBuf, FileDiagnostic)>>>
}

impl ProjectWorld {
	#[try_fn]
	pub fn new(
		app: &AppHandle,
		path: PathBuf,
		additional_mods: &[PathBuf],
		file_diagnostics: Arc<Mutex<Vec<(PathBuf, FileDiagnostic)>>>
	) -> Result<Self, eyre::Report> {
		use eyre::WrapErr;

		let mut mods = HashMap::new();
		let mut mod_order = Vec::new();

		for mod_path in additional_mods {
			let manifest_path = mod_path.join("manifest.json");
			let manifest = match fs::read(&manifest_path) {
				Ok(data) => match serde_json::from_slice::<simple_mod_framework_types::Manifest>(&data) {
					Ok(manifest) => Arc::new(manifest),
					Err(e) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Warning,
								title: format!("Skipping {}", mod_path.display()),
								subtitle: format!("Invalid manifest: {e}")
							}
						)
						.map_err(|e| eyre::eyre!("{e:?}"))?;
						continue;
					}
				},
				Err(e) => {
					send_notification(
						app,
						Notification {
							kind: NotificationKind::Warning,
							title: format!("Skipping {}", mod_path.display()),
							subtitle: format!("Couldn't read manifest: {e}")
						}
					)
					.map_err(|e| eyre::eyre!("{e:?}"))?;
					continue;
				}
			};

			if mods.contains_key(&manifest.id) {
				send_notification(
					app,
					Notification {
						kind: NotificationKind::Warning,
						title: format!("Skipping {}", mod_path.display()),
						subtitle: format!("Duplicate mod ID {}", manifest.id)
					}
				)
				.map_err(|e| eyre::eyre!("{e:?}"))?;
				continue;
			}

			mod_order.push(manifest.id.to_owned());
			mods.insert(manifest.id.to_owned(), (mod_path.to_owned(), manifest));
		}

		let project_manifest = Arc::new(
			serde_json::from_slice::<simple_mod_framework_types::Manifest>(
				&fs::read(path.join("manifest.json")).wrap_err("Couldn't read project manifest.json")?
			)
			.wrap_err("Project manifest is invalid")?
		);

		let project_mod_id = project_manifest.id.to_owned();
		if mods.contains_key(&project_mod_id) {
			send_notification(
				app,
				Notification {
					kind: NotificationKind::Warning,
					title: format!("Additional mod {project_mod_id} conflicts with project"),
					subtitle: "The project folder's copy will be used for deployment.".into()
				}
			)
			.map_err(|e| eyre::eyre!("{e:?}"))?;
			mod_order.retain(|id| id != &project_mod_id);
		}
		mod_order.push(project_mod_id.to_owned());
		mods.insert(project_mod_id.to_owned(), (path, project_manifest));

		Self {
			mods,
			mod_order,
			project_mod_id,
			diagnostics: NotificationDiagnostics::new(app),
			file_diagnostics
		}
	}

	fn project_mod_id(&self) -> &simple_mod_framework_types::ModID {
		&self.project_mod_id
	}

	fn collected_file_diagnostics(&self) -> Vec<(PathBuf, Vec<FileDiagnostic>)> {
		let mut map: IndexMap<PathBuf, Vec<FileDiagnostic>> = IndexMap::new();
		for (path, diag) in self.file_diagnostics.lock().iter().cloned() {
			map.entry(path).or_default().push(diag);
		}
		map.into_iter().collect()
	}
}

impl Diagnostics for ProjectWorld {
	#[try_fn]
	fn emit_diagnostic(&self, diagnostic: simple_mod_framework::diagnostics::Diagnostic) -> Result<(), eyre::Report> {
		if let simple_mod_framework::diagnostics::DiagnosticTarget::Operation { mod_id, source, .. } =
			&diagnostic.target
			&& let Some((mod_root, _)) = self.mods.get(mod_id)
		{
			self.file_diagnostics.lock().push((
				source.to_logical_path(mod_root),
				FileDiagnostic {
					severity: FileDiagnosticSeverity::Warning,
					message: diagnostic.kind.to_string()
				}
			));
		} else {
			self.diagnostics.emit_diagnostic(diagnostic)?
		}
	}
}

impl Mods for ProjectWorld {
	#[try_fn]
	fn get_all_mods(&self) -> eyre::Result<Vec<simple_mod_framework_types::ModID>> {
		self.mod_order.to_owned()
	}

	fn get_mod_manifest(
		&self,
		id: &simple_mod_framework_types::ModID
	) -> eyre::Result<Arc<simple_mod_framework_types::Manifest>> {
		self.mods
			.get(id)
			.map(|(_, manifest)| manifest.to_owned())
			.ok_or_else(|| eyre::eyre!("No such mod: {}", id))
	}

	fn get_mod_root(&self, id: &simple_mod_framework_types::ModID) -> Option<PathBuf> {
		self.mods.get(id).map(|(path, _)| path.to_owned())
	}

	#[try_fn]
	fn read_mod_file(&self, id: &simple_mod_framework_types::ModID, path: &RelativePath) -> eyre::Result<Vec<u8>> {
		let mod_path = self.get_mod_root(id).ok_or_eyre("No such mod")?;
		fs::read(path.to_logical_path(mod_path))?
	}

	fn read_mod_content_folder(
		&self,
		id: &simple_mod_framework_types::ModID,
		content_folder: &RelativePath
	) -> eyre::Result<Vec<RelativePathBuf>> {
		use eyre::WrapErr;

		let mod_path = self.get_mod_root(id).ok_or_eyre("No such mod")?;

		walkdir::WalkDir::new(content_folder.to_logical_path(&mod_path))
			.sort_by_file_name()
			.into_iter()
			.map(|entry| {
				let entry = entry.wrap_err("Error reading partition folder")?;

				if entry.file_type().is_file() && entry.path().extension().is_some() {
					Ok(Some(entry.path().relative_to(&mod_path)?))
				} else {
					Ok(None)
				}
			})
			.flatten_ok()
			.collect::<eyre::Result<Vec<_>>>()
	}

	#[try_fn]
	fn read_mod_blob_folder(
		&self,
		id: &simple_mod_framework_types::ModID,
		blob_folder: &RelativePath
	) -> eyre::Result<Vec<(String, RelativePathBuf)>> {
		use eyre::WrapErr;

		let mod_path = self.get_mod_root(id).ok_or_eyre("No such mod")?;
		let blob_folder = blob_folder.to_logical_path(&mod_path);

		walkdir::WalkDir::new(&blob_folder)
			.sort_by_file_name()
			.into_iter()
			.map(|entry| {
				let entry = entry.wrap_err("Error reading blob folder")?;

				if entry.file_type().is_file() && !entry.file_name().to_string_lossy().ends_with(".ini") {
					Ok(Some((
						entry.path().relative_to(&blob_folder)?.to_string().to_lowercase(),
						entry.path().relative_to(&mod_path)?
					)))
				} else {
					Ok(None)
				}
			})
			.collect::<eyre::Result<Vec<_>>>()?
			.into_iter()
			.flatten()
			.collect()
	}
}

impl Output for ProjectWorld {
	fn emit_package_definition(&self, _: String) -> eyre::Result<()> {
		Ok(())
	}

	fn emit_thumbs(&self, _: String) -> eyre::Result<()> {
		Ok(())
	}

	fn emit_rpkg(
		&self,
		_: (
			rpkg_rs::resource::pdefs::PartitionId,
			rpkg_rs::resource::resource_partition::PatchId
		),
		_: &[u8]
	) -> eyre::Result<()> {
		Ok(())
	}

	fn emit_sdk_mod(&self, _: String, _: PathBuf) -> eyre::Result<()> {
		Ok(())
	}
}

impl Progress for ProjectWorld {
	fn start_progress(&self, name: &str, max: u64) -> eyre::Result<u64> {
		log::debug!("SMF progress: starting {name} ({max})");
		Ok(0)
	}

	fn start_spinner(&self, prefix: &str, target: Option<&str>, name: &str) -> eyre::Result<u64> {
		log::debug!("SMF progress: {prefix} {} {name}", target.unwrap_or(""));
		Ok(0)
	}

	fn advance_progress(&self, _: u64, _: u64) -> eyre::Result<()> {
		Ok(())
	}

	fn finish_progress(&self, _: u64) -> eyre::Result<()> {
		Ok(())
	}
}

impl Project {
	#[try_fn]
	pub async fn deploy(
		&self,
		app: &AppHandle,
		localisation_hash_list: Arc<tonytools::hashlist::HashList>,
		game: Arc<GameContext>
	) -> Result<(), eyre::Report> {
		use eyre::WrapErr;

		let _guard = self.deploy.sync.write().await;
		self.deploy.file_diagnostics.lock().clear();

		let additional_mods = app.state::<AppSettings>().settings().additional_mods.to_owned();
		let world = Arc::new(ProjectWorld::new(
			app,
			self.path.to_owned(),
			&additional_mods,
			self.deploy.file_diagnostics.clone()
		)?);

		let mod_id = world.project_mod_id().to_owned();

		let config = Arc::new(simple_mod_framework_types::Config {
			deploy_order: world.get_all_mods()?,
			mod_options: [(
				mod_id.to_owned(),
				self.settings.load().mod_options.clone().into_iter().collect()
			)]
			.into_iter()
			.collect(),
			developer_mode: true,
			..Default::default()
		});

		let enabled_mod_versions: Arc<HashMap<simple_mod_framework_types::ModID, _, _>> = config
			.deploy_order
			.iter()
			.map(|mod_id| Ok((mod_id.to_owned(), world.get_mod_manifest(mod_id)?.version.0.to_owned())))
			.collect::<Result<HashMap<_, _, _>, eyre::Report>>()?
			.into();

		let mut effective_options = IndexMap::default();
		for option in &world.get_mod_manifest(&mod_id)?.options {
			get_effective_option_values(
				&world,
				(&*game).into(),
				&config,
				&enabled_mod_versions,
				config.mod_options.get(&mod_id).unwrap(),
				&mut effective_options,
				option
			)?;
		}

		self.settings.store(
			ProjectSettings {
				mod_options: effective_options.into_iter().collect()
			}
			.into()
		);

		send_request(
			app,
			Request::Tool(ToolRequest::ProjectSettings(
				ProjectSettingsRequest::ChangeProjectSettings {
					settings: (**self.settings.load()).to_owned()
				}
			))
		)
		.map_err(|e| eyre::eyre!("{e:?}"))?;

		let cache = Cache::new(app.state::<AppSettings>().data_dir().join("smf-cache"), &game.hash)?;
		let (mut deploy_graph, enums, peacock_plugins, sdk_mods, resources_to_port) =
			analyse(&config, &world, &game, &cache)?;

		cache.gc(&deploy_graph);

		let cache = Arc::new(cache);

		let mut state = State {
			deployment: DeployContext::new(&config, &game)?,
			localisation_hash_list,
			game: game.clone(),
			config,
			world: world.clone()
		};

		state
			.prepare(
				&deploy_graph,
				enums,
				peacock_plugins,
				sdk_mods,
				resources_to_port,
				&cache
			)
			.await?;

		let state = Arc::new(state);

		// Evaluate graph
		let mut active_tasks = FuturesUnordered::new();

		let concurrency = Arc::new(tokio::sync::Semaphore::new(std::thread::available_parallelism()?.get()));

		loop {
			while let Some(ready_id) = deploy_graph.ready_mut().pop_front() {
				let ready_node = deploy_graph.take(&ready_id).unwrap();

				let cache = cache.clone();
				let state = state.clone();
				let concurrency = concurrency.clone();

				active_tasks.push(tokio::spawn(async move {
					let _permit = concurrency.acquire().await?;

					let attribution = ready_node.attribution.to_owned();
					let warn_on_identical = ready_node.operation.warn_on_identical();

					let mutations = ready_node.evaluate(&cache, &state, &ready_id).await.wrap_err_with(|| {
						format!(
							"Couldn't apply graph operation {} - {}",
							attribution.mod_id, attribution.source
						)
					})?;

					for mutation in mutations {
						state.apply(&attribution, mutation, warn_on_identical).await?;
					}

					eyre::Ok(ready_id)
				}));
			}

			if active_tasks.is_empty() && deploy_graph.nodes().is_empty() {
				break;
			}

			deploy_graph.complete(&active_tasks.next().await.unwrap()??);
		}

		let cache = Arc::into_inner(cache).unwrap();
		let state = Arc::into_inner(state).unwrap();

		cache.persist()?;

		// Will emit diagnostics for unused resources
		state.resolve_partitions().await?;

		let mut resource_states = HashMap::default();

		for (id, states) in &state.deployment.resource_states {
			let mut states = std::mem::take(&mut *states.lock().await);
			states.shrink_to_fit();
			resource_states.insert(*id, states);
		}

		log::debug!("SMF deployment complete with {} resources", resource_states.len());

		send_request(
			app,
			Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetFileIDs {
				files: resource_states
					.iter()
					.flat_map(|(id, states)| {
						states.iter().filter_map(move |(attr, state)| {
							attr.as_ref().map(|attr| {
								(
									attr.source.to_logical_path(&self.path),
									(state.metadata.resource_type, *id)
								)
							})
						})
					})
					.sorted_by_key(|(_, (ty, _))| if is_valid_entity_factory(*ty) { 0 } else { 1 })
					.into_group_map()
					.into_iter()
					.collect()
			}))
		)
		.map_err(|e| eyre::eyre!("{e:?}"))?;

		self.deploy.result.write().replace(Arc::new(SMFResult {
			resource_states,
			entity_cache: Default::default(),
			reverse_references: Default::default(),
			repository: Default::default()
		}));

		let diagnostics = world.collected_file_diagnostics();

		if !diagnostics.is_empty() {
			send_notification(
				app,
				Notification {
					kind: NotificationKind::Warning,
					title: "Potential issues found".into(),
					subtitle: "Some files have warnings or errors. Check the file browser for details.".into()
				}
			)
			.map_err(|e| eyre::eyre!("{e:?}"))?;
		}

		send_request(
			app,
			Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetFileDiagnostics {
				diagnostics
			}))
		)
		.map_err(|e| eyre::eyre!("{e:?}"))?;
	}

	fn collected_file_diagnostics(&self) -> Vec<(PathBuf, Vec<FileDiagnostic>)> {
		let mut map: IndexMap<PathBuf, Vec<FileDiagnostic>> = IndexMap::new();
		for (path, diag) in self.deploy.file_diagnostics.lock().iter().cloned() {
			map.entry(path).or_default().push(diag);
		}
		map.into_iter().collect()
	}

	pub fn source_file_for_resource(&self, resource: RuntimeID, additional_mods: &[PathBuf]) -> Option<PathBuf> {
		let deploy = self.deploy.result.read();
		let deploy = deploy.as_ref()?;

		let states = deploy.resource_states.get(&resource)?;

		let mut mod_roots: HashMap<simple_mod_framework_types::ModID, PathBuf> = HashMap::default();
		if let Ok(manifest) = fs::read(self.path.join("manifest.json"))
			&& let Ok(manifest) = serde_json::from_slice::<simple_mod_framework_types::Manifest>(&manifest)
		{
			mod_roots.insert(manifest.id, self.path.clone());
		}

		for mod_path in additional_mods {
			if let Ok(manifest) = fs::read(mod_path.join("manifest.json"))
				&& let Ok(manifest) = serde_json::from_slice::<simple_mod_framework_types::Manifest>(&manifest)
			{
				mod_roots.insert(manifest.id, mod_path.clone());
			}
		}

		for (attribution, _) in states {
			let Some(attribution) = attribution else { continue };
			let Some(mod_root) = mod_roots.get(&attribution.mod_id) else {
				continue;
			};
			let file_path = attribution.source.to_logical_path(mod_root);
			if file_path.is_file() && file_path.starts_with(&self.path) {
				return Some(file_path);
			}
		}

		None
	}

	pub fn background_deploy(self: &Arc<Self>, app: &AppHandle) {
		if app.state::<AppSettings>().settings().smf_integration && self.path.join("manifest.json").exists() {
			let app_state = app.state::<crate::model::AppState>();
			if let Some(localisation_hash_list) = app_state.tonytools_hash_list.load_full()
				&& let Some(game) = app_state.game.load().as_deref()
			{
				tauri::async_runtime::spawn({
					let project = self.clone();
					let app = app.clone();
					let game = game.smf_context();
					async move {
						let task = start_task(&app, "Deploying mod").unwrap();
						let deploy_error = project.deploy(&app, localisation_hash_list, game).await.err();

						let mut diagnostics = project.collected_file_diagnostics();
						if let Some(e) = &deploy_error {
							let error_text = format!("{e:?}");
							let error_text =
								lazy_regex::regex_replace_all!(r"^ *Location:\r?\n.*(\r?\n\r?\n|$)"m, &error_text, "");
							let error_text = error_text.trim();

							let _ = send_notification(
								&app,
								Notification {
									kind: NotificationKind::Error,
									title: "Mod failed to deploy".into(),
									subtitle: error_text.into()
								}
							);

							for entry in walkdir::WalkDir::new(&project.path).into_iter().filter_map(|x| x.ok()) {
								if entry.file_type().is_file()
									&& error_text.contains(entry.path().relative_to(&project.path).unwrap().as_str())
								{
									let diag = FileDiagnostic {
										severity: FileDiagnosticSeverity::Error,
										message: error_text.into()
									};

									if let Some((_, diags)) = diagnostics.iter_mut().find(|(p, _)| p == entry.path()) {
										diags.push(diag);
									} else {
										diagnostics.push((entry.path().into(), vec![diag]));
									}
								}
							}
						}

						let _ = send_request(
							&app,
							Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetFileDiagnostics {
								diagnostics
							}))
						);

						let _ = finish_task(&app, task);
					}
				});
			}
		}
	}
}
