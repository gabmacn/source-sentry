use std::{
	cell::RefCell,
	fs,
	path::{Path, PathBuf},
	process::Command,
	rc::Rc,
};

use source_sentry_core::ports::{
	BytesHash, Canonical, PlannedDelete, PlannedWrite, Precondition,
	Snapshot as _,
};
use tempfile::TempDir;

use super::{
	commit::Left,
	inspect::Original,
	stage::{Backup, STAGED_NAME_BYTES, StagedFile, Step, shortened},
	*,
};

thread_local! {
	/// Runs once, right after the next plan on this thread is verified, so
	/// that a test can change a target before the plan is committed.
	static AFTER_VERIFICATION: RefCell<Option<Box<dyn FnOnce()>>> =
		const { RefCell::new(None) };
}

/// Runs the hook set for this point, if any.
pub(super) fn after_verification() {
	let hook = AFTER_VERIFICATION.with(|slot| slot.borrow_mut().take());
	if let Some(hook) = hook {
		hook();
	}
}

thread_local! {
	/// Runs once, right after the first step of the next commit on this
	/// thread is taken, so that a test can act between two steps.
	static AFTER_FIRST_STEP: RefCell<Option<Box<dyn FnOnce()>>> =
		const { RefCell::new(None) };
}

/// Runs the hook set for this point, if any.
pub(super) fn after_first_step() {
	let hook = AFTER_FIRST_STEP.with(|slot| slot.borrow_mut().take());
	if let Some(hook) = hook {
		hook();
	}
}

thread_local! {
	/// Runs once just before the next staged file is flushed on this thread.
	static BEFORE_STAGED_FILE_SYNC: RefCell<Option<Box<dyn FnOnce()>>> =
		const { RefCell::new(None) };
}

/// Runs the hook set for this point, if any.
pub(super) fn before_staged_file_sync() {
	let hook = BEFORE_STAGED_FILE_SYNC.with(|slot| slot.borrow_mut().take());
	if let Some(hook) = hook {
		hook();
	}
}

type AbsentPlacementHook = Box<dyn FnOnce(&Path)>;

thread_local! {
	/// Runs once after the next absence check and just before placement.
	static BEFORE_ABSENT_PLACEMENT: RefCell<Option<AbsentPlacementHook>> =
		const { RefCell::new(None) };
}

/// Runs the hook set for this point, if any.
pub(super) fn before_absent_placement(target: &Path) {
	let hook = BEFORE_ABSENT_PLACEMENT.with(|slot| slot.borrow_mut().take());
	if let Some(hook) = hook {
		hook(target);
	}
}

/// A repository in a temporary directory with `files` committed, and the
/// working tree's path. Git runs with an empty global configuration.
fn repository(files: &[(&str, &[u8])]) -> (TempDir, PathBuf) {
	let root = tempfile::tempdir().unwrap();
	fs::write(root.path().join("global.gitconfig"), "").unwrap();
	let work = root.path().join("repo");
	fs::create_dir(&work).unwrap();
	let git = |args: &[&str]| {
		let output = Command::new("git")
			.args(args)
			.current_dir(&work)
			.env("GIT_CONFIG_GLOBAL", root.path().join("global.gitconfig"))
			.env("GIT_CONFIG_NOSYSTEM", "1")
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
	};
	git(&["init", "--quiet"]);
	for (key, value) in [
		("user.name", "Test Author"),
		("user.email", "author@example.com"),
		("commit.gpgsign", "false"),
		("core.autocrlf", "false"),
		("core.safecrlf", "false"),
	] {
		git(&["config", key, value]);
	}
	for (name, contents) in files {
		let file = work.join(name);
		fs::create_dir_all(file.parent().unwrap()).unwrap();
		fs::write(file, contents).unwrap();
	}
	git(&["add", "--all"]);
	git(&["commit", "--quiet", "--message", "files"]);
	(root, work)
}

/// The canonical oid of a working-tree file.
fn oid(work: &Path, name: &str) -> ObjectId {
	let repository = GitRepository::open(work).unwrap();
	let snapshot = repository.working_tree_snapshot().unwrap();
	match snapshot.canonical_oids(&[RepoPath::new(name).unwrap()]) {
		Ok(mut oids) => match oids.pop() {
			Some(Canonical::Oid(id)) => id,
			other => panic!("no oid for {name}: {other:?}"),
		},
		Err(error) => panic!("no oid for {name}: {error}"),
	}
}

/// Applies `plan` to the repository at `work`, running `meanwhile` once
/// the plan has been verified and before anything is changed.
fn apply_meanwhile(
	work: &Path,
	plan: &WritePlan,
	meanwhile: impl FnOnce() + 'static,
) -> Result<(), ApplyError> {
	AFTER_VERIFICATION
		.with(|slot| *slot.borrow_mut() = Some(Box::new(meanwhile)));
	let result = GitRepository::open(work).unwrap().apply(plan);
	AFTER_VERIFICATION.with(|slot| slot.borrow_mut().take());
	result
}

/// The hash of a working-tree file's bytes, as a planner reading it now
/// would carry it.
fn read_hash(work: &Path, name: &str) -> BytesHash {
	BytesHash::of(&fs::read(work.join(name)).unwrap())
}

/// A planned rewrite of `name`, which must hold what it holds now.
fn rewrite(work: &Path, name: &str, contents: &[u8]) -> PlannedWrite {
	PlannedWrite {
		path: RepoPath::new(name).unwrap(),
		precondition: Precondition::Present {
			expected: oid(work, name),
			read_hash: read_hash(work, name),
		},
		contents: contents.to_vec(),
	}
}

/// Applies a plan that writes `first`, then rewrites `b.md`, whose
/// rename fails. Between the two steps, `meanwhile` runs with the path of
/// `first`, and the staged content of `b.md` is removed.
fn apply_failing_second_step(
	work: &Path,
	first: PlannedWrite,
	meanwhile: impl FnOnce(&Path) + 'static,
) -> Result<(), ApplyError> {
	let target = work.join(first.path.to_string());
	let plan = WritePlan {
		writes: vec![first, rewrite(work, "b.md", b"planned b\n")],
		deletes: Vec::new(),
	};
	let directory = work.to_path_buf();
	apply_after_first_step(work, &plan, move || {
		meanwhile(&target);
		let staged = names(&directory)
			.into_iter()
			.find(|name| {
				name.starts_with(".b.md.") && name.ends_with(".source-sentry.tmp")
			})
			.unwrap();
		fs::remove_file(directory.join(staged)).unwrap();
	})
}

