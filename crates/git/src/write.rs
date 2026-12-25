//! Applies write plans: the only code in Source Sentry that writes or deletes
//! files, or changes the index.
//!
//! A plan is applied in five phases. Nothing visible changes before the
//! third, and the third and fourth undo themselves if any of their steps
//! fails:
//!
//! 1. **Verify.** Every target must still have the canonical oid the plan
//!    expects, computed exactly as a working-tree snapshot computes it, and
//!    the bytes the planner read, which the plan carries as a hash: a file
//!    saved after the plan was made fails even when git would store it as
//!    the same object. A write whose expectation is `None` requires that no
//!    file exists; a delete requires the file. Symbolic links, paths below
//!    them, sparse-checkout paths, submodules and non-files are refused, and
//!    so is a new file that git ignores or that lies outside the
//!    sparse-checkout definition, because neither could be marked
//!    intent-to-add, and any new file while git commits with a temporary
//!    index, which would lose the mark.
//! 2. **Stage.** Each new content is written to a temporary file beside its
//!    target and flushed to disk, and missing parent directories are created.
//!    Beside each file to delete, an empty placeholder reserves a unique
//!    backup name. A caller-supplied check then validates the approved
//!    decision against a fresh working-tree snapshot before the commit.
//! 3. **Commit.** Each file to delete is renamed onto its backup name, then
//!    each staged file is placed. A rewrite uses a rename. A creation takes
//!    a hard link to the complete staged file, then removes the staged name.
//!    Just before each step, the target is checked again: unchanged bytes,
//!    or a still-free path for a new file, pass. Other targets are verified
//!    again as in phase 1. A change to the bytes fails even when git would
//!    store them as the same object. On failure, steps
//!    already taken are undone in reverse: deletions are restored by linking
//!    their backups and removing the backup names, rewrites are restored
//!    from the original contents, and new files are removed. A path that
//!    another program changed is left as it is. A path that becomes occupied
//!    just before hard linking also stays as it is. If this blocks a restore,
//!    the error chain names the retained backup. Creation and restoration
//!    after a deletion require filesystem support for hard links.
//! 4. **Mark.** The files the plan creates, those the index did not hold
//!    before, are marked intent-to-add in one `git add --intent-to-add`, so
//!    the next snapshot sees them. If that fails, any path it
//!    recorded is removed from the index again and every step of the commit
//!    is undone, so the plan stays all or nothing. Rewritten and
//!    deleted files leave the index alone.
//! 5. **Clean up.** The backups of deleted files are removed. Directories
//!    that a delete leaves empty stay, because git does not track directories
//!    and one may hold meaning for the user.

mod commit;
mod inspect;
mod stage;
mod verify;

use std::{
	collections::{BTreeMap, HashSet},
	convert::Infallible,
	io,
};

use source_sentry_core::model::{PathDisplay, RecordedPaths};
use source_sentry_core::mutate::{RenderContext, canonical_problem};
use source_sentry_core::ports::{
	BackendError, Canonical, ObjectId, PlannedWrite, Precondition, Refusal,
	RepoPath, WritePlan,
};

use self::{
	commit::{Interrupted, Placement, Taken, commit, roll_back},
	inspect::{WriteTarget, inspect, inspect_delete},
	stage::{CreatedDirectories, Staging, stage},
};
use crate::{
	index::{IndexRecord, read_index},
	intent,
	repository::GitRepository,
	snapshot::WorkingTreeSnapshot,
};

