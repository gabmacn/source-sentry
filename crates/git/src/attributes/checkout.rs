//! Supplies index-only attributes to Git commands that do not load the index.

use std::{
	collections::{BTreeMap, HashMap, HashSet},
	fs, io,
	path::{Path, PathBuf},
};

use source_sentry_core::ports::{BackendError, BackendErrorKind, RepoPath};

use super::MAX_LINE_LENGTH;
use crate::{
	command::{Git, exit_failure},
	error,
	index::IndexRecord,
	presence::{is_absence, native},
	repository::GitRepository,
};

/// Git ignores an attribute file or blob this large.
const MAX_FILE_SIZE: usize = 100 * 1024 * 1024;

/// A temporary working tree containing only the attribute files needed by
/// `git hash-object`. The ordinary working tree is used unless an ancestor
/// supplies a `.gitattributes` file only through the index. Git still reads
/// the original repository's configuration and higher-priority info file.
pub(crate) struct AttributeCheckout<'a> {
	repository: &'a GitRepository,
	index: &'a BTreeMap<RepoPath, IndexRecord>,
	/// Cached for each directory that has an index attribute entry.
	uses_index: HashMap<RepoPath, bool>,
	scratch: Option<(tempfile::TempDir, Git)>,
	copied: HashSet<RepoPath>,
}

impl<'a> AttributeCheckout<'a> {
	/// Creates the state for a canonicalization pass. It starts without a
	/// temporary directory and materializes attribute files only as needed.
	pub(crate) fn new(
		repository: &'a GitRepository,
		index: &'a BTreeMap<RepoPath, IndexRecord>,
	) -> Self {
		Self {
			repository,
			index,
			uses_index: HashMap::new(),
			scratch: None,
			copied: HashSet::new(),
		}
	}

	/// Git bound to the scratch attribute checkout for `path`, if one is
	/// needed. The caller must still pass the real file bytes to Git.
	pub(crate) fn for_path(
		&mut self,
		work_dir: &Path,
		path: &RepoPath,
	) -> Result<Option<&Git>, BackendError> {
		if !self.needs_checkout(work_dir, path)? {
			return Ok(None);
		}

		if self.scratch.is_none() {
			let directory = tempfile::tempdir().map_err(|source| {
				error::io("cannot create an attribute checkout", source)
			})?;
			let checkout = directory.path().join("tree");
			fs::create_dir(&checkout).map_err(|source| {
				error::io("cannot create an attribute checkout", source)
			})?;
			let global = self.global_attributes(work_dir)?;
			let filter_config = directory.path().join("filters");
			self.disable_filters(&filter_config)?;
			let git = self.repository.git().with_attribute_checkout(
				&checkout,
				global.as_deref(),
				filter_config,
			);
			self.scratch = Some((directory, git));
		}
		let Some((directory, git)) = &self.scratch else {
			return Err(error::failure(
				BackendErrorKind::Io,
				"missing attribute checkout",
			));
		};

		for file in attribute_paths(path) {
			if !self.copied.contains(&file) {
				self.copy_attributes(
					work_dir,
					&directory.path().join("tree"),
					&file,
				)?;
				self.copied.insert(file);
			}
		}
		Ok(Some(git))
	}

	/// A path with any index-only attribute file in its ancestry needs a
	/// checkout. Check the index first to avoid probing untracked candidates.
	fn needs_checkout(
		&mut self,
		work_dir: &Path,
		path: &RepoPath,
	) -> Result<bool, BackendError> {
		for file in attribute_paths(path) {
			if self
				.index
				.get(&file)
				.and_then(|record| record.consulted.as_ref())
				.is_none()
			{
				continue;
			}
			let uses_index = if let Some(found) = self.uses_index.get(&file) {
				*found
			} else {
				let disk = native(work_dir, &file);
				let found = match fs::symlink_metadata(&disk) {
					Ok(metadata) => {
						metadata.is_symlink() || metadata.len() >= MAX_FILE_SIZE as u64
					}
					Err(source) if is_absence(&source) => true,
					Err(source) => {
						return Err(error::io(format!("cannot inspect {file}"), source));
					}
				};
				self.uses_index.insert(file, found);
				found
			};
			if uses_index {
				return Ok(true);
			}
		}
		Ok(false)
	}