/// Applies `plan` to the repository at `work`, running `meanwhile` once
/// its first step has been taken.
fn apply_after_first_step(
	work: &Path,
	plan: &WritePlan,
	meanwhile: impl FnOnce() + 'static,
) -> Result<(), ApplyError> {
	AFTER_FIRST_STEP.with(|slot| *slot.borrow_mut() = Some(Box::new(meanwhile)));
	let result = GitRepository::open(work).unwrap().apply(plan);
	AFTER_FIRST_STEP.with(|slot| slot.borrow_mut().take());
	result
}

/// A planned new file `new.md`.
fn creation() -> PlannedWrite {
	PlannedWrite {
		path: RepoPath::new("new.md").unwrap(),
		precondition: Precondition::Absent,
		contents: b"planned a\n".to_vec(),
	}
}

/// Creates a file as another program could, after the final absence check.
fn occupy_path_before_placement(name: &'static str) {
	BEFORE_ABSENT_PLACEMENT.with(|slot| {
		*slot.borrow_mut() = Some(Box::new(move |target| {
			assert_eq!(target.file_name().unwrap(), name);
			assert!(!target.exists());
			fs::write(target, b"saved by another program\n").unwrap();
		}));
	});
}

#[test]
fn a_file_appearing_at_final_creation_is_kept() {
	let (_root, work) = repository(&[("a.md", b"original a\n")]);
	let plan = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"planned a\n"), creation()],
		deletes: Vec::new(),
	};
	occupy_path_before_placement("new.md");

	let repository = GitRepository::open(&work).unwrap();
	let result = repository.apply(&plan);

	assert_eq!(
		fs::read_to_string(work.join("new.md")).unwrap(),
		"saved by another program\n",
		"apply result: {result:?}"
	);
	assert!(
		matches!(result, Err(ApplyError::ChangedDuringVerification(path)) if path.as_str() == "new.md")
	);
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"original a\n");
	assert_eq!(names(&work), [".git", "a.md", "new.md"]);
	assert_eq!(
		repository.working_tree_snapshot().unwrap().paths().unwrap(),
		[RepoPath::new("a.md").unwrap()]
	);
}

#[test]
fn a_directory_appearing_before_the_creation_recheck_is_a_stale_plan() {
	let (_root, work) = repository(&[("a.md", b"original a\n")]);
	let plan = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"planned a\n"), creation()],
		deletes: Vec::new(),
	};
	let occupied = work.join("new.md");

	let result = apply_after_first_step(&work, &plan, move || {
		fs::create_dir(&occupied).unwrap();
	});

	assert!(
		matches!(&result, Err(ApplyError::ChangedDuringVerification(path)) if path.as_str() == "new.md"),
		"apply result: {result:?}"
	);
	assert!(work.join("new.md").is_dir());
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"original a\n");
	assert_eq!(names(&work), [".git", "a.md", "new.md"]);
}

#[test]
fn a_directory_present_before_the_plan_keeps_its_own_refusal() {
	let (_root, work) = repository(&[("a.md", b"original a\n")]);
	fs::create_dir(work.join("new.md")).unwrap();
	let plan = WritePlan {
		writes: vec![creation()],
		deletes: Vec::new(),
	};

	let result = GitRepository::open(&work).unwrap().apply(&plan);

	assert!(
		matches!(
			&result,
			Err(ApplyError::Unwritable { path, reason: Unwritable::NotAFile })
				if path.as_str() == "new.md"
		),
		"apply result: {result:?}"
	);
}

#[test]
fn a_file_appearing_at_final_restoration_is_kept() {
	let (_root, work) =
		repository(&[("gone.lock", b"original lock\n"), ("b.md", b"original b\n")]);
	let plan = WritePlan {
		writes: vec![rewrite(&work, "b.md", b"planned b\n")],
		deletes: vec![PlannedDelete {
			path: RepoPath::new("gone.lock").unwrap(),
			expected: oid(&work, "gone.lock"),
			read_hash: read_hash(&work, "gone.lock"),
		}],
	};
	occupy_path_before_placement("gone.lock");
	let second = work.join("b.md");

	let result = apply_after_first_step(&work, &plan, move || {
		fs::write(second, b"saved b\n").unwrap();
	});

	assert_eq!(
		fs::read_to_string(work.join("gone.lock")).unwrap(),
		"saved by another program\n",
		"apply result: {result:?}"
	);
	let ApplyError::RollbackFailed {
		path,
		source,
		unrestored,
		changed,
	} = result.unwrap_err()
	else {
		panic!("expected a rollback failure");
	};
	assert_eq!(path.as_str(), "b.md");
	assert_eq!(unrestored, Vec::<RepoPath>::new());
	assert_eq!(changed, [RepoPath::new("gone.lock").unwrap()]);
	assert_eq!(fs::read(work.join("b.md")).unwrap(), b"saved b\n");
	let backups: Vec<_> = names(&work)
		.into_iter()
		.filter(|name| name.ends_with(".source-sentry.bak"))
		.collect();
	assert_eq!(backups.len(), 1);
	let backup = work.join(&backups[0]);
	// Windows may print the repository root with `/` and in its long form,
	// so the named path is compared as a file rather than as text.
	let message = source.to_string();
	let named = message
		.strip_prefix("backup kept at ")
		.unwrap_or_else(|| panic!("unexpected message: {message}"));
	assert_eq!(
		fs::canonicalize(named).unwrap(),
		fs::canonicalize(&backup).unwrap()
	);
	assert_eq!(fs::read(backup).unwrap(), b"original lock\n");
}