/// Why a write plan was not applied, or not applied cleanly.
///
/// Every variant except [`ApplyError::RollbackFailed`] guarantees that no file
/// was changed.
///
/// Its `Display` names files by their repository paths;
/// [`ApplyError::message`] names them as a given reader sees them.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.message(&RecordedPaths))]
pub enum ApplyError {
	/// The plan names the same path more than once: twice among its writes,
	/// twice among its deletes, or once in each.
	DuplicatePath(RepoPath),
	/// A target cannot be written or deleted safely.
	Unwritable {
		/// The target.
		path: RepoPath,
		/// Why it cannot be changed.
		reason: Unwritable,
	},
	/// A target's canonical oid is not the one the plan expects, so the file
	/// changed after the plan was made. For a delete, `expected` is always
	/// `Some`, and `actual` is `None` when the file is missing.
	///
	/// When `expected` and `actual` are equal, the file's bytes changed after
	/// they were read for the plan, although git would store them as the
	/// same object: line endings, or the text inside an `$Id$` keyword, are
	/// content another program wrote, so the file is kept.
	Stale {
		/// The target.
		path: RepoPath,
		/// The oid the plan expects, or `None` for a file that must not
		/// exist.
		expected: Option<ObjectId>,
		/// The file's canonical oid, or `None` when it does not exist.
		actual: Option<ObjectId>,
	},
	/// A target's current content cannot be canonicalized, so the plan's
	/// expectation cannot be checked.
	Unverifiable {
		/// The target.
		path: RepoPath,
		/// Why no canonical oid could be computed.
		reason: Refusal,
	},
	/// A target changed during verification or appeared at placement time.
	ChangedDuringVerification(RepoPath),
	/// The backend failed before anything was changed.
	#[error(transparent)]
	Backend(#[from] BackendError),
	/// Writing a file failed. Every change already made was undone, so
	/// nothing changed.
	WriteFailed {
		/// The target that could not be written.
		path: RepoPath,
		/// The underlying failure.
		#[source]
		source: io::Error,
	},
	/// Marking the created files intent-to-add failed. Every
	/// change already made was undone, the index included, so nothing
	/// changed; the plan can be applied again once the cause, such as another
	/// git process holding `index.lock`, is gone.
	IntentToAddFailed {
		/// The files the plan would have created.
		paths: Vec<RepoPath>,
		/// Why `git add --intent-to-add` failed.
		#[source]
		source: BackendError,
	},
	/// Deleting a file failed. Every change already made was undone, so
	/// nothing changed.
	DeleteFailed {
		/// The file that could not be deleted.
		path: RepoPath,
		/// The underlying failure.
		#[source]
		source: io::Error,
	},
	/// Applying the plan failed, and some of the changes already made were
	/// not undone cleanly: undoing them or removing a backup failed, or
	/// another program changed the file after the plan did, and it was left
	/// as it is.
	///
	/// A written file in `unrestored` may hold its new contents, or be
	/// missing, and a created one may remain marked intent-to-add. A deleted
	/// file in `unrestored` is missing. A path in `changed` holds what another
	/// program saved there after the plan changed it. Retained backups are
	/// hidden files beside their targets named
	/// `.<name>.<process>.<n>.source-sentry.bak`, where a long `<name>` is cut
	/// to its first 64 bytes. Backup recovery details appear in the error
	/// chain. When marking failed, `path` is the first created file and the
	/// error chain includes the [`BackendError`].
	RollbackFailed {
		/// The target whose change failed.
		path: RepoPath,
		/// The underlying failure.
		#[source]
		source: io::Error,
		/// The files that could not be restored.
		unrestored: Vec<RepoPath>,
		/// The files that another program changed after the plan had written
		/// or deleted them, which were left as they are rather than restored.
		changed: Vec<RepoPath>,
	},
}

impl ApplyError {
	/// The message, with its files and any command it advises written by
	/// `context`.
	pub fn message<C: RenderContext + ?Sized>(&self, context: &C) -> String {
		match self {
			Self::DuplicatePath(path) => {
				format!("the write plan names {} more than once", context.path(path))
			}
			Self::Unwritable { path, reason } => {
				format!("cannot change {}: {reason}", context.path(path))
			}
			Self::Stale {
				path,
				expected,
				actual,
			} => stale(&context.path(path), expected.as_ref(), actual.as_ref()),
			Self::Unverifiable { path, reason } => format!(
				"cannot verify {}: {}",
				context.path(path),
				canonical_problem(context, path, reason)
			),
			Self::ChangedDuringVerification(path) => format!(
				"{} changed while the write plan was being verified",
				context.path(path)
			),
			Self::Backend(error) => error.to_string(),
			Self::WriteFailed { path, .. } => {
				format!("cannot write {}; nothing was changed", context.path(path))
			}
			Self::IntentToAddFailed { paths, .. } => format!(
				"cannot mark {} intent-to-add; nothing was changed",
				list(context, paths)
			),
			Self::DeleteFailed { path, .. } => {
				format!("cannot delete {}; nothing was changed", context.path(path))
			}
			Self::RollbackFailed {
				path,
				unrestored,
				changed,
				..
			} => rollback_failure(context, path, unrestored, changed),
		}
	}
}

/// A checked application failed in the backend or in the caller's validator.
#[derive(Debug, thiserror::Error)]
pub enum CheckedApplyError<E> {
	/// A Git or filesystem error while applying the plan.
	#[error(transparent)]
	Apply(#[from] ApplyError),
	/// The caller refused to commit after checking a fresh snapshot.
	#[error("{0}")]
	Check(E),
}

/// Why a target cannot be written or deleted safely.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unwritable {
	/// The target, or a directory above it, is a symbolic link, which Source
	/// Sentry never follows.
	#[error("it is or lies below a symbolic link")]
	SymbolicLink,
	/// The target is a directory or another non-file, or a component above it
	/// is a file.
	#[error("it is not a regular file")]
	NotAFile,
	/// Sparse checkout excludes the path: it is marked skip-worktree, so git
	/// would ignore a change there, or it is a new file outside the
	/// sparse-checkout definition, which git refuses to mark intent-to-add.
	#[error("sparse checkout excludes it from the working tree")]
	SparseCheckout,
	/// The path is a new file that git ignores, through `.gitignore`,
	/// `info/exclude` or `core.excludesFile`. It could not be marked
	/// intent-to-add without overriding that rule, and a file git never
	/// commits would leave CI's evaluation different from the local one.
	#[error("git ignores it, so it could not be marked intent-to-add")]
	Ignored,
	/// The path is a submodule or lies inside one. Submodules are
	/// unsupported, and the superproject does not track their
	/// files.
	#[error("it is or lies inside a submodule")]
	Submodule,
	/// The path is the repository root.
	#[error("it is the repository root")]
	Root,
	/// The path is a new file, and git is committing with a temporary index,
	/// as it does for a `pre-commit` hook of `git commit -a` or
	/// `git commit <paths>`. Git discards that index when the commit ends,
	/// and the file's intent-to-add mark with it.
	#[error(
		"it is a new file, and git is committing with a temporary index, \
		 which would lose its intent-to-add mark; create it before or after \
		 the commit"
	)]
	TemporaryIndex,
}

