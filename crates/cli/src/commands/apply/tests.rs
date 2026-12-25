//! Tests at the approval boundary, using private fixture repositories.

use std::{cell::RefCell, fs, process::Command};

use source_sentry_core::model::{HashAlgorithm, RepoPath};
use source_sentry_core::ports::{
	ObjectId, PlannedWrite, Precondition, WritePlan,
};
use source_sentry_git::ApplyError;

use crate::exit::Failure;
use crate::output::Printer;
use crate::workspace::Workspace;

use super::{
	applied, exit, files, plan_joins_question, preview_notes, write_confirmation,
};

/// A plan that creates both a new file and a tracked file deleted from the
/// working tree speaks of the mark for the new file only.
#[test]
fn only_files_new_to_the_index_are_said_to_be_marked() {
	let repo = Repo::new();
	repo.write("tracked.lock", "old\n");
	repo.git(&["add", "tracked.lock"]);
	fs::remove_file(repo.path("tracked.lock")).unwrap();
	let create = |path: &str| PlannedWrite {
		path: RepoPath::new(path).unwrap(),
		precondition: Precondition::Absent,
		contents: b"{}\n".to_vec(),
	};
	let plan = WritePlan {
		writes: vec![create("new.lock"), create("tracked.lock")],
		deletes: Vec::new(),
	};
	let workspace = repo.workspace();

	let marked = workspace.repository.files_to_mark(&plan).unwrap();

	assert_eq!(marked, [RepoPath::new("new.lock").unwrap()]);
	let planned = files(&workspace, &plan, &marked, false);
	assert!(
		planned.contains(
			"Created files that git does not track yet will be marked intent-to-add"
		),
		"{planned}"
	);
	let done = applied(&workspace, &plan, &marked);
	assert!(done.contains("new.lock"), "{done}");
	assert!(!done.contains("tracked.lock"), "{done}");
}

/// A plan that creates an empty file at each of `paths`.
fn creating(paths: &[&str]) -> WritePlan {
	WritePlan {
		writes: paths
			.iter()
			.map(|path| PlannedWrite {
				path: RepoPath::new(path).unwrap(),
				precondition: Precondition::Absent,
				contents: Vec::new(),
			})
			.collect(),
		deletes: Vec::new(),
	}
}

/// The `git add` that follows an applied plan, and the one advised for a
/// file that git does not track, stage only the files they name. A path that
/// git could read as a pattern takes `--literal-pathspecs`; any other path
/// keeps the plain command.
#[test]
fn printed_git_add_commands_name_only_their_files() {
	let repo = Repo::new();
	let root = crate::quote::shell_word(&repo.path("").display().to_string());
	let workspace = Workspace::open(Some(&repo.path(""))).unwrap();

	for (paths, expected) in [
		(&["docs/v1/a.lock"][..], "add -- docs/v1/a.lock"),
		(
			&["docs/v[1]/a.lock"],
			"--literal-pathspecs add -- 'docs/v[1]/a.lock'",
		),
		(&[":docs/a.lock"], "--literal-pathspecs add -- :docs/a.lock"),
		(
			&["docs/a b.lock", "docs/v[1]/a.lock"],
			"--literal-pathspecs add -- 'docs/a b.lock' 'docs/v[1]/a.lock'",
		),
	] {
		let plan = creating(paths);
		let marked = workspace.repository.files_to_mark(&plan).unwrap();
		let text = applied(&workspace, &plan, &marked);
		let command = format!("git -C {root} {expected}");
		assert!(text.ends_with(&format!("\n  {command}")), "{text}");
	}

	for (path, expected) in [
		("docs/v1/a.lock", "add -- docs/v1/a.lock"),
		(
			"docs/v[1]/a.lock",
			"--literal-pathspecs add -- 'docs/v[1]/a.lock'",
		),
	] {
		let error = ApplyError::Stale {
			path: RepoPath::new(path).unwrap(),
			expected: None,
			actual: Some(
				ObjectId::new(HashAlgorithm::Sha1, &"a".repeat(40)).unwrap(),
			),
		};
		let message = Failure::apply(&workspace, &error).message;
		let command = format!("`git -C {root} {expected}`");
		assert!(message.contains(&command), "{message}");
	}
}