#[test]
fn a_save_after_a_step_is_kept_when_a_later_step_fails() {
	for creates in [false, true] {
		let (_root, work) =
			repository(&[("a.md", b"original a\n"), ("b.md", b"original b\n")]);
		let first = if creates {
			creation()
		} else {
			rewrite(&work, "a.md", b"planned a\n")
		};
		let name = first.path.clone();
		let result = apply_failing_second_step(&work, first, |target| {
			assert_eq!(fs::read(target).unwrap(), b"planned a\n");
			fs::write(target, b"saved by an editor\n").unwrap();
		});

		let error = result.unwrap_err();
		match &error {
			ApplyError::RollbackFailed {
				path,
				unrestored,
				changed,
				..
			} => {
				assert_eq!(*path, RepoPath::new("b.md").unwrap());
				assert_eq!(*unrestored, Vec::<RepoPath>::new());
				assert_eq!(changed.as_slice(), std::slice::from_ref(&name));
			}
			other => panic!("expected a path left changed, got {other:?}"),
		}
		assert_eq!(
			error.to_string(),
			format!(
				"cannot change b.md, and left {name} as it is, because \
				 another program changed it meanwhile"
			)
		);
		assert_eq!(
			fs::read(work.join(name.to_string())).unwrap(),
			b"saved by an editor\n"
		);
		assert_eq!(fs::read(work.join("b.md")).unwrap(), b"original b\n");
		if creates {
			assert_eq!(fs::read(work.join("a.md")).unwrap(), b"original a\n");
		}
	}
}

#[test]
fn a_save_during_rollback_staging_is_kept() {
	let (_root, work) =
		repository(&[("a.md", b"original a\n"), ("b.md", b"original b\n")]);
	let first = rewrite(&work, "a.md", b"planned a\n");
	let error = apply_failing_second_step(&work, first, |target| {
		let target = target.to_path_buf();
		BEFORE_STAGED_FILE_SYNC.with(|slot| {
			*slot.borrow_mut() = Some(Box::new(move || {
				assert_eq!(fs::read(&target).unwrap(), b"planned a\n");
				fs::write(target, b"saved during rollback\n").unwrap();
			}));
		});
	})
	.unwrap_err();

	assert_eq!(
		fs::read(work.join("a.md")).unwrap(),
		b"saved during rollback\n"
	);
	match error {
		ApplyError::RollbackFailed {
			path,
			unrestored,
			changed,
			..
		} => {
			assert_eq!(path, RepoPath::new("b.md").unwrap());
			assert_eq!(unrestored, Vec::<RepoPath>::new());
			assert_eq!(changed, [RepoPath::new("a.md").unwrap()]);
		}
		other => panic!("expected a path left changed, got {other:?}"),
	}
	assert_eq!(fs::read(work.join("b.md")).unwrap(), b"original b\n");
	assert_eq!(names(&work), [".git", "a.md", "b.md"]);
}

#[test]
fn a_step_left_as_it_was_is_undone_when_a_later_step_fails() {
	for creates in [false, true] {
		let (_root, work) =
			repository(&[("a.md", b"original a\n"), ("b.md", b"original b\n")]);
		let first = if creates {
			creation()
		} else {
			rewrite(&work, "a.md", b"planned a\n")
		};
		let result = apply_failing_second_step(&work, first, |_| {});

		match result {
			Err(ApplyError::WriteFailed { path, .. }) => {
				assert_eq!(path, RepoPath::new("b.md").unwrap());
			}
			other => panic!("expected a failed write, got {other:?}"),
		}
		assert_eq!(fs::read(work.join("a.md")).unwrap(), b"original a\n");
		assert_eq!(fs::read(work.join("b.md")).unwrap(), b"original b\n");
		assert_eq!(names(&work), [".git", "a.md", "b.md"]);
	}
}

#[test]
fn a_file_saved_after_verification_is_not_overwritten() {
	let (_root, work) = repository(&[("a.md", b"old a\n"), ("b.md", b"old b\n")]);
	let plan = WritePlan {
		writes: vec![
			rewrite(&work, "a.md", b"new a\n"),
			rewrite(&work, "b.md", b"new b\n"),
		],
		deletes: Vec::new(),
	};
	let edited = work.join("b.md");
	let result = apply_meanwhile(&work, &plan, move || {
		fs::write(edited, b"saved by an editor\n").unwrap();
	});

	match result {
		Err(ApplyError::Stale {
			path,
			expected,
			actual,
		}) => {
			assert_eq!(path, RepoPath::new("b.md").unwrap());
			assert_eq!(expected, plan.writes[1].precondition.expected().cloned());
			assert_eq!(actual, Some(oid(&work, "b.md")));
		}
		other => panic!("expected a stale plan, got {other:?}"),
	}
	// The rewrite already made is undone, and the saved file is kept.
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"old a\n");
	assert_eq!(
		fs::read(work.join("b.md")).unwrap(),
		b"saved by an editor\n"
	);
	assert_eq!(names(&work), [".git", "a.md", "b.md"]);
}

#[test]
fn a_new_file_saved_after_verification_is_not_overwritten() {
	let (_root, work) = repository(&[("a.md", b"a\n")]);
	let plan = WritePlan {
		writes: vec![PlannedWrite {
			path: RepoPath::new("new.md").unwrap(),
			precondition: Precondition::Absent,
			contents: b"planned\n".to_vec(),
		}],
		deletes: Vec::new(),
	};
	let created = work.join("new.md");
	let result = apply_meanwhile(&work, &plan, move || {
		fs::write(created, b"saved by an editor\n").unwrap();
	});

	assert!(
		matches!(
			&result,
			Err(ApplyError::Stale {
				expected: None,
				actual: Some(_),
				..
			})
		),
		"{result:?}"
	);
	assert_eq!(
		fs::read(work.join("new.md")).unwrap(),
		b"saved by an editor\n"
	);
	assert_eq!(names(&work), [".git", "a.md", "new.md"]);
}

#[test]
fn a_file_to_delete_saved_after_verification_is_kept() {
	let (_root, work) = repository(&[("gone.lock", b"{}\n")]);
	let plan = WritePlan {
		writes: Vec::new(),
		deletes: vec![PlannedDelete {
			path: RepoPath::new("gone.lock").unwrap(),
			expected: oid(&work, "gone.lock"),
			read_hash: read_hash(&work, "gone.lock"),
		}],
	};
	let edited = work.join("gone.lock");
	let result = apply_meanwhile(&work, &plan, move || {
		fs::write(edited, b"{\"saved\": true}\n").unwrap();
	});

	assert!(
		matches!(
			&result,
			Err(ApplyError::Stale {
				actual: Some(_),
				..
			})
		),
		"{result:?}"
	);
	assert_eq!(
		fs::read(work.join("gone.lock")).unwrap(),
		b"{\"saved\": true}\n"
	);
	assert_eq!(names(&work), [".git", "gone.lock"]);
}

