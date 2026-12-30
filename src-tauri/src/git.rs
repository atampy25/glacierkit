use std::{
	fs,
	ops::Deref,
	path::{Path, PathBuf},
	process::Command
};

use anyhow::{Context, Result, anyhow, bail};
use ecow::EcoString;
use fn_error_context::context;
use glacier_commons::game_detection::GameInstall;
use inflector::Inflector;
use simple_mod_framework_types::{DeploySummary, Manifest, NonEmptyString, NonEmptyVec, UIText};
use tryvial::try_fn;
use zip::ZipArchive;

use crate::{RunCommandExt, biome::format_json};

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
#[context("Couldn't create local mod")]
pub async fn create_local_mod(
	mods_folder: &Path,
	id: EcoString,
	name: EcoString,
	authors: Vec<EcoString>
) -> Result<()> {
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

	if mods_folder.join("..").join("config.json").exists() {
		let mut config: simple_mod_framework_types::Config =
			serde_json::from_slice(&fs::read(mods_folder.join("..").join("config.json"))?)?;

		if !config.developer_mode {
			config.developer_mode = true;
			fs::write(
				mods_folder.join("..").join("config.json"),
				format_json(serde_json::to_string(&config)?)?
			)?;
		}
	}
}

/// Migrate an existing mod to use the SMF mod template.
#[try_fn]
#[context("Couldn't init mod")]
pub async fn init_mod(mod_folder: &Path) -> Result<()> {
	let archive = reqwest::get(format!("{TEMPLATE_REPO}/archive/refs/heads/main.zip"))
		.await?
		.error_for_status()?
		.bytes()
		.await?;

	let manifest: Manifest = serde_json::from_slice(&fs::read(mod_folder.join("manifest.json"))?)?;

	ZipArchive::new(std::io::Cursor::new(archive))?
		.extract_unwrapped_root_dir(&mod_folder, zip::read::root_dir_common_filter)
		.context("Couldn't extract mod template")?;

	if gix::open(&mod_folder).is_ok() {
		fs::write(
			mod_folder.join("manifest.json"),
			format_json(serde_json::to_string(&manifest)?)?
		)?;

		Command::new("git").arg("add").arg(".").current_dir(&mod_folder).run()?;

		Command::new("git")
			.arg("commit")
			.arg("-m")
			.arg("chore: switch to mod template")
			.current_dir(&mod_folder)
			.run()?;

		Command::new("git")
			.arg("tag")
			.arg(&manifest.version.to_string())
			.current_dir(&mod_folder)
			.run()?;
	} else {
		gix::init(mod_folder)?;

		Command::new("git").arg("add").arg(".").current_dir(&mod_folder).run()?;

		Command::new("git")
			.arg("commit")
			.arg("-m")
			.arg("chore: switch to mod template")
			.current_dir(&mod_folder)
			.run()?;

		fs::write(
			mod_folder.join("manifest.json"),
			format_json(serde_json::to_string(&manifest)?)?
		)?;

		Command::new("git").arg("add").arg(".").current_dir(&mod_folder).run()?;

		Command::new("git")
			.arg("commit")
			.arg("-m")
			.arg("chore: migrate existing manifest")
			.current_dir(&mod_folder)
			.run()?;

		Command::new("git")
			.arg("tag")
			.arg(&manifest.version.to_string())
			.current_dir(&mod_folder)
			.run()?;
	}
}

/// Authenticate a Git command with the given token, so that pushes and pulls work for private repositories.
pub fn authed_git(token: &str) -> Command {
	let mut command = Command::new("git");
	command
		.arg("-c")
		.arg(format!("url.https://{token}@github.com/.insteadOf=https://github.com/"));
	command
}

