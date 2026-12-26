//! The two snapshots: the working tree, and a committed tree.

use std::{
	collections::{BTreeMap, HashSet},
	fs,
	path::Path,
};

use source_sentry_core::ports::{
	BackendError, BackendErrorKind, Canonical, CommitId, ObjectId, Refusal,
	RepoPath, Revision, Snapshot,
};

use crate::{
	canonical::Canonicalizer,
	error::{self, failure},
	ids::{blob_oid, object_id},
	index::{
		IndexRecord, MODE_GITLINK, MODE_SYMLINK, is_regular, read_index, repo_path,
	},
	presence::{FollowedLinks, Presence, Probe, native},
	repository::GitRepository,
};

/// The working tree on top of `HEAD`, as `check` evaluates it by default.
///
/// - Membership is the index's, captured when the snapshot was made: only
///   tracked paths count. A path that sparse checkout marks skip-worktree is
///   present, and its index blob stands for it. A tracked path that the
///   working tree no longer holds is absent, as an unstaged deletion. A path
///   marked intent-to-add, as [`GitRepository::apply`] marks the files it
///   creates, is a member. Its index entry holds the empty blob,
///   so, like every working-tree file, it is hashed from the working tree.
/// - A submodule (gitlink) is a member while its directory exists, so that
///   the core can report it. Its canonical value is
///   [`Refusal::Submodule`]; it has no content, so [`Snapshot::read`]
///   fails for it.
/// - Content and canonical oids are read from the working tree when asked
///   for. A symbolic link is never followed: its content is its target. A
///   directory junction on Windows is a directory, as it is to git.
/// - A path in a merge conflict is classified by what the working tree
///   holds, whatever the kinds of its stages, and hashed as `git add` would
///   store it: a regular file is hashed as a regular file, even when a
///   stage is a symbolic link or a submodule, and a symbolic link as its
///   target. A directory there makes it a submodule only when its first
///   stage is one.
#[derive(Debug)]
pub struct WorkingTreeSnapshot<'repo> {
	repository: &'repo GitRepository,
	revision: Revision,
	index: BTreeMap<RepoPath, IndexRecord>,
	links: FollowedLinks,
	fixed_paths: Option<Vec<RepoPath>>,
}

impl<'repo> WorkingTreeSnapshot<'repo> {
	/// A snapshot over `index`, based on `head`.
	fn new(
		repository: &'repo GitRepository,
		head: Option<CommitId>,
		index: BTreeMap<RepoPath, IndexRecord>,
	) -> Self {
		Self {
			repository,
			revision: Revision::WorkingTree { head },
			index,
			links: FollowedLinks::default(),
			fixed_paths: None,
		}
	}

	/// Capture membership once for a read-only traversal of many projects.
	/// Subsequent path lists agree on project boundaries without probing
	/// every working-tree file again. Contents are still read on demand,
	/// so removing a captured file can cause a read to fail.
	///
	/// # Errors
	///
	/// Fails if the working tree cannot be enumerated.
	pub fn fix_membership(&mut self) -> Result<(), BackendError> {
		if self.fixed_paths.is_none() {
			self.fixed_paths = Some(self.paths()?);
		}
		Ok(())
	}

	/// A probe of the working tree, which shares git's answers about links
	/// with the other probes of this snapshot.
	fn probe(&self) -> Result<Probe<'_>, BackendError> {
		Ok(Probe::new(
			self.repository.git(),
			self.repository.require_work_dir()?,
			&self.links,
		))
	}

	/// The index record of a member path, submodules included.
	fn member(&self, path: &RepoPath) -> Result<&IndexRecord, BackendError> {
		self.index.get(path).ok_or_else(|| not_a_member(path))
	}
}