/// Makes `link` a symbolic link to the directory `target`, or returns
/// `false` where this process may not create one.
#[cfg(any(unix, windows))]
fn link_directory(target: &Path, link: &Path) -> bool {
	#[cfg(unix)]
	let made = std::os::unix::fs::symlink(target, link);
	#[cfg(windows)]
	let made = std::os::windows::fs::symlink_dir(target, link);
	match made {
		Ok(()) => true,
		// ERROR_PRIVILEGE_NOT_HELD: neither administrator rights nor
		// Developer Mode.
		#[cfg(windows)]
		Err(error) if error.raw_os_error() == Some(1314) => false,
		Err(error) => panic!("cannot link {}: {error}", link.display()),
	}
}

#[cfg(any(unix, windows))]
#[test]
fn a_parent_directory_linked_after_verification_is_refused() {
	let (root, work) = repository(&[("docs/a.md", b"a\n")]);
	let probe = root.path().join("probe");
	if !link_directory(&work, &probe) {
		return;
	}
	fs::remove_dir(&probe)
		.or_else(|_| fs::remove_file(&probe))
		.unwrap();
	let plan = WritePlan {
		writes: vec![rewrite(&work, "docs/a.md", b"new a\n")],
		deletes: Vec::new(),
	};
	// The directory moves away, and a link to it takes its place, so the
	// target reached through the link holds the same bytes.
	let docs = work.join("docs");
	let moved = root.path().join("moved");
	let linked = moved.clone();
	let result = apply_meanwhile(&work, &plan, move || {
		fs::rename(&docs, &linked).unwrap();
		assert!(link_directory(&linked, &docs));
	});

	match result {
		Err(ApplyError::Unwritable { path, reason }) => {
			assert_eq!(path, RepoPath::new("docs/a.md").unwrap());
			assert_eq!(reason, Unwritable::SymbolicLink);
		}
		other => panic!("expected a refused link, got {other:?}"),
	}
	assert_eq!(fs::read(moved.join("a.md")).unwrap(), b"a\n");
	assert_eq!(names(&moved), ["a.md"]);
}

/// A missing directory that another program makes a symbolic link after
/// verification is refused while the plan stages its files, before
/// anything is written through the link.
#[cfg(any(unix, windows))]
#[test]
fn a_missing_directory_linked_after_verification_is_refused() {
	let (root, work) = repository(&[("gone.md", b"gone\n")]);
	let outside = root.path().join("outside");
	fs::create_dir(&outside).unwrap();
	let probe = root.path().join("probe");
	if !link_directory(&outside, &probe) {
		return;
	}
	fs::remove_dir(&probe)
		.or_else(|_| fs::remove_file(&probe))
		.unwrap();
	let plan = WritePlan {
		writes: vec![PlannedWrite {
			path: RepoPath::new("docs/new.md").unwrap(),
			precondition: Precondition::Absent,
			contents: b"new\n".to_vec(),
		}],
		deletes: vec![PlannedDelete {
			path: RepoPath::new("gone.md").unwrap(),
			expected: oid(&work, "gone.md"),
			read_hash: read_hash(&work, "gone.md"),
		}],
	};
	// The delete is the first step, so a hook after it would see what
	// staging left in the linked directory.
	let seen = Rc::new(RefCell::new(None));
	let record = Rc::clone(&seen);
	let watched = outside.clone();
	AFTER_FIRST_STEP.with(|slot| {
		*slot.borrow_mut() = Some(Box::new(move || {
			*record.borrow_mut() = Some(names(&watched));
		}));
	});
	let docs = work.join("docs");
	let target = outside.clone();
	let result = apply_meanwhile(&work, &plan, move || {
		assert!(link_directory(&target, &docs));
	});
	AFTER_FIRST_STEP.with(|slot| slot.borrow_mut().take());

	match result {
		Err(ApplyError::Unwritable { path, reason }) => {
			assert_eq!(path, RepoPath::new("docs/new.md").unwrap());
			assert_eq!(reason, Unwritable::SymbolicLink);
		}
		other => panic!("expected a refused link, got {other:?}"),
	}
	assert_eq!(*seen.borrow(), None, "a step was taken");
	assert_eq!(names(&outside), Vec::<String>::new());
	assert_eq!(fs::read(work.join("gone.md")).unwrap(), b"gone\n");
}

#[cfg(unix)]
#[test]
fn a_permission_change_after_staging_is_kept() {
	use std::os::unix::fs::PermissionsExt as _;

	let (_root, work) = repository(&[("a.md", b"a\n"), ("b.md", b"b\n")]);
	let plan = WritePlan {
		writes: vec![
			rewrite(&work, "b.md", b"new b\n"),
			rewrite(&work, "a.md", b"new a\n"),
		],
		deletes: Vec::new(),
	};
	let target = work.join("a.md");
	let mode =
		|path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
	let executable = mode(&target) | 0o111;
	assert_ne!(mode(&target), executable);
	// Both replacements are staged by now, `a.md`'s with the mode read
	// before the change.
	let changed = target.clone();
	apply_after_first_step(&work, &plan, move || {
		fs::set_permissions(&changed, fs::Permissions::from_mode(executable))
			.unwrap();
	})
	.unwrap();

	assert_eq!(fs::read(&target).unwrap(), b"new a\n");
	assert_eq!(mode(&target), executable);
}

/// Checks that `result` is the failure for a save whose bytes git would
/// store as `expected`, the object the plan expects for `name`.
fn assert_saved_as_same_object(
	result: &Result<(), ApplyError>,
	name: &str,
	expected: &ObjectId,
) {
	match result {
		Err(
			error @ ApplyError::Stale {
				path,
				expected: Some(planned),
				actual: Some(actual),
			},
		) => {
			assert_eq!(path, &RepoPath::new(name).unwrap());
			assert_eq!(planned, expected);
			assert_eq!(actual, expected);
			assert_eq!(
				error.to_string(),
				format!(
					"{name} changed since the plan was made: its bytes differ, \
					 although git would store them as the same object, {expected}"
				)
			);
		}
		other => panic!("expected a stale plan, got {other:?}"),
	}
}

