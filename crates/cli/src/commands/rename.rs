//! `rename`: update records after a document has been moved in git.

use std::fs;
use std::path::Path;
use std::{fmt::Write as _, io};

use source_sentry_core::claims::case_variants;
use source_sentry_core::model::{DocumentId, RepoPath};
use source_sentry_core::mutate::{RenameRequest, RenameSummary, rename};
use source_sentry_core::ports::Snapshot as _;
use source_sentry_git::GitRepository;

use super::apply::{
	confirm_checked, recheck_load, recheck_mutation, same_plan, stale_decision,
};
use crate::cli::RenameArgs;
use crate::commands::load;
use crate::exit::{self, Failure, spelling_advice};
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
	let old_exists = entry_kind(workspace, root, old)? == Some(EntryKind::File);
	let new_kind = entry_kind(workspace, root, new)?;
	let reason = match (old_exists, new_kind == Some(EntryKind::File)) {
		(false, true) => return Ok(()),
		_ if old == new => format!(
			"`{}` is both the old and the new path; name the path the file was \
			 moved to",
			workspace.display_path(new),
		),
		(true, true) => format!(
			"both `{}` and `{}` exist, and a rename needs the old file to be gone; \
			 remove it if the new file replaces it, or name another new path",
			workspace.display_path(old),
			workspace.display_path(new),
		),
		(_, false) if new_kind == Some(EntryKind::Directory) => format!(
			"`{}` is a directory; name the new path of the file itself",
			workspace.display_path(new),
		),
		(true, false) => not_moved(workspace, root, old, new)?,
		(false, false) => neither_exists(workspace, old, new)?,
	};

	Err(Failure::new(exit::REFUSED, reason))
}

/// The refusal for an old file that has not been moved to `new`, where
/// nothing exists. It offers `git mv` only when git would accept it: the old
/// file is tracked and the new directory exists.
fn not_moved(
	workspace: &Workspace,
	root: &Path,
	old: &RepoPath,
	new: &RepoPath,
) -> Result<String, Failure> {
	let directory = new.parent().unwrap_or(RepoPath::ROOT);
	let has_directory = directory.is_root()
		|| entry_kind(workspace, root, &directory)? == Some(EntryKind::Directory);
	let tracked = workspace
		.repository
		.working_tree_snapshot()
		.and_then(|snapshot| snapshot.paths())
		.map_err(|error| Failure::backend_in(workspace, &error))?;

	Ok(if has_directory && tracked.contains(old) {
		format!(
			"the old file still exists; move the file first with `{}`",
			workspace.git_command(&["mv"], &[old, new]),
		)
	} else {
		format!(
			"the old file still exists; move it to the new path first, then add \
			 that path with `{}`",
			workspace.git_intend_to_add(new),
		)
	})
}

/// The refusal when neither file exists with its exact spelling. It names the
/// tracked spelling of the path that differs from one only in letter case: of
/// the new path, which the file may have been moved to already, or else of
/// the old one. Two names that differ from each other only in letter case are
/// a change of case, whose new path need not exist yet.
fn neither_exists(
	workspace: &Workspace,
	old: &RepoPath,
	new: &RepoPath,
) -> Result<String, Failure> {
	let tracked = workspace
		.repository
		.working_tree_snapshot()
		.and_then(|snapshot| snapshot.paths())
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let changes_case = !case_variants(old, [new]).is_empty();
	let advice = |path: &RepoPath| {
		spelling_advice(workspace, &case_variants(path, &tracked))
	};

	if !changes_case && let Some(advice) = advice(new) {
		return Ok(format!(
			"the new file `{}` does not exist. {advice}",
			workspace.display_path(new),
		));
	}
	if let Some(advice) = advice(old) {
		return Ok(format!(
			"the old file `{}` does not exist, and neither does the new one. \
			 {advice}",
			workspace.display_path(old),
		));
	}

	Ok(format!(
		"the new file `{}` does not exist, and neither does the old one; name \
		 the path the file was moved to",
		workspace.display_path(new),
	))
}

/// What a directory entry is to git.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
	/// A file or a symbolic link, either of which can be a document.
	File,
	/// A directory, or a junction that git follows on Windows.
	Directory,
	/// Anything else, such as a socket.
	Other,
}

/// The kind of the entry at `path`, or `None` when there is none with that
/// exact spelling.
fn entry_kind(
	workspace: &Workspace,
	root: &Path,
	path: &RepoPath,
) -> Result<Option<EntryKind>, Failure> {
	match find_exactly(&workspace.repository, root, path) {
		Ok(kind) => Ok(kind),
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
		Err(error) => Err(Failure::new(
			exit::OPERATIONAL,
			format!("cannot inspect `{}`: {error}", workspace.display_path(path)),
		)),
	}
}

/// Finds an entry with the exact directory-entry spelling, including every
/// parent, to distinguish case-only git renames.
fn find_exactly(
	repository: &GitRepository,
	root: &Path,
	path: &RepoPath,
) -> io::Result<Option<EntryKind>> {
	let mut directory = root.to_path_buf();
	let mut entry_path = RepoPath::ROOT;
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
			return Ok(None);
		};

		entry_path = entry_path.join(component).map_err(io::Error::other)?;
		let kind = if kind.is_dir() {
			EntryKind::Directory
		} else if kind.is_symlink() {
			let followed = repository
				.holds_directory(&entry_path)
				.map_err(io::Error::other)?;
			if followed {
				EntryKind::Directory
			} else {
				EntryKind::File
			}
		} else if kind.is_file() {
			EntryKind::File
		} else {
			EntryKind::Other
		};

		if components.peek().is_none() {
			return Ok(Some(kind));
		}
		if kind != EntryKind::Directory {
			return Ok(None);
		}
		directory.push(component);
	}
	Ok(None)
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
	series_changes(workspace, &mut text, summary);
	text
}

/// The document's place in a series before and after the rename, when it
/// changes, and the credit in a series' cadence that the rename drops.
fn series_changes(
	workspace: &Workspace,
	text: &mut String,
	summary: &RenameSummary,
) {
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
		} else {
			leave_and_join(workspace, text, summary);
		}
	}
	if summary.loses_credit
		&& let Some(before) = &summary.series_before
	{
		let _ = writeln!(
			text,
			"  stop counting towards the cadence of series `{}` ({}): the window \
			 that this document completed loses its credit",
			before.name,
			scope(workspace, &before.scope)
		);
	}
}

/// The series that the document leaves and the one that it joins.
fn leave_and_join(
	workspace: &Workspace,
	text: &mut String,
	summary: &RenameSummary,
) {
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
