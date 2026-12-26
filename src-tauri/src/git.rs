use std::{
	fs,
	ops::Deref,
	path::{Path, PathBuf}
};

use anyhow::{Context, Result, anyhow, bail};
use ecow::EcoString;
use fn_error_context::context;
use glacier_commons::game_detection::GameInstall;
use simple_mod_framework_types::{DeploySummary, Manifest, NonEmptyString, NonEmptyVec, UIText};
use tryvial::try_fn;
use zip::ZipArchive;

use crate::biome::format_json;

const TEMPLATE_REPO: &str = "https://github.com/hitman-rs/smf-mod";

#[try_fn]
#[context("Couldn't get SMF path")]
pub fn get_smf_path(game: &GameInstall) -> Result<Option<PathBuf>> {
	let summary_path = dirs::data_local_dir()
		.context("No app data directory found")?
		.join("Simple Mod Framework")
		.join("deployments")
		.join(format!(
			"{:x}",
			md5::compute(fs::canonicalize(&game.path)?.to_string_lossy().deref())
		))
		.join("summary.json");

	if !summary_path.exists() {
		return Ok(None);
	}

	let summary: DeploySummary = serde_json::from_slice(&fs::read(summary_path)?)?;

	Some(summary.framework_path)
}

#[try_fn]
#[context("Couldn't create mod")]
pub async fn create_mod(mods_folder: &Path, id: EcoString, name: EcoString, authors: Vec<EcoString>) -> Result<()> {
	let archive = reqwest::get(format!("{TEMPLATE_REPO}/archive/refs/heads/main.zip"))
		.await?
		.error_for_status()?
		.bytes()
		.await?;

	let mod_folder = mods_folder.join(&id);

	if mod_folder.exists() {
		bail!("Mod folder already exists");
	}

	fs::create_dir_all(&mod_folder)?;

	ZipArchive::new(std::io::Cursor::new(archive))?
		.extract_unwrapped_root_dir(&mod_folder, zip::read::root_dir_common_filter)
		.context("Couldn't extract mod template")?;

	let mut manifest: Manifest = serde_json::from_slice(&fs::read(mod_folder.join("manifest.json"))?)?;

	manifest.id = id.try_into().map_err(|e: &str| anyhow!(e))?;
	manifest.name = UIText::from_english(name.try_into().map_err(|e: &str| anyhow!(e))?);
	manifest.authors = NonEmptyVec(
		authors
			.into_iter()
			.map(|a| a.try_into())
			.collect::<Result<Vec<NonEmptyString>, _>>()
			.map_err(|e| anyhow!(e))?
			.try_into()?
	);

	fs::write(
		mod_folder.join("manifest.json"),
		format_json(serde_json::to_string(&manifest)?)?
	)?;

	gix::init(mod_folder)?;
}