/// A save that changes the bytes but not the canonical oid fails the
/// write, and the saved file is kept: its line endings are content
/// another program wrote.
#[test]
fn a_save_that_keeps_the_canonical_oid_fails_the_write() {
	let (_root, work) =
		repository(&[(".gitattributes", b"*.md text\n"), ("a.md", b"a\n")]);
	let plan = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"new a\n")],
		deletes: Vec::new(),
	};
	let expected = plan.writes[0].precondition.expected().cloned().unwrap();
	let edited = work.join("a.md");
	let result = apply_meanwhile(&work, &plan, move || {
		fs::write(edited, b"a\r\n").unwrap();
	});

	assert_eq!(oid(&work, "a.md"), expected);
	assert_saved_as_same_object(&result, "a.md", &expected);
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"a\r\n");
	assert_eq!(names(&work), [".git", ".gitattributes", "a.md"]);
}

/// Line endings under `text=auto`, and the text inside an `$Id$`
/// keyword under `ident`, are content another program wrote: a save that
/// changes only them fails the write, the saved file is kept, and the
/// step already taken is undone.
#[test]
fn a_save_git_stores_as_the_same_object_is_kept() {
	let cases: [(&str, &[u8], &[u8]); 2] = [
		("*.md text=auto\n", b"a\n", b"a\r\n"),
		(
			"*.md ident text=auto\n",
			b"$Id$\n",
			b"$Id: manual note from editor $\n",
		),
	];
	for (case, before, saved) in cases {
		let (_root, work) = repository(&[
			(".gitattributes", case.as_bytes()),
			("a.md", b"old a\n"),
			("b.md", before),
		]);
		let plan = WritePlan {
			writes: vec![
				rewrite(&work, "a.md", b"new a\n"),
				rewrite(&work, "b.md", b"planned replacement\n"),
			],
			deletes: Vec::new(),
		};
		let expected = plan.writes[1].precondition.expected().cloned().unwrap();
		let edited = work.join("b.md");
		let result = apply_meanwhile(&work, &plan, move || {
			fs::write(edited, saved).unwrap();
		});

		assert_eq!(oid(&work, "b.md"), expected, "{case}");
		assert_saved_as_same_object(&result, "b.md", &expected);
		assert_eq!(fs::read(work.join("a.md")).unwrap(), b"old a\n", "{case}");
		assert_eq!(fs::read(work.join("b.md")).unwrap(), saved, "{case}");
		assert_eq!(
			names(&work),
			[".git", ".gitattributes", "a.md", "b.md"],
			"{case}"
		);
	}
}

/// A file to delete that is saved with bytes git would store as the
/// same object is kept, and the delete fails.
#[test]
fn a_file_to_delete_saved_as_the_same_object_is_kept() {
	let (_root, work) = repository(&[
		(".gitattributes", b"*.lock text=auto\n"),
		("gone.lock", b"{}\n"),
	]);
	let expected = oid(&work, "gone.lock");
	let plan = WritePlan {
		writes: Vec::new(),
		deletes: vec![PlannedDelete {
			path: RepoPath::new("gone.lock").unwrap(),
			expected: expected.clone(),
			read_hash: read_hash(&work, "gone.lock"),
		}],
	};
	let edited = work.join("gone.lock");
	let result = apply_meanwhile(&work, &plan, move || {
		fs::write(edited, b"{}\r\n").unwrap();
	});

	assert_eq!(oid(&work, "gone.lock"), expected);
	assert_saved_as_same_object(&result, "gone.lock", &expected);
	assert_eq!(fs::read(work.join("gone.lock")).unwrap(), b"{}\r\n");
	assert_eq!(names(&work), [".git", ".gitattributes", "gone.lock"]);
}

/// The saves that git stores as the same object: other line endings
/// under `text=auto`, and other text inside an `$Id$` keyword under
/// `ident`, each as `(attributes, before, saved)`.
const SAME_OBJECT_SAVES: [(&str, &[u8], &[u8]); 2] = [
	("*.md text=auto\n", b"a\n", b"a\r\n"),
	(
		"*.md ident text=auto\n",
		b"$Id$\n",
		b"$Id: manual note from editor $\n",
	),
];

/// A file saved after the plan was made, while a confirmation waits for
/// instance, fails the write and is kept, even when git would store the
/// saved bytes as the object the plan expects. Nothing is written.
#[test]
fn a_save_after_the_plan_was_made_is_kept_as_the_same_object() {
	for (case, before, saved) in SAME_OBJECT_SAVES {
		let (_root, work) = repository(&[
			(".gitattributes", case.as_bytes()),
			("a.md", b"old a\n"),
			("b.md", before),
		]);
		let plan = WritePlan {
			writes: vec![
				rewrite(&work, "a.md", b"new a\n"),
				rewrite(&work, "b.md", b"planned replacement\n"),
			],
			deletes: Vec::new(),
		};
		let expected = plan.writes[1].precondition.expected().cloned().unwrap();
		fs::write(work.join("b.md"), saved).unwrap();

		let result = GitRepository::open(&work).unwrap().apply(&plan);

		assert_eq!(oid(&work, "b.md"), expected, "{case}");
		assert_saved_as_same_object(&result, "b.md", &expected);
		assert_eq!(fs::read(work.join("a.md")).unwrap(), b"old a\n", "{case}");
		assert_eq!(fs::read(work.join("b.md")).unwrap(), saved, "{case}");
		assert_eq!(
			names(&work),
			[".git", ".gitattributes", "a.md", "b.md"],
			"{case}"
		);
	}
}

