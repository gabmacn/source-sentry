//! Refusing to create a lockfile whose earlier entries would be lost.
//!
//! A lockfile that was deleted only from the working tree is absent from the
//! snapshot, while git's index still holds it. A command that then creates
//! it would replace the entries the index holds with its own. A move can
//! also delete a lockfile, when it takes the last entry away; the entries are
//! then declared elsewhere, and creating the lockfile again loses nothing.

use std::collections::BTreeSet;

use super::MutateError;
use super::repo::Repo;
use super::verify::dependency_inventory;
use crate::adapters::lockfile::{LocalLockfile, RemoteLockfile};
use crate::claims::Inventory;
use crate::config::project_of;
use crate::model::{
	DocumentId, Rename, RepoPath, Retired, resolve_project_source,
};
use crate::ports::Snapshot;

/// The entries of a lockfile as the index holds it.
struct Held {
	/// The documents it declares.
	documents: Vec<DocumentId>,
	/// The tombstones it holds.
	retired: Vec<(DocumentId, Retired)>,
}

/// Refuses to create the local lockfile `path` of `directory`, in `project`,
/// while the index holds it with entries that nothing else declares. The
/// snapshot must lack `path`.
///
/// # Errors
///
/// Fails with [`MutateError::LockfileDeleted`], with
/// [`MutateError::LockfileUnmerged`] when the index holds the lockfile in a
/// merge conflict, and when the backend fails.
pub(super) fn refuse_lost_local_entries<S: Snapshot>(
	repo: &Repo<'_, S>,
	project: &RepoPath,
	directory: &RepoPath,
	path: &RepoPath,
) -> Result<(), MutateError> {
	refuse_lost_entries(repo, path, |bytes| {
		let lockfile =
			LocalLockfile::parse_in_project(project, directory, bytes).ok()?;
		Some(Held {
			documents: lockfile
				.documents
				.into_keys()
				.map(DocumentId::Local)
				.collect(),
			retired: tombstones(lockfile.retired, DocumentId::Local),
		})
	})
}

/// Refuses to create the owner lockfile `path` of `project` as
/// [`refuse_lost_local_entries`] does.
///
/// # Errors
///
/// Fails as [`refuse_lost_local_entries`] does.
pub(super) fn refuse_lost_remote_entries<S: Snapshot>(
	repo: &Repo<'_, S>,
	project: &RepoPath,
	path: &RepoPath,
) -> Result<(), MutateError> {
	refuse_lost_entries(repo, path, |bytes| {
		let lockfile = RemoteLockfile::parse_in_project(project, bytes).ok()?;
		Some(Held {
			documents: lockfile
				.documents
				.into_keys()
				.map(DocumentId::Remote)
				.collect(),
			retired: tombstones(lockfile.retired, DocumentId::Remote),
		})
	})
}

/// Each tombstone of `retired`, with its document as `identify` names it.
fn tombstones<K>(
	retired: impl IntoIterator<Item = (K, Vec<Retired>)>,
	identify: impl Fn(K) -> DocumentId,
) -> Vec<(DocumentId, Retired)> {
	retired
		.into_iter()
		.flat_map(|(key, tombstones)| {
			let document = identify(key);
			tombstones
				.into_iter()
				.map(move |tombstone| (document.clone(), tombstone))
		})
		.collect()
}

/// Refuses to create `path` while the index holds entries there, read by
/// `parse`, that would be lost. Content that `parse` cannot read may hold
/// any entry, so it refuses too.
fn refuse_lost_entries<S: Snapshot>(
	repo: &Repo<'_, S>,
	path: &RepoPath,
	parse: impl FnOnce(&[u8]) -> Option<Held>,
) -> Result<(), MutateError> {
	if repo.snapshot.is_unmerged(path)? {
		return Err(MutateError::LockfileUnmerged { path: path.clone() });
	}

	// A path marked intent-to-add holds nothing that could be restored.
	let Some(bytes) = repo
		.snapshot
		.read_index(path)?
		.filter(|bytes| !bytes.is_empty())
	else {
		return Ok(());
	};

	let deleted = |documents| MutateError::LockfileDeleted {
		path: path.clone(),
		documents,
	};
	let Some(held) = parse(&bytes) else {
		return Err(deleted(Vec::new()));
	};

	// A rename can also have moved an entry to another project.
	let inventory = dependency_inventory(
		repo.snapshot,
		repo.inventory,
		&BTreeSet::from([repo.inventory.project.clone()]),
	)?;
	let lost = lost_documents(&inventory, &held);
	if lost.is_empty() {
		Ok(())
	} else {
		Err(deleted(lost.into_iter().collect()))
	}
}

/// The documents with an entry of `held` that `inventory` lacks.
///
/// A declaration is kept when the document is declared, when it was renamed
/// since, or when it was retired after the index took the lockfile. A
/// tombstone is kept when a lockfile still holds it.
fn lost_documents(inventory: &Inventory, held: &Held) -> BTreeSet<DocumentId> {
	let mut kept: BTreeSet<DocumentId> =
		inventory.elsewhere.keys().cloned().collect();
	for claim in &inventory.claims {
		kept.insert(claim.document.clone());
		kept.extend(former_paths(
			inventory,
			&claim.declared_in,
			&claim.declaration.renamed,
		));
	}

	let mut tombstoned = BTreeSet::new();
	for tombstone in &inventory.tombstones {
		let was_held = held.retired.iter().any(|(document, retired)| {
			document == &tombstone.document
				&& retired.retired == tombstone.retired.retired
		});
		if was_held {
			tombstoned.insert((
				&tombstone.document,
				tombstone.retired.retired.at,
				&tombstone.retired.retired.by,
			));
			continue;
		}

		kept.insert(tombstone.document.clone());
		kept.extend(former_paths(
			inventory,
			&tombstone.lockfile,
			tombstone.retired.renamed.as_deref().unwrap_or_default(),
		));
	}

	let documents = held
		.documents
		.iter()
		.filter(|document| !kept.contains(*document));
	let retired = held
		.retired
		.iter()
		.filter(|(document, retired)| {
			!tombstoned.contains(&(document, retired.retired.at, &retired.retired.by))
		})
		.map(|(document, _)| document);
	documents.chain(retired).cloned().collect()
}

/// The former paths in `renames`, a chain that `declared_in` records.
fn former_paths(
	inventory: &Inventory,
	declared_in: &RepoPath,
	renames: &[Rename],
) -> Vec<DocumentId> {
	let project = project_of(&inventory.projects, declared_in);
	renames
		.iter()
		.filter_map(|rename| {
			resolve_project_source(&project, None, &rename.from).ok()
		})
		.map(DocumentId::Local)
		.collect()
}
