//! `rename`: update records after a document has been moved in git.

use std::{fmt::Write as _, fs, io};

use source_sentry_core::model::DocumentId;
use source_sentry_core::mutate::{RenameRequest, RenameSummary, rename};

use super::apply::{
	confirm_checked, recheck_load, recheck_mutation, same_plan, stale_decision,
};
use crate::cli::RenameArgs;
use crate::commands::load;
use crate::exit::{self, Failure};
use crate::output::Printer;
use crate::workspace::Workspace;

/// Plans, confirms and applies a rename using filesystem document paths.
pub(super) fn run(
	workspace: &Workspace,
	args: &RenameArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let request = RenameRequest {
		at: super::now(),
		by: super::person(workspace, args.by.as_deref())?,
		old: workspace.document(&args.old)?,
		new: workspace.document(&args.new)?,
	};
	check_files(workspace, &request)?;
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (configs, inventory) = load(workspace, &snapshot)?;
	let planned = rename(
		&snapshot,
		&workspace.repository,
		&configs,
		&inventory,
		&request,
	)
	.map_err(|error| Failure::mutate(workspace, &error))?;
	confirm_checked(
		workspace,
		&planned.plan,
		&summary(workspace, &planned.summary),
		args.confirm,
		printer,
		|fresh| {
			check_files(workspace, &request)
				.map_err(|error| stale_decision(error.message))?;
			let (configs, inventory) =
				load(workspace, fresh).map_err(recheck_load)?;
			let mut fresh =
				rename(fresh, &workspace.repository, &configs, &inventory, &request)
					.map_err(|error| recheck_mutation(workspace, &error))?;
			if super::moved::same_settings_changes(
				&planned.summary.settings,
				&fresh.summary.settings,
			) {
				fresh.summary.settings.clone_from(&planned.summary.settings);
			}
			same_plan(&planned, &fresh, || {
				format!(
					"the declarations or settings for the move from {} to {} changed",
					workspace.display_path(&planned.summary.old),
					workspace.display_path(&planned.summary.new),
				)
			})
		},
	)
}

/// Checks physical existence independently of git membership: an untracked
/// old file is still present, and a sparse destination is not a moved file.
fn check_files(
	workspace: &Workspace,
	request: &RenameRequest,
) -> Result<(), Failure> {
	let (DocumentId::Local(old), DocumentId::Local(new)) =
		(&request.old, &request.new)
	else {
		return Err(Failure::new(
			exit::REFUSED,
			"remote identities cannot be renamed; name two filesystem paths",
		));
	};
	let root = workspace.repository.work_dir().ok_or_else(|| {
		Failure::new(exit::OPERATIONAL, "rename requires a working tree")
	})?;
	for (path, should_exist) in [(old, false), (new, true)] {
		let exists = match exists_exactly(root, path) {
			Ok(exists) => exists,
			Err(error) if error.kind() == io::ErrorKind::NotFound => false,
			Err(error) => {
				return Err(Failure::new(
					exit::OPERATIONAL,
					format!("cannot inspect `{}`: {error}", workspace.display_path(path)),
				));
			}
		};
		if exists != should_exist {
			return Err(Failure::new(
				exit::REFUSED,
				format!(
					"{}; move the file first with `{}`",
					if should_exist {
						"the new file does not exist"
					} else {
						"the old file still exists"
					},
					workspace.git_command(&["mv"], &[old, new])
				),
			));
		}
	}
	Ok(())
}

/// Checks for a file or link with the exact directory-entry spelling,
/// including every parent, to distinguish case-only git renames.
fn exists_exactly(
	root: &std::path::Path,
	path: &source_sentry_core::model::RepoPath,
) -> io::Result<bool> {
	let mut directory = root.to_path_buf();
	let mut components = path.components().peekable();
	while let Some(component) = components.next() {
		let mut kind = None;
		for entry in fs::read_dir(&directory)? {
			let entry = entry?;
			if entry.file_name() == std::ffi::OsStr::new(component) {
				kind = Some(entry.file_type()?);
				break;
			}
		}
		let Some(kind) = kind else {
			return Ok(false);
		};
		if components.peek().is_none() {
			return Ok(kind.is_file() || kind.is_symlink());
		}
		if !kind.is_dir() {
			return Ok(false);
		}
		directory.push(component);
	}
	Ok(false)
}

