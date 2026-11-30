//! Collecting a command's changes to lockfiles and frontmatter, and turning
//! them into a [`WritePlan`].
//!
//! A command loads each file it changes once, edits it in memory, and calls
//! [`Edits::finish`], which writes every changed file through its adapter,
//! parses the bytes back, deletes the lockfiles the change empties, and
//! records each file's current canonical oid and the hash of the bytes it
//! was read as.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use super::MutateError;
use super::repo::{Placement, Repo, lockfile_path, remote_lockfile_path};
use crate::adapters::frontmatter;
use crate::adapters::lockfile::{LocalLockfile, RemoteLockfile};
use crate::claims::Claim;
use crate::model::{Declaration, DocumentId, RepoPath};
use crate::ports::{
	BytesHash, PlannedDelete, PlannedWrite, Precondition, Snapshot, WritePlan,
};

/// A lockfile held in memory, as the snapshot holds it and as edited.
#[derive(Debug)]
struct Loaded<T> {
	/// The lockfile as the snapshot holds it, with the hash of the bytes it
	/// was parsed from, or `None` when it does not exist yet.
	original: Option<(T, BytesHash)>,
	/// The lockfile as edited.
	current: T,
}

/// What [`Edits::finish`] does with one lockfile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
	/// Nothing: the lockfile is unchanged, or it is new and empty.
	Keep,
	/// Write it.
	Write,
	/// Delete it, because the change left it with no documents and no
	/// tombstones. It holds the hash of the bytes the lockfile was read as.
	Delete(BytesHash),
}

impl<T: PartialEq> Loaded<T> {
	/// What becomes of the lockfile, given whether it is now `empty`.
	fn fate(&self, empty: bool) -> Fate {
		match &self.original {
			Some((original, _)) if *original == self.current => Fate::Keep,
			Some((_, read)) if empty => Fate::Delete(*read),
			None if empty => Fate::Keep,
			Some(_) | None => Fate::Write,
		}
	}
}

/// The files one command changes, held in memory until
/// [`Edits::finish`].
#[derive(Debug, Default)]
pub(super) struct Edits {
	/// Local lockfiles, by directory.
	locals: BTreeMap<RepoPath, Loaded<LocalLockfile>>,
	/// Remote owner lockfiles, by owner.
	remotes: BTreeMap<(RepoPath, String), Loaded<RemoteLockfile>>,
	/// On-file declarations, by document: the new declaration, or `None`
	/// to remove the `source-sentry` key.
	documents: BTreeMap<RepoPath, Option<Declaration>>,
	/// Former paths of carried frontmatter, whose old spellings must be
	/// validated at their original location before replacement.
	former_documents: BTreeMap<RepoPath, RepoPath>,
}

impl Edits {
	/// The local lockfile of `directory`: as the snapshot holds it, or empty
	/// when it does not exist yet.
	///
	/// # Errors
	///
	/// Fails when the snapshot cannot read the lockfile, and with
	/// [`MutateError::InvalidLockfile`] when it does not parse, since a
	/// lockfile that cannot be read is never rewritten.
	pub(super) fn local<S: Snapshot>(
		&mut self,
		repo: &Repo<'_, S>,
		directory: &RepoPath,
	) -> Result<&mut LocalLockfile, MutateError> {
		match self.locals.entry(directory.clone()) {
			Entry::Occupied(entry) => Ok(&mut entry.into_mut().current),
			Entry::Vacant(entry) => {
				let path = lockfile_path(directory);
				let original = if repo.tracked.contains(&path) {
					let bytes = repo.snapshot.read(&path)?;
					let lockfile = LocalLockfile::parse_in_project(
						&crate::config::project_of(&repo.inventory.projects, directory),
						directory,
						&bytes,
					)
					.map_err(|error| MutateError::InvalidLockfile { path, error })?;
					Some((lockfile, BytesHash::of(&bytes)))
				} else {
					None
				};
				let current = original.as_ref().map_or_else(
					|| LocalLockfile::new(directory.clone()),
					|(lockfile, _)| lockfile.clone(),
				);
				Ok(&mut entry.insert(Loaded { original, current }).current)
			}
		}
	}

