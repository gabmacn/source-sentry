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
//!    backup name.
//! 3. **Commit.** Each file to delete is renamed onto its backup name, then
//!    each staged file is renamed over its target. Just before each rename,
//!    the target is checked again: unchanged bytes, or a still-free path for
//!    a new file, pass; anything else is verified again as in phase 1, and
//!    a file whose bytes differ from those read during verification fails
//!    even when git would store them as the same object. If a
//!    check or a rename fails, the steps already taken are undone in
//!    reverse: backups are renamed back, replaced files are restored from
//!    the contents read during verification, and new files are removed. A
//!    target that no longer holds what its step left there was changed by
//!    another program meanwhile, and is left as it is.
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
	fs, io,
};

use source_sentry_core::ports::{
	BackendError, Canonical, ObjectId, RepoPath, WritePlan,
};

use self::{
	commit::{Interrupted, Interruption, Taken, commit, roll_back},
	inspect::{WriteTarget, inspect, inspect_delete},
	stage::{CreatedDirectories, Failure, Staging, Step, stage},
};
use crate::{
	index::{IndexRecord, read_index},
	intent,
	repository::GitRepository,
};

/// Why a write plan was not applied, or not applied cleanly.
///
/// Every variant except [`ApplyError::RollbackFailed`] guarantees that no file
/// was changed.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
	/// The plan names the same path more than once: twice among its writes,
	/// twice among its deletes, or once in each.
	#[error("the write plan names {0} more than once")]
	DuplicatePath(RepoPath),
	/// A target cannot be written or deleted safely.
	#[error("cannot change {path}: {reason}")]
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
	#[error("{}", stale(path, expected.as_ref(), actual.as_ref()))]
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
	#[error("cannot verify {path}: {}", describe_reason(reason))]
	Unverifiable {
		/// The target.
		path: RepoPath,
		/// Why no canonical oid could be computed.
		reason: Canonical,
	},
	/// A target changed while the plan was being verified.
	#[error("{0} changed while the write plan was being verified")]
	ChangedDuringVerification(RepoPath),
	/// The backend failed before anything was changed.
	#[error(transparent)]
	Backend(#[from] BackendError),
	/// Writing a file failed. Every change already made was undone, so
	/// nothing changed.
	#[error("cannot write {path}; nothing was changed")]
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
	#[error("cannot mark {} intent-to-add; nothing was changed", list(paths))]
	IntentToAddFailed {
		/// The files the plan would have created.
		paths: Vec<RepoPath>,
		/// Why `git add --intent-to-add` failed.
		#[source]
		source: BackendError,
	},
	/// Deleting a file failed. Every change already made was undone, so
	/// nothing changed.
	#[error("cannot delete {path}; nothing was changed")]
	DeleteFailed {
		/// The file that could not be deleted.
		path: RepoPath,
		/// The underlying failure.
		#[source]
		source: io::Error,
	},
	/// Applying the plan failed, and some of the changes already made were
	/// not undone: undoing them failed, or another program changed the file
	/// after the plan did, and it was left as it is.
	///
	/// A written file in `unrestored` may hold its new contents, or be
	/// missing, and a created one may remain marked intent-to-add. A deleted
	/// file in `unrestored` is missing. A path in `changed` holds what another
	/// program saved there after the plan changed it. The contents of a
	/// deleted file in either list remain beside it in a hidden file named
	/// `.<name>.<process>.<n>.source-sentry.bak`, where a long `<name>` is cut
	/// to its first 64 bytes. When marking failed, `path`
	/// is the first created file, and `source` wraps the [`BackendError`].
	#[error("{}", rollback_failure(path, unrestored, changed))]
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

/// The message of an [`ApplyError::Stale`].
fn stale(
	path: &RepoPath,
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

/// The failure for a target whose bytes changed after they were read for
/// the plan, although git would store them as the object it expects.
fn saved_as_same_object(path: &RepoPath, expected: &ObjectId) -> ApplyError {
	ApplyError::Stale {
		path: path.clone(),
		expected: Some(expected.clone()),
		actual: Some(expected.clone()),
	}
}

/// Explains a [`Canonical`] that is not an oid.
fn describe_reason(reason: &Canonical) -> String {
	match reason {
		Canonical::Oid(id) => id.to_string(),
		Canonical::UnsupportedFilter {
			filter,
			attribute_origin,
		} => format!("unsupported clean filter {filter} ({attribute_origin})"),
		Canonical::UnsupportedLfsExtension => {
			"a Git LFS pointer uses extensions".to_owned()
		}
		Canonical::CrlfInIndex => "the index holds it with CRLF line endings \
		                           although its attributes ask git to \
		                           normalize it; run `git add --renormalize .`"
			.to_owned(),
		Canonical::Submodule => "it is a submodule".to_owned(),
	}
}

/// Joins paths for a message.
fn list(paths: &[RepoPath]) -> String {
	paths
		.iter()
		.map(ToString::to_string)
		.collect::<Vec<_>>()
		.join(", ")
}

/// The message of an [`ApplyError::RollbackFailed`]: the change that failed,
/// the paths that could not be restored, and those left as another program
/// changed them.
fn rollback_failure(
	path: &RepoPath,
	unrestored: &[RepoPath],
	changed: &[RepoPath],
) -> String {
	let mut parts = vec![format!("cannot change {path}")];
	if !unrestored.is_empty() {
		parts.push(format!("cannot restore {}", list(unrestored)));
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
			list(changed)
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
	/// Applies `plan` to the working tree, all or nothing.
	///
	/// Each target must still have its expected canonical oid, computed as a
	/// working-tree snapshot computes it, and the bytes the planner read: a
	/// file saved after the plan was made, while a confirmation waited for
	/// instance, fails the plan even when git would store the saved bytes as
	/// the same object. A write whose expectation is `None` requires that no
	/// file exists, and a delete requires the file. Only then is anything
	/// changed: each new content goes to a temporary file beside
	/// its target and is renamed into place, and each deleted file is first
	/// renamed to a backup beside it, which is removed once every change has
	/// succeeded. Directories that a delete leaves empty stay.
	///
	/// Immediately before each rename, the target is checked again against
	/// what verification found, so that a file another program saves while
	/// the plan is being applied fails the plan, which is then undone, rather
	/// than being overwritten, even when git would store the saved bytes as
	/// the same object. No file is locked, so a short window remains:
	/// a change made between that last check and the rename itself is still
	/// replaced.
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
	/// with
	/// [`ApplyError::RollbackFailed`] in the one case where files may be left
	/// changed: a change failed, and an earlier one was not undone, because
	/// undoing it failed or because another program changed that file after
	/// the plan did. Such a file is left as that program saved it.
	pub fn apply(&self, plan: &WritePlan) -> Result<(), ApplyError> {
		if plan.writes.is_empty() && plan.deletes.is_empty() {
			return Ok(());
		}
		let work_dir = self.require_work_dir()?;
		check_paths(plan)?;

		let index = read_index(self.git(), self.algorithm())?;
		let changed = plan
			.writes
			.iter()
			.map(|write| &write.path)
			.chain(plan.deletes.iter().map(|delete| &delete.path));
		for path in changed {
			if index.get(path).is_some_and(|record| record.skip_worktree) {
				return Err(unwritable(path, Unwritable::SparseCheckout));
			}
			if inside_submodule(&index, path) {
				return Err(unwritable(path, Unwritable::Submodule));
			}
			// Under `core.symlinks=false` a link is a plain-file placeholder,
			// which the filesystem checks below cannot recognize.
			if index.get(path).is_some_and(IndexRecord::is_symlink) {
				return Err(unwritable(path, Unwritable::SymbolicLink));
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
		let created: Vec<RepoPath> = writes
			.iter()
			.filter(|target| {
				target.inspected.original.is_none()
					&& !index.contains_key(&target.write.path)
			})
			.map(|target| target.write.path.clone())
			.collect();
		self.check_markable(&created)?;
		self.verify(&index, &writes, &deletes)?;
		#[cfg(test)]
		tests::after_verification();

		let Staging { steps, directories } = stage(writes, deletes)?;
		let result = commit(
			steps,
			&mut |step| self.recheck(work_dir, &index, plan, step),
			&mut |from, to| fs::rename(from, to),
		);
		let interrupted = match result {
			// Dropping the steps taken removes the backups of deleted files.
			Ok(_) if created.is_empty() => return Ok(()),
			Ok(taken) => return self.mark_created(&created, taken, &directories),
			Err(interrupted) => *interrupted,
		};

		let Interrupted {
			taken,
			failed,
			rest,
			interruption,
		} = interrupted;
		let path = failed.path().clone();
		let deleting = matches!(failed, Step::Delete { .. });
		let left = roll_back(taken);
		// The steps not taken remove their staged files and reserved backups,
		// so that the directories created for them are empty again.
		drop((failed, rest));
		directories.remove();
		if !left.is_empty() {
			let source = match interruption {
				Interruption::Failed(source) => source,
				Interruption::Changed(error) => io::Error::other(error),
			};
			return Err(ApplyError::RollbackFailed {
				path,
				source,
				unrestored: left.unrestored,
				changed: left.changed,
			});
		}
		Err(match interruption {
			Interruption::Failed(source) => Failure {
				path,
				deleting,
				source,
			}
			.into_error(),
			Interruption::Changed(error) => error,
		})
	}

	/// Refuses new files that `git add --intent-to-add` would not record:
	/// ignored paths, and paths outside the sparse-checkout definition. Git
	/// records the other paths and still fails for those, so they must be
	/// found before anything is written. Every new file is refused while
	/// git commits with a temporary index, which keeps no mark.
	fn check_markable(&self, created: &[RepoPath]) -> Result<(), ApplyError> {
		let Some(first) = created.first() else {
			return Ok(());
		};
		if self.temporary_index().is_some() {
			return Err(unwritable(first, Unwritable::TemporaryIndex));
		}
		if self.config_bool("core.sparseCheckout")?
			&& let Some(path) =
				intent::outside_sparse_checkout(self.git(), created)?.first()
		{
			return Err(unwritable(path, Unwritable::SparseCheckout));
		}
		if let Some(path) = intent::ignored(self.git(), created)?.first() {
			return Err(unwritable(path, Unwritable::Ignored));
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
		if unrestored.is_empty() && left.changed.is_empty() {
			return Err(ApplyError::IntentToAddFailed {
				paths: created.to_vec(),
				source: error,
			});
		}
		Err(ApplyError::RollbackFailed {
			path: created.first().cloned().unwrap_or_default(),
			source: io::Error::other(error),
			unrestored,
			changed: left.changed,
		})
	}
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
