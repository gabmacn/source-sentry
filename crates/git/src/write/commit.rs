//! The commit phase: each step taken in order, and the steps taken undone
//! when a later one fails.

use std::{
	fs, io,
	path::{Path, PathBuf},
};

use source_sentry_core::ports::RepoPath;

use super::{
	ApplyError,
	inspect::Original,
	stage::{Backup, StagedFile, Step},
};
use crate::presence::is_absence;

/// Why the commit phase stopped before a step.
#[derive(Debug)]
pub(super) enum Interruption {
	/// The step's target is no longer as verification found it.
	Changed(ApplyError),
	/// The step's rename failed.
	Failed(io::Error),
}

/// Whether the file at `target` still holds exactly `contents`, or, for
/// `None`, whether nothing is there yet. A symbolic link never matches.
pub(super) fn unchanged(target: &Path, contents: Option<&[u8]>) -> bool {
	match (fs::symlink_metadata(target), contents) {
		(Ok(metadata), Some(contents)) => {
			metadata.is_file()
				&& fs::read(target).is_ok_and(|current| current == contents)
		}
		(Err(source), None) => is_absence(&source),
		_ => false,
	}
}

/// Whether the file at `target` still has the Unix permissions of
/// `original`, which its replacement was staged with. Elsewhere, and for a
/// new file, there are none to compare.
pub(super) fn same_permissions(
	target: &Path,
	original: Option<&Original>,
) -> bool {
	#[cfg(unix)]
	if let Some(original) = original {
		use std::os::unix::fs::PermissionsExt as _;
		return fs::symlink_metadata(target).is_ok_and(|metadata| {
			metadata.permissions().mode() & 0o7777
				== original.permissions.mode() & 0o7777
		});
	}
	#[cfg(not(unix))]
	let _ = (target, original);
	true
}

/// A step of the commit phase that has been taken, with what undoing it
/// needs.
#[derive(Debug)]
pub(super) enum Taken {
	/// The file to delete is now its backup, which is removed when this is
	/// dropped, once the plan has succeeded.
	Deleted {
		path: RepoPath,
		target: PathBuf,
		backup: Backup,
	},
	/// The staged content is now the target.
	Written {
		path: RepoPath,
		target: PathBuf,
		/// The new contents, which the target holds.
		contents: Vec<u8>,
		original: Option<Original>,
	},
}

impl Taken {
	/// The repository path the step changed.
	fn path(&self) -> &RepoPath {
		match self {
			Self::Deleted { path, .. } | Self::Written { path, .. } => path,
		}
	}
}

impl Step {
	/// Renames the file the step moves with `rename`.
	fn rename(
		&self,
		rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
	) -> io::Result<()> {
		match self {
			Self::Delete { target, backup, .. } => rename(target, backup.path()),
			Self::Write { target, staged, .. } => rename(staged.path(), target),
		}
	}

	/// The step as taken, once its rename has succeeded.
	fn into_taken(self) -> Taken {
		match self {
			Self::Delete {
				path,
				target,
				backup,
				..
			} => Taken::Deleted {
				path,
				target,
				backup,
			},
			Self::Write {
				path,
				target,
				staged,
				contents,
				original,
			} => {
				staged.placed();
				Taken::Written {
					path,
					target,
					contents,
					original,
				}
			}
		}
	}
}

/// Where and why the commit phase stopped, with every step.
#[derive(Debug)]
pub(super) struct Interrupted {
	/// The steps taken, in order.
	pub(super) taken: Vec<Taken>,
	/// The step that was not taken.
	pub(super) failed: Step,
	/// The steps after it, not taken either.
	pub(super) rest: Vec<Step>,
	/// Why `failed` was not taken.
	pub(super) interruption: Interruption,
}

/// Takes every step in order: moves each file to delete onto its backup, and
/// each staged content over its target, each only once `check` has found its
/// target as verified. Returns the steps taken, or, on failure, every step
/// with where the phase stopped.
pub(super) fn commit(
	steps: Vec<Step>,
	check: &mut dyn FnMut(&mut Step) -> Result<(), ApplyError>,
	rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<Vec<Taken>, Box<Interrupted>> {
	let mut taken = Vec::with_capacity(steps.len());
	let mut pending = steps.into_iter();
	while let Some(mut step) = pending.next() {
		let stopped = match check(&mut step) {
			Ok(()) => step.rename(rename).err().map(Interruption::Failed),
			Err(error) => Some(Interruption::Changed(error)),
		};
		if let Some(interruption) = stopped {
			return Err(Box::new(Interrupted {
				taken,
				failed: step,
				rest: pending.collect(),
				interruption,
			}));
		}

		taken.push(step.into_taken());
		#[cfg(test)]
		if taken.len() == 1 {
			super::tests::after_first_step();
		}
	}
	Ok(taken)
}

/// The paths that undoing the steps taken did not restore.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Left {
	/// The paths whose restoring failed.
	pub(super) unrestored: Vec<RepoPath>,
	/// The paths that another program changed after their step was taken,
	/// left as they are.
	pub(super) changed: Vec<RepoPath>,
}

impl Left {
	/// Whether every step was undone.
	pub(super) fn is_empty(&self) -> bool {
		self.unrestored.is_empty() && self.changed.is_empty()
	}
}

/// Undoes the steps in `taken`, newest first, and returns the paths that were
/// not restored. A target that no longer holds what its step left there, the
/// written contents or, for a delete, no file, was changed by another program
/// meanwhile: it is left as it is, so that this newer change is not lost. A
/// backup is never removed here: once its file is back in place there is
/// nothing left to remove, and otherwise it holds the only copy.
pub(super) fn roll_back(taken: Vec<Taken>) -> Left {
	let mut left = Left::default();
	for step in taken.into_iter().rev() {
		let path = step.path().clone();
		let restored = match step {
			Taken::Deleted { target, backup, .. } => {
				let backup = backup.keep();
				if !unchanged(&target, None) {
					left.changed.push(path);
					continue;
				}
				fs::rename(&backup, &target)
			}
			Taken::Written {
				target, contents, ..
			} if !unchanged(&target, Some(&contents)) => {
				left.changed.push(path);
				continue;
			}
			Taken::Written {
				target, original, ..
			} => match original {
				Some(original) => StagedFile::create(
					&target,
					&original.contents,
					Some(&original.permissions),
				)
				.and_then(|staged| {
					fs::rename(staged.path(), &target)?;
					staged.placed();
					Ok(())
				}),
				None => fs::remove_file(&target),
			},
		};
		if restored.is_err() {
			left.unrestored.push(path);
		}
	}
	left
}