	/// The owner lockfile of `owner`: as the snapshot holds it, or empty when
	/// it does not exist yet.
	///
	/// # Errors
	///
	/// Fails as [`Edits::local`] does, and with
	/// [`MutateError::InvalidOwnerName`] when `owner` cannot name a file.
	pub(super) fn remote<S: Snapshot>(
		&mut self,
		repo: &Repo<'_, S>,
		project: &RepoPath,
		owner: &str,
	) -> Result<&mut RemoteLockfile, MutateError> {
		match self.remotes.entry((project.clone(), owner.to_owned())) {
			Entry::Occupied(entry) => Ok(&mut entry.into_mut().current),
			Entry::Vacant(entry) => {
				let path = remote_lockfile_path(project, owner)?;
				let original = if repo.tracked.contains(&path) {
					let bytes = repo.snapshot.read(&path)?;
					let lockfile = RemoteLockfile::parse_in_project(project, &bytes)
						.map_err(|error| MutateError::InvalidLockfile { path, error })?;
					Some((lockfile, BytesHash::of(&bytes)))
				} else {
					None
				};
				let current = original
					.as_ref()
					.map(|(lockfile, _)| lockfile.clone())
					.unwrap_or_default();
				Ok(&mut entry.insert(Loaded { original, current }).current)
			}
		}
	}

	/// Sets the on-file declaration of `document`, or removes it with
	/// `None`.
	pub(super) fn frontmatter(
		&mut self,
		document: &RepoPath,
		declaration: Option<Declaration>,
	) {
		self.documents.insert(document.clone(), declaration);
	}

	/// Rewrites frontmatter that travelled from `old` to `new`, validating
	/// the existing source spellings against their original directory.
	pub(super) fn renamed_frontmatter(
		&mut self,
		old: &RepoPath,
		new: &RepoPath,
		declaration: Declaration,
	) {
		self.former_documents.insert(new.clone(), old.clone());
		self.frontmatter(new, Some(declaration));
	}

	/// Sets the declaration of `document` at `placement`, or removes it with
	/// `None`. A lockfile entry that is removed leaves no tombstone.
	///
	/// # Errors
	///
	/// Fails as [`Edits::local`] and [`Edits::remote`] do, and with
	/// [`MutateError::TargetMismatch`] when the placement does not fit the
	/// document's kind.
	pub(super) fn place<S: Snapshot>(
		&mut self,
		repo: &Repo<'_, S>,
		document: &DocumentId,
		placement: &Placement,
		declaration: Option<Declaration>,
	) -> Result<(), MutateError> {
		match (document, placement) {
			(DocumentId::Local(path), Placement::OnFile) => {
				self.frontmatter(path, declaration);
			}
			(DocumentId::Local(path), Placement::Lockfile { directory }) => {
				let documents = &mut self.local(repo, directory)?.documents;
				match declaration {
					Some(declaration) => {
						documents.insert(path.clone(), declaration);
					}
					None => {
						documents.remove(path);
					}
				}
			}
			(DocumentId::Remote(identity), Placement::Remote { project, owner }) => {
				let documents = &mut self.remote(repo, project, owner)?.documents;
				match declaration {
					Some(declaration) => {
						documents.insert(identity.clone(), declaration);
					}
					None => {
						documents.remove(identity);
					}
				}
			}
			(document, placement) => {
				return Err(MutateError::TargetMismatch {
					document: document.clone(),
					target: placement.into(),
				});
			}
		}
		Ok(())
	}

	/// Replaces `claim`'s declaration where it lives, or removes it with
	/// `None`.
	///
	/// # Errors
	///
	/// Fails as [`Edits::place`] does.
	pub(super) fn set<S: Snapshot>(
		&mut self,
		repo: &Repo<'_, S>,
		claim: &Claim,
		declaration: Option<Declaration>,
	) -> Result<(), MutateError> {
		self.place(repo, &claim.document, &Placement::of(claim), declaration)
	}

