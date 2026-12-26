//! Snapshot membership and content: the working tree and `--rev`.

use std::error::Error as _;

use source_sentry_core::mutate::default_reviewer;
use source_sentry_core::ports::{
	BackendErrorKind, Canonical, History as _, Refusal, RepoPath, Revision,
	Snapshot,
};
use source_sentry_git::{GitRepository, ReviewerNames};

use crate::support::{TestRepo, path};

/// The paths of a snapshot, as text.
fn names(paths: &[RepoPath]) -> Vec<&str> {
	paths.iter().map(RepoPath::as_str).collect()
}

#[test]
fn the_working_tree_lists_tracked_files_only() {
	let repo = TestRepo::init();
	repo.write("b.txt", "b\n");
	repo.write("a/z.txt", "z\n");
	repo.write("a.txt", "a\n");
	let head = repo.commit_all("add files");
	repo.write("untracked.txt", "untracked\n");

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		snapshot.revision(),
		&Revision::WorkingTree { head: Some(head) }
	);
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		["a.txt", "a/z.txt", "b.txt"]
	);
}

#[test]
fn fixing_membership_keeps_the_list_but_still_reads_current_contents() {
	let repo = TestRepo::init();
	repo.write("kept.txt", "before\n");
	repo.write("deleted.txt", "deleted\n");
	repo.commit_all("add files");
	let repository = repo.open();
	let mut snapshot = repository.working_tree_snapshot().unwrap();
	snapshot.fix_membership().unwrap();
	repo.write("kept.txt", "after\n");
	std::fs::remove_file(repo.path().join("deleted.txt")).unwrap();
	snapshot.fix_membership().unwrap();
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		["deleted.txt", "kept.txt"]
	);
	assert_eq!(snapshot.read(&path("kept.txt")).unwrap(), b"after\n");
	assert!(snapshot.read(&path("deleted.txt")).is_err());
	let fresh = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&fresh.paths().unwrap()), ["kept.txt"]);
}

#[test]
fn an_unborn_head_has_no_commit() {
	let repo = TestRepo::init();
	repo.write("staged.txt", "staged\n");
	repo.git(&["add", "staged.txt"]);

	let repository = repo.open();
	assert_eq!(repository.head().unwrap(), None);
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(snapshot.revision(), &Revision::WorkingTree { head: None });
	assert_eq!(names(&snapshot.paths().unwrap()), ["staged.txt"]);
	assert_eq!(
		snapshot.canonical_oids(&[path("staged.txt")]).unwrap(),
		[Canonical::Oid(repo.hash(b"staged\n"))]
	);
}

#[test]
fn an_unstaged_deletion_is_absent() {
	let repo = TestRepo::init();
	repo.write("kept.txt", "kept\n");
	repo.write("deleted.txt", "deleted\n");
	repo.commit_all("add files");
	std::fs::remove_file(repo.path().join("deleted.txt")).unwrap();

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&snapshot.paths().unwrap()), ["kept.txt"]);
}

/// The index is read apart from the working tree: it still holds a file that
/// was deleted from disk alone, nothing for one whose deletion is staged, and
/// an empty file for a path marked intent-to-add.
#[test]
fn the_index_keeps_what_the_working_tree_lacks() {
	let repo = TestRepo::init();
	for file in ["edited.txt", "deleted.txt", "removed.txt"] {
		repo.write(file, "staged\n");
	}
	repo.commit_all("add files");
	repo.write("edited.txt", "edited\n");
	std::fs::remove_file(repo.path().join("deleted.txt")).unwrap();
	repo.git(&["rm", "--quiet", "removed.txt"]);
	repo.write("marked.txt", "marked\n");
	repo.git(&["add", "--intent-to-add", "marked.txt"]);
	let ours = repo.write_blob(b"ours\n");
	let theirs = repo.write_blob(b"theirs\n");
	repo.conflict(
		"conflict.txt",
		&[(2, "100644", &ours), (3, "100644", &theirs)],
	);

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	for (file, content, unmerged) in [
		("edited.txt", Some("staged\n"), false),
		("deleted.txt", Some("staged\n"), false),
		("removed.txt", None, false),
		("untracked.txt", None, false),
		("marked.txt", Some(""), false),
		("conflict.txt", Some("ours\n"), true),
	] {
		assert_eq!(
			snapshot.read_index(&path(file)).unwrap().as_deref(),
			content.map(str::as_bytes),
			"{file}"
		);
		assert_eq!(
			snapshot.is_unmerged(&path(file)).unwrap(),
			unmerged,
			"{file}"
		);
	}
}

