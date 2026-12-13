//! Staging: new contents written beside their targets, and backup names
//! reserved beside the files to delete, before anything visible changes.

use std::{
	fs::{self, File, OpenOptions},
	io::{self, Write as _},
	mem::{self, ManuallyDrop},
	path::{Path, PathBuf},
	process,
};

use source_sentry_core::ports::RepoPath;

use super::{
	ApplyError, Unwritable,
	inspect::{DeleteTarget, Original, WriteTarget},
	unwritable,
};

/// A file this plan made beside a target, removed when dropped unless it
/// was released first.
#[derive(Debug)]
struct TempFile {
	path: PathBuf,
}

impl TempFile {
	/// Writes `contents` to a new file beside `target`, named
	/// `.<name>.<process>.<n>.source-sentry.<suffix>`, with `permissions` on
	/// Unix, and flushes it to disk. `<name>` is the target's name, cut to
	/// [`STAGED_NAME_BYTES`] so that the temporary name stays well within the
	/// file system's limit on one name however long the target's is; `<n>`
	/// tells apart names that are still the same.
	fn create(
		target: &Path,
		contents: &[u8],
		permissions: Option<&fs::Permissions>,
		suffix: &str,
	) -> io::Result<Self> {
		let directory = target
			.parent()
			.ok_or_else(|| io::Error::other("the target has no parent directory"))?;
		let name = target
			.file_name()
			.ok_or_else(|| io::Error::other("the target has no file name"))?
			.to_string_lossy();
		let name = shortened(&name, STAGED_NAME_BYTES);
		let mut attempt = 0_u32;
		let (path, mut file) = loop {
			let candidate = directory.join(format!(
				".{name}.{}.{attempt}.source-sentry.{suffix}",
				process::id()
			));
			match OpenOptions::new()
				.write(true)
				.create_new(true)
				.open(&candidate)
			{
				Ok(file) => break (candidate, file),
				Err(source)
					if source.kind() == io::ErrorKind::AlreadyExists
						&& attempt < 1000 =>
				{
					attempt += 1;
				}
				Err(source) => return Err(source),
			}
		};
		let created = Self { path };
		write_and_sync(&mut file, contents)?;
		drop(file);
		if let Some(permissions) = permissions {
			created.set_permissions(permissions)?;
		}
		Ok(created)
	}

	/// Gives the file `permissions` on Unix. Only Unix permissions, such as an
	/// executable bit, are copied: a read-only copy on Windows could not be
	/// cleaned up.
	fn set_permissions(&self, permissions: &fs::Permissions) -> io::Result<()> {
		if cfg!(unix) {
			fs::set_permissions(&self.path, permissions.clone())
		} else {
			Ok(())
		}
	}

	/// Leaves the file where it is, or wherever a rename moved it, and
	/// returns its path.
	fn release(self) -> PathBuf {
		// Never dropped, so nothing is removed; the empty path left behind
		// owns no memory.
		let mut released = ManuallyDrop::new(self);
		mem::take(&mut released.path)
	}
}

impl Drop for TempFile {
	fn drop(&mut self) {
		// Best effort: a leftover temporary file changes no tracked file.
		let _ = fs::remove_file(&self.path);
	}
}

/// Complete contents written beside a target, ready to rename or hard link.
/// The staged name is removed on drop unless it was already released.
#[derive(Debug)]
pub(super) struct StagedFile(TempFile);

impl StagedFile {
	/// Writes `contents` beside `target`, with `permissions` on Unix, as
	/// [`TempFile::create`] names it, with the suffix `tmp`.
	pub(super) fn create(
		target: &Path,
		contents: &[u8],
		permissions: Option<&fs::Permissions>,
	) -> io::Result<Self> {
		TempFile::create(target, contents, permissions, "tmp").map(Self)
	}

	/// Where the file is.
	pub(super) fn path(&self) -> &Path {
		&self.0.path
	}

	/// Gives the file `permissions` on Unix, as
	/// [`TempFile::set_permissions`] does.
	pub(super) fn set_permissions(
		&self,
		permissions: &fs::Permissions,
	) -> io::Result<()> {
		self.0.set_permissions(permissions)
	}

	/// Records that the file was renamed over its target, so that nothing is
	/// left to remove.
	pub(super) fn renamed(self) {
		self.0.release();
	}

	/// Removes the staged name after linking. On failure, drop retries cleanup.
	pub(super) fn remove(self) -> io::Result<()> {
		fs::remove_file(self.path())?;
		self.0.release();
		Ok(())
	}
}

/// The backup of a file to delete. Staging reserves its name with an empty
/// file, and the commit renames the file to delete onto it. It is removed
/// when dropped, which, once the plan has succeeded, removes the deleted
/// file's contents.
#[derive(Debug)]
pub(super) struct Backup(TempFile);

impl Backup {
	/// Reserves a backup name beside `target`, as [`TempFile::create`] names
	/// it, with the suffix `bak`.
	pub(super) fn reserve(target: &Path) -> io::Result<Self> {
		TempFile::create(target, b"", None, "bak").map(Self)
	}

	/// Where the backup is.
	pub(super) fn path(&self) -> &Path {
		&self.0.path
	}

	/// Keeps the backup, which may hold the only copy of the deleted file,
	/// and returns its path.
	pub(super) fn keep(self) -> PathBuf {
		self.0.release()
	}
}