	/// Writes every changed file and returns the plan, sorted by path.
	///
	/// - A changed lockfile is written with its adapter's `to_bytes` and
	///   parsed back. One that the change leaves with no documents and no
	///   tombstones is deleted instead, and a new one that would be empty is
	///   never created.
	/// - A document's frontmatter is rewritten with [`frontmatter::write`] and
	///   must read back as the planned declaration.
	/// - A file whose contents would not change is left out.
	///
	/// Each written file that the snapshot tracks expects its current
	/// canonical oid, and a new file expects to be absent. Each deleted file
	/// expects its current canonical oid. Each written or deleted file that
	/// exists also carries the hash of the bytes it was read as, the read
	/// its new contents were computed from.
	///
	/// # Errors
	///
	/// Fails with [`MutateError::InvalidLockfile`] or
	/// [`MutateError::InvalidFrontmatter`] when a file cannot be written, with
	/// [`MutateError::RoundTrip`] when it would not read back as planned, with
	/// [`MutateError::NotCanonical`] when a changed or deleted file has no
	/// canonical oid, and when the backend fails.
	pub(super) fn finish<S: Snapshot>(
		self,
		repo: &Repo<'_, S>,
	) -> Result<WritePlan, MutateError> {
		let mut files: BTreeMap<RepoPath, Vec<u8>> = BTreeMap::new();
		let mut deleted: Vec<(RepoPath, BytesHash)> = Vec::new();
		// The hash of the bytes of each existing file to write, as read for
		// computing its new contents.
		let mut read: BTreeMap<RepoPath, BytesHash> = BTreeMap::new();
		for (directory, loaded) in self.locals {
			let path = lockfile_path(&directory);
			let lockfile = &loaded.current;
			let empty = lockfile.documents.is_empty() && lockfile.retired.is_empty();
			match loaded.fate(empty) {
				Fate::Keep => {}
				Fate::Write => {
					let bytes = write_local(
						&crate::config::project_of(&repo.inventory.projects, &path),
						&path,
						lockfile,
					)?;
					if let Some((_, hash)) = loaded.original {
						read.insert(path.clone(), hash);
					}
					files.insert(path, bytes);
				}
				Fate::Delete(hash) => deleted.push((path, hash)),
			}
		}
		for ((project, owner), loaded) in self.remotes {
			let path = remote_lockfile_path(&project, &owner)?;
			let lockfile = &loaded.current;
			let empty = lockfile.documents.is_empty() && lockfile.retired.is_empty();
			match loaded.fate(empty) {
				Fate::Keep => {}
				Fate::Write => {
					let bytes = write_remote(&project, &path, lockfile)?;
					if let Some((_, hash)) = loaded.original {
						read.insert(path.clone(), hash);
					}
					files.insert(path, bytes);
				}
				Fate::Delete(hash) => deleted.push((path, hash)),
			}
		}
		for (document, declaration) in self.documents {
			let original = repo.snapshot.read(&document)?;
			let previous = self.former_documents.get(&document).unwrap_or(&document);
			let bytes = write_frontmatter(
				&crate::config::project_of(&repo.inventory.projects, previous),
				&crate::config::project_of(&repo.inventory.projects, &document),
				previous,
				&document,
				&original,
				declaration.as_ref(),
			)?;
			if bytes != original {
				read.insert(document.clone(), BytesHash::of(&original));
				files.insert(document, bytes);
			}
		}

		let mut preconditions = preconditions(repo, &files, &read)?;
		deleted.sort_by(|(left, _), (right, _)| left.cmp(right));
		let deleted_paths: Vec<RepoPath> =
			deleted.iter().map(|(path, _)| path.clone()).collect();
		let deleted_oids = repo.oids(&deleted_paths)?;
		Ok(WritePlan {
			writes: files
				.into_iter()
				.map(|(path, contents)| PlannedWrite {
					precondition: preconditions
						.remove(&path)
						.unwrap_or(Precondition::Absent),
					path,
					contents,
				})
				.collect(),
			deletes: deleted
				.into_iter()
				.zip(deleted_oids)
				.map(|((path, read_hash), expected)| PlannedDelete {
					path,
					expected,
					read_hash,
				})
				.collect(),
		})
	}
}

