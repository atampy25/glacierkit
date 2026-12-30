use std::{
	fs,
	path::PathBuf,
	process::Command,
	time::{Duration, SystemTime}
};

use anyhow::{Context, Result, anyhow};
use ecow::EcoString;
use fn_error_context::context;
use gix::bstr::ByteSlice;
use itertools::Itertools;
use tauri::{AppHandle, Manager};
use tryvial::try_fn;

use crate::{
	Notification, NotificationKind, RunCommandExt, finish_task,
	game::GameFiles,
	model::{
		AppSettings, AppState, FileBrowserRequest, GitEvent, GitFileStatus, GitHistoryEntry, GitHubSettings,
		GitInformation, GitRequest, Request, ToolRequest
	},
	send_notification, send_request, start_task
};

#[try_fn]
#[context("Couldn't handle Git tool event")]
pub async fn handle(app: &AppHandle, event: GitEvent) -> Result<()> {
	let app_settings = app.state::<AppSettings>();
	let app_state = app.state::<AppState>();

	match event {
		GitEvent::Initialise => {
			send_repository_info(app)?;
		}

		GitEvent::SetGitHubToken { token } => {
			send_request(
				app,
				Request::Tool(ToolRequest::FileBrowser(FileBrowserRequest::SetModsInfo {
					github_logged_in: token.is_some(),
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
									.unwrap_or(SystemTime::UNIX_EPOCH)
							})
							.rev()
							.take(5)
							.collect()
					} else {
						vec![]
					}
				}))
			)?;

			if token.is_some() {
				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "Logged in with GitHub".into(),
						subtitle: "You can now use GlacierKit's GitHub integration.".into()
					}
				)?;
			}

			app_settings.set_github(GitHubSettings { token })?;
		}

		GitEvent::InitMod => {
			if let Some(project) = app_state.project.load().as_ref() {
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to set \
								           up version control."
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

				let task = start_task(app, "Initialising Git for mod")?;
				crate::git::init_mod(&project.path).await?;
				finish_task(app, task)?;

				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "Git initialised".into(),
						subtitle: "Your mod has been successfully set up with Git.".into()
					}
				)?;

				send_repository_info(app)?;
			}
		}

		GitEvent::UploadToGithub => {
			if let Some(project) = app_state.project.load().as_ref()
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
								           upload the mod to GitHub."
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

				let task = start_task(app, "Uploading mod to GitHub")?;
				let created = crate::git::upload_to_github(token, &project.path).await?;
				finish_task(app, task)?;

				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "Mod uploaded to GitHub".into(),
						subtitle: format!("Your mod has been successfully uploaded to GitHub as {created}!")
					}
				)?;

				send_repository_info(app)?;
			}
		}

		GitEvent::UpdateTemplate => {
			if let Some(project) = app_state.project.load().as_ref() {
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to \
								           update the mod template."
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

				let task = start_task(app, "Updating mod template")?;
				crate::git::update_template(&project.path).await?;
				finish_task(app, task)?;

				send_notification(
					app,
					Notification {
						kind: NotificationKind::Success,
						title: "Mod template updated".into(),
						subtitle: "Your mod has been successfully updated to the latest version of the template."
							.into()
					}
				)?;

				send_repository_info(app)?;
			}
		}

		GitEvent::Commit { message } => {
			if let Some(project) = app_state.project.load().as_ref() {
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to \
								           commit changes."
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

				Command::new("git")
					.arg("add")
					.arg(".")
					.current_dir(&project.path)
					.run()?;

				Command::new("git")
					.arg("commit")
					.arg("-m")
					.arg(&message)
					.current_dir(&project.path)
					.run()?;

				send_repository_info(app)?;
			}
		}

		GitEvent::Sync => {
			if let Some(project) = app_state.project.load().as_ref()
				&& let Ok(repo) = gix::open(&project.path)
			{
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to sync \
								           your project with a remote repository."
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

				let task = start_task(app, "Syncing with remote repository")?;

				let authed_git = || {
					if let Some(token) = app_settings.settings().github.token.as_ref() {
						crate::git::authed_git(token)
					} else {
						Command::new("git")
					}
				};

				authed_git().arg("fetch").current_dir(&project.path).run()?;

				if let Some(head_ref) = repo.head()?.try_into_referent()
					&& let Some(Ok(_)) = head_ref.remote_tracking_ref_name(gix::remote::Direction::Fetch)
				{
					authed_git()
						.arg("pull")
						.arg("--rebase")
						.arg("--autostash")
						.current_dir(&project.path)
						.run()?;
				}

				authed_git().arg("push").current_dir(&project.path).run()?;

				finish_task(app, task)?;

				send_repository_info(app)?;
			}
		}

		GitEvent::CommitAndSync { message } => {
			if let Some(project) = app_state.project.load().as_ref()
				&& let Ok(repo) = gix::open(&project.path)
			{
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to sync \
								           your project with a remote repository."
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

				let task = start_task(app, "Syncing with remote repository")?;

				Command::new("git")
					.arg("add")
					.arg(".")
					.current_dir(&project.path)
					.run()?;

				Command::new("git")
					.arg("commit")
					.arg("-m")
					.arg(&message)
					.current_dir(&project.path)
					.run()?;

				let authed_git = || {
					if let Some(token) = app_settings.settings().github.token.as_ref() {
						crate::git::authed_git(token)
					} else {
						Command::new("git")
					}
				};

				authed_git().arg("fetch").current_dir(&project.path).run()?;

				if let Some(head_ref) = repo.head()?.try_into_referent()
					&& let Some(Ok(_)) = head_ref.remote_tracking_ref_name(gix::remote::Direction::Fetch)
				{
					authed_git()
						.arg("pull")
						.arg("--rebase")
						.arg("--autostash")
						.current_dir(&project.path)
						.run()?;
				}

				authed_git().arg("push").current_dir(&project.path).run()?;

				finish_task(app, task)?;

				send_repository_info(app)?;
			}
		}

		GitEvent::SwitchBranch { branch } => {
			if let Some(project) = app_state.project.load().as_ref()
				&& let Ok(repo) = gix::open(&project.path)
			{
				match Command::new("git").arg("version").status() {
					Err(_) => {
						send_notification(
							app,
							Notification {
								kind: NotificationKind::Error,
								title: "Couldn't run Git".into(),
								subtitle: "Git is not installed or is unavailable. You'll need to install Git to \
								           switch branches."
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

				let branches = repo
					.references()?
					.local_branches()?
					.map(|r| Ok(r?.name().file_name().to_str_lossy().into_owned()))
					.collect::<Result<Vec<_>>>()?;

				if branches.contains(&branch) {
					Command::new("git")
						.arg("switch")
						.arg("-m")
						.arg(&branch)
						.current_dir(&project.path)
						.run()?;
				} else {
					Command::new("git")
						.arg("switch")
						.arg("-m")
						.arg("-c")
						.arg(&branch)
						.current_dir(&project.path)
						.run()?;
				}

				send_repository_info(app)?;
			}
		}
	}
}

#[try_fn]
pub fn send_repository_info(app: &AppHandle) -> Result<()> {
	if let Err(e) = send_repository_info_inner(app) {
		send_notification(
			app,
			Notification {
				kind: NotificationKind::Error,
				title: "Couldn't get repository information".into(),
				subtitle: format!("{e:?}")
			}
		)?;
	}
}

#[try_fn]
pub fn send_repository_info_inner(app: &AppHandle) -> Result<()> {
	let app_settings = app.state::<AppSettings>();
	let app_state = app.state::<AppState>();

	if let Some(project) = app_state.project.load().as_ref()
		&& let Ok(repo) = gix::open(&project.path)
	{
		if !project.path.join(".github").join("setup").exists() {
			send_request(
				app,
				Request::Tool(ToolRequest::Git(GitRequest::SetInformation(
					GitInformation::GitNoTemplate {
						github_logged_in: app_settings.settings().github.token.is_some()
					}
				)))
			)?;
			return Ok(());
		}

		if project.path.join(".github").join("setup").exists()
			&& !(project.path.join(".github").join("biome").exists()
				|| project.path.join(".github").join("biome.exe").exists())
		{
			let task = start_task(app, "Setting up Git repository")?;

			#[cfg(unix)]
			{
				use std::os::unix::fs::PermissionsExt;
				if project
					.path
					.join(".github")
					.join("setup")
					.metadata()?
					.permissions()
					.mode()
					& 0o111
					== 0
				{
					fs::set_permissions(
						project.path.join(".github").join("setup"),
						fs::Permissions::from_mode(0o755)
					)?;
				}
			}

			cfg_select! {
				windows => Command::new("cmd")
					.arg("/C")
					.arg(project.path.join(".github").join("setup.cmd")),
				_ => Command::new(project.path.join(".github").join("setup"))
			}
			.current_dir(&project.path)
			.run()
			.context("Template setup failed")?;
			finish_task(app, task)?;
		}

		let authed_git = || {
			if let Some(token) = app_settings.settings().github.token.as_ref() {
				crate::git::authed_git(token)
			} else {
				Command::new("git")
			}
		};

		let any_remote = !repo.remote_names().is_empty();

		if (!project.path.join(".git").join("FETCH_HEAD").exists()
			|| project.path.join(".git").join("FETCH_HEAD").metadata()?.modified()?
				< SystemTime::now()
					.checked_sub(Duration::from_mins(10))
					.context("Couldn't calculate time")?)
			&& let Ok(status) = Command::new("git").arg("version").status()
			&& status.success()
		{
			let task = start_task(app, "Fetching remote repository")?;

			if any_remote {
				authed_git().arg("fetch").current_dir(&project.path).run()?;
			}

			Command::new("git")
				.arg("config")
				.arg("--local")
				.arg("push.autoSetupRemote")
				.arg("true")
				.current_dir(&project.path)
				.run()?;

			Command::new("git")
				.arg("config")
				.arg("--local")
				.arg("pull.rebase")
				.arg("true")
				.current_dir(&project.path)
				.run()?;

			finish_task(app, task)?;
		}

		let remote_is_github = if let Some(remote_name) = repo.remote_names().first()
			&& let Ok(remote) = repo.find_remote(remote_name)
			&& let Some(url) = remote.url(gix::remote::Direction::Fetch)
		{
			url.host.as_ref().is_some_and(|h| h.contains("github.com"))
		} else {
			false
		};

		let remote_head = if let Some(head_ref) = repo.head()?.try_into_referent()
			&& let Some(remote_ref) = head_ref.remote_tracking_ref_name(gix::remote::Direction::Fetch)
		{
			Some(
				repo.find_reference(&remote_ref?)?
					.peel_to_id()?
					.shorten_or_id()
					.to_string()
			)
		} else {
			None
		};

		let current_version = serde_json::from_slice::<simple_mod_framework_types::Manifest>(&fs::read(
			project.path.join("manifest.json")
		)?)?
		.version
		.0
		.to_string();

		let mut modified_files = vec![];

		let status = repo.status(gix::progress::Discard)?;
		for item in status.into_iter(None)? {
			let item = item?;
			match item {
				gix::status::Item::IndexWorktree(item) => match item {
					gix::status::index_worktree::Item::DirectoryContents { entry, .. } => {
						modified_files.push((
							PathBuf::from(entry.rela_path.to_str_lossy().as_ref()),
							GitFileStatus::Added
						));
					}

					gix::status::index_worktree::Item::Modification { rela_path, .. } => {
						modified_files.push((
							PathBuf::from(rela_path.to_str_lossy().as_ref()),
							GitFileStatus::Modified
						));
					}

					gix::status::index_worktree::Item::Rewrite {
						source, dirwalk_entry, ..
					} => {
						modified_files.push((
							PathBuf::from(source.rela_path().to_str_lossy().as_ref()),
							GitFileStatus::Removed
						));
						modified_files.push((
							PathBuf::from(dirwalk_entry.rela_path.to_str_lossy().as_ref()),
							GitFileStatus::Added
						));
					}
				},

				gix::status::Item::TreeIndex(item) => match item {
					gix::diff::index::ChangeRef::Addition { location, .. } => {
						modified_files.push((PathBuf::from(location.to_str_lossy().as_ref()), GitFileStatus::Added));
					}

					gix::diff::index::ChangeRef::Deletion { location, .. } => {
						modified_files.push((PathBuf::from(location.to_str_lossy().as_ref()), GitFileStatus::Removed));
					}

					gix::diff::index::ChangeRef::Modification { location, .. } => {
						modified_files.push((PathBuf::from(location.to_str_lossy().as_ref()), GitFileStatus::Modified));
					}

					gix::diff::index::ChangeRef::Rewrite {
						source_location,
						location,
						..
					} => {
						modified_files.push((
							PathBuf::from(source_location.to_str_lossy().as_ref()),
							GitFileStatus::Removed
						));
						modified_files.push((PathBuf::from(location.to_str_lossy().as_ref()), GitFileStatus::Added));
					}
				}
			}
		}

		let mut history = vec![];

		if repo.head_commit().is_ok() {
			let head_commit = if let Some(head_ref) = repo.head()?.try_into_referent()
				&& let Some(remote_ref) = head_ref.remote_tracking_ref_name(gix::remote::Direction::Fetch)
			{
				repo.find_reference(&remote_ref?)?.peel_to_commit()?
			} else {
				repo.head_commit()?
			};

			for commit in repo.head_commit()?.ancestors().all()?.take(15) {
				let commit = commit?;
				let object = commit.object()?;
				history.push(GitHistoryEntry {
					hash: commit.id().shorten_or_id().to_string(),
					author: {
						let author = object.author()?.name.to_str_lossy().into_owned();
						if let Some(repo_author) = repo.author()
							&& author == repo_author?.name.to_str_lossy()
						{
							"you".into()
						} else {
							author
						}
					},
					message: object
						.message()
						.map(|m| m.summary().to_str_lossy().into_owned())
						.unwrap_or_default(),
					time: object.committer()?.time()?.seconds,
					tag: repo.references()?.tags()?.find_map(|tag| {
						let tag = tag.ok()?;
						if *tag.target().id() == *commit.id() {
							Some(tag.name().file_name().to_str_lossy().into())
						} else {
							None
						}
					}),
					is_local_only: !repo.is_ancestor(commit.id(), head_commit.id())?
				});
			}
		}

		let branches = repo
			.references()?
			.local_branches()?
			.map(|r| Ok(r?.name().file_name().to_str_lossy().into_owned()))
			.collect::<Result<Vec<_>>>()?;

		let current_branch = repo.head_name()?.map(|name| name.shorten().to_str_lossy().into_owned());

		send_request(
			app,
			Request::Tool(ToolRequest::Git(GitRequest::SetInformation(GitInformation::Git {
				github_logged_in: app_settings.settings().github.token.is_some(),
				remote_is_github,
				current_version,
				history,
				modified_files,
				any_remote,
				remote_head,
				branches,
				current_branch
			})))
		)?;
	} else if app_state.project.load().as_ref().is_some() {
		send_request(
			app,
			Request::Tool(ToolRequest::Git(GitRequest::SetInformation(GitInformation::NoGit {
				github_logged_in: app_settings.settings().github.token.is_some()
			})))
		)?;
	} else {
		send_request(
			app,
			Request::Tool(ToolRequest::Git(GitRequest::SetInformation(
				GitInformation::NoWorkspace
			)))
		)?;
	}
}