/// A file to delete that is saved after the plan was made is kept, and
/// the plan fails, even when git would store the saved bytes as the same
/// object. Nothing is written.
#[test]
fn a_file_to_delete_saved_after_the_plan_was_made_is_kept() {
	for (case, before, saved) in SAME_OBJECT_SAVES {
		let (_root, work) = repository(&[
			(".gitattributes", case.as_bytes()),
			("a.md", b"old a\n"),
			("gone.md", before),
		]);
		let expected = oid(&work, "gone.md");
		let plan = WritePlan {
			writes: vec![rewrite(&work, "a.md", b"new a\n")],
			deletes: vec![PlannedDelete {
				path: RepoPath::new("gone.md").unwrap(),
				expected: expected.clone(),
				read_hash: read_hash(&work, "gone.md"),
			}],
		};
		fs::write(work.join("gone.md"), saved).unwrap();

		let result = GitRepository::open(&work).unwrap().apply(&plan);

		assert_eq!(oid(&work, "gone.md"), expected, "{case}");
		assert_saved_as_same_object(&result, "gone.md", &expected);
		assert_eq!(fs::read(work.join("a.md")).unwrap(), b"old a\n", "{case}");
		assert_eq!(fs::read(work.join("gone.md")).unwrap(), saved, "{case}");
		assert_eq!(
			names(&work),
			[".git", ".gitattributes", "a.md", "gone.md"],
			"{case}"
		);
	}
}

/// The same plans apply when nothing changed after they were made.
#[test]
fn a_plan_applies_when_its_files_are_as_it_read_them() {
	for (case, before, _) in SAME_OBJECT_SAVES {
		let (_root, work) = repository(&[
			(".gitattributes", case.as_bytes()),
			("b.md", before),
			("gone.md", before),
		]);
		let plan = WritePlan {
			writes: vec![rewrite(&work, "b.md", b"planned replacement\n")],
			deletes: vec![PlannedDelete {
				path: RepoPath::new("gone.md").unwrap(),
				expected: oid(&work, "gone.md"),
				read_hash: read_hash(&work, "gone.md"),
			}],
		};

		GitRepository::open(&work).unwrap().apply(&plan).unwrap();

		assert_eq!(
			fs::read(work.join("b.md")).unwrap(),
			b"planned replacement\n",
			"{case}"
		);
		assert_eq!(names(&work), [".git", ".gitattributes", "b.md"], "{case}");
	}
}

/// Two writes in one run, where the first leaves bytes that git stores
/// as the object the file had: the second, planned from the file as the
/// first left it, applies. A second plan made before the first was
/// applied read the bytes the first replaced, and fails.
#[test]
fn a_plan_made_after_an_earlier_write_applies() {
	let (_root, work) =
		repository(&[(".gitattributes", b"*.md text=auto\n"), ("a.md", b"a\n")]);
	fs::write(work.join("a.md"), b"a\r\n").unwrap();
	let early = rewrite(&work, "a.md", b"second\n");
	let expected = early.precondition.expected().cloned().unwrap();
	let first = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"a\n")],
		deletes: Vec::new(),
	};
	let repository = GitRepository::open(&work).unwrap();
	repository.apply(&first).unwrap();
	assert_eq!(oid(&work, "a.md"), expected);

	let stale = repository.apply(&WritePlan {
		writes: vec![early],
		deletes: Vec::new(),
	});
	assert_saved_as_same_object(&stale, "a.md", &expected);
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"a\n");

	let second = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"second\n")],
		deletes: Vec::new(),
	};
	repository.apply(&second).unwrap();
	assert_eq!(fs::read(work.join("a.md")).unwrap(), b"second\n");
}

/// A change of permissions alone after the plan was made keeps the
/// bytes the planner read, so the plan applies.
#[cfg(unix)]
#[test]
fn a_permission_change_after_the_plan_was_made_is_accepted() {
	use std::os::unix::fs::PermissionsExt as _;

	let (_root, work) = repository(&[("a.md", b"a\n")]);
	let plan = WritePlan {
		writes: vec![rewrite(&work, "a.md", b"new a\n")],
		deletes: Vec::new(),
	};
	let target = work.join("a.md");
	let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
	fs::set_permissions(&target, fs::Permissions::from_mode(mode | 0o100))
		.unwrap();

	GitRepository::open(&work).unwrap().apply(&plan).unwrap();

	assert_eq!(fs::read(&target).unwrap(), b"new a\n");
}

/// A write step over `name`, which holds `old` beforehand when given.
fn write_step(
	directory: &Path,
	name: &str,
	old: Option<&[u8]>,
	new: &[u8],
) -> Step {
	let target = directory.join(name);
	let original = old.map(|contents| {
		fs::write(&target, contents).unwrap();
		Original {
			contents: contents.to_vec(),
			permissions: fs::metadata(&target).unwrap().permissions(),
		}
	});
	Step::Write {
		path: RepoPath::new(name).unwrap(),
		staged: StagedFile::create(&target, new, None).unwrap(),
		contents: new.to_vec(),
		target,
		original,
	}
}

/// A delete step for `name`, which holds `contents`.
fn delete_step(directory: &Path, name: &str, contents: &[u8]) -> Step {
	let target = directory.join(name);
	fs::write(&target, contents).unwrap();
	Step::Delete {
		path: RepoPath::new(name).unwrap(),
		backup: Backup::reserve(&target).unwrap(),
		target,
		contents: contents.to_vec(),
	}
}

/// The names in `directory`.
fn names(directory: &Path) -> Vec<String> {
	let mut names: Vec<String> = fs::read_dir(directory)
		.unwrap()
		.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
		.collect();
	names.sort();
	names
}

/// Steps that delete `gone.lock` and `old.lock`, replace `a.md`, and
/// create `new.md`.
fn plan_steps(directory: &Path) -> Vec<Step> {
	vec![
		delete_step(directory, "gone.lock", b"gone"),
		delete_step(directory, "old.lock", b"old"),
		write_step(directory, "a.md", Some(b"old a"), b"new a"),
		write_step(directory, "new.md", None, b"new"),
	]
}

#[test]
fn a_failure_at_any_step_restores_everything() {
	for failing in 1..=4 {
		let directory = tempfile::tempdir().unwrap();
		let steps = plan_steps(directory.path());
		let mut calls = 0;
		let result = commit(steps, &mut |_| Ok(()), &mut |placement, from, to| {
			calls += 1;
			if calls == failing {
				Err(io::Error::other("injected"))
			} else {
				placement.place(from, to)
			}
		});
		let Interrupted { taken, rest, .. } = *result.unwrap_err();
		assert_eq!(taken.len(), failing - 1);
		assert_eq!(rest.len(), 5 - failing);
		assert_eq!(roll_back(taken), Left::default());
		drop(rest);

		let read = |name: &str| fs::read(directory.path().join(name)).unwrap();
		assert_eq!(read("gone.lock"), b"gone", "failing step {failing}");
		assert_eq!(read("old.lock"), b"old", "failing step {failing}");
		assert_eq!(read("a.md"), b"old a", "failing step {failing}");
		assert_eq!(
			names(directory.path()),
			["a.md", "gone.lock", "old.lock"],
			"failing step {failing}"
		);
	}
}