/// The most bytes of a target's name that a temporary name beside it repeats.
/// The rest of the temporary name takes at most 35 bytes, so the whole stays
/// far below the 255 bytes, or UTF-16 units, that common file systems allow
/// in one name.
pub(super) const STAGED_NAME_BYTES: usize = 64;

/// `name` cut to at most `limit` bytes, on a character boundary.
pub(super) fn shortened(name: &str, limit: usize) -> &str {
	name.get(..name.floor_char_boundary(limit)).unwrap_or(name)
}

/// Writes all of `contents` and flushes them to disk.
pub(super) fn write_and_sync(
	file: &mut File,
	contents: &[u8],
) -> io::Result<()> {
	file.write_all(contents)?;
	#[cfg(test)]
	super::tests::before_staged_file_sync();
	file.sync_all()
}

/// One filesystem change of the commit phase, with what undoing it needs.
#[derive(Debug)]
pub(super) enum Step {
	/// Moves a file to delete onto its backup.
	Delete {
		path: RepoPath,
		target: PathBuf,
		backup: Backup,
		/// The contents verification found, which the target must still hold.
		contents: Vec<u8>,
	},
	/// Places a staged content at its target.
	Write {
		path: RepoPath,
		target: PathBuf,
		staged: StagedFile,
		/// The new contents, which the target holds once the step is taken.
		contents: Vec<u8>,
		original: Option<Original>,
	},
}

impl Step {
	/// The repository path the step changes.
	pub(super) fn path(&self) -> &RepoPath {
		match self {
			Self::Delete { path, .. } | Self::Write { path, .. } => path,
		}
	}
}

/// A change that failed, before the error that reports it is chosen.
pub(super) struct Failure {
	pub(super) path: RepoPath,
	pub(super) deleting: bool,
	pub(super) source: io::Error,
}

impl Failure {
	/// The error for a failure after which nothing changed.
	pub(super) fn into_error(self) -> ApplyError {
		if self.deleting {
			ApplyError::DeleteFailed {
				path: self.path,
				source: self.source,
			}
		} else {
			ApplyError::WriteFailed {
				path: self.path,
				source: self.source,
			}
		}
	}
}

/// The directories that staging created, outermost first.
#[derive(Debug, Default)]
pub(super) struct CreatedDirectories(Vec<PathBuf>);

impl CreatedDirectories {
	/// Removes the directories, innermost first, where they are empty.
	pub(super) fn remove(&self) {
		for directory in self.0.iter().rev() {
			// Best effort: a directory that is not empty holds something else.
			let _ = fs::remove_dir(directory);
		}
	}
}

/// What staging prepared for the commit phase.
pub(super) struct Staging {
	/// The commit steps, deletes first.
	pub(super) steps: Vec<Step>,
	/// The directories created for new files, which a plan that fails later
	/// removes again.
	pub(super) directories: CreatedDirectories,
}

/// Creates missing directories, stages every new content, and reserves a
/// backup name beside every file to delete. On failure, removes the files
/// staged and the directories created so far. A missing directory that has
/// become a symbolic link since verification refuses its target.
pub(super) fn stage(
	writes: Vec<WriteTarget<'_>>,
	deletes: Vec<DeleteTarget<'_>>,
) -> Result<Staging, ApplyError> {
	let mut steps = Vec::with_capacity(writes.len() + deletes.len());
	let mut directories = CreatedDirectories::default();
	match stage_into(writes, deletes, &mut steps, &mut directories) {
		Ok(()) => Ok(Staging { steps, directories }),
		Err(error) => {
			// The staged files go first, so that the directories are empty.
			drop(steps);
			directories.remove();
			Err(error)
		}
	}
}

/// Stages `deletes`, then `writes`, into `steps`, recording in `created`
/// each directory it creates.
fn stage_into(
	writes: Vec<WriteTarget<'_>>,
	deletes: Vec<DeleteTarget<'_>>,
	steps: &mut Vec<Step>,
	created: &mut CreatedDirectories,
) -> Result<(), ApplyError> {
	for target in deletes {
		let path = &target.delete.path;
		let backup = Backup::reserve(&target.native).map_err(|source| {
			Failure {
				path: path.clone(),
				deleting: true,
				source,
			}
			.into_error()
		})?;
		steps.push(Step::Delete {
			path: path.clone(),
			target: target.native,
			backup,
			contents: target.original.contents,
		});
	}
	for target in writes {
		let path = &target.write.path;
		let failed = |source| {
			Failure {
				path: path.clone(),
				deleting: false,
				source,
			}
			.into_error()
		};
		for directory in &target.inspected.missing_directories {
			match fs::create_dir(directory) {
				Ok(()) => created.0.push(directory.clone()),
				Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
					match fs::symlink_metadata(directory) {
						// Another program made it a link since verification.
						Ok(metadata) if metadata.file_type().is_symlink() => {
							return Err(unwritable(path, Unwritable::SymbolicLink));
						}
						// An earlier target in the plan created it.
						Ok(metadata) if metadata.is_dir() => {}
						_ => return Err(failed(source)),
					}
				}
				Err(source) => return Err(failed(source)),
			}
		}
		let permissions = target
			.inspected
			.original
			.as_ref()
			.map(|original| &original.permissions);
		let staged = StagedFile::create(
			&target.inspected.native,
			&target.write.contents,
			permissions,
		)
		.map_err(failed)?;
		steps.push(Step::Write {
			path: path.clone(),
			target: target.inspected.native,
			staged,
			contents: target.write.contents.clone(),
			original: target.inspected.original,
		});
	}
	Ok(())
}
