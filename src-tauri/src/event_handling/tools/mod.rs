use std::{fs, path::Path, process::Command, sync::Arc};

use anyhow::{Context, Result, anyhow, bail};
use ecow::{EcoString, eco_format};
use fn_error_context::context;
use glacier_commons::{
	game::GlacierGame,
	metadata::{ResourceReference, ResourceType, RuntimeID},
	resource_type, rid
};
use glacier_formats::material::{MaterialEntity, MaterialInstance, MaterialOverride, MaterialPropertyValue};
use indexmap::IndexMap;
use itertools::Itertools;
use lazy_regex::{regex_captures, regex_replace};
use quickentity_rs::{
	apply_patch,
	entity::{CommentEntity, Entity, EntityID, SubEntity, SubType},
	generate_patch,
	patch::Patch
};
use rayon::iter::{
	IndexedParallelIterator, IntoParallelIterator, IntoParallelRefMutIterator, ParallelBridge, ParallelIterator
};
use relative_path::PathExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_slice, from_str, from_value, to_string, to_value};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tryvial::try_fn;
use uuid::Uuid;
use velcro::vec;

use crate::{
	Notification, NotificationKind,
	biome::format_json,
	convert_json_patch_to_merge_patch,
	event_handling::{
		content_search::start_content_search,
		resource_overview::{extract_file, get_extract_kinds, open_resource_overview}
	},
	finish_task,
	game::{GameFiles, custom_game_install, valid_game_path},
	general::{EMPTY_ID, REPO_ID, initialise_app, load_game_files, open_file, open_in_editor},
	model::{
		AppSettings, AppState, ContentSearchEvent, EditorData, EditorState, EditorType, Event, FileBrowserEvent,
		GameBrowserEntry, GameBrowserEvent, GameBrowserRequest, GlobalEvent, GlobalRequest, Hash, ProjectSettingsEvent,
		ProjectSettingsRequest, Request, SearchFilter, SearchSort, SettingsEvent, SettingsRequest, TabRequest,
		TabRequestData, ToolEvent, ToolRequest
	},
	ores_repo::UnlockableItem,
	send_notification, send_request, start_progress, start_task, task_progress
};

pub mod git;

#[derive(Type, Serialize, Deserialize, Clone, derive_more::Debug, PartialEq, Eq, Hash)]
#[serde(
	rename_all = "camelCase",
	rename_all_fields = "camelCase",
	tag = "type",
	content = "data"
)]
pub enum FileAction {
	NormaliseQN,
	ConvertEntityToPatch,
	ConvertPatchToEntity,
	ConvertRepoPatchToMergePatch,
	ConvertRepoPatchToJsonPatch,
	ConvertUnlockablesPatchToMergePatch,
	ConvertUnlockablesPatchToJsonPatch,
	CreateMaterialEntity,
	PatchThisEntity
}

impl std::fmt::Display for FileAction {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::NormaliseQN => write!(f, "Normalise"),
			Self::ConvertEntityToPatch => write!(f, "Convert to Patch"),
			Self::ConvertPatchToEntity => write!(f, "Convert to Entity"),
			Self::ConvertRepoPatchToMergePatch => write!(f, "Convert to repository.json"),
			Self::ConvertRepoPatchToJsonPatch => write!(f, "Convert to JSON.patch.json"),
			Self::ConvertUnlockablesPatchToMergePatch => {
				write!(f, "Convert to unlockables.json")
			}
			Self::ConvertUnlockablesPatchToJsonPatch => {
				write!(f, "Convert to JSON.patch.json")
			}
			Self::CreateMaterialEntity => write!(f, "Create Material Entity"),
			Self::PatchThisEntity => write!(f, "Patch This Entity")
		}
	}
}

impl FileAction {
	#[try_fn]
	pub fn all_available(path: &Path) -> Result<Vec<Self>> {
		let extension = path.file_name().context("No file name")?.to_string_lossy();

		let Some((_, extension)) = extension.split_once('.') else {
			return Ok(vec![]);
		};

		match extension {
			"entity.json" => vec![Self::NormaliseQN, Self::ConvertEntityToPatch, Self::PatchThisEntity],
			"entity.patch.json" => vec![Self::NormaliseQN, Self::ConvertPatchToEntity, Self::PatchThisEntity],
			"repository.json" => vec![Self::ConvertRepoPatchToJsonPatch],
			"unlockables.json" => vec![Self::ConvertUnlockablesPatchToJsonPatch],
			"JSON.patch.json" => vec![
				Self::ConvertRepoPatchToMergePatch,
				Self::ConvertUnlockablesPatchToMergePatch,
			],
			"material.json" => vec![Self::CreateMaterialEntity],
			_ => vec![]
		}
	}

	pub fn icon(&self) -> String {
		match self {
			Self::NormaliseQN => "fa-solid fa-rotate".into(),
			Self::ConvertEntityToPatch => "fa-solid fa-right-left".into(),
			Self::ConvertPatchToEntity => "fa-solid fa-right-left".into(),
			Self::ConvertRepoPatchToMergePatch => "fa-solid fa-right-left".into(),
			Self::ConvertRepoPatchToJsonPatch => "fa-solid fa-right-left".into(),
			Self::ConvertUnlockablesPatchToMergePatch => "fa-solid fa-right-left".into(),
			Self::ConvertUnlockablesPatchToJsonPatch => "fa-solid fa-right-left".into(),
			Self::CreateMaterialEntity => "fa fa-plus".into(),
			Self::PatchThisEntity => "fa fa-plus".into()
		}
	}