impl Snapshot for WorkingTreeSnapshot<'_> {
	fn revision(&self) -> &Revision {
		&self.revision
	}

	fn paths(&self) -> Result<Vec<RepoPath>, BackendError> {
		if let Some(paths) = &self.fixed_paths {
			return Ok(paths.clone());
		}
		let mut probe = self.probe()?;
		let mut paths = Vec::with_capacity(self.index.len());
		for record in self.index.values() {
			let present = if record.skip_worktree {
				true
			} else if record.is_gitlink() && !record.unmerged {
				probe.holds_directory(&record.path)?
			} else {
				probe.presence(&record.path)? != Presence::Absent
					|| (record.is_gitlink() && probe.holds_directory(&record.path)?)
			};
			if present {
				paths.push(record.path.clone());
			}
		}
		Ok(paths)
	}

	fn containing_submodule(
		&self,
		path: &RepoPath,
	) -> Result<Option<RepoPath>, BackendError> {
		let candidate = std::iter::successors(Some(path.clone()), RepoPath::parent)
			.find_map(|ancestor| self.index.get(&ancestor));
		let Some(record) = candidate.filter(|record| record.is_gitlink()) else {
			return Ok(None);
		};
		if record.unmerged && !self.probe()?.holds_directory(&record.path)? {
			return Ok(None);
		}
		Ok(Some(record.path.clone()))
	}

	fn read(&self, path: &RepoPath) -> Result<Vec<u8>, BackendError> {
		let record = self.member(path)?;
		if record.is_gitlink() && !record.unmerged {
			return Err(submodule(path));
		}
		if record.skip_worktree {
			return self.repository.required_blob(&record.oid, path);
		}
		let work_dir = self.repository.require_work_dir()?;
		read_working_file(&mut self.probe()?, work_dir, path)?.ok_or_else(|| {
			if record.is_gitlink() {
				submodule(path)
			} else {
				absent(path)
			}
		})
	}

	/// Under `core.autocrlf` or a `text` attribute, the working tree holds
	/// CRLF where the blob holds LF, and showing those bytes would mark every
	/// line as changed. The CRLF-to-LF conversion is undone only when the
	/// result hashes to `canonical`, so other conversions (`ident`,
	/// `working-tree-encoding`, LFS) never produce a wrong text.
	fn read_canonical(
		&self,
		path: &RepoPath,
		canonical: &ObjectId,
	) -> Result<Option<Vec<u8>>, BackendError> {
		let bytes = self.read(path)?;
		let algorithm = self.repository.algorithm();
		if blob_oid(algorithm, &bytes)? == *canonical {
			return Ok(Some(bytes));
		}
		if bytes.windows(2).any(|pair| pair == b"\r\n") {
			let converted = crlf_to_lf(&bytes);
			if blob_oid(algorithm, &converted)? == *canonical {
				return Ok(Some(converted));
			}
		}
		// Another conversion, such as `working-tree-encoding`: the object
		// database holds the canonical blob once the file is staged.
		self.repository.blob_content(canonical)
	}

	fn is_unmerged(&self, path: &RepoPath) -> Result<bool, BackendError> {
		Ok(self.index.get(path).is_some_and(|record| record.unmerged))
	}

	/// A path in a merge conflict has the content that git reads for it:
	/// stage 2's, or none without a stage 2.
	fn read_index(
		&self,
		path: &RepoPath,
	) -> Result<Option<Vec<u8>>, BackendError> {
		let Some(record) =
			self.index.get(path).filter(|record| !record.is_gitlink())
		else {
			return Ok(None);
		};

		record
			.consulted
			.as_ref()
			.map(|oid| self.repository.required_blob(oid, path))
			.transpose()
	}

	fn canonical_oids(
		&self,
		paths: &[RepoPath],
	) -> Result<Vec<Canonical>, BackendError> {
		let work_dir = self.repository.require_work_dir()?;
		let mut probe = self.probe()?;
		let mut known = Vec::with_capacity(paths.len());
		let mut regular = Vec::new();
		let mut edited = HashSet::new();
		let mut placeholders = None;
		for path in paths {
			let record = self.member(path)?;
			// The stages of a path in a merge conflict may be of other kinds
			// than the file on disk, so only a path in no conflict can be a
			// placeholder.
			let link = record.is_symlink() && !record.unmerged;
			let canonical = if record.is_gitlink() && !record.unmerged {
				Some(Canonical::Refused(Refusal::Submodule))
			} else if record.skip_worktree {
				Some(Canonical::Oid(record.oid.clone()))
			} else {
				let presence = probe.presence(path)?;
				if link && matches!(presence, Presence::File) && placeholders.is_none()
				{
					placeholders = Some(self.repository.symlink_placeholders()?);
				}
				match presence {
					Presence::Symlink(target) => Some(Canonical::Oid(blob_oid(
						self.repository.algorithm(),
						&target,
					)?)),
					// A placeholder under `core.symlinks=false`. While its bytes
					// are the index blob's, git takes it as clean and never
					// converts it, so the index oid stands for it. Once edited,
					// `git add` keeps the link's mode but stores the bytes after
					// the conversions and filters any file gets, so it is hashed
					// like a regular file. Where the checkout holds real links,
					// a regular file in place of a link is a new regular file,
					// hashed as git would add it.
					Presence::File if link && placeholders == Some(true) => {
						let target =
							fs::read(native(work_dir, path)).map_err(|source| {
								error::io(format!("cannot read {path}"), source)
							})?;
						let raw = blob_oid(self.repository.algorithm(), &target)?;
						if raw == record.oid {
							Some(Canonical::Oid(raw))
						} else {
							edited.insert(path);
							regular.push(path);
							None
						}
					}
					Presence::File => {
						regular.push(path);
						None
					}
					// A conflicted submodule whose directory is still there.
					Presence::Absent
						if record.is_gitlink() && probe.holds_directory(path)? =>
					{
						Some(Canonical::Refused(Refusal::Submodule))
					}
					Presence::Absent => return Err(absent(path)),
				}
			};
			known.push(canonical);
		}
		let mut hashed = Canonicalizer::new(self.repository, &self.index)
			.with_placeholders(edited)
			.regular_files(&regular)?
			.into_iter();
		known
			.into_iter()
			.map(|canonical| {
				canonical.or_else(|| hashed.next()).ok_or_else(|| {
					failure(
						BackendErrorKind::GitExecutable,
						"fewer canonical oids than files",
					)
				})
			})
			.collect()
	}
}