/// The precondition of each file in `files` that the snapshot tracks: its
/// current canonical oid, and the hash in `read` of the bytes its new
/// contents were computed from. A file left out must not exist yet.
///
/// # Errors
///
/// Fails as [`Repo::oids`] does.
fn preconditions<S: Snapshot>(
	repo: &Repo<'_, S>,
	files: &BTreeMap<RepoPath, Vec<u8>>,
	read: &BTreeMap<RepoPath, BytesHash>,
) -> Result<BTreeMap<RepoPath, Precondition>, MutateError> {
	// Each tracked file to write was read: a lockfile is read exactly when it
	// is tracked, and a document always is.
	let existing: Vec<(RepoPath, BytesHash)> = files
		.keys()
		.filter(|path| repo.tracked.contains(*path))
		.filter_map(|path| Some((path.clone(), *read.get(path)?)))
		.collect();
	let paths: Vec<RepoPath> =
		existing.iter().map(|(path, _)| path.clone()).collect();
	let oids = repo.oids(&paths)?;

	Ok(
		existing
			.into_iter()
			.zip(oids)
			.map(|((path, read_hash), expected)| {
				let precondition = Precondition::Present {
					expected,
					read_hash,
				};
				(path, precondition)
			})
			.collect(),
	)
}

/// The canonical bytes of a local lockfile, parsed back.
fn write_local(
	project: &RepoPath,
	path: &RepoPath,
	lockfile: &LocalLockfile,
) -> Result<Vec<u8>, MutateError> {
	let invalid = |error| MutateError::InvalidLockfile {
		path: path.clone(),
		error,
	};
	let bytes = lockfile.to_bytes_in_project(project).map_err(invalid)?;
	let reread =
		LocalLockfile::parse_in_project(project, &lockfile.directory, &bytes)
			.map_err(invalid)?;
	round_tripped(path, bytes, &lockfile.canonical(), &reread)
}

/// The canonical bytes of a remote owner lockfile, parsed back.
fn write_remote(
	project: &RepoPath,
	path: &RepoPath,
	lockfile: &RemoteLockfile,
) -> Result<Vec<u8>, MutateError> {
	let invalid = |error| MutateError::InvalidLockfile {
		path: path.clone(),
		error,
	};
	let bytes = lockfile.to_bytes_in_project(project).map_err(invalid)?;
	let reread =
		RemoteLockfile::parse_in_project(project, &bytes).map_err(invalid)?;
	round_tripped(path, bytes, &lockfile.canonical(), &reread)
}

/// `bytes`, the lockfile written to `path`, when `reread`, parsed back from
/// them, equals `written` in every value, not only in its keys. `written` is
/// the lockfile in the canonical form that writing gives it.
///
/// # Errors
///
/// Fails with [`MutateError::RoundTrip`] when the two differ.
pub(super) fn round_tripped<T: PartialEq>(
	path: &RepoPath,
	bytes: Vec<u8>,
	written: &T,
	reread: &T,
) -> Result<Vec<u8>, MutateError> {
	if written == reread {
		Ok(bytes)
	} else {
		Err(MutateError::RoundTrip { path: path.clone() })
	}
}

/// `original` with its declaration replaced by `declaration`, which must
/// read back unchanged.
fn write_frontmatter(
	previous_project: &RepoPath,
	project: &RepoPath,
	previous: &RepoPath,
	document: &RepoPath,
	original: &[u8],
	declaration: Option<&Declaration>,
) -> Result<Vec<u8>, MutateError> {
	let invalid = |error| MutateError::InvalidFrontmatter {
		document: document.clone(),
		error,
	};
	let bytes = match declaration {
		Some(declaration) if previous != document => {
			frontmatter::write_in_projects(
				previous_project,
				project,
				previous,
				document,
				original,
				Some(declaration),
			)
		}
		_ => frontmatter::write_in_projects(
			project,
			project,
			document,
			document,
			original,
			declaration,
		),
	}
	.map_err(invalid)?;
	let reread =
		frontmatter::read_in_project(project, document, &bytes).map_err(invalid)?;
	if reread.as_ref() == declaration {
		Ok(bytes)
	} else {
		Err(MutateError::RoundTrip {
			path: document.clone(),
		})
	}
}