#[test]
fn submodules_are_members_without_content() {
	let repo = TestRepo::init();
	repo.write(
		"file.txt", "one
",
	);
	let first = repo.commit_all("one");
	let gitlink = format!("160000,{},vendor/lib", first.0.hex());
	repo.git(&["update-index", "--add", "--cacheinfo", &gitlink]);
	repo.git(&["commit", "--quiet", "--message", "add a submodule entry"]);

	let repository = repo.open();
	// Without its directory, the submodule is deleted from the working tree.
	let working = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&working.paths().unwrap()), ["file.txt"]);
	// An uninitialized submodule is an empty directory, as `git clone` leaves
	// it.
	std::fs::create_dir_all(repo.path().join("vendor").join("lib")).unwrap();
	assert_eq!(names(&working.paths().unwrap()), ["file.txt", "vendor/lib"]);
	assert_eq!(
		working
			.canonical_oids(&[path("vendor/lib"), path("file.txt")])
			.unwrap(),
		[
			Canonical::Refused(Refusal::Submodule),
			Canonical::Oid(repo.blob_at("HEAD", "file.txt")),
		]
	);
	assert_eq!(
		working.read(&path("vendor/lib")).unwrap_err().kind,
		BackendErrorKind::Io
	);

	let committed = repository.commit_snapshot("HEAD").unwrap();
	assert_eq!(
		names(&committed.paths().unwrap()),
		["file.txt", "vendor/lib"]
	);
	assert_eq!(
		committed.canonical_oids(&[path("vendor/lib")]).unwrap(),
		[Canonical::Refused(Refusal::Submodule)]
	);
	assert!(committed.read(&path("vendor/lib")).is_err());
}

/// A regular file in place of a submodule in a merge conflict is a member
/// with the file's content, not a missing submodule.
#[test]
fn a_regular_file_in_a_submodule_conflict_is_a_member() {
	let repo = TestRepo::init();
	repo.write("file.txt", "one\n");
	let commit = repo.commit_all("one");
	let blob = repo.write_blob(b"regular\n");
	repo.conflict(
		"source.txt",
		&[
			(1, "160000", commit.0.hex()),
			(2, "100644", &blob),
			(3, "160000", commit.0.hex()),
		],
	);
	repo.write("source.txt", "regular\n");

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		["file.txt", "source.txt"]
	);
	assert_eq!(snapshot.read(&path("source.txt")).unwrap(), b"regular\n");
	assert_eq!(
		snapshot.canonical_oids(&[path("source.txt")]).unwrap(),
		[Canonical::Oid(repo.hash(b"regular\n"))]
	);

	// While its directory is there, it is a submodule, as before the
	// conflict.
	std::fs::remove_file(repo.path().join("source.txt")).unwrap();
	std::fs::create_dir(repo.path().join("source.txt")).unwrap();
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		["file.txt", "source.txt"]
	);
	assert_eq!(
		snapshot.canonical_oids(&[path("source.txt")]).unwrap(),
		[Canonical::Refused(Refusal::Submodule)]
	);
	assert_eq!(
		snapshot.read(&path("source.txt")).unwrap_err().kind,
		BackendErrorKind::Io
	);
}

