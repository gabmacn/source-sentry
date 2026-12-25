//! Choosing the local lockfile that lists a document, and moving authority
//! and tombstones between lockfiles when one is split or merged.

use std::collections::BTreeSet;

use super::super::MutateError;
use super::super::edits::Edits;
use super::super::repo::{Repo, lockfile_path};
use super::CarriedTombstone;
use crate::claims::{Mode, owner_lockfile};
use crate::model::{DocumentId, RepoPath, is_owner_name};
use crate::ports::Snapshot;

/// The directory of the local lockfile that will list `document`: `requested`,
/// which must contain the document, or else the nearest existing lockfile, or
/// else the document's own directory.
///
/// Only the nearest lockfile may list a document, so every lockfile between
/// the document and `requested` must be one that this change empties and
/// therefore deletes: at least one of its entries is among
/// `moving`, and all of them are. This is how a nested lockfile merges back
/// into its parent.
///
/// # Errors
///
/// Fails with [`MutateError::NotAnAncestor`]; with
/// [`MutateError::NearerLockfile`] for a lockfile in between that none of
/// `moving` leaves; and with [`MutateError::StrandedEntries`] for one that
/// would keep entries outside `moving`.
pub(in crate::mutate) fn lockfile_directory<S: Snapshot>(
	repo: &Repo<'_, S>,
	document: &RepoPath,
	requested: Option<&RepoPath>,
	moving: &BTreeSet<DocumentId>,
) -> Result<RepoPath, MutateError> {
	let project = crate::config::project_of(&repo.inventory.projects, document);
	if let Some(directory) = requested
		&& crate::config::project_of(&repo.inventory.projects, directory) != project
	{
		return Err(MutateError::OutsideProject {
			document: DocumentId::Local(document.clone()),
			project,
			destination: directory.clone(),
		});
	}
	let nearest = repo.nearest_lockfile(document);
	let Some(directory) = requested else {
		return Ok(
			nearest.unwrap_or_else(|| document.parent().unwrap_or(RepoPath::ROOT)),
		);
	};
	if directory == document || !document.starts_with(directory) {
		return Err(MutateError::NotAnAncestor {
			document: document.clone(),
			directory: directory.clone(),
		});
	}
	for between in repo.lockfiles_between(document, directory) {
		let lockfile = lockfile_path(&between);
		let (moved, kept): (Vec<DocumentId>, Vec<DocumentId>) = repo
			.entries_of(&lockfile)
			.into_iter()
			.partition(|entry| moving.contains(entry));
		if moved.is_empty() {
			return Err(MutateError::NearerLockfile {
				document: document.clone(),
				directory: directory.clone(),
				nearest: lockfile,
			});
		}
		if !kept.is_empty() {
			return Err(MutateError::StrandedEntries {
				lockfile,
				directory: between,
				documents: kept,
			});
		}
	}
	Ok(directory.clone())
}

/// The directory of the nearest existing lockfile whose authority covers
/// `path`, after checking that the lockfile can be read. One that cannot be
/// read may already list the documents below it, so none of them may be
/// declared elsewhere until it is corrected.
///
/// # Errors
///
/// Fails as [`Edits::local`] does.
pub(in crate::mutate) fn readable_nearest_lockfile<S: Snapshot>(
	repo: &Repo<'_, S>,
	edits: &mut Edits,
	path: &RepoPath,
) -> Result<Option<RepoPath>, MutateError> {
	let nearest = repo.nearest_lockfile(path);
	if let Some(directory) = &nearest {
		edits.local(repo, directory)?;
	}

	Ok(nearest)
}

/// Checks that every owner lockfile in the repository can be read. A remote
/// identity is declared in one of them at most, whichever project holds it,
/// so one that cannot be read may already list an identity that no other
/// does.
///
/// # Errors
///
/// Fails with [`MutateError::InvalidOwnerLockfileName`] for an owner lockfile
/// that discovery does not read because of its name, and as
/// [`Edits::remote`] does.
pub(super) fn readable_owner_lockfiles<S: Snapshot>(
	repo: &Repo<'_, S>,
	edits: &mut Edits,
) -> Result<(), MutateError> {
	for path in &repo.tracked {
		let Some((project, owner)) = owner_lockfile(&repo.inventory.projects, path)
		else {
			continue;
		};
		if !is_owner_name(&owner) {
			return Err(MutateError::InvalidOwnerLockfileName {
				path: path.clone(),
				owner,
			});
		}

		edits.remote(repo, &project, &owner)?;
	}

	Ok(())
}