/// The declaration move, preserved metadata, source rewrites and series
/// changes, displayed from the current directory.
fn summary(workspace: &Workspace, summary: &RenameSummary) -> String {
	let mut text = format!(
		"Rename {} to {}\n  declaration: {} -> {}\n  keep every source review, document review, seal and completion\n  old tombstones stay in place\n",
		workspace.display_path(&summary.old),
		workspace.display_path(&summary.new),
		crate::workspace::location(workspace, &summary.from),
		crate::workspace::location(workspace, &summary.to)
	);
	let _ = writeln!(
		text,
		"  projects: {} -> {}",
		workspace.display_path(&summary.project_before),
		workspace.display_path(&summary.project_after)
	);
	super::moved::settings_preview(&mut text, &summary.settings);
	super::moved::source_changes(workspace, &mut text, &summary.sources);
	if summary.series_before != summary.series_after {
		if let (Some(before), Some(after)) =
			(&summary.series_before, &summary.series_after)
			&& before.scope == after.scope
			&& before.name == after.name
		{
			let _ = writeln!(
				text,
				"  change series `{}` ({}) from version {} to {}",
				before.name,
				scope(workspace, &before.scope),
				before.version,
				after.version
			);
			return text;
		}
		if let Some(before) = &summary.series_before {
			let _ = writeln!(
				text,
				"  leave series `{}` ({}) at version {}",
				before.name,
				scope(workspace, &before.scope),
				before.version
			);
		}
		if let Some(after) = &summary.series_after {
			let _ = writeln!(
				text,
				"  join series `{}` ({}) at version {}",
				after.name,
				scope(workspace, &after.scope),
				after.version
			);
		}
	}
	text
}

/// A series scope in sentence form, with directory paths displayed locally.
fn scope(
	workspace: &Workspace,
	scope: &source_sentry_core::config::Scope,
) -> String {
	match scope {
		source_sentry_core::config::Scope::Directory(path) => {
			format!("directory {}", workspace.display_path(path))
		}
		other => other.to_string(),
	}
}

#[cfg(test)]
mod tests {
	use std::fs;

	use clap::Parser as _;

	use super::*;
	use crate::cli::{Cli, Command};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};

	#[test]
	fn an_untracked_old_path_reappearing_refuses_the_approved_rename() {
		let repo = Repo::new();
		let original = r#"{"schema":1,"documents":{"old.md":{}},"retired":{}}"#;
		repo.write("old.md", "# Guide\n");
		repo.write("source-sentry.lock", original);
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", "Register guide"]);
		repo.git(&["mv", "old.md", "new.md"]);
		let old = repo.path("old.md");
		save_before_commit_check(move || fs::write(old, "# Restored\n").unwrap());

		let cli =
			Cli::parse_from(["source-sentry", "rename", "old.md", "new.md", "--yes"]);
		let Command::Rename(args) = cli.command else {
			panic!("expected rename")
		};
		let error = run(&repo.workspace(), &args, Printer::new(true)).unwrap_err();

		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(error.message.contains("old.md"), "{}", error.message);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert_eq!(
			fs::read_to_string(repo.path("source-sentry.lock")).unwrap(),
			original
		);
		assert_eq!(
			fs::read_to_string(repo.path("old.md")).unwrap(),
			"# Restored\n"
		);
	}

	#[test]
	fn a_body_edit_does_not_invalidate_a_lockfile_rename() {
		let repo = Repo::new();
		repo.write("old.md", "# Guide\n");
		repo.write(
			"source-sentry.lock",
			r#"{"schema":1,"documents":{"old.md":{}},"retired":{}}"#,
		);
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", "Register guide"]);
		repo.git(&["mv", "old.md", "new.md"]);
		let new = repo.path("new.md");
		save_before_commit_check(move || fs::write(new, "# Edited\n").unwrap());

		let cli =
			Cli::parse_from(["source-sentry", "rename", "old.md", "new.md", "--yes"]);
		let Command::Rename(args) = cli.command else {
			panic!("expected rename")
		};
		assert_eq!(
			run(&repo.workspace(), &args, Printer::new(true)).unwrap(),
			0
		);
		assert_eq!(
			fs::read_to_string(repo.path("new.md")).unwrap(),
			"# Edited\n"
		);
		let lock = fs::read_to_string(repo.path("source-sentry.lock")).unwrap();
		assert!(lock.contains("\"new.md\""), "{lock}");
	}

	#[test]
	fn an_equivalent_config_edit_does_not_invalidate_a_rename() {
		let repo = Repo::new();
		repo.write("old.md", "# Guide\n");
		repo.write("source-sentry.yaml", "schedule:\n  grace: 0\n");
		repo.write(
			"source-sentry.lock",
			r#"{"schema":1,"documents":{"old.md":{}},"retired":{}}"#,
		);
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", "Register guide"]);
		repo.git(&["mv", "old.md", "new.md"]);
		let config = repo.path("source-sentry.yaml");
		save_before_commit_check(move || fs::write(config, "{}\n").unwrap());

		let cli =
			Cli::parse_from(["source-sentry", "rename", "old.md", "new.md", "--yes"]);
		let Command::Rename(args) = cli.command else {
			panic!("expected rename")
		};
		assert_eq!(
			run(&repo.workspace(), &args, Printer::new(true)).unwrap(),
			exit::SUCCESS
		);
		let lock = fs::read_to_string(repo.path("source-sentry.lock")).unwrap();
		assert!(lock.contains("\"new.md\""), "{lock}");
	}
}