#[test]
fn success_removes_the_backups() {
	let directory = tempfile::tempdir().unwrap();
	let steps = plan_steps(directory.path());
	let taken = commit(steps, &mut |_| Ok(()), &mut Placement::place).unwrap();
	drop(taken);

	assert_eq!(names(directory.path()), ["a.md", "new.md"]);
	assert_eq!(fs::read(directory.path().join("a.md")).unwrap(), b"new a");
}

#[test]
fn a_link_is_rolled_back_when_removing_its_staged_name_fails() {
	let directory = tempfile::tempdir().unwrap();
	let steps = vec![write_step(directory.path(), "new.md", None, b"new")];
	let interrupted =
		commit(steps, &mut |_| Ok(()), &mut |placement, from, to| {
			placement.place(from, to)?;
			assert_eq!(fs::read(to).unwrap(), b"new");
			fs::remove_file(from).unwrap();
			fs::create_dir(from).unwrap();
			Ok(())
		})
		.unwrap_err();

	let error = abort_commit(*interrupted, &CreatedDirectories::default());
	assert!(
		matches!(error, ApplyError::WriteFailed { path, .. } if path.as_str() == "new.md")
	);
	assert!(!directory.path().join("new.md").exists());
}

#[test]
fn a_link_failure_keeps_its_cause_and_leaves_the_target_absent() {
	let directory = tempfile::tempdir().unwrap();
	let refused = |cause: &dyn Fn() -> io::Error| {
		let steps = vec![write_step(directory.path(), "new.md", None, b"new")];
		let interrupted = commit(steps, &mut |_| Ok(()), &mut |placement, _, _| {
			assert!(matches!(placement, Placement::Link));
			Err(cause())
		})
		.unwrap_err();
		let error = abort_commit(*interrupted, &CreatedDirectories::default());
		assert_eq!(names(directory.path()), Vec::<String>::new());
		let ApplyError::WriteFailed { source, .. } = error else {
			panic!("expected a write failure");
		};
		source
	};

	let source = refused(&|| {
		io::Error::new(io::ErrorKind::PermissionDenied, "permission denied")
	});
	assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
	assert_eq!(
		source.to_string(),
		"cannot create a hard link: permission denied"
	);

	let unsupported = if cfg!(target_os = "macos") {
		Some(45)
	} else if cfg!(all(
		target_os = "linux",
		any(target_arch = "aarch64", target_arch = "x86_64")
	)) {
		Some(95)
	} else if cfg!(windows) {
		Some(1)
	} else {
		None
	};
	if let Some(code) = unsupported {
		let source = refused(&|| io::Error::from_raw_os_error(code));
		assert!(
			source
				.to_string()
				.starts_with("the volume does not support hard links:")
		);
		let native = std::error::Error::source(&source)
			.unwrap()
			.downcast_ref::<io::Error>()
			.unwrap();
		assert_eq!(native.raw_os_error(), Some(code));
	}
}

#[test]
fn temporary_names_repeat_at_most_a_bounded_part_of_the_target_name() {
	assert_eq!(shortened("short.md", 64), "short.md");
	let long = "é".repeat(100);
	let cut = shortened(&long, 64);
	assert_eq!(cut, "é".repeat(32));
	assert_eq!(
		shortened(&format!("a{long}"), 64),
		format!("a{}", "é".repeat(31))
	);

	let directory = tempfile::tempdir().unwrap();
	let target = directory.path().join(format!("{}.md", "x".repeat(247)));
	let staged = StagedFile::create(&target, b"new", None).unwrap();
	let name = staged.path().file_name().unwrap().len();
	assert!(name <= 1 + STAGED_NAME_BYTES + 35, "{name}");
}

#[test]
fn steps_whose_targets_changed_since_are_left_as_they_are() {
	let directory = tempfile::tempdir().unwrap();
	let steps = plan_steps(directory.path());
	let taken = commit(steps, &mut |_| Ok(()), &mut Placement::place).unwrap();
	let write = |name: &str, contents: &[u8]| {
		fs::write(directory.path().join(name), contents).unwrap();
	};
	write("gone.lock", b"saved again");
	write("a.md", b"saved a");
	write("new.md", b"saved new");

	let left = roll_back(taken);
	assert_eq!(left.unrestored, Vec::<RepoPath>::new());
	assert_eq!(
		left.changed,
		["new.md", "a.md", "gone.lock"].map(|name| RepoPath::new(name).unwrap())
	);
	let read = |name: &str| fs::read(directory.path().join(name)).unwrap();
	assert_eq!(read("gone.lock"), b"saved again");
	assert_eq!(read("old.lock"), b"old");
	assert_eq!(read("a.md"), b"saved a");
	assert_eq!(read("new.md"), b"saved new");
	// The backup of the deleted file that was saved again is kept.
	let backups: Vec<String> = names(directory.path())
		.into_iter()
		.filter(|name| name.ends_with(".source-sentry.bak"))
		.collect();
	assert_eq!(backups.len(), 1);
	let backup = directory.path().join(&backups[0]);
	assert_eq!(
		left.backup_notes,
		[format!("backup kept at {}", backup.display())]
	);
	assert_eq!(fs::read(backup).unwrap(), b"gone");
}

#[test]
fn rollback_failures_name_both_kinds_of_path() {
	let path = |name: &str| RepoPath::new(name).unwrap();
	let message = |unrestored: &[&str], changed: &[&str]| {
		ApplyError::RollbackFailed {
			path: path("b.md"),
			source: io::Error::other("failed"),
			unrestored: unrestored.iter().map(|name| path(name)).collect(),
			changed: changed.iter().map(|name| path(name)).collect(),
		}
		.to_string()
	};
	assert_eq!(
		message(&["a.md"], &[]),
		"cannot change b.md, and cannot restore a.md"
	);
	assert_eq!(
		message(&[], &["a.md", "c.md"]),
		"cannot change b.md, and left a.md, c.md as they are, because \
		 another program changed them meanwhile"
	);
	assert_eq!(
		message(&["a.md"], &["c.md"]),
		"cannot change b.md, cannot restore a.md, and left c.md as it is, \
		 because another program changed it meanwhile"
	);
}