/// Writes `ObjectId`s and absence for messages.
fn describe(id: Option<&ObjectId>) -> String {
	id.map_or_else(|| "no file".to_owned(), ToString::to_string)
}

/// The message of an [`ApplyError::Stale`] for the file shown as `path`.
fn stale(
	path: &str,
	expected: Option<&ObjectId>,
	actual: Option<&ObjectId>,
) -> String {
	match (expected, actual) {
		(Some(expected), Some(actual)) if expected == actual => format!(
			"{path} changed since the plan was made: its bytes differ, although \
			 git would store them as the same object, {expected}"
		),
		_ => format!(
			"{path} changed since the plan was made: expected {}, found {}",
			describe(expected),
			describe(actual)
		),
	}
}

/// Undoes the steps taken on failure and drops the staged steps left over.
fn abort_commit(
	interrupted: Interrupted,
	directories: &CreatedDirectories,
) -> ApplyError {
	let Interrupted {
		taken,
		rest,
		path,
		error,
	} = interrupted;
	let left = roll_back(taken);
	// Drop staged files and backups before removing their parent directories.
	drop(rest);
	directories.remove();

	if left.is_empty() {
		return error;
	}
	let source = match error {
		ApplyError::WriteFailed { source, .. }
		| ApplyError::DeleteFailed { source, .. } => source,
		error => io::Error::other(error),
	};
	ApplyError::RollbackFailed {
		path,
		source: rollback_source(source, left.backup_notes),
		unrestored: left.unrestored,
		changed: left.changed,
	}
}