#[test]
fn a_confirmation_that_cannot_be_shown_fails() {
	let (reader, writer) = std::io::pipe().unwrap();
	drop(reader);

	let failure = write_confirmation(writer, format_args!("Apply?")).unwrap_err();

	assert_eq!(failure.code, exit::OPERATIONAL);
	assert!(
		failure.message.contains("standard error"),
		"{}",
		failure.message
	);
}

/// A dry run states a target that cannot be written as the blocker it is,
/// naming the file from the directory the command runs in, as the plan does.
#[test]
fn a_preview_states_an_unwritable_target_from_the_current_directory() {
	let repo = Repo::new();
	fs::create_dir_all(repo.path("docs/source-sentry.lock")).unwrap();
	let workspace = Workspace::open(Some(&repo.path("docs"))).unwrap();

	let mut text = String::new();
	preview_notes(
		&workspace,
		&creating(&["docs/source-sentry.lock"]),
		&mut text,
	);

	assert_eq!(
		text,
		"\n\nPreview note: cannot currently change source-sentry.lock: it is \
		 not a regular file."
	);
}

/// The plan accompanies the question on standard error whenever the
/// question alone would reach the terminal, and is not repeated otherwise.
#[test]
fn the_plan_accompanies_a_question_that_would_appear_alone() {
	let shown = Printer::new(false);
	for (stdout_is_terminal, stderr_is_terminal, joins) in [
		(true, true, false),
		(false, true, true),
		(true, false, false),
		(false, false, false),
	] {
		assert_eq!(
			plan_joins_question(shown, stdout_is_terminal, stderr_is_terminal),
			joins,
			"stdout {stdout_is_terminal}, stderr {stderr_is_terminal}"
		);
		assert!(plan_joins_question(
			Printer::new(true),
			stdout_is_terminal,
			stderr_is_terminal
		));
	}
}

thread_local! {
	static BEFORE_COMMIT_CHECK: RefCell<Option<Box<dyn FnOnce()>>> =
		const { RefCell::new(None) };
}

/// Simulates a working-tree save after staging, just before the next
/// command validator on this test thread.
pub(in crate::commands) fn save_before_commit_check(
	change: impl FnOnce() + 'static,
) {
	BEFORE_COMMIT_CHECK.with(|hook| {
		assert!(hook.borrow_mut().replace(Box::new(change)).is_none());
	});
}

/// Runs the fixture's change, if any, once.
pub(super) fn before_commit_check() {
	if let Some(change) =
		BEFORE_COMMIT_CHECK.with(|hook| hook.borrow_mut().take())
	{
		change();
	}
}

/// A repository set up for exercising command confirmation and rechecks.
pub(in crate::commands) struct Repo {
	directory: tempfile::TempDir,
	global: tempfile::NamedTempFile,
}

impl Repo {
	/// Initializes a Git fixture with isolated author and Git configuration.
	pub(in crate::commands) fn new() -> Self {
		let repo = Self {
			directory: tempfile::tempdir().unwrap(),
			global: tempfile::NamedTempFile::new().unwrap(),
		};
		repo.git(&["init", "--quiet"]);
		for (key, value) in [
			("user.name", "Test Reviewer"),
			("user.email", "reviewer@example.test"),
			("commit.gpgsign", "false"),
			("core.autocrlf", "false"),
		] {
			repo.git(&["config", key, value]);
		}
		repo
	}

	/// Runs Git inside the fixture.
	pub(in crate::commands) fn git(&self, args: &[&str]) {
		let output = Command::new("git")
			.args(args)
			.current_dir(self.directory.path())
			.env("GIT_CONFIG_NOSYSTEM", "1")
			.env("GIT_CONFIG_GLOBAL", self.global.path())
			.env_remove("GIT_DIR")
			.env_remove("GIT_WORK_TREE")
			.env_remove("GIT_INDEX_FILE")
			.output()
			.unwrap();
		assert!(
			output.status.success(),
			"git {args:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
	}

	/// Resolves a path inside the working tree.
	pub(in crate::commands) fn path(&self, path: &str) -> std::path::PathBuf {
		self.directory.path().join(path)
	}

	/// Writes a file inside the fixture, creating parents as needed.
	pub(in crate::commands) fn write(&self, path: &str, contents: &str) {
		let path = self.path(path);
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(path, contents).unwrap();
	}

	/// Opens the fixture for a command starting at its root.
	pub(in crate::commands) fn workspace(&self) -> Workspace {
		Workspace::open(Some(self.directory.path())).unwrap()
	}
}