/// A path in a merge conflict whose file is gone is absent, as an unstaged
/// deletion is.
#[test]
fn a_conflicted_path_without_a_file_is_absent() {
	let repo = TestRepo::init();
	repo.write("file.txt", "one\n");
	repo.commit_all("one");
	let base = repo.write_blob(b"base\n");
	let ours = repo.write_blob(b"ours\n");
	let theirs = repo.write_blob(b"theirs\n");
	repo.conflict(
		"source.txt",
		&[
			(1, "100644", &base),
			(2, "100644", &ours),
			(3, "100644", &theirs),
		],
	);

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&snapshot.paths().unwrap()), ["file.txt"]);
	// `git add` records the deletion.
	repo.git(&["add", "--", "source.txt"]);
	assert_eq!(repo.git(&["ls-files", "--", "source.txt"]), "");
}

/// A populated submodule is one member, with no content or child members.
fn assert_populated_submodule(snapshot: &impl Snapshot, repo: &TestRepo) {
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		[".gitmodules", "vendor/lib"]
	);
	assert_eq!(
		snapshot
			.canonical_oids(&[path("vendor/lib"), path(".gitmodules")])
			.unwrap(),
		[
			Canonical::Refused(Refusal::Submodule),
			Canonical::Oid(repo.blob_at("HEAD", ".gitmodules")),
		]
	);
	let error = snapshot.read(&path("vendor/lib")).unwrap_err();
	assert_eq!(error.kind, BackendErrorKind::Io);
	assert_eq!(
		error.source().unwrap().to_string(),
		"vendor/lib is a submodule, which has no file content"
	);
	for child in [
		"vendor/lib/.git",
		"vendor/lib/README.md",
		"vendor/lib/src/lib.rs",
	] {
		let expected = format!("{child} is not a file of this snapshot");
		let error = snapshot.read(&path(child)).unwrap_err();
		assert_eq!(error.kind, BackendErrorKind::Io);
		assert_eq!(error.source().unwrap().to_string(), expected);
		let error = snapshot.canonical_oids(&[path(child)]).unwrap_err();
		assert_eq!(error.kind, BackendErrorKind::Io);
		assert_eq!(error.source().unwrap().to_string(), expected);
	}
}

#[test]
fn populated_submodules_are_members_of_the_index_backed_working_tree() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	let submodule_head = repo.git(&["-C", "vendor/lib", "rev-parse", "HEAD"]);
	assert_eq!(
		repo.git(&["ls-files", "--stage", "vendor/lib"]),
		format!("160000 {submodule_head} 0\tvendor/lib")
	);
	assert_eq!(repo.git(&["ls-files"]), ".gitmodules\nvendor/lib");

	let repository = repo.open();
	let working = repository.working_tree_snapshot().unwrap();
	assert_populated_submodule(&working, &repo);

	// Membership is captured from the index, rather than inferred by walking
	// the populated directory. Removing the gitlink does not remove its files.
	repo.git(&["update-index", "--force-remove", "vendor/lib"]);
	assert_populated_submodule(&working, &repo);
	let updated = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&updated.paths().unwrap()), [".gitmodules"]);
	assert!(repo.path().join("vendor/lib/README.md").is_file());
}

#[test]
fn populated_submodules_are_commit_members_without_content() {
	let repo = TestRepo::init();
	let head = repo.add_populated_submodule();
	let repository = repo.open();
	let committed = repository.commit_snapshot("HEAD").unwrap();
	assert_eq!(committed.revision(), &Revision::Commit(head));
	assert_populated_submodule(&committed, &repo);
}

#[test]
fn populated_submodules_and_their_contents_are_not_untracked_files() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	// The backend uses the normal environment; override any user-wide ignore
	// file so it cannot hide the parent repository's positive control.
	repo.write(".git/info/exclude", "");
	repo.git(&[
		"config",
		"core.excludesFile",
		repo
			.path()
			.join(".git/info/exclude")
			.to_str()
			.expect("UTF-8 excludes file"),
	]);
	let repository = repo.open();
	assert_eq!(repository.untracked_files().unwrap(), []);

	repo.write("vendor/lib/README.md", "modified submodule readme\n");
	repo.write(
		"vendor/lib/untracked.md",
		"untracked inside the submodule\n",
	);
	repo.write("untracked.md", "untracked in the parent repository\n");
	assert_eq!(
		repo.git(&[
			"-C",
			"vendor/lib",
			"ls-files",
			"--others",
			"--exclude-standard",
		]),
		"untracked.md"
	);
	assert_eq!(
		names(&repository.untracked_files().unwrap()),
		["untracked.md"]
	);
	assert_eq!(
		names(&repository.working_tree_snapshot().unwrap().paths().unwrap()),
		[".gitmodules", "vendor/lib"]
	);
}

