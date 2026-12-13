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
	stage::{Backup, Failure, StagedFile, Step},
};
use crate::presence::is_absence;

/// The filesystem operation that places a file.
#[derive(Clone, Copy)]
pub(super) enum Placement {
	/// Moves a file over an existing target or backup placeholder.
	Replace,
	/// Adds a name for an already complete file, requiring an empty path.
	Link,
}

impl Placement {
	/// Performs the placement. A link leaves the source name in place.
	pub(super) fn place(self, from: &Path, to: &Path) -> io::Result<()> {
		match self {
			Self::Replace => fs::rename(from, to),
			Self::Link => {
				#[cfg(test)]
				super::tests::before_absent_placement(to);
				fs::hard_link(from, to)
			}
		}
	}
}

/// Whether a failed link found the target occupied. On Windows an existing
/// target may return access denied, so check for the directory entry itself.
fn occupied(target: &Path, source: &io::Error) -> bool {
	source.kind() == io::ErrorKind::AlreadyExists
		|| (cfg!(windows)
			&& source.kind() == io::ErrorKind::PermissionDenied
			&& fs::symlink_metadata(target).is_ok())
}

/// The native unsupported-operation errors from `link` or `CreateHardLinkW`.
/// Other errors, including Linux EPERM, can have causes unrelated to volume
/// support and are reported as returned.
#[cfg(target_os = "macos")]
const UNSUPPORTED_LINK_ERRORS: &[i32] = &[45]; // ENOTSUP, Darwin sys/errno.h
#[cfg(all(
	target_os = "linux",
	any(target_arch = "aarch64", target_arch = "x86_64")
))]
const UNSUPPORTED_LINK_ERRORS: &[i32] = &[95]; // EOPNOTSUPP, Linux asm-generic/errno.h
#[cfg(windows)]
const UNSUPPORTED_LINK_ERRORS: &[i32] = &[1, 50]; // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED (WinError.h)
#[cfg(not(any(
	target_os = "macos",
	all(
		target_os = "linux",
		any(target_arch = "aarch64", target_arch = "x86_64")
	),
	windows
)))]
const UNSUPPORTED_LINK_ERRORS: &[i32] = &[];