	pub async fn perform(self, app: &AppHandle, path: &Path) -> Result<()> {
		match self {
			Self::NormaliseQN => normalise_qn_file(app, path),
			Self::ConvertEntityToPatch => convert_entity_to_patch(app, path),
			Self::ConvertPatchToEntity => convert_patch_to_entity(app, path),
			Self::ConvertRepoPatchToMergePatch => convert_repo_to_merge_patch(app, path),
			Self::ConvertRepoPatchToJsonPatch => convert_repo_to_json_patch(app, path),
			Self::ConvertUnlockablesPatchToMergePatch => convert_unlockables_to_merge_patch(app, path),
			Self::ConvertUnlockablesPatchToJsonPatch => convert_unlockables_to_json_patch(app, path),
			Self::CreateMaterialEntity => create_material_entity(app, path),
			Self::PatchThisEntity => patch_this_entity(app, path).await
		}
	}
}

#[try_fn]
pub fn normalise_qn_file(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	let task = start_task(
		app,
		format!("Normalising {}", path.file_name().unwrap().to_string_lossy())
	)?;

	let extension = path
		.file_name()
		.context("No file name")?
		.to_string_lossy()
		.split('.')
		.skip(1)
		.collect_vec()
		.join(".");

	if let Some(game) = app_state.game.load().as_ref() {
		match extension.as_ref() {
			"entity.json" => {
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
				entity.comments = vec![]; // we don't need them here, since they get erased by the conversion to RT anyway

				let mut reconverted = match game.version() {
					GlacierGame::H1 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h1::STemplateEntity, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::H2 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h2::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::H3 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h3::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::FL => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::fl::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}
				};

				reconverted.comments = comments;

				fs::write(path, format_json(to_string(&reconverted)?)?)?;

				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "File normalised".into(),
						subtitle: "The entity file has been re-saved in canonical format.".into()
					}
				)?;
			}

			"entity.patch.json" => {
				let patch: Patch =
					from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity")?;

				let mut entity = (*game.extract_entity(patch.factory)?).to_owned();

				let base = entity.to_owned();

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
				entity.comments = vec![];

				let mut reconverted = match game.version() {
					GlacierGame::H1 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h1::STemplateEntity, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::H2 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h2::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::H3 => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::h3::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}

					GlacierGame::FL => {
						let (fac, fac_meta, blu, blu_meta): (glacier_bin1::game::fl::STemplateEntityFactory, _, _, _) =
							entity.to_game().map_err(|x| anyhow!("QuickEntity error: {:?}", x))?;
						Entity::from_game(&fac, &fac_meta, &blu, &blu_meta, false)
							.map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					}
				};

				reconverted.comments = comments;

				fs::write(
					path,
					format_json(to_string(
						&generate_patch(&base, &reconverted).map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
					)?)?
				)?;

				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "File normalised".into(),
						subtitle: "The patch file has been re-saved in canonical format.".into()
					}
				)?;
			}

			_ => {
				Err(anyhow!("Can't normalise non-QN files"))?;
				panic!();
			}
		}
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't normalise QuickEntity files without a copy of the game selected.".into()
			}
		)?;
	}

	finish_task(app, task)?;
}