/// Checks that a sparse checkout keeps `other/` through its index blobs.
fn assert_sparse_members(repo: &TestRepo) {
	assert!(!repo.path().join("other").join("h.txt").exists());
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		names(&snapshot.paths().unwrap()),
		["d/g.txt", "other/deep/x.txt", "other/h.txt", "r.txt"]
	);
	assert_eq!(snapshot.read(&path("other/h.txt")).unwrap(), b"outside\n");
	assert_eq!(
		snapshot
			.canonical_oids(&[path("other/h.txt"), path("d/g.txt")])
			.unwrap(),
		[
			Canonical::Oid(repo.blob_at("HEAD", "other/h.txt")),
			Canonical::Oid(repo.blob_at("HEAD", "d/g.txt")),
		]
	);
}

/// A repository with one directory inside the sparse cone and one outside.
fn sparse_repo() -> TestRepo {
	let repo = TestRepo::init();
	repo.write("d/g.txt", "inside\n");
	repo.write("other/h.txt", "outside\n");
	repo.write("other/deep/x.txt", "deep\n");
	repo.write("r.txt", "root\n");
	repo.commit_all("add tree");
	repo
}

#[test]
fn sparse_checkout_keeps_index_blobs() {
	let repo = sparse_repo();
	repo.git(&["sparse-checkout", "set", "--cone", "--no-sparse-index", "d"]);
	assert_sparse_members(&repo);
}

#[test]
fn a_sparse_index_is_expanded() {
	let repo = sparse_repo();
	repo.git(&["sparse-checkout", "set", "--cone", "--sparse-index", "d"]);
	assert_eq!(repo.git(&["config", "index.sparse"]), "true");
	assert_sparse_members(&repo);
}

#[test]
fn a_commit_snapshot_reads_the_tree() {
	let repo = TestRepo::init();
	repo.write("a.txt", "one\n");
	repo.write("dir/b.txt", "bee\n");
	let first = repo.commit_all("first");
	repo.write("a.txt", "two\n");
	std::fs::remove_file(repo.path().join("dir/b.txt")).unwrap();
	repo.commit_all("second");
	repo.write("a.txt", "uncommitted\n");

	let repository = repo.open();
	let snapshot = repository.commit_snapshot("HEAD~1").unwrap();
	assert_eq!(snapshot.revision(), &Revision::Commit(first.clone()));
	assert_eq!(names(&snapshot.paths().unwrap()), ["a.txt", "dir/b.txt"]);
	assert_eq!(snapshot.read(&path("a.txt")).unwrap(), b"one\n");
	assert_eq!(
		snapshot
			.canonical_oids(&[path("dir/b.txt"), path("a.txt")])
			.unwrap(),
		[
			Canonical::Oid(repo.blob_at(first.0.hex(), "dir/b.txt")),
			Canonical::Oid(repo.blob_at(first.0.hex(), "a.txt")),
		]
	);
	assert_eq!(
		repository.blobs_at(&first, &[path("a.txt")]).unwrap(),
		[Some(repo.blob_at(first.0.hex(), "a.txt"))]
	);
	assert!(snapshot.read(&path("missing.txt")).is_err());
}

#[test]
fn an_unknown_revision_is_an_error() {
	let repo = TestRepo::init();
	repo.write("a.txt", "one\n");
	repo.commit_all("first");

	let repository = repo.open();
	let error = repository.commit_snapshot("no-such-branch").unwrap_err();
	assert_eq!(error.kind, BackendErrorKind::Git);
}