#[try_fn]
#[context("Couldn't update mod template")]
pub async fn update_template(mod_folder: &Path) -> Result<()> {
	let archive = reqwest::get(format!("{TEMPLATE_REPO}/archive/refs/heads/main.zip"))
		.await?
		.error_for_status()?
		.bytes()
		.await?;

	let temp_folder = tempfile::tempdir()?;
	ZipArchive::new(std::io::Cursor::new(archive))?
		.extract_unwrapped_root_dir(&temp_folder, zip::read::root_dir_common_filter)
		.context("Couldn't extract mod template")?;
	let _ = fs::remove_dir_all(mod_folder.join(".github"));
	fs::create_dir_all(mod_folder.join(".github"))?;
	fs_extra::dir::copy(
		temp_folder.path().join(".github"),
		mod_folder.join(".github"),
		&fs_extra::dir::CopyOptions {
			overwrite: true,
			content_only: true,
			..Default::default()
		}
	)?;

	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if mod_folder
			.join(".github")
			.join("setup")
			.metadata()?
			.permissions()
			.mode()
			& 0o111
			== 0
		{
			fs::set_permissions(
				mod_folder.join(".github").join("setup"),
				fs::Permissions::from_mode(0o755)
			)?;
		}
	}

	cfg_select! {
		windows => Command::new("cmd")
			.arg("/C")
			.arg(mod_folder.join(".github").join("setup.cmd")),
		_ => Command::new(mod_folder.join(".github").join("setup"))
	}
	.current_dir(&mod_folder)
	.run()?;

	Command::new("git").arg("add").arg(".").current_dir(&mod_folder).run()?;

	Command::new("git")
		.arg("commit")
		.arg("-m")
		.arg("chore: update template")
		.current_dir(&mod_folder)
		.run()?;
}

/// Upload the mod to GitHub, creating a new private repository based on the mod template.
#[try_fn]
#[context("Couldn't upload mod to GitHub")]
pub async fn upload_to_github(token: &str, mod_folder: &Path) -> Result<String> {
	if gix::open(&mod_folder).is_err() {
		init_mod(mod_folder).await?;
	}

	let manifest: Manifest = serde_json::from_slice(&fs::read(mod_folder.join("manifest.json"))?)?;

	let repo = octocrab::OctocrabBuilder::new()
		.oauth(octocrab::auth::OAuth {
			access_token: token.into(),
			token_type: "bearer".into(),
			expires_in: None,
			refresh_token: None,
			refresh_token_expires_in: None,
			scope: vec!["repo".into(), "workflow".into()]
		})
		.build()?
		.repos("hitman-rs", "smf-mod")
		.generate(&format!("smf-{}", manifest.name.loc("en").to_kebab_case()))
		.description(manifest.description.loc("en").as_str())
		.private(true)
		.send()
		.await?;

	Command::new("git")
		.arg("remote")
		.arg("add")
		.arg("origin")
		.arg(repo.html_url.context("No HTML URL for created GitHub repo")?.as_str())
		.current_dir(&mod_folder)
		.run()?;

	authed_git(token)
		.arg("push")
		.arg("-u")
		.arg("origin")
		.arg("main")
		.arg("--force")
		.current_dir(&mod_folder)
		.run()?;

	repo.full_name.unwrap_or(repo.name)
}

/// Create a new private GitHub repository based on the mod template and clone it into the Mods folder.
#[try_fn]
#[context("Couldn't create GitHub mod")]
pub async fn create_github_mod(
	token: &str,
	mods_folder: &Path,
	id: EcoString,
	name: EcoString,
	authors: Vec<EcoString>
) -> Result<()> {
	let mod_folder = mods_folder.join(&id);

	if mod_folder.exists() {
		bail!("Mod folder already exists");
	}

	let repo = octocrab::OctocrabBuilder::new()
		.oauth(octocrab::auth::OAuth {
			access_token: token.into(),
			token_type: "bearer".into(),
			expires_in: None,
			refresh_token: None,
			refresh_token_expires_in: None,
			scope: vec!["repo".into(), "workflow".into()]
		})
		.build()?
		.repos("hitman-rs", "smf-mod")
		.generate(&format!("smf-{}", name.to_kebab_case()))
		.private(true)
		.send()
		.await?;

	authed_git(token)
		.arg("clone")
		.arg(repo.html_url.context("No HTML URL for created GitHub repo")?.as_str())
		.arg(&mod_folder)
		.status()?
		.success()
		.ok_or(anyhow!("Git clone failed"))?;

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

	if mods_folder.join("..").join("config.json").exists() {
		let mut config: simple_mod_framework_types::Config =
			serde_json::from_slice(&fs::read(mods_folder.join("..").join("config.json"))?)?;

		if !config.developer_mode {
			config.developer_mode = true;
			fs::write(
				mods_folder.join("..").join("config.json"),
				format_json(serde_json::to_string(&config)?)?
			)?;
		}
	}
}
