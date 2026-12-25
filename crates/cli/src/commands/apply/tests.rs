//! Tests at the approval boundary, using private fixture repositories.

use std::{cell::RefCell, fs, process::Command};

use source_sentry_core::ports::{
	PlannedWrite, Precondition, RepoPath, WritePlan,
};

use crate::workspace::Workspace;

use super::{applied, exit, files, write_confirmation};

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