/// A commit's tree, as `check --rev` evaluates it.
///
/// Its members are the tree's blobs, symbolic links included, and its
/// submodules (gitlinks), so that the core can report them.
/// Canonical oids are the tree's blob oids, which need no hashing; a
/// submodule's canonical value is [`Refusal::Submodule`], and
/// [`Snapshot::read`] fails for it.
#[derive(Debug)]
pub struct CommitSnapshot<'repo> {
	repository: &'repo GitRepository,
	revision: Revision,
	files: BTreeMap<RepoPath, TreeFile>,
}

/// One member of a committed tree.
#[derive(Clone, Debug)]
enum TreeFile {
	/// A file or symbolic link, with its blob.
	Blob(ObjectId),
	/// A submodule, which has no blob.
	Submodule,
}

impl<'repo> CommitSnapshot<'repo> {
	/// Reads the complete tree of `commit`.
	fn new(
		repository: &'repo GitRepository,
		commit: CommitId,
	) -> Result<Self, BackendError> {
		let algorithm = repository.algorithm();
		let raw = repository.raw();
		let oid = repository.git_oid(&commit.0).ok_or_else(|| {
			failure(
				BackendErrorKind::MissingObject,
				format!("the commit {commit} is missing"),
			)
		})?;
		let tree = raw
			.find_commit(oid)
			.and_then(|found| found.tree())
			.map_err(|source| {
				error::git(format!("cannot read the tree of {commit}"), source)
			})?;
		let mut files = BTreeMap::new();
		let mut pending = vec![(RepoPath::ROOT, tree)];
		while let Some((directory, tree)) = pending.pop() {
			for entry in &tree {
				let name = repo_path(entry.name_bytes())?;
				let path = directory.join(name.as_str()).map_err(|source| {
					error::caused(
						BackendErrorKind::Git,
						format!("the tree of {commit} holds an invalid path"),
						source,
					)
				})?;
				let mode = u32::try_from(entry.filemode()).unwrap_or_default();
				if is_regular(mode) || mode == MODE_SYMLINK {
					files.insert(path, TreeFile::Blob(object_id(entry.id(), algorithm)?));
				} else if mode == MODE_GITLINK {
					files.insert(path, TreeFile::Submodule);
				} else {
					let subtree = raw.find_tree(entry.id()).map_err(|source| {
						error::git(
							format!("cannot read the directory {path} of {commit}"),
							source,
						)
					})?;
					pending.push((path, subtree));
				}
			}
		}
		Ok(Self {
			repository,
			revision: Revision::Commit(commit),
			files,
		})
	}

	/// A member path's entry.
	fn member(&self, path: &RepoPath) -> Result<&TreeFile, BackendError> {
		self.files.get(path).ok_or_else(|| not_a_member(path))
	}
}

impl Snapshot for CommitSnapshot<'_> {
	fn revision(&self) -> &Revision {
		&self.revision
	}

	fn paths(&self) -> Result<Vec<RepoPath>, BackendError> {
		Ok(self.files.keys().cloned().collect())
	}

	fn read(&self, path: &RepoPath) -> Result<Vec<u8>, BackendError> {
		match self.member(path)? {
			TreeFile::Blob(id) => self.repository.required_blob(id, path),
			TreeFile::Submodule => Err(submodule(path)),
		}
	}

	fn canonical_oids(
		&self,
		paths: &[RepoPath],
	) -> Result<Vec<Canonical>, BackendError> {
		paths
			.iter()
			.map(|path| {
				Ok(match self.member(path)? {
					TreeFile::Blob(id) => Canonical::Oid(id.clone()),
					TreeFile::Submodule => Canonical::Refused(Refusal::Submodule),
				})
			})
			.collect()
	}
}