/// Backup recovery details carried in the error chain with the original
/// reason the plan failed.
#[derive(Debug, thiserror::Error)]
#[error("{}", notes.join("; "))]
struct BackupNotes {
	notes: Vec<String>,
	#[source]
	cause: io::Error,
}

/// Adds backup recovery details while preserving the original error chain.
fn rollback_source(source: io::Error, notes: Vec<String>) -> io::Error {
	if notes.is_empty() {
		source
	} else {
		io::Error::other(BackupNotes {
			notes,
			cause: source,
		})
	}
}

/// The failure for a target whose bytes changed after they were read for
/// the plan, although git would store them as the object it expects.
fn saved_as_same_object(path: &RepoPath, expected: &ObjectId) -> ApplyError {
	ApplyError::Stale {
		path: path.clone(),
		expected: Some(expected.clone()),
		actual: Some(expected.clone()),
	}
}

/// Joins paths, as `context` shows them, for a message.
fn list<C: PathDisplay + ?Sized>(context: &C, paths: &[RepoPath]) -> String {
	paths
		.iter()
		.map(|path| context.path(path))
		.collect::<Vec<_>>()
		.join(", ")
}

/// The message of an [`ApplyError::RollbackFailed`]: the change that failed,
/// the paths that could not be restored, and those left as another program
/// changed them.
fn rollback_failure<C: PathDisplay + ?Sized>(
	context: &C,
	path: &RepoPath,
	unrestored: &[RepoPath],
	changed: &[RepoPath],
) -> String {
	let mut parts = vec![format!("cannot change {}", context.path(path))];
	if !unrestored.is_empty() {
		parts.push(format!("cannot restore {}", list(context, unrestored)));
	}
	if !changed.is_empty() {
		let (state, pronoun) = if changed.len() == 1 {
			("it is", "it")
		} else {
			("they are", "them")
		};
		parts.push(format!(
			"left {} as {state}, because another program changed {pronoun} \
			 meanwhile",
			list(context, changed)
		));
	}
	match parts.split_last() {
		Some((last, rest)) if !rest.is_empty() => {
			format!("{}, and {last}", rest.join(", "))
		}
		_ => parts.concat(),
	}
}

impl GitRepository {
	/// The files that applying `plan` marks intent-to-add: those it creates
	/// and the index does not hold. A tracked file deleted from the working
	/// tree keeps its index entry when the plan recreates it, so it is not
	/// among them.
	///
	/// # Errors
	///
	/// Fails when the index cannot be read.
	pub fn files_to_mark(
		&self,
		plan: &WritePlan,
	) -> Result<Vec<RepoPath>, BackendError> {
		let index = read_index(self.git(), self.algorithm())?;
		Ok(new_files(&index, plan))
	}

	/// Checks the plan for sparse exclusions and for new files that the
	/// active index or ignore rules would prevent marking intent-to-add.
	/// The findings describe the current state. No files or index entries
	/// are changed, and other write preconditions are checked only on apply.
	///
	/// # Errors
	///
	/// Fails when the working tree or index cannot be opened. A failure to
	/// finish a check is returned alongside any findings already known.
	pub fn preview_blockers(
		&self,
		plan: &WritePlan,
	) -> Result<Vec<ApplyError>, ApplyError> {
		let work_dir = self.require_work_dir()?;
		let index = read_index(self.git(), self.algorithm())?;
		let mut blockers = Vec::new();
		let mut created = Vec::new();

		for write in &plan.writes {
			if let Err(error) = check_sparse_path(&index, &write.path) {
				blockers.push(error);
			} else if is_new(&index, write) {
				match inspect(work_dir, &write.path) {
					Ok(_) => created.push(write.path.clone()),
					Err(error) => blockers.push(error),
				}
			}
		}
		for delete in &plan.deletes {
			if let Err(error) = check_sparse_path(&index, &delete.path) {
				blockers.push(error);
			}
		}

		let checked = self.check_markable(&created, |error| {
			blockers.push(error);
			Ok(())
		});
		if let Err(error) = checked {
			blockers.push(error);
		}
		Ok(blockers)
	}