#[test]
fn opening_finds_the_repository_from_a_subdirectory() {
	let repo = TestRepo::init();
	repo.write("deep/dir/file.txt", "x\n");
	repo.commit_all("add");

	let repository =
		GitRepository::open(repo.path().join("deep").join("dir")).unwrap();
	let work_dir = repository.work_dir().unwrap().canonicalize().unwrap();
	assert_eq!(work_dir, repo.path().canonicalize().unwrap());
}

#[test]
fn opening_outside_a_repository_fails() {
	let directory = tempfile::tempdir().unwrap();
	let error = GitRepository::open(directory.path()).unwrap_err();
	assert_eq!(error.kind, BackendErrorKind::Git);
}

/// The two names git's configuration gives, with the core's choice between
/// them: the name recorded by default.
fn names_and_default(
	repository: &GitRepository,
) -> (ReviewerNames, Option<String>) {
	let names = repository.reviewer_names().unwrap();
	let recorded =
		default_reviewer(names.reviewer.as_deref(), names.user_name.as_deref());
	(names, recorded)
}

/// The names as a test expects them.
fn reviewers(reviewer: Option<&str>, user_name: Option<&str>) -> ReviewerNames {
	ReviewerNames {
		reviewer: reviewer.map(str::to_owned),
		user_name: user_name.map(str::to_owned),
	}
}

/// A name remembered for Source Sentry is read beside git's own, and comes
/// before it, until it is forgotten; forgetting twice is not an error.
#[test]
fn a_remembered_reviewer_precedes_git_user_name_until_forgotten() {
	let repo = TestRepo::init();
	repo.git(&["config", "user.name", "Test Reviewer"]);
	let repository = repo.open();
	repository.remember_reviewer(Some("-A Name")).unwrap();
	assert_eq!(
		names_and_default(&repository),
		(
			reviewers(Some("-A Name"), Some("Test Reviewer")),
			Some("-A Name".to_owned())
		)
	);
	repository.remember_reviewer(None).unwrap();
	repository.remember_reviewer(None).unwrap();
	assert_eq!(
		names_and_default(&repository),
		(
			reviewers(None, Some("Test Reviewer")),
			Some("Test Reviewer".to_owned())
		)
	);
}

#[test]
fn the_default_reviewer_is_git_user_name() {
	let repo = TestRepo::init();
	repo.git(&["config", "user.name", "Test Reviewer"]);

	let repository = repo.open();
	assert_eq!(
		names_and_default(&repository),
		(
			reviewers(None, Some("Test Reviewer")),
			Some("Test Reviewer".to_owned())
		)
	);
}

/// The variable that hands [`default_reviewer_in_a_child`] its repository.
const REVIEWER_REPOSITORY: &str = "SOURCE_SENTRY_TEST_REVIEWER_REPOSITORY";
/// The variable that hands [`default_reviewer_in_a_child`] the names and
/// the name it expects, written with `{:?}`.
const REVIEWER_EXPECTED: &str = "SOURCE_SENTRY_TEST_REVIEWER_EXPECTED";

/// Run only by [`an_empty_name_at_a_more_specific_level_counts_as_unset`],
/// in a child process whose git reads an isolated global configuration.
#[test]
#[ignore = "run by its parent test with an isolated global configuration"]
fn default_reviewer_in_a_child() {
	let Ok(repository) = std::env::var(REVIEWER_REPOSITORY) else {
		return;
	};
	let expected = std::env::var(REVIEWER_EXPECTED).unwrap();
	let found = names_and_default(&GitRepository::open(repository).unwrap());
	assert_eq!(format!("{found:?}"), expected);
}