#[try_fn]
pub fn convert_entity_to_patch(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	if let Some(game) = app_state.game.load().as_ref() {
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

		let base = game.extract_entity(entity.factory)?;

		fs::write(
			{
				let mut x = path.to_owned();
				x.pop();
				x.push(
					path.file_name()
						.context("No file name")?
						.to_string_lossy()
						.replace(".entity.json", ".entity.patch.json")
				);
				x
			},
			format_json(to_string(
				&generate_patch(&base, &entity).map_err(|x| anyhow!("QuickEntity error: {:?}", x))?
			)?)?
		)?;

		fs::remove_file(path)?;

		send_notification(
			app,
			Notification {
				kind: NotificationKind::Success,
				title: "File converted to patch".into(),
				subtitle: "The entity.json file has been converted into a patch file.".into()
			}
		)?;
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between entity and patch without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub fn convert_patch_to_entity(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	let patch: Patch = from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity")?;

	if let Some(game) = app_state.game.load().as_ref() {
		let mut entity = (*game.extract_entity(patch.factory)?).to_owned();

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

		fs::write(
			{
				let mut x = path.to_owned();
				x.pop();
				x.push(
					path.file_name()
						.context("No file name")?
						.to_string_lossy()
						.replace(".entity.patch.json", ".entity.json")
				);
				x
			},
			format_json(to_string(&entity)?)?
		)?;

		fs::remove_file(path)?;

		send_notification(
			app,
			Notification {
				kind: NotificationKind::Success,
				title: "File converted to entity.json".into(),
				subtitle: "The patch file has been converted into an entity.json file.".into()
			}
		)?;
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between entity and patch without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub async fn patch_this_entity(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	let extension = path
		.file_name()
		.context("No file name")?
		.to_string_lossy()
		.split('.')
		.skip(1)
		.collect_vec()
		.join(".");

	let base = match extension.as_ref() {
		"entity.json" => {
			Arc::new(from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity")?)
		}

		"entity.patch.json" => {
			let patch: Patch =
				from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid entity patch")?;

			if let Some(game) = app_state.game.load().as_ref()
				&& let Some(project) = app_state.project.load().as_ref()
				&& let Ok(relative_file) = path.relative_to(&project.path)
				&& let Some(deploy_result) = project.deploy.result.read().as_ref()
				&& let Some((_, temp_state)) = deploy_result.resource_states.get(&patch.factory).and_then(|states| {
					states.iter().find(|(attribution, _)| {
						attribution.as_ref().is_some_and(|attribution| {
							attribution.source == relative_file && attribution.script_identifier.is_none()
						})
					})
				})
				&& let Some((_, tblu_state)) = deploy_result.resource_states.get(&patch.blueprint).and_then(|states| {
					states.iter().find(|(attribution, _)| {
						attribution.as_ref().is_some_and(|attribution| {
							attribution.source == relative_file && attribution.script_identifier.is_none()
						})
					})
				}) {
				macro_rules! impl_game {
					($ty:ty) => {{
						let factory = glacier_bin1::deserialize::<$ty>(&temp_state.data)?;
						let blueprint = glacier_bin1::deserialize(&tblu_state.data)?;
						Entity::from_game(
							&factory,
							&temp_state.metadata,
							&blueprint,
							&tblu_state.metadata,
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

				Arc::new(entity)
			} else {
				send_notification(
					app,
					Notification {
						kind: NotificationKind::Error,
						title: "Unknown patch".into(),
						subtitle: "The selected file is not included in the current deploy configuration.".into()
					}
				)?;
				return Ok(());
			}
		}

		_ => {
			bail!("Can't patch non-QN files");
		}
	};

	let id = Uuid::new_v4();
	let name = format!(
		"Patch to {}",
		path.file_name().context("No file name")?.to_string_lossy()
	);

	app_state
		.editor_states
		.insert(
			id.to_owned(),
			EditorState {
				file: None,
				data: EditorData::QNPatch {
					base: base.clone(),
					current: (*base).clone().into(),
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
				name,
				editor_type: EditorType::QNPatch
			}
		})
	)?;
}

#[try_fn]
pub fn convert_repo_to_merge_patch(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	if let Some(game) = app_state.game.load().as_ref()
		&& let Some(repo) = game.repository()
	{
		if game.resource_type(
			from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
				.context("Invalid JSON")?
				.get("id")
				.context("Patch had no id key")?
				.as_str()
				.context("id key was not string")?
				.parse::<RuntimeID>()
				.context("id key was invalid")?
		) == Some(resource_type!("REPO"))
		{
			let mut current = to_value(
				repo.iter()
					.cloned()
					.map(|x| (x.id, x.data))
					.collect::<IndexMap<Uuid, IndexMap<String, Value>>>()
			)?;

			let base = current.to_owned();

			let patch: Vec<json_patch::PatchOperation> = from_value(
				from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
					.context("Invalid JSON")?
					.get("patch")
					.context("No patch key")?
					.to_owned()
			)
			.context("Invalid JSON patch")?;

			json_patch::patch(&mut current, &patch)?;

			let patch = json_patch::diff(&base, &current);

			fs::write(
				{
					let mut x = path.to_owned();
					x.pop();
					x.push(
						path.file_name()
							.context("No file name")?
							.to_string_lossy()
							.replace(".JSON.patch.json", ".repository.json")
					);
					x
				},
				format_json(to_string(&convert_json_patch_to_merge_patch(&current, &patch)?)?)?
			)?;

			fs::remove_file(path)?;

			send_notification(
				app,
				Notification {
					kind: NotificationKind::Success,
					title: "File converted to repository.json".into(),
					subtitle: "The patch file has been converted into a repository.json file.".into()
				}
			)?;
		} else {
			send_notification(
				app,
				Notification {
					kind: NotificationKind::Error,
					title: "Not a repository patch".into(),
					subtitle: "This patch is for a different type of file, so it can't be converted to a \
					           repository.json file."
						.into()
				}
			)?;
		}
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between patch formats without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub fn convert_repo_to_json_patch(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	if let Some(game) = app_state.game.load().as_ref()
		&& let Some(repo) = game.repository()
	{
		let mut current = to_value(
			repo.iter()
				.cloned()
				.map(|x| (x.id, x.data))
				.collect::<IndexMap<Uuid, IndexMap<String, Value>>>()
		)?;

		let base = current.to_owned();

		let patch: Value = from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid JSON")?;

		json_patch::merge(&mut current, &patch);

		send_request(
			app,
			Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
				base,
				current,
				save_path: {
					let mut x = path.to_owned();
					x.pop();
					x.push(
						path.file_name()
							.context("No file name")?
							.to_string_lossy()
							.replace(".repository.json", ".JSON.patch.json")
					);
					x
				},
				id: REPO_ID
			})
		)?;

		fs::remove_file(path)?;

		send_notification(
			app,
			Notification {
				kind: NotificationKind::Success,
				title: "File converted to JSON.patch.json".into(),
				subtitle: "The patch file has been converted into a JSON.patch.json file.".into()
			}
		)?;
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between patch formats without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub fn convert_unlockables_to_merge_patch(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	if let Some(game) = app_state.game.load().as_ref() {
		if from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
			.context("Invalid JSON")?
			.get("file")
			.context("Patch had no file key")?
			.as_str()
			.context("File key was not string")?
			.parse::<RuntimeID>()
			.context("File key was invalid")?
			== game.unlockables_id()
		{
			let mut current = to_value(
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

			let base = current.to_owned();

			let patch: Vec<json_patch::PatchOperation> = from_value(
				from_slice::<Value>(&fs::read(path).context("Couldn't read file")?)
					.context("Invalid JSON")?
					.get("patch")
					.context("No patch key")?
					.to_owned()
			)
			.context("Invalid JSON patch")?;

			json_patch::patch(&mut current, &patch)?;

			let patch = json_patch::diff(&base, &current);

			fs::write(
				{
					let mut x = path.to_owned();
					x.pop();
					x.push(
						path.file_name()
							.context("No file name")?
							.to_string_lossy()
							.replace(".JSON.patch.json", ".unlockables.json")
					);
					x
				},
				format_json(to_string(&convert_json_patch_to_merge_patch(&current, &patch)?)?)?
			)?;

			fs::remove_file(path)?;

			send_notification(
				app,
				Notification {
					kind: NotificationKind::Success,
					title: "File converted to unlockables.json".into(),
					subtitle: "The patch file has been converted into a unlockables.json file.".into()
				}
			)?;
		} else {
			send_notification(
				app,
				Notification {
					kind: NotificationKind::Error,
					title: "Not an unlockables patch".into(),
					subtitle: "This patch is for a different type of file, so it can't be converted to a \
					           unlockables.json file."
						.into()
				}
			)?;
		}
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between patch formats without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub fn convert_unlockables_to_json_patch(app: &AppHandle, path: &Path) -> Result<()> {
	let app_state = app.state::<AppState>();

	if let Some(game) = app_state.game.load().as_ref() {
		let mut current = to_value(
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

		let base = current.to_owned();

		let patch: Value = from_slice(&fs::read(path).context("Couldn't read file")?).context("Invalid JSON")?;

		json_patch::merge(&mut current, &patch);

		send_request(
			app,
			Request::Global(GlobalRequest::ComputeJSONPatchAndSave {
				base,
				current,
				save_path: {
					let mut x = path.to_owned();
					x.pop();
					x.push(
						path.file_name()
							.context("No file name")?
							.to_string_lossy()
							.replace(".unlockables.json", ".JSON.patch.json")
					);
					x
				},
				id: game.unlockables_id()
			})
		)?;

		fs::remove_file(path)?;

		send_notification(
			app,
			Notification {
				kind: NotificationKind::Success,
				title: "File converted to JSON.patch.json".into(),
				subtitle: "The patch file has been converted into a JSON.patch.json file.".into()
			}
		)?;
	} else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "No game selected".into(),
				subtitle: "You can't convert between patch formats without a copy of the game selected.".into()
			}
		)?;
	}
}

#[try_fn]
pub fn create_material_entity(app: &AppHandle, path: &Path) -> Result<()> {
	let material = from_slice::<MaterialInstance>(&fs::read(path).context("Couldn't read file")?)
		.context("Invalid material instance")?;

	let Some(material_path) = material.id.get_path() else {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "Material has no path".into(),
				subtitle: "The material instance must have a known path to automatically create an associated \
				           material entity."
					.into()
			}
		)?;
		return Ok(());
	};

	let factory = regex_replace!(r"mi$", &material_path, "entitytype");
	let blueprint = regex_replace!(r"mi$", &material_path, "entityblueprint");

	if *factory == *material_path || *blueprint == *material_path {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "Material path invalid".into(),
				subtitle: "The material instance's path cannot be automatically converted into a material entity."
					.into()
			}
		)?;
		return Ok(());
	}

	fs::write(
		path.with_extension("entity.json"),
		format_json(to_string(&MaterialEntity {
			factory: RuntimeID::from_path(&factory),
			blueprint: RuntimeID::from_path(&blueprint),
			material: material.id,
			overrides: material
				.binder
				.properties
				.into_iter()
				.filter_map(|(prop, val)| match val {
					MaterialPropertyValue::Float { enabled, value } if enabled => {
						Some((prop, MaterialOverride::Float(value)))
					}
					MaterialPropertyValue::Vector { enabled, value } if enabled && [2, 3, 4].contains(&value.len()) => {
						Some((prop, MaterialOverride::Vector(value)))
					}
					MaterialPropertyValue::Texture { enabled, value, .. } if enabled => {
						Some((prop.trim_prefix("map").into(), MaterialOverride::Texture(value)))
					}
					MaterialPropertyValue::Colour { enabled, value } if enabled => {
						Some((prop, MaterialOverride::Color(value)))
					}
					_ => None
				})
				.collect()
		})?)?
	)?;
}

#[try_fn]
#[context("Couldn't handle tool event")]
pub async fn handle_tool_event(app: &AppHandle, event: ToolEvent) -> Result<()> {
	let app_settings = app.state::<AppSettings>();
	let app_state = app.state::<AppState>();

	match event {
		ToolEvent::FileBrowser(event) => match event {
			FileBrowserEvent::Select { path } => {
				if let Some(path) = path {
					open_file(app, path).await?;
				}
			}

			FileBrowserEvent::Create { path, is_folder } => {
				let task = start_task(
					app,
					format!(
						"Creating {} {}",
						if is_folder { "folder" } else { "file" },
						path.file_name().unwrap().to_string_lossy()
					)
				)?;

				if is_folder {
					fs::create_dir(path)?;
				} else if path.extension().is_some() {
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
							fs::write(
								path,
								to_string(&Entity {
									factory: EMPTY_ID,
									blueprint: EMPTY_ID,
									root_entity: 0xfffffffffffffffe.into(),
									sub_entities: velcro::map_iter! {
										EntityID::from(0xfffffffffffffffe): SubEntity {
											parent: None,
											name: "Scene".into(),
											factory: ResourceReference {
												id: if let Some(game) = app_state.game.load().as_ref() && game.version() == GlacierGame::FL {
													rid!("[modules:/zspatialentity.class].entitytype")
												} else {
													rid!("[modules:/zspatialentity.class].pc_entitytype")
												},
												flags: Default::default()
											},
											blueprint: if let Some(game) = app_state.game.load().as_ref() && game.version() == GlacierGame::FL {
												rid!("[modules:/zspatialentity.class].entityblueprint")
											} else {
												rid!("[modules:/zspatialentity.class].pc_entityblueprint")
											},
											..Default::default()
										}
									}
									.map(|(x, y)| (x.to_owned(), y))
									.collect(),
									property_overrides: vec![],
									override_deletes: vec![],
									pin_connection_overrides: vec![],
									pin_connection_override_deletes: vec![],
									external_scenes: vec![],
									sub_type: SubType::Scene,
									quickentity_version: 3.2,
									extra_factory_references: vec![],
									extra_blueprint_references: vec![],
									comments: vec![]
								})?
							)?;
						}

						ext if ext.ends_with(".json") => {
							fs::write(path, "{}")?;
						}

						_ => {
							fs::write(path, "")?;
						}
					}
				} else {
					fs::write(path, "")?;
				}

				finish_task(app, task)?;
			}

			FileBrowserEvent::Delete { path } => {
				let task = start_task(
					app,
					format!("Moving {} to bin", path.file_name().unwrap().to_string_lossy())
				)?;

				trash::delete(path)?;

				finish_task(app, task)?;
			}

			FileBrowserEvent::Rename { old_path, new_path } => {
				let task = start_task(
					app,
					format!(
						"Renaming {} to {}",
						old_path.file_name().unwrap().to_string_lossy(),
						new_path.file_name().unwrap().to_string_lossy()
					)
				)?;

				fs::rename(old_path, new_path)?;

				finish_task(app, task)?;
			}

			FileBrowserEvent::PerformFileAction { path, action } => {
				action.perform(app, &path).await?;
			}

			FileBrowserEvent::NewLocalMod { id, name, authors } => {
				let id: EcoString = id.into();
				let name = name.into();
				let authors = authors.split(",").map(|x| EcoString::from(x.trim())).collect();

				if let Some(game) = app_state.game.load().as_ref()
					&& let Some(smf_path) = crate::git::get_smf_path(game.install())?
				{
					let task = start_task(app, format!("Creating new mod {name}"))?;

					match crate::git::create_local_mod(&smf_path.join("Mods"), id.to_owned(), name, authors).await {
						Ok(_) => crate::handle_event(
							app,
							Event::Global(GlobalEvent::LoadWorkspace(smf_path.join("Mods").join(id)))
						),

						Err(e) => {
							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Failed to create mod".into(),
									subtitle: format!("{e:?}")
								}
							)?;
						}
					}

					finish_task(app, task)?;
				} else {
					send_notification(
						app,
						Notification {
							kind: NotificationKind::Error,
							title: "Game or SMF path unavailable".into(),
							subtitle: "A game must be selected and SMF must have been deployed at least once to \
							           create a new mod."
								.into()
						}
					)?;
				}
			}

			FileBrowserEvent::NewGithubMod { id, name, authors } => {
				let id: EcoString = id.into();
				let name = name.into();
				let authors = authors.split(",").map(|x| EcoString::from(x.trim())).collect();

				if let Some(game) = app_state.game.load().as_ref()
					&& let Some(smf_path) = crate::git::get_smf_path(game.install())?
					&& let Some(token) = app_settings.settings().github.token.as_ref()
				{
					match Command::new("git").arg("version").status() {
						Err(_) => {
							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Couldn't run Git".into(),
									subtitle: "Git is not installed or is unavailable. You'll need to install Git to \
									           create a new mod on GitHub."
										.into()
								}
							)?;
							return Ok(());
						}

						Ok(status) if !status.success() => {
							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Couldn't run Git".into(),
									subtitle: "Running `git version` failed".into()
								}
							)?;
							return Ok(());
						}

						_ => {}
					}

					let task = start_task(app, format!("Creating new mod {name}"))?;

					match crate::git::create_github_mod(&token, &smf_path.join("Mods"), id.to_owned(), name, authors)
						.await
					{
						Ok(_) => crate::handle_event(
							app,
							Event::Global(GlobalEvent::LoadWorkspace(smf_path.join("Mods").join(id)))
						),

						Err(e) => {
							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Failed to create mod".into(),
									subtitle: format!("{e:?}")
								}
							)?;
						}
					}

					finish_task(app, task)?;
				} else {
					send_notification(
						app,
						Notification {
							kind: NotificationKind::Error,
							title: "Game or SMF path unavailable".into(),
							subtitle: "A game must be selected and SMF must have been deployed at least once to \
							           create a new mod."
								.into()
						}
					)?;
				}
			}
		},

		ToolEvent::Git(event) => git::handle(app, event).await?,

		ToolEvent::GameBrowser(event) => match event {
			GameBrowserEvent::Select { resource } => {
				open_resource_overview(app, resource.0).await?;
			}

			GameBrowserEvent::Search { query, filter, sort } => {
				let task = start_task(app, format!("Searching game files for {query}"))?;

				if let Some(game) = app_state.game.load().as_ref() {
					let filter_includes: &[ResourceType] = match filter {
						SearchFilter::All => &[],
						SearchFilter::Templates => &[
							resource_type!("TEMP"),
							resource_type!("CPPT"),
							resource_type!("ASET"),
							resource_type!("UICT"),
							resource_type!("MATT"),
							resource_type!("WSWT"),
							resource_type!("ECPT"),
							resource_type!("AIBX"),
							resource_type!("WSGT")
						],
						SearchFilter::Classes => &[resource_type!("CPPT")],
						SearchFilter::Models => {
							&[resource_type!("PRIM"), resource_type!("BORG"), resource_type!("ALOC")]
						}
						SearchFilter::Textures => &[resource_type!("TEXT"), resource_type!("TEXD")],
						SearchFilter::Sound => &[
							resource_type!("WBNK"),
							resource_type!("WWFX"),
							resource_type!("WWEV"),
							resource_type!("WWES"),
							resource_type!("WWEM")
						]
					};

					let query = match query.compile() {
						Ok(query) => query,
						Err(e) => {
							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Invalid search query".into(),
									subtitle: format!("{e:?}")
								}
							)?;

							finish_task(app, task)?;

							return Ok(());
						}
					};

					send_request(
						app,
						Request::Tool(ToolRequest::GameBrowser(GameBrowserRequest::NewTree {
							game_description: format!("{} ({})", game.version(), game.platform()),
							entries: {
								let mut entries: Vec<_> = if matches!(filter, SearchFilter::All) {
									game.all_resources()
										.par_bridge()
										.map(|id| (id, id.get_info(), game.resource_type(id).unwrap()))
										.filter(|(id, info, resource_type)| {
											let mut s = if let Some(info) = &info {
												format!(
													"!{}.{}!{}!{}",
													id.to_hash(),
													resource_type,
													info.path.as_deref().unwrap_or(""),
													info.hint.as_deref().unwrap_or(""),
												)
											} else {
												format!("!{}.{}", id.to_hash(), resource_type)
											};
											s.make_ascii_lowercase();
											query.is_match(s)
										})
										.map(|(id, info, resource_type)| {
											let (path, hint) = if let Some(info) = info {
												(info.path, info.hint)
											} else {
												(None, None)
											};

											let rrid = game.to_rrid(id);

											let partition = game
												.partition_manager()
												.partitions
												.iter()
												.find(|x| x.contains(&rrid))
												.unwrap();

											(
												partition,
												GameBrowserEntry {
													hash: Hash(id),
													path,
													hint,
													resource_type,
													partition: {
														(
															partition.partition_info().id.to_string(),
															partition
																.partition_info()
																.name
																.to_owned()
																.unwrap_or("<unnamed>".into())
														)
													},
													order: None,
													extract_kinds: get_extract_kinds(game, id)
														.unwrap_or_default()
														.into_iter()
														.map(|x| (x.to_string(), x))
														.collect()
												}
											)
										})
										.collect()
								} else {
									game.all_resources()
										.par_bridge()
										.map(|id| (id, game.resource_type(id).unwrap()))
										.filter_map(|(id, resource_type)| {
											filter_includes.contains(&resource_type).then_some((
												id,
												id.get_info(),
												resource_type
											))
										})
										.filter(|(id, info, resource_type)| {
											let mut s = if let Some(info) = &info {
												format!(
													"!{}.{}!{}!{}",
													info.path.as_deref().unwrap_or(""),
													info.hint.as_deref().unwrap_or(""),
													id.to_hash(),
													resource_type
												)
											} else {
												format!("!{}.{}", id.to_hash(), resource_type)
											};
											s.make_ascii_lowercase();
											query.is_match(s)
										})
										.map(|(id, info, resource_type)| {
											let (path, hint) = if let Some(info) = info {
												(info.path, info.hint)
											} else {
												(None, None)
											};

											let rrid = game.to_rrid(id);

											let partition = game
												.partition_manager()
												.partitions
												.iter()
												.find(|x| x.contains(&rrid))
												.unwrap();

											(
												partition,
												GameBrowserEntry {
													hash: Hash(id),
													path,
													hint,
													resource_type,
													partition: {
														(
															partition.partition_info().id.to_string(),
															partition
																.partition_info()
																.name
																.to_owned()
																.unwrap_or("<unnamed>".into())
														)
													},
													order: None,
													extract_kinds: get_extract_kinds(game, id)
														.unwrap_or_default()
														.into_iter()
														.map(|x| (x.to_string(), x))
														.collect()
												}
											)
										})
										.collect()
								};

								if let Some((sort, descending)) = sort {
									match sort {
										SearchSort::Size => {
											entries.par_iter_mut().try_for_each(|(partition, entry)| {
												let size =
													partition.get_resource_info(&game.to_rrid(entry.hash.0))?.size();

												entry.order = Some(if descending { u32::MAX - size } else { size });

												anyhow::Ok(())
											})?;
										}
									}
								}

								entries.into_iter().map(|(_, entry)| entry).collect()
							}
						}))
					)?;
				}

				finish_task(app, task)?;
			}

			GameBrowserEvent::OpenInEditor { resource } => {
				if let Some(game) = app_state.game.load().as_ref() {
					open_in_editor(app, game, resource.0).await?;
				}
			}

			GameBrowserEvent::Extract { resource, kind } => {
				if let Some(game) = app_state.game.load().as_ref()
					&& let Some(sweet_hash_list) = app_state.sweet_hash_list.load().as_ref()
				{
					let hash = resource.0;

					let task = start_task(app, format!("Extracting {hash}"))?;
					match extract_file(game, sweet_hash_list, hash, kind) {
						Ok(extracted) => {
							finish_task(app, task)?;

							let mut last_filename = None;
							let mut last_dir = None;
							for file in extracted {
								let ext = regex_captures!(r"\.(.+)$", &file.suffix).unwrap().1;

								let mut dialog = app.dialog().file().set_title("Extract file");

								if let Some(dir) = last_dir.as_ref() {
									dialog = dialog.set_directory(dir);
								} else if let Some(project) = app_state.project.load().as_ref() {
									dialog = dialog.set_directory(&project.path);
								}

								if let Some(path) = dialog
									.set_file_name(format!(
										"{}{}",
										last_filename.as_ref().unwrap_or(&hash.to_hash()),
										file.suffix
									))
									.add_filter(format!("{ext} file"), &[ext])
									.blocking_save_file()
								{
									let path = path.as_path().context("Invalid path")?;
									fs::write(path, file.data)?;
									last_filename = path
										.file_name()
										.and_then(|x| x.to_str())
										.map(|x| x.trim_end_matches(&*file.suffix).to_owned());
									last_dir = path.parent().map(|x| x.to_owned());
								}
							}
						}

						Err(e) => {
							finish_task(app, task)?;

							send_notification(
								app,
								Notification {
									kind: NotificationKind::Error,
									title: "Error extracting resource".into(),
									subtitle: format!("{e:?}")
								}
							)?;
						}
					}
				}
			}

			GameBrowserEvent::MassExtract {
				resources,
				kinds,
				use_paths
			} => {
				if let Some(game) = app_state.game.load().as_ref()
					&& let Some(sweet_hash_list) = app_state.sweet_hash_list.load().as_ref()
				{
					let mut dialog = app.dialog().file().set_title("Extract to folder");

					if let Some(project) = app_state.project.load().as_ref() {
						dialog = dialog.set_directory(&project.path);
					}

					if let Some(path) = dialog.blocking_pick_folder() {
						let path = path.as_path().context("Invalid path")?;

						let task = start_progress(app, "Extracting resources")?;
						let total = resources.len();

						let path_prefix = if use_paths {
							let mut paths = resources
								.iter()
								.filter_map(|x| x.0.get_path())
								.map(|mut path| {
									while let Some((_, inner)) = regex_captures!(r"^\[(.+?)\]", &path) {
										path = inner.into();
									}

									path.split("/").map(|x| x.to_owned()).collect_vec()
								})
								.collect_vec();

							paths.pop().map(|longest_prefix| {
								longest_prefix
									.into_iter()
									.enumerate()
									.take_while(|(idx, element)| paths.iter().all(|arr| arr.get(*idx) == Some(element)))
									.map(|(_, x)| x)
									.collect_vec()
									.join("/")
									+ "/"
							})
						} else {
							None
						};

						resources
							.into_par_iter()
							.enumerate()
							.try_for_each(|(progress, resource)| {
								let id = resource.0;

								let resource_type = game.resource_type(id).context("No such resource")?;

								for kind in kinds
									.iter()
									.filter_map(|(ty, kind)| (*ty == resource_type).then_some(kind))
									.cloned()
								{
									let Ok(extracted) = extract_file(game, sweet_hash_list, id, kind) else {
										return Ok(());
									};

									for file in extracted {
										if use_paths {
											if let Some(mut resource_path) = id.get_path() {
												while let Some((_, inner)) =
													regex_captures!(r"^\[(.+?)\]", &resource_path)
												{
													resource_path = inner.into();
												}

												let resource_path = resource_path
													.strip_prefix(path_prefix.as_deref().unwrap_or(""))
													.unwrap_or(&resource_path);

												let (parent, filename) =
													resource_path.rsplit_once("/").unwrap_or(("", resource_path));

												let parent = parent
													.split("/")
													.map(|s| regex_replace!(r#"[/<>:"\\|?*^]|([ .]$)"#, s, ""))
													.collect_vec()
													.join("/");

												let filename = regex_replace!(r#"[/<>:"\\|?*^]|([ .]$)"#, filename, "");

												let parent_dir = path.join(&*parent);
												fs::create_dir_all(&parent_dir)?;
												fs::write(
													parent_dir.join(format!("{}{}", filename, file.suffix)),
													file.data
												)?;
											} else if let Some(hint) = id.get_info().and_then(|x| x.hint) {
												fs::write(
													path.join(format!("{} ({}){}", hint, id.to_hash(), file.suffix)),
													file.data
												)?;
											} else {
												fs::write(
													path.join(format!("{}{}", id.to_hash(), file.suffix)),
													file.data
												)?;
											}
										} else {
											fs::write(
												path.join(format!("{}{}", id.to_hash(), file.suffix)),
												file.data
											)?;
										}
									}
								}

								let _ = task_progress(app, task, (progress as f32) / (total as f32));

								anyhow::Ok(())
							})?;

						finish_task(app, task)?;
					}
				}
			}
		},

		ToolEvent::Settings(event) => match event {
			SettingsEvent::Initialise => {
				initialise_app(app).await?;
			}

			SettingsEvent::ChangeGameInstall { path } => {
				if path != app_settings.settings().game_path {
					if let Some(path) = &path
						&& !valid_game_path(path)
					{
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Invalid game path".into(),
								subtitle: "Make sure to select the Retail path containing the game executable.".into()
							}
						)?;

						return Ok(());
					}

					if let Some(path) = &path
						&& !app_state.game_installs.iter().any(|x| x.path == *path)
					{
						let mut custom_game_paths = app_settings.settings().custom_game_paths.to_owned();
						if !custom_game_paths.contains(path) {
							custom_game_paths.push(path.to_owned());
							app_settings.set_custom_game_paths(custom_game_paths)?;
						}
					}

					app_settings.set_game_path(path)?;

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

					load_game_files(app).await?;
				}
			}

			SettingsEvent::RemoveCustomGamePath { path } => {
				let mut custom_game_paths = app_settings.settings().custom_game_paths.to_owned();
				custom_game_paths.retain(|x| *x != path);
				app_settings.set_custom_game_paths(custom_game_paths)?;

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
			}

			SettingsEvent::AddAdditionalMod { path } => {
				if !path.join("manifest.json").is_file() {
					send_notification(
						app,
						Notification {
							kind: NotificationKind::Error,
							title: "Invalid mod folder".into(),
							subtitle: "The selected folder should contain a manifest.json file.".into()
						}
					)?;

					return Ok(());
				}

				let mut additional_mods = app_settings.settings().additional_mods.to_owned();
				if !additional_mods.contains(&path) {
					additional_mods.push(path);
					app_settings.set_additional_mods(additional_mods)?;
				}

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

				if let Some(project) = app_state.project.load().as_ref() {
					project.background_deploy(app);
				}
			}

			SettingsEvent::RemoveAdditionalMod { path } => {
				let mut additional_mods = app_settings.settings().additional_mods.to_owned();
				additional_mods.retain(|x| *x != path);
				app_settings.set_additional_mods(additional_mods)?;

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

				if let Some(project) = app_state.project.load().as_ref() {
					project.background_deploy(app);
				}
			}

			SettingsEvent::ChangeColourblindMode { value } => {
				app_settings.set_colourblind_mode(value)?;
			}

			SettingsEvent::ChangeEditorConnection { value } => {
				app_settings.set_editor_connection(value)?;

				if !value && app_state.editor_connection.is_connected().await {
					app_state.editor_connection.disconnect().await?;
				}
			}

			SettingsEvent::ChangeSMFIntegration { value } => {
				app_settings.set_smf_integration(value)?;
			}
		},

		ToolEvent::ProjectSettings(event) => match event {
			ProjectSettingsEvent::Initialise => {
				if let Some(project) = app_state.project.load().as_ref() {
					send_request(
						app,
						Request::Tool(ToolRequest::ProjectSettings(
							ProjectSettingsRequest::ChangeProjectSettings {
								settings: (*project.settings.load_full()).to_owned()
							}
						))
					)?;
				}
			}

			ProjectSettingsEvent::ChangeProjectSettings { settings } => {
				if let Some(project) = app_state.project.load().as_ref() {
					project.settings.store(settings.into());
					project.save()?;
				}
			}
		},

		ToolEvent::ContentSearch(event) => match event {
			ContentSearchEvent::Search {
				query,
				resource_types,
				partitions_to_search
			} => {
				start_content_search(app, query, resource_types, partitions_to_search).await?;
			}
		}
	}
}