	/// Applies `plan` to the working tree, all or nothing.
	///
	/// Each target must still have its expected canonical oid, computed as a
	/// working-tree snapshot computes it, and the bytes the planner read: a
	/// file saved after the plan was made, while a confirmation waited for
	/// instance, fails the plan even when git would store the saved bytes as
	/// the same object. A write whose expectation is `None` requires that no
	/// file exists, and a delete requires the file. Only then is anything
	/// changed: each new content goes to a temporary file beside its target.
	/// Rewrites rename that file over the existing target. Creations hard link
	/// it into place and remove the temporary name. Each deleted file is first
	/// renamed to a backup beside it. A rollback restores it by hard linking
	/// the backup and removing the backup name. Directories that a delete
	/// leaves empty stay.
	///
	/// Immediately before each step, the target is checked again against
	/// what verification found, so that a file another program saves while
	/// the plan is being applied fails the plan, which is then undone, rather
	/// than being overwritten, even when git would store the saved bytes as
	/// the same object. No file is locked, so a short window remains:
	/// a change made between that last check and a replacing rename can still
	/// be replaced. A hard link refuses an occupied target even if it appeared
	/// after the last check. These placements require hard-link support on
	/// the target volume.
	///
	/// Files the plan creates, those the index did not hold before, are then
	/// marked intent-to-add, so the next snapshot sees them; this is the only
	/// change Source Sentry makes to the index. Files the plan
	/// rewrites or deletes leave the index alone.
	///
	/// # Errors
	///
	/// Fails without changing anything when the plan is inconsistent, a
	/// target is unsafe to change, an expectation does not hold, or a change
	/// or the marking fails and every change already made is undone. Fails
	/// with [`ApplyError::RollbackFailed`] if undoing an earlier step or
	/// removing its backup fails, or if another program changes a target
	/// after the plan did. Rollback leaves such a target as it found it.
	pub fn apply(&self, plan: &WritePlan) -> Result<(), ApplyError> {
		self
			.apply_with(plan, || Ok::<_, CheckedApplyError<Infallible>>(()))
			.map_err(|error| match error {
				CheckedApplyError::Apply(error) => error,
				CheckedApplyError::Check(never) => match never {},
			})
	}