	/// Copies the working-tree file, or Git's index fallback. A symbolic
	/// link is never read as an in-tree attribute file.
	fn copy_attributes(
		&self,
		work_dir: &Path,
		checkout: &Path,
		file: &RepoPath,
	) -> Result<(), BackendError> {
		let disk = native(work_dir, file);
		let read_error = |source| error::io(format!("cannot read {file}"), source);
		let contents = match fs::symlink_metadata(&disk) {
			Ok(metadata)
				if metadata.is_file() && metadata.len() < MAX_FILE_SIZE as u64 =>
			{
				Some(fs::read(&disk).map_err(read_error)?)
			}
			Ok(metadata) if metadata.is_symlink() || metadata.is_file() => {
				self.index_content(file)?
			}
			Err(source) if is_absence(&source) => self.index_content(file)?,
			Err(source) => return Err(read_error(source)),
			Ok(_) => {
				return Err(read_error(io::Error::other("not an attribute file")));
			}
		};
		let Some(contents) = contents else {
			return Ok(());
		};

		let target = native(checkout, file);
		let write_error =
			|source| error::io(format!("cannot materialize {file}"), source);
		if let Some(parent) = target.parent() {
			fs::create_dir_all(parent).map_err(write_error)?;
		}
		fs::write(target, contents).map_err(write_error)
	}

	/// Git consults stage 2 for a conflicted attribute file. A non-blob
	/// object contributes no attribute rules.
	fn index_content(
		&self,
		file: &RepoPath,
	) -> Result<Option<Vec<u8>>, BackendError> {
		let Some(oid) = self
			.index
			.get(file)
			.and_then(|record| record.consulted.as_ref())
		else {
			return Ok(None);
		};
		Ok(
			self
				.repository
				.blob_content(oid)?
				.as_deref()
				.and_then(blob_as_file),
		)
	}

	/// The original attribute lookup already decides whether to refuse or
	/// emulate a clean filter. Disable all drivers in the scratch command,
	/// where Git should apply only its built-in conversions.
	fn disable_filters(&self, config_path: &Path) -> Result<(), BackendError> {
		let args = [
			"config",
			"--null",
			"--name-only",
			"--get-regexp",
			r"^filter\..*\.(clean|process|required)$",
		];
		let output = self.repository.git().run(&args, None)?;
		if !matches!(output.status.code(), Some(0 | 1)) {
			return Err(exit_failure(&args, &output));
		}
		let keys = str::from_utf8(&output.stdout).map_err(|source| {
			error::caused(
				BackendErrorKind::Git,
				"Git's filter names are not UTF-8",
				source,
			)
		})?;
		let config_error = |source| {
			error::git("cannot disable filters in the attribute checkout", source)
		};
		let mut config = git2::Config::open(config_path).map_err(config_error)?;
		for name in keys.split_terminator('\0') {
			let value = if name.ends_with(".required") {
				"false"
			} else {
				""
			};
			config.set_str(name, value).map_err(config_error)?;
		}
		Ok(())
	}

	/// Makes an explicitly configured attribute file absolute in the
	/// original working tree before changing Git's working directory.
	fn global_attributes(
		&self,
		work_dir: &Path,
	) -> Result<Option<PathBuf>, BackendError> {
		let args = ["config", "--path", "--null", "--get", "core.attributesFile"];
		let result = self.repository.git().run(&args, None)?;
		match result.status.code() {
			Some(0) => {
				let path = str::from_utf8(&result.stdout).map_err(|source| {
					error::caused(
						BackendErrorKind::Git,
						"Git's attribute file path is not UTF-8",
						source,
					)
				})?;
				let path = path.strip_suffix('\0').unwrap_or(path);
				Ok((!path.is_empty()).then(|| work_dir.join(path)))
			}
			Some(1) => Ok(None),
			_ => Err(exit_failure(&args, &result)),
		}
	}
}

/// Git's blob reader stops at NUL, keeps a leading BOM as part of the first
/// line, and checks the raw line length before removing any line endings.
/// Preserve those choices when Git reads the fallback as a working-tree file.
fn blob_as_file(blob: &[u8]) -> Option<Vec<u8>> {
	if blob.len() >= MAX_FILE_SIZE {
		return None;
	}
	let (blob, _) = blob.split_at(
		blob
			.iter()
			.position(|&byte| byte == 0)
			.unwrap_or(blob.len()),
	);
	let mut file = Vec::with_capacity(blob.len());
	if blob.starts_with(b"\xef\xbb\xbf") {
		file.push(b'\n');
	}
	for line in blob.split_inclusive(|&byte| byte == b'\n') {
		let raw = line.strip_suffix(b"\n").unwrap_or(line);
		if raw.len() < MAX_LINE_LENGTH {
			file.extend_from_slice(line);
		}
	}
	Some(file)
}

/// Each in-tree attribute file that can affect `path`, from its directory
/// up to the root. The fixed filename is valid in any repository directory.
fn attribute_paths(path: &RepoPath) -> impl Iterator<Item = RepoPath> {
	std::iter::successors(path.parent(), RepoPath::parent)
		.filter_map(|directory| directory.join(".gitattributes").ok())
}