#[test]
fn a_restore_that_fails_is_reported() {
	let directory = tempfile::tempdir().unwrap();
	let steps = vec![delete_step(directory.path(), "gone.lock", b"gone")];
	let taken = commit(steps, &mut |_| Ok(()), &mut Placement::place).unwrap();
	// The backup disappears, so the deleted file cannot be linked back.
	let Taken::Deleted { backup, .. } = &taken[0] else {
		panic!("expected a delete step");
	};
	let backup = backup.path().to_path_buf();
	fs::remove_file(&backup).unwrap();

	let left = roll_back(taken);
	assert_eq!(left.unrestored, [RepoPath::new("gone.lock").unwrap()]);
	assert_eq!(left.changed, Vec::<RepoPath>::new());
	let [note] = left.backup_notes.as_slice() else {
		panic!("expected one backup note");
	};
	assert!(note.starts_with(&format!(
		"cannot restore from backup {}: cannot create a hard link:",
		backup.display()
	)));
}

#[test]
fn a_backup_whose_path_is_taken_meanwhile_is_kept() {
	let directory = tempfile::tempdir().unwrap();
	let steps = vec![delete_step(directory.path(), "gone.lock", b"gone")];
	let taken = commit(steps, &mut |_| Ok(()), &mut Placement::place).unwrap();
	// Something now occupies the deleted path with a directory, which is
	// left as it is.
	fs::create_dir(directory.path().join("gone.lock")).unwrap();
	fs::write(directory.path().join("gone.lock").join("inner"), b"x").unwrap();

	let left = roll_back(taken);
	assert_eq!(left.unrestored, Vec::<RepoPath>::new());
	assert_eq!(left.changed, [RepoPath::new("gone.lock").unwrap()]);
	let backups: Vec<String> = names(directory.path())
		.into_iter()
		.filter(|name| name.ends_with(".source-sentry.bak"))
		.collect();
	assert_eq!(backups.len(), 1);
	let backup = directory.path().join(&backups[0]);
	assert_eq!(
		left.backup_notes,
		[format!("backup kept at {}", backup.display())]
	);
	assert_eq!(fs::read(backup).unwrap(), b"gone");
}

/// An unverifiable target's message names the reason no oid was computed,
/// in the core's wording, with commands as they run from the root.
#[test]
fn an_unverifiable_target_explains_its_reason() {
	let reasons = [
		Refusal::UnsupportedFilter {
			filter: "lfs".to_owned(),
			attribute_origin: ".gitattributes:1".to_owned(),
		},
		Refusal::UnsupportedLfsExtension,
		Refusal::CrlfInIndex,
		Refusal::Submodule,
	];
	let messages: Vec<String> = reasons
		.into_iter()
		.map(|reason| {
			ApplyError::Unverifiable {
				path: RepoPath::new("docs/a.rs").unwrap(),
				reason,
			}
			.to_string()
		})
		.collect();
	assert_eq!(
		messages,
		[
			"cannot verify docs/a.rs: unsupported clean filter lfs \
			 (.gitattributes:1). Run `source-sentry check --rev HEAD` to evaluate \
			 committed blobs, or use a supported conversion",
			"cannot verify docs/a.rs: its Git LFS pointer uses extensions, which \
			 are not supported",
			"cannot verify docs/a.rs: the index holds it with CRLF line endings \
			 although its attributes ask git to normalize it. Run `git add \
			 --renormalize .`",
			"cannot verify docs/a.rs: it is a submodule, and submodules are not \
			 supported",
		]
	);
}

/// A read input changed during staging. The validator observes the save
/// while the original target, the index and the delete are still untouched.
#[test]
fn a_pre_commit_refusal_discards_every_staged_step() {
	let (_root, work) = repository(&[
		("input.md", b"original input\n"),
		("delete.md", b"original target\n"),
	]);
	let plan = WritePlan {
		writes: vec![PlannedWrite {
			path: RepoPath::new("new/subdir/created.md").unwrap(),
			precondition: Precondition::Absent,
			contents: b"planned output\n".to_vec(),
		}],
		deletes: vec![PlannedDelete {
			path: RepoPath::new("delete.md").unwrap(),
			expected: oid(&work, "delete.md"),
			read_hash: read_hash(&work, "delete.md"),
		}],
	};
	let input = RepoPath::new("input.md").unwrap();
	let approved = oid(&work, "input.md");
	let changed = work.join("input.md");
	BEFORE_STAGED_FILE_SYNC.with(|slot| {
		*slot.borrow_mut() = Some(Box::new(move || {
			fs::write(changed, "saved input\n").unwrap();
		}));
	});

	let repository = GitRepository::open(&work).unwrap();
	let result = repository.apply_checked(&plan, |fresh| {
		assert!(work.join("new/subdir").is_dir());
		assert_eq!(
			fs::read(work.join("delete.md")).unwrap(),
			b"original target\n"
		);
		assert!(!work.join("new/subdir/created.md").exists());
		let actual = fresh.canonical_oids(std::slice::from_ref(&input)).unwrap();
		assert_ne!(actual, [Canonical::Oid(approved)]);
		Err(input)
	});

	assert!(
		matches!(result, Err(CheckedApplyError::Check(path)) if path.as_str() == "input.md")
	);
	assert_eq!(fs::read(work.join("input.md")).unwrap(), b"saved input\n");
	assert_eq!(
		fs::read(work.join("delete.md")).unwrap(),
		b"original target\n"
	);
	assert!(!work.join("new").exists());
	assert!(
		!names(&work)
			.iter()
			.any(|name| name.contains(".source-sentry."))
	);
	assert_eq!(
		repository.working_tree_snapshot().unwrap().paths().unwrap(),
		[
			RepoPath::new("delete.md").unwrap(),
			RepoPath::new("input.md").unwrap()
		],
	);
}
