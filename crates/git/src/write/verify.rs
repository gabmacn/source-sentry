//! Verification: every target against the plan's expectation, once before
//! anything changes and again just before each step is taken.

use std::{collections::BTreeMap, fs, path::Path};

use source_sentry_core::ports::{
	BytesHash, Canonical, Precondition, RepoPath, WritePlan,
};

use super::{
	ApplyError, Unwritable,
	commit::{same_permissions, unchanged},
	inspect::{
		DeleteTarget, WriteTarget, inspect, inspect_delete, inspect_parents,
	},
	saved_as_same_object,
	stage::Step,
};
use crate::{
	canonical::Canonicalizer, error, index::IndexRecord,
	repository::GitRepository,
};

impl GitRepository {
	/// Checks, just before a step is taken, that its target is still as
	/// verification found it. The directories above it are inspected again,
	/// and one that has become a symbolic link or a file fails the step with
	/// verification's error. Then a file whose bytes, and on Unix
	/// permissions, are unchanged, or a new file's path that is still free,
	/// passes at once. Anything else is verified again exactly as the
	/// verification phase verifies it, and fails with that phase's error. A
	/// file that still meets the expectation fails all the same when its
	/// bytes differ from those read during verification, with an
	/// [`ApplyError::Stale`] whose two oids are equal: git would store the
	/// new bytes as the same object, but they are another program's. A file
	/// whose permissions alone changed passes, and its current permissions
	/// become what a rollback restores; the staged replacement takes them
	/// too.
	pub(super) fn recheck(
		&self,
		work_dir: &Path,
		index: &BTreeMap<RepoPath, IndexRecord>,
		plan: &WritePlan,
		step: &mut Step,
	) -> Result<(), ApplyError> {
		match step {
			Step::Write {
				path,
				target,
				staged,
				original,
				..
			} => {
				inspect_parents(work_dir, path)
					.map_err(|error| appeared(path, error))?;
				let contents = original.as_ref().map(|kept| kept.contents.as_slice());
				if unchanged(target, contents)
					&& same_permissions(target, original.as_ref())
				{
					return Ok(());
				}
				let write = plan
					.writes
					.iter()
					.find(|write| write.path == *path)
					.ok_or_else(|| ApplyError::ChangedDuringVerification(path.clone()))?;
				let targets = [WriteTarget {
					write,
					inspected: inspect(work_dir, path)
						.map_err(|error| appeared(path, error))?,
				}];
				self.verify(index, &targets, &[])?;
				let [WriteTarget { inspected, .. }] = targets;
				if let (Some(kept), Some(current), Some(expected)) = (
					original.as_ref(),
					inspected.original.as_ref(),
					write.precondition.expected(),
				) && kept.contents != current.contents
				{
					return Err(saved_as_same_object(path, expected));
				}
				if let Some(current) = &inspected.original {
					staged
						.set_permissions(&current.permissions)
						.map_err(|source| {
							ApplyError::from(error::io(
								format!("cannot write {path}"),
								source,
							))
						})?;
				}
				*original = inspected.original;
			}
			Step::Delete {
				path,
				target,
				contents,
				..
			} => {
				inspect_parents(work_dir, path)
					.map_err(|error| appeared(path, error))?;
				if unchanged(target, Some(contents)) {
					return Ok(());
				}
				let delete = plan
					.deletes
					.iter()
					.find(|delete| delete.path == *path)
					.ok_or_else(|| ApplyError::ChangedDuringVerification(path.clone()))?;
				let targets = [inspect_delete(work_dir, delete)
					.map_err(|error| appeared(path, error))?];
				self.verify(index, &[], &targets)?;
				let [DeleteTarget { original, .. }] = targets;
				if original.contents != *contents {
					return Err(saved_as_same_object(path, &delete.expected));
				}
			}
		}
		Ok(())
	}

	/// Checks every target against the plan's expectation, computing all
	/// canonical oids in one batch. A target that has the expected oid but
	/// not the bytes the planner read fails with an [`ApplyError::Stale`]
	/// whose two oids are equal.
	pub(super) fn verify(
		&self,
		index: &BTreeMap<RepoPath, IndexRecord>,
		writes: &[WriteTarget<'_>],
		deletes: &[DeleteTarget<'_>],
	) -> Result<(), ApplyError> {
		let existing: Vec<&RepoPath> = writes
			.iter()
			.filter(|target| target.inspected.original.is_some())
			.map(|target| &target.write.path)
			.chain(deletes.iter().map(|target| &target.delete.path))
			.collect();
		let mut canonical = Canonicalizer::new(self, index)
			.regular_files(&existing)?
			.into_iter();
		let mut next_oid = |path: &RepoPath| match canonical.next() {
			Some(Canonical::Oid(id)) => Ok(id),
			Some(Canonical::Refused(reason)) => Err(ApplyError::Unverifiable {
				path: path.clone(),
				reason,
			}),
			None => Err(ApplyError::ChangedDuringVerification(path.clone())),
		};
		for target in writes {
			let write = target.write;
			let actual = match &target.inspected.original {
				None => None,
				Some(_) => Some(next_oid(&write.path)?),
			};
			if actual.as_ref() != write.precondition.expected() {
				return Err(ApplyError::Stale {
					path: write.path.clone(),
					expected: write.precondition.expected().cloned(),
					actual,
				});
			}
			if let (
				Some(original),
				Precondition::Present {
					expected,
					read_hash,
				},
			) = (&target.inspected.original, &write.precondition)
				&& BytesHash::of(&original.contents) != *read_hash
			{
				return Err(saved_as_same_object(&write.path, expected));
			}
		}
		for target in deletes {
			let delete = target.delete;
			let actual = next_oid(&delete.path)?;
			if actual != delete.expected {
				return Err(ApplyError::Stale {
					path: delete.path.clone(),
					expected: Some(delete.expected.clone()),
					actual: Some(actual),
				});
			}
			if BytesHash::of(&target.original.contents) != delete.read_hash {
				return Err(saved_as_same_object(&delete.path, &delete.expected));
			}
		}
		// The oids were computed from the files on disk; the contents kept for
		// rollback must be the same files.
		let originals =
			writes
				.iter()
				.filter_map(|target| {
					let original = target.inspected.original.as_ref()?;
					Some((&target.write.path, &target.inspected.native, original))
				})
				.chain(deletes.iter().map(|target| {
					(&target.delete.path, &target.native, &target.original)
				}));
		for (path, native, original) in originals {
			if fs::read(native).ok().as_deref() != Some(original.contents.as_slice())
			{
				return Err(ApplyError::ChangedDuringVerification(path.clone()));
			}
		}
		Ok(())
	}
}

/// Treats a target that has become a non-file since verification as a
/// change made after approval. The same check passed in the verification
/// phase, so another program put it there; the plan is stale rather than
/// impossible. A symbolic link keeps its own refusal, which says why Source
/// Sentry will not write there.
fn appeared(path: &RepoPath, error: ApplyError) -> ApplyError {
	match error {
		ApplyError::Unwritable {
			reason: Unwritable::NotAFile,
			..
		} => ApplyError::ChangedDuringVerification(path.clone()),
		other => other,
	}
}