/// A name takes the value git uses, the one set at the most specific level,
/// and an empty value is read as it is. That empty value counts as unset
/// even though the global configuration sets a name: an empty
/// `source-sentry.reviewer` falls back to `user.name`, and an empty
/// `user.name` leaves no name.
#[test]
fn an_empty_name_at_a_more_specific_level_counts_as_unset() {
	let global_both = "[source-sentry]\n\treviewer = Global Reviewer\n\
		[user]\n\tname = Global User\n";
	// The global configuration, the keys set to an empty value in the
	// repository's own, the names read and the name recorded.
	let cases: [(&str, &[&str], ReviewerNames, Option<&str>); 4] = [
		(
			global_both,
			&[],
			reviewers(Some("Global Reviewer"), Some("Test Author")),
			Some("Global Reviewer"),
		),
		(
			global_both,
			&["source-sentry.reviewer"],
			reviewers(Some(""), Some("Test Author")),
			Some("Test Author"),
		),
		(
			"[user]
	name = Global User
",
			&["user.name"],
			reviewers(None, Some("")),
			None,
		),
		(
			global_both,
			&["source-sentry.reviewer", "user.name"],
			reviewers(Some(""), Some("")),
			None,
		),
	];
	for (global, emptied, read, recorded) in cases {
		let repo = TestRepo::init();
		for key in emptied {
			repo.git(&["config", key, ""]);
		}
		let configuration = tempfile::tempdir().unwrap();
		let global_file = configuration.path().join("global.gitconfig");
		std::fs::write(&global_file, global).unwrap();

		let output = std::process::Command::new(std::env::current_exe().unwrap())
			.args([
				"--exact",
				"snapshot::default_reviewer_in_a_child",
				"--ignored",
				"--test-threads=1",
			])
			.env("GIT_CONFIG_GLOBAL", &global_file)
			.env("GIT_CONFIG_NOSYSTEM", "1")
			.env(REVIEWER_REPOSITORY, repo.path())
			.env(
				REVIEWER_EXPECTED,
				format!("{:?}", (read, recorded.map(str::to_owned))),
			)
			.output()
			.unwrap();
		let stdout = String::from_utf8_lossy(&output.stdout);
		assert!(
			output.status.success() && stdout.contains("1 passed"),
			"{emptied:?}: {stdout}{}",
			String::from_utf8_lossy(&output.stderr)
		);
	}
}

/// Every file under `.git`, with its contents.
fn git_directory_contents(
	repo: &TestRepo,
) -> Vec<(std::path::PathBuf, Vec<u8>)> {
	let mut files = Vec::new();
	let mut pending = vec![repo.path().join(".git")];
	while let Some(directory) = pending.pop() {
		for entry in std::fs::read_dir(&directory).unwrap() {
			let entry = entry.unwrap();
			if entry.file_type().unwrap().is_dir() {
				pending.push(entry.path());
			} else {
				files.push((entry.path(), std::fs::read(entry.path()).unwrap()));
			}
		}
	}
	files.sort();
	files
}

#[test]
fn reading_a_snapshot_writes_nothing() {
	let repo = TestRepo::init();
	repo.write(
		".gitattributes",
		"*.bin filter=lfs -text\n*.dat filter=other\n",
	);
	repo.write("asset.bin", "hydrated content\n");
	repo.write("data.dat", "payload\n");
	repo.write("doc.md", "document\n");
	repo.write("notes.txt", "kept\r\ncrlf\r\n");
	repo.commit_all("add files");
	repo.write("doc.md", "edited\n");
	// `text=auto` over committed CRLF makes `git ls-files --eol` run too.
	repo.write(
		".gitattributes",
		"*.bin filter=lfs -text\n*.dat filter=other\n*.txt text=auto\n",
	);
	let before = git_directory_contents(&repo);

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	let paths = snapshot.paths().unwrap();
	let oids = snapshot.canonical_oids(&paths).unwrap();
	let notes = paths.iter().position(|path| path.as_str() == "notes.txt");
	assert_eq!(
		oids[notes.unwrap()],
		Canonical::Refused(Refusal::CrlfInIndex)
	);
	for path in &paths {
		snapshot.read(path).unwrap();
	}
	let head = repository.head().unwrap().unwrap();
	for commit in repository.first_parent_walk(&head) {
		commit.unwrap();
	}
	repository.blobs_at(&head, &paths).unwrap();
	repository.reviewer_names().unwrap();
	drop(snapshot);
	drop(repository);

	assert!(
		before == git_directory_contents(&repo),
		"the .git directory changed"
	);
}