/// Prepares the lockfile of `directory` to receive `document`, after
/// [`lockfile_directory`] chose it, and returns whether the plan creates it.
/// Authority moves between lockfiles in two cases:
///
/// - **Merging.** Each lockfile between `document` and `directory` is
///   emptied by the change and deleted, so its tombstones move
///   into the lockfile of `directory`.
/// - **Splitting.** A new lockfile takes authority over its directory's
///   subtree from the lockfile that held it. Every entry there must be among
///   `moving`, and every tombstone there moves into the new lockfile.
///
/// Each tombstone moved is recorded in `carried`.
///
/// # Errors
///
/// Fails with [`MutateError::StrandedEntries`] for entries outside
/// `moving`, with [`MutateError::TombstoneConflict`], and as
/// [`Edits::local`] does.
pub(in crate::mutate) fn prepare_lockfile<S: Snapshot>(
	repo: &Repo<'_, S>,
	edits: &mut Edits,
	document: &RepoPath,
	directory: &RepoPath,
	moving: &BTreeSet<DocumentId>,
	carried: &mut Vec<CarriedTombstone>,
) -> Result<bool, MutateError> {
	for between in repo.lockfiles_between(document, directory) {
		carry_tombstones(repo, edits, &between, directory, &between, carried)?;
	}
	let path = lockfile_path(directory);
	if repo.tracked.contains(&path) {
		return Ok(false);
	}
	let Some(parent) = readable_nearest_lockfile(repo, edits, &path)? else {
		return Ok(true);
	};
	let parent_path = lockfile_path(&parent);
	let below = |document: &DocumentId| match document {
		DocumentId::Local(document) => document.starts_with(directory),
		DocumentId::Remote(_) => false,
	};
	let stranded: Vec<DocumentId> = repo
		.inventory
		.claims
		.iter()
		.filter(|claim| {
			claim.mode == Mode::LocalLockfile
				&& claim.declared_in == parent_path
				&& below(&claim.document)
				&& !moving.contains(&claim.document)
		})
		.map(|claim| claim.document.clone())
		.collect();
	if !stranded.is_empty() {
		return Err(MutateError::StrandedEntries {
			lockfile: parent_path,
			directory: directory.clone(),
			documents: stranded,
		});
	}
	carry_tombstones(repo, edits, &parent, directory, directory, carried)?;
	Ok(true)
}

/// Moves every tombstone list at or below `below` from the lockfile of `from`
/// to the lockfile of `to`, recording each in `carried`. A tombstone that this
/// change has moved already is skipped.
///
/// # Errors
///
/// Fails with [`MutateError::TombstoneConflict`] when the lockfile of `to`
/// already holds a tombstone for the same document, and as [`Edits::local`]
/// does.
pub(in crate::mutate) fn carry_tombstones<S: Snapshot>(
	repo: &Repo<'_, S>,
	edits: &mut Edits,
	from: &RepoPath,
	to: &RepoPath,
	below: &RepoPath,
	carried: &mut Vec<CarriedTombstone>,
) -> Result<(), MutateError> {
	let from_path = lockfile_path(from);
	let to_path = lockfile_path(to);
	let retired: BTreeSet<RepoPath> = repo
		.inventory
		.tombstones
		.iter()
		.filter(|tombstone| tombstone.lockfile == from_path)
		.filter_map(|tombstone| match &tombstone.document {
			DocumentId::Local(document) if document.starts_with(below) => {
				Some(document.clone())
			}
			DocumentId::Local(_) | DocumentId::Remote(_) => None,
		})
		.collect();
	for document in retired {
		let Some(mut tombstones) =
			edits.local(repo, from)?.retired.remove(&document)
		else {
			continue;
		};
		let target = edits.local(repo, to)?;
		if target.retired.contains_key(&document) {
			return Err(MutateError::TombstoneConflict {
				document: DocumentId::Local(document),
				from: from_path,
				to: to_path,
			});
		}
		super::super::rename::sources::rebase_tombstone_renames(
			&mut tombstones,
			&document,
			&repo.inventory.projects,
			from,
			to,
		)?;
		target.retired.insert(document.clone(), tombstones);
		carried.push(CarriedTombstone {
			document: DocumentId::Local(document),
			from: from_path.clone(),
			to: to_path.clone(),
		});
	}
	Ok(())
}
