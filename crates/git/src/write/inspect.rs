//! Inspection: what is on disk at each target, without following symbolic
//! links.

use std::{
	fs,
	path::{Path, PathBuf},
};

use source_sentry_core::ports::{PlannedDelete, PlannedWrite, RepoPath};

use super::{ApplyError, Unwritable, unwritable};
use crate::{
	error,
	presence::{is_absence, native},
};

/// What is on disk at a target now.
pub(super) struct Inspected {
	/// The native path of the target.
	pub(super) native: PathBuf,
	/// The directories above the target that do not exist yet, outermost
	/// first.
	pub(super) missing_directories: Vec<PathBuf>,
	/// The current file, or `None` when there is none.
	pub(super) original: Option<Original>,
}

/// One planned write, with what is on disk now.
pub(super) struct WriteTarget<'plan> {
	pub(super) write: &'plan PlannedWrite,
	pub(super) inspected: Inspected,
}

/// One planned delete, with the file it removes.
pub(super) struct DeleteTarget<'plan> {
	pub(super) delete: &'plan PlannedDelete,
	/// The native path of the file.
	pub(super) native: PathBuf,
	/// The file, which a delete requires.
	pub(super) original: Original,
}

/// A file's contents and permissions before the plan, kept for rollback and
/// for detecting a change during verification.
#[derive(Debug)]
pub(super) struct Original {
	pub(super) contents: Vec<u8>,
	pub(super) permissions: fs::Permissions,
}

/// Inspects a target without following symbolic links.
pub(super) fn inspect(
	work_dir: &Path,
	path: &RepoPath,
) -> Result<Inspected, ApplyError> {
	let missing_directories = inspect_parents(work_dir, path)?;
	let native = native(work_dir, path);
	let original = if missing_directories.is_empty() {
		match fs::symlink_metadata(&native) {
			Ok(metadata) if metadata.file_type().is_symlink() => {
				return Err(unwritable(path, Unwritable::SymbolicLink));
			}
			Ok(metadata) if metadata.is_file() => {
				let contents = fs::read(&native).map_err(|source| {
					ApplyError::from(error::io(format!("cannot read {path}"), source))
				})?;
				Some(Original {
					contents,
					permissions: metadata.permissions(),
				})
			}
			Ok(_) => return Err(unwritable(path, Unwritable::NotAFile)),
			Err(source) if is_absence(&source) => None,
			Err(source) => {
				return Err(error::io(format!("cannot inspect {path}"), source).into());
			}
		}
	} else {
		None
	};
	Ok(Inspected {
		native,
		missing_directories,
		original,
	})
}

/// Inspects the directories above a target without following symbolic
/// links, and returns those that do not exist yet, outermost first. A
/// directory above the target that is a symbolic link or a file refuses it.
pub(super) fn inspect_parents(
	work_dir: &Path,
	path: &RepoPath,
) -> Result<Vec<PathBuf>, ApplyError> {
	let mut missing_directories = Vec::new();
	let mut directory = work_dir.to_path_buf();
	let components: Vec<&str> = path.components().collect();
	let (_, parents) = components.split_last().unwrap_or((&"", &[]));
	for component in parents {
		directory.push(component);
		if !missing_directories.is_empty() {
			missing_directories.push(directory.clone());
			continue;
		}
		match fs::symlink_metadata(&directory) {
			Ok(metadata) if metadata.file_type().is_symlink() => {
				return Err(unwritable(path, Unwritable::SymbolicLink));
			}
			Ok(metadata) if metadata.is_dir() => {}
			Ok(_) => return Err(unwritable(path, Unwritable::NotAFile)),
			Err(source) if is_absence(&source) => {
				missing_directories.push(directory.clone());
			}
			Err(source) => {
				return Err(error::io(format!("cannot inspect {path}"), source).into());
			}
		}
	}
	Ok(missing_directories)
}

/// Inspects the file a delete removes, which must exist.
pub(super) fn inspect_delete<'plan>(
	work_dir: &Path,
	delete: &'plan PlannedDelete,
) -> Result<DeleteTarget<'plan>, ApplyError> {
	let inspected = inspect(work_dir, &delete.path)?;
	let Some(original) = inspected.original else {
		return Err(ApplyError::Stale {
			path: delete.path.clone(),
			expected: Some(delete.expected.clone()),
			actual: None,
		});
	};
	Ok(DeleteTarget {
		delete,
		native: inspected.native,
		original,
	})
}