/// Moves `directory` out of the repository and returns its new place.
fn move_outside(repo: &TestRepo, directory: &str) -> std::path::PathBuf {
	let outside = repo.path().with_file_name("outside");
	std::fs::create_dir_all(&outside).unwrap();
	let moved = outside.join(directory);
	std::fs::rename(repo.path().join(directory), &moved).unwrap();
	moved
}

/// Git for Windows takes a junction for the directory it leads to, whatever
/// `core.symlinks` says, so the tracked files below it are still there.
#[cfg(windows)]
#[test]
fn files_below_a_junction_are_read_as_git_reads_them() {
	for symlinks in ["false", "true"] {
		let repo = TestRepo::init();
		repo.git(&["config", "core.symlinks", symlinks]);
		repo.write("src/deep/a.rs", "a\n");
		repo.write("src/gone.rs", "gone\n");
		repo.write("kept.txt", "kept\n");
		repo.commit_all("add files");
		let moved = move_outside(&repo, "src");
		crate::support::junction(&repo.path().join("src"), &moved);
		assert_eq!(repo.git(&["status", "--short"]), "");
		std::fs::write(moved.join("deep/a.rs"), "edited\n").unwrap();
		std::fs::remove_file(moved.join("gone.rs")).unwrap();
		assert_eq!(
			repo.git(&["status", "--short"]),
			"M src/deep/a.rs\n D src/gone.rs"
		);

		let repository = repo.open();
		let snapshot = repository.working_tree_snapshot().unwrap();
		assert_eq!(
			names(&snapshot.paths().unwrap()),
			["kept.txt", "src/deep/a.rs"]
		);
		let source = path("src/deep/a.rs");
		assert_eq!(snapshot.read(&source).unwrap(), b"edited\n");
		assert_eq!(
			snapshot
				.canonical_oids(std::slice::from_ref(&source))
				.unwrap(),
			[Canonical::Oid(repo.hash(b"edited\n"))]
		);
		assert_eq!(
			repository.read_working_file(&source).unwrap().as_deref(),
			Some(b"edited\n".as_slice())
		);
		assert!(repository.holds_directory(&path("src")).unwrap());
	}
}

/// A junction in place of a tracked file is a directory to git, so the file
/// is deleted rather than replaced by a link.
#[cfg(windows)]
#[test]
fn a_junction_in_place_of_a_file_leaves_the_file_absent() {
	let repo = TestRepo::init();
	repo.write("file.txt", "file\n");
	repo.write("other/a.txt", "a\n");
	repo.commit_all("add files");
	std::fs::remove_file(repo.path().join("file.txt")).unwrap();
	crate::support::junction(
		&repo.path().join("file.txt"),
		&repo.path().join("other"),
	);
	assert!(repo.git(&["status", "--short"]).starts_with("D file.txt"));

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&snapshot.paths().unwrap()), ["other/a.txt"]);
}

/// Git never follows a symbolic link, on any system, so a tracked file below
/// one is deleted.
#[test]
fn files_below_a_symbolic_link_are_absent() {
	let repo = TestRepo::init();
	repo.write("src/a.rs", "a\n");
	repo.write("kept.txt", "kept\n");
	repo.commit_all("add files");
	let moved = move_outside(&repo, "src");
	let link = repo.path().join("src");
	#[cfg(unix)]
	let made = std::os::unix::fs::symlink(moved, link);
	#[cfg(windows)]
	let made = std::os::windows::fs::symlink_dir(moved, link);
	if made.is_err() {
		eprintln!("skipped: this account cannot create a symbolic link");
		return;
	}
	assert!(repo.git(&["status", "--short"]).starts_with("D src/a.rs"));

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(names(&snapshot.paths().unwrap()), ["kept.txt"]);
	assert!(!repository.holds_directory(&path("src")).unwrap());
}