/// A failed hard-link operation, with the native error preserved.
#[derive(Debug, thiserror::Error)]
enum LinkFailure {
	#[error("the volume does not support hard links: {0}")]
	Unsupported(#[source] io::Error),
	#[error("cannot create a hard link: {0}")]
	Io(#[source] io::Error),
}

/// Adds context to a failed hard link without conflating I/O errors with a
/// volume limitation.
fn link_failure(source: io::Error) -> io::Error {
	let kind = source.kind();
	let failure = if source
		.raw_os_error()
		.is_some_and(|code| UNSUPPORTED_LINK_ERRORS.contains(&code))
	{
		LinkFailure::Unsupported(source)
	} else {
		LinkFailure::Io(source)
	};
	io::Error::new(kind, failure)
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
	/// Places the staged file or moves the file to delete to its backup.
	fn place(
		&self,
		place: &mut dyn FnMut(Placement, &Path, &Path) -> io::Result<()>,
	) -> Result<(), ApplyError> {
		let (placement, from, to) = match self {
			Self::Delete { target, backup, .. } => {
				(Placement::Replace, target.as_path(), backup.path())
			}
			Self::Write {
				target,
				staged,
				original,
				..
			} => {
				let placement = if original.is_none() {
					Placement::Link
				} else {
					Placement::Replace
				};
				(placement, staged.path(), target.as_path())
			}
		};
		place(placement, from, to).map_err(|source| {
			let path = self.path().clone();
			let source = match placement {
				Placement::Link if occupied(to, &source) => {
					return ApplyError::ChangedDuringVerification(path);
				}
				Placement::Link => link_failure(source),
				Placement::Replace => source,
			};
			Failure {
				path,
				deleting: matches!(self, Self::Delete { .. }),
				source,
			}
			.into_error()
		})
	}

	/// Records a successful placement before trying to remove a staged name
	/// left by a link, so a cleanup failure also undoes this step.
	fn record(self, taken: &mut Vec<Taken>) -> Result<(), Failure> {
		match self {
			Self::Delete {
				path,
				target,
				backup,
				..
			} => taken.push(Taken::Deleted {
				path,
				target,
				backup,
			}),
			Self::Write {
				path,
				target,
				staged,
				contents,
				original,
			} => {
				let linked = original.is_none();
				taken.push(Taken::Written {
					path: path.clone(),
					target,
					contents,
					original,
				});
				if linked {
					staged.remove().map_err(|source| Failure {
						path,
						deleting: false,
						source,
					})?;
				} else {
					staged.renamed();
				}
			}
		}
		Ok(())
	}
}

/// Where and why the commit phase stopped, with the steps to undo or discard.
#[derive(Debug)]
pub(super) struct Interrupted {
	/// The steps taken, in order.
	pub(super) taken: Vec<Taken>,
	/// The steps that were not taken, including one whose placement failed.
	pub(super) rest: Vec<Step>,
	/// The target whose check, placement or cleanup failed.
	pub(super) path: RepoPath,
	/// Why the commit phase stopped.
	pub(super) error: ApplyError,
}

/// Takes every step in order: moves each file to delete onto its backup, and
/// places each staged content at its target once `check` has found its
/// target as verified. Returns the steps taken, or, on failure, every step
/// with where the phase stopped.
pub(super) fn commit(
	steps: Vec<Step>,
	check: &mut dyn FnMut(&mut Step) -> Result<(), ApplyError>,
	place: &mut dyn FnMut(Placement, &Path, &Path) -> io::Result<()>,
) -> Result<Vec<Taken>, Box<Interrupted>> {
	let mut taken = Vec::with_capacity(steps.len());
	let mut pending = steps.into_iter();
	while let Some(mut step) = pending.next() {
		if let Err(error) = check(&mut step).and_then(|()| step.place(place)) {
			return Err(Box::new(Interrupted {
				taken,
				path: step.path().clone(),
				rest: std::iter::once(step).chain(pending).collect(),
				error,
			}));
		}

		if let Err(failure) = step.record(&mut taken) {
			return Err(Box::new(Interrupted {
				taken,
				path: failure.path.clone(),
				rest: pending.collect(),
				error: failure.into_error(),
			}));
		}
		#[cfg(test)]
		if taken.len() == 1 {
			super::tests::after_first_step();
		}
	}
	Ok(taken)
}

/// Paths and backup details left by an incomplete rollback.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Left {
	/// The paths whose restoring failed.
	pub(super) unrestored: Vec<RepoPath>,
	/// The paths that another program changed after their step was taken,
	/// left as they are.
	pub(super) changed: Vec<RepoPath>,
	/// Recovery details to report alongside a failed rollback.
	pub(super) backup_notes: Vec<String>,
}

impl Left {
	/// Whether every step was undone and its backup name removed.
	pub(super) fn is_empty(&self) -> bool {
		self.unrestored.is_empty()
			&& self.changed.is_empty()
			&& self.backup_notes.is_empty()
	}
}

/// Restores a deleted file by linking its backup. A collision or other link
/// failure leaves the backup available for recovery.
fn restore_deleted(
	left: &mut Left,
	path: RepoPath,
	target: &Path,
	backup: Backup,
) {
	let backup = backup.keep();
	let result = match fs::symlink_metadata(target) {
		Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
		Err(source) if is_absence(&source) => {
			Placement::Link.place(&backup, target).map_err(|source| {
				if occupied(target, &source) {
					io::ErrorKind::AlreadyExists.into()
				} else {
					link_failure(source)
				}
			})
		}
		Err(source) => Err(source),
	};
	match result {
		Ok(()) => {
			if let Err(source) = fs::remove_file(&backup) {
				left.backup_notes.push(format!(
					"cannot remove backup {}: {source}",
					backup.display()
				));
			}
		}
		Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
			left.changed.push(path);
			left
				.backup_notes
				.push(format!("backup kept at {}", backup.display()));
		}
		Err(source) => {
			left.unrestored.push(path);
			left.backup_notes.push(format!(
				"cannot restore from backup {}: {source}",
				backup.display()
			));
		}
	}
}

/// Undoes the steps in `taken`, newest first, and returns the paths that were
/// not restored. A target that no longer holds what its step left there, the
/// written contents or, for a delete, no file, was changed by another program
/// meanwhile: it is left as it is, so that this newer change is not lost.
/// For a rewritten target, the restoring file is staged and flushed before
/// this check. A deleted file's backup name is removed only after its file
/// is back in place.
pub(super) fn roll_back(taken: Vec<Taken>) -> Left {
	let mut left = Left::default();
	for step in taken.into_iter().rev() {
		let path = step.path().clone();
		let restored = match step {
			Taken::Deleted { target, backup, .. } => {
				restore_deleted(&mut left, path, &target, backup);
				continue;
			}
			Taken::Written {
				target,
				contents,
				original,
				..
			} => {
				let staged = original.map(|original| {
					StagedFile::create(
						&target,
						&original.contents,
						Some(&original.permissions),
					)
				});

				// Check even if staging failed so a changed target is still
				// reported as such.
				if !unchanged(&target, Some(&contents)) {
					left.changed.push(path);
					continue;
				}
				match staged {
					Some(staged) => staged.and_then(|staged| {
						fs::rename(staged.path(), &target)?;
						staged.renamed();
						Ok(())
					}),
					None => fs::remove_file(&target),
				}
			}
		};
		if restored.is_err() {
			left.unrestored.push(path);
		}
	}
	left
}