	/// Applies a nonempty plan after staging and validating the approved
	/// decision against a fresh working-tree snapshot. The validator runs
	/// once, immediately before the commit phase, and only if staging
	/// succeeds. An empty plan skips validation.
	///
	/// # Errors
	///
	/// Returns backend failures as in [`Self::apply`], including failure
	/// to obtain the snapshot. A validator refusal drops all staged files
	/// and removes the directories created for them before returning.
	pub fn apply_checked<E>(
		&self,
		plan: &WritePlan,
		check: impl FnOnce(&WorkingTreeSnapshot<'_>) -> Result<(), E>,
	) -> Result<(), CheckedApplyError<E>> {
		self.apply_with(plan, || {
			let snapshot = self.working_tree_snapshot().map_err(ApplyError::from)?;
			check(&snapshot).map_err(CheckedApplyError::Check)
		})
	}

	/// Applies a plan that also depends on a file's canonical content, such
	/// as the document that a lockfile write seals.
	///
	/// The file at `path` must still have the `expected` oid in a fresh
	/// working-tree snapshot after staging, before the commit phase. Like
	/// written files, this file is not locked against another program.
	///
	/// # Errors
	///
	/// Fails as [`Self::apply`] does. Also fails before changing anything
	/// when the oid differs or cannot be verified.
	pub fn apply_requiring_oid(
		&self,
		plan: &WritePlan,
		path: &RepoPath,
		expected: &ObjectId,
	) -> Result<(), ApplyError> {
		use source_sentry_core::ports::Snapshot as _;

		self
			.apply_checked(plan, |snapshot| {
				let current = snapshot.canonical_oids(std::slice::from_ref(path))?;
				match current.into_iter().next() {
					Some(Canonical::Oid(actual)) if &actual == expected => Ok(()),
					Some(Canonical::Oid(actual)) => Err(ApplyError::Stale {
						path: path.clone(),
						expected: Some(expected.clone()),
						actual: Some(actual),
					}),
					Some(Canonical::Refused(reason)) => Err(ApplyError::Unverifiable {
						path: path.clone(),
						reason,
					}),
					None => Err(ApplyError::ChangedDuringVerification(path.clone())),
				}
			})
			.map_err(|error| match error {
				CheckedApplyError::Apply(error) | CheckedApplyError::Check(error) => {
					error
				}
			})
	}

	/// Stages a verified plan, then runs `check` before committing it.
	fn apply_with<E>(
		&self,
		plan: &WritePlan,
		check: impl FnOnce() -> Result<(), CheckedApplyError<E>>,
	) -> Result<(), CheckedApplyError<E>> {
		if plan.writes.is_empty() && plan.deletes.is_empty() {
			return Ok(());
		}
		let work_dir = self.require_work_dir().map_err(ApplyError::from)?;
		check_paths(plan)?;

		let index =
			read_index(self.git(), self.algorithm()).map_err(ApplyError::from)?;
		let changed = plan
			.writes
			.iter()
			.map(|write| &write.path)
			.chain(plan.deletes.iter().map(|delete| &delete.path));
		for path in changed {
			check_sparse_path(&index, path)?;
			if inside_submodule(&index, path) {
				return Err(unwritable(path, Unwritable::Submodule).into());
			}
			// Under `core.symlinks=false` a link is a plain-file placeholder,
			// which the filesystem checks below cannot recognize.
			if index.get(path).is_some_and(IndexRecord::is_symlink) {
				return Err(unwritable(path, Unwritable::SymbolicLink).into());
			}
		}
		let writes = plan
			.writes
			.iter()
			.map(|write| {
				inspect(work_dir, &write.path)
					.map(|inspected| WriteTarget { write, inspected })
			})
			.collect::<Result<Vec<_>, _>>()?;
		let deletes = plan
			.deletes
			.iter()
			.map(|delete| inspect_delete(work_dir, delete))
			.collect::<Result<Vec<_>, _>>()?;

		// An untracked file may already exist at a new path. Verification
		// refuses it, but a path that git could not record is reported first:
		// adding or moving that file would not let the plan apply.
		let created = new_files(&index, plan);
		self.check_markable(&created, Err)?;
		self.verify(&index, &writes, &deletes)?;
		#[cfg(test)]
		tests::after_verification();

		let Staging { steps, directories } = stage(writes, deletes)?;
		if let Err(error) = check() {
			drop(steps);
			directories.remove();
			return Err(error);
		}

		let result = commit(
			steps,
			&mut |step| self.recheck(work_dir, &index, plan, step),
			&mut Placement::place,
		);
		match result {
			// Dropping the steps taken removes the backups of deleted files.
			Ok(_) if created.is_empty() => Ok(()),
			Ok(taken) => self
				.mark_created(&created, taken, &directories)
				.map_err(Into::into),
			Err(interrupted) => Err(abort_commit(*interrupted, &directories).into()),
		}
	}

	/// Reports new files that `git add --intent-to-add` would not record:
	/// ignored paths, and paths outside the sparse-checkout definition. Git
	/// records the other paths and still fails for those, so they must be
	/// found before anything is written. Every new file is refused while
	/// git commits with a temporary index, which keeps no mark. The caller
	/// can stop at the first blocker or collect the findings.
	fn check_markable(
		&self,
		created: &[RepoPath],
		mut report: impl FnMut(ApplyError) -> Result<(), ApplyError>,
	) -> Result<(), ApplyError> {
		let Some(first) = created.first() else {
			return Ok(());
		};
		if self.temporary_index().is_some() {
			report(unwritable(first, Unwritable::TemporaryIndex))?;
		}
		let excluded = self.config_bool("core.sparseCheckout").and_then(|sparse| {
			if sparse {
				intent::outside_sparse_checkout(self.git(), created)
			} else {
				Ok(Vec::new())
			}
		});
		match excluded {
			Ok(paths) => {
				for path in paths {
					report(unwritable(&path, Unwritable::SparseCheckout))?;
				}
			}
			Err(error) => report(error.into())?,
		}
		match intent::ignored(self.git(), created) {
			Ok(paths) => {
				for path in paths {
					report(unwritable(&path, Unwritable::Ignored))?;
				}
			}
			Err(error) => report(error.into())?,
		}
		Ok(())
	}

	/// Marks the created files intent-to-add once every step has been taken.
	/// If that fails, removes from the index any path it recorded, and undoes
	/// every step.
	fn mark_created(
		&self,
		created: &[RepoPath],
		taken: Vec<Taken>,
		directories: &CreatedDirectories,
	) -> Result<(), ApplyError> {
		let Err(error) = intent::mark(self.git(), created) else {
			// Dropping the steps taken removes the backups of deleted files.
			return Ok(());
		};
		// A failed `git add` normally records nothing, but whatever it did
		// record must go before the files do.
		let recorded: Vec<RepoPath> = match read_index(self.git(), self.algorithm())
		{
			Ok(index) => created
				.iter()
				.filter(|path| index.contains_key(*path))
				.cloned()
				.collect(),
			Err(_) => created.to_vec(),
		};
		let mut unrestored = Vec::new();
		if !recorded.is_empty() && intent::unmark(self.git(), &recorded).is_err() {
			unrestored.extend(recorded);
		}
		let left = roll_back(taken);
		for path in left.unrestored {
			if !unrestored.contains(&path) {
				unrestored.push(path);
			}
		}
		directories.remove();
		if unrestored.is_empty()
			&& left.changed.is_empty()
			&& left.backup_notes.is_empty()
		{
			return Err(ApplyError::IntentToAddFailed {
				paths: created.to_vec(),
				source: error,
			});
		}
		Err(ApplyError::RollbackFailed {
			path: created.first().cloned().unwrap_or_default(),
			source: rollback_source(io::Error::other(error), left.backup_notes),
			unrestored,
			changed: left.changed,
		})
	}
}

/// Whether the plan creates a file that the index does not hold, which is
/// then marked intent-to-add. A tracked file deleted from the working tree
/// is recreated instead: the index already records its path.
fn is_new(
	index: &BTreeMap<RepoPath, IndexRecord>,
	write: &PlannedWrite,
) -> bool {
	write.precondition == Precondition::Absent && !index.contains_key(&write.path)
}

/// The files the plan creates that the index does not hold.
fn new_files(
	index: &BTreeMap<RepoPath, IndexRecord>,
	plan: &WritePlan,
) -> Vec<RepoPath> {
	plan
		.writes
		.iter()
		.filter(|write| is_new(index, write))
		.map(|write| write.path.clone())
		.collect()
}

/// Refuses an indexed path whose skip-worktree mark excludes it.
fn check_sparse_path(
	index: &BTreeMap<RepoPath, IndexRecord>,
	path: &RepoPath,
) -> Result<(), ApplyError> {
	if index.get(path).is_some_and(|record| record.skip_worktree) {
		return Err(unwritable(path, Unwritable::SparseCheckout));
	}
	Ok(())
}

/// Refuses the root, and any path the plan names more than once.
fn check_paths(plan: &WritePlan) -> Result<(), ApplyError> {
	let mut seen = HashSet::new();
	let paths = plan
		.writes
		.iter()
		.map(|write| &write.path)
		.chain(plan.deletes.iter().map(|delete| &delete.path));
	for path in paths {
		if path.is_root() {
			return Err(unwritable(path, Unwritable::Root));
		}
		if !seen.insert(path) {
			return Err(ApplyError::DuplicatePath(path.clone()));
		}
	}
	Ok(())
}

/// Whether `path` or a directory above it is a submodule (gitlink) in the
/// index.
fn inside_submodule(
	index: &BTreeMap<RepoPath, IndexRecord>,
	path: &RepoPath,
) -> bool {
	let mut current = Some(path.clone());
	while let Some(candidate) = current {
		if index.get(&candidate).is_some_and(IndexRecord::is_gitlink) {
			return true;
		}
		current = candidate.parent();
	}
	false
}

/// An [`ApplyError::Unwritable`] for `path`.
fn unwritable(path: &RepoPath, reason: Unwritable) -> ApplyError {
	ApplyError::Unwritable {
		path: path.clone(),
		reason,
	}
}

#[cfg(test)]
mod tests;