/// The error for a path the snapshot does not contain.
fn not_a_member(path: &RepoPath) -> BackendError {
	failure(
		BackendErrorKind::Io,
		format!("{path} is not a file of this snapshot"),
	)
}

/// The error for reading a submodule, which has no content of its own.
fn submodule(path: &RepoPath) -> BackendError {
	failure(
		BackendErrorKind::Io,
		format!("{path} is a submodule, which has no file content"),
	)
}

/// The error for a member path that the working tree no longer holds.
fn absent(path: &RepoPath) -> BackendError {
	failure(
		BackendErrorKind::Io,
		format!("{path} is no longer in the working tree"),
	)
}

/// `bytes` with every CRLF pair replaced by LF, as git's `text` conversion
/// stores a file. A lone CR is kept.
fn crlf_to_lf(bytes: &[u8]) -> Vec<u8> {
	let mut converted = Vec::with_capacity(bytes.len());
	let mut rest = bytes.iter().peekable();
	while let Some(&byte) = rest.next() {
		if byte == b'\r' && rest.peek() == Some(&&b'\n') {
			continue;
		}
		converted.push(byte);
	}
	converted
}

/// Reads a working-tree path as stored on disk, without following links.
fn read_working_file(
	probe: &mut Probe<'_>,
	work_dir: &Path,
	path: &RepoPath,
) -> Result<Option<Vec<u8>>, BackendError> {
	match probe.presence(path)? {
		Presence::File => fs::read(native(work_dir, path))
			.map(Some)
			.map_err(|source| error::io(format!("cannot read {path}"), source)),
		Presence::Symlink(target) => Ok(Some(target)),
		Presence::Absent => Ok(None),
	}
}

impl GitRepository {
	/// Reads a path for a working-tree preview regardless of index membership.
	/// Returns a symbolic link's target bytes, or `None` for a missing path.
	///
	/// # Errors
	///
	/// Fails if there is no working tree or the path cannot be inspected or read.
	pub fn read_working_file(
		&self,
		path: &RepoPath,
	) -> Result<Option<Vec<u8>>, BackendError> {
		let work_dir = self.require_work_dir()?;
		let links = FollowedLinks::default();
		let mut probe = Probe::new(self.git(), work_dir, &links);
		read_working_file(&mut probe, work_dir, path)
	}

	/// Whether the working tree holds a directory at `path`, as git sees it.
	/// A path that is, or lies below, a symbolic link holds none, whereas a
	/// directory junction that git follows on Windows does.
	///
	/// # Errors
	///
	/// Fails if there is no working tree or the path cannot be inspected.
	pub fn holds_directory(&self, path: &RepoPath) -> Result<bool, BackendError> {
		let links = FollowedLinks::default();
		Probe::new(self.git(), self.require_work_dir()?, &links)
			.holds_directory(path)
	}

	/// A snapshot of the working tree on top of `HEAD`.
	///
	/// Its membership is the index's at this moment: tracked paths only, with
	/// paths that sparse checkout omits present through their index blobs.
	/// File contents are read when asked for.
	///
	/// # Errors
	///
	/// Fails for a bare repository, when `HEAD` cannot be read, and when
	/// `git ls-files` fails or lists a path that Source Sentry cannot
	/// represent.
	pub fn working_tree_snapshot(
		&self,
	) -> Result<WorkingTreeSnapshot<'_>, BackendError> {
		self.require_work_dir()?;
		let head = self.head()?;
		let index = read_index(self.git(), self.algorithm())?;
		Ok(WorkingTreeSnapshot::new(self, head, index))
	}

	/// A snapshot of a commit's tree, for `--rev`. `revision` is
	/// resolved like [`GitRepository::resolve`].
	///
	/// # Errors
	///
	/// Fails like [`GitRepository::resolve`], and when the commit's tree
	/// cannot be read completely.
	pub fn commit_snapshot(
		&self,
		revision: &str,
	) -> Result<CommitSnapshot<'_>, BackendError> {
		let commit = self.resolve(revision)?;
		CommitSnapshot::new(self, commit)
	}
}

#[cfg(test)]
mod tests {
	use super::crlf_to_lf;

	#[test]
	fn crlf_to_lf_keeps_lone_carriage_returns() {
		assert_eq!(crlf_to_lf(b"a\r\nb\rc\r\n\r\n"), b"a\nb\rc\n\n");
		assert_eq!(crlf_to_lf(b"\r"), b"\r");
		assert_eq!(crlf_to_lf(b""), b"");
	}
}
