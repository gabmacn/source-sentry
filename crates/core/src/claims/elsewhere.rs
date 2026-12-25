//! Remote identities that other projects' owner lockfiles track or retire.

use std::collections::{BTreeMap, BTreeSet};

use super::read::{self, lockfile_kind};
use super::{Location, LockfileKind, in_tool_directory};
use crate::config::{ConfigSet, project_of};
use crate::model::{DocumentId, RepoPath};
use crate::ports::{BackendError, Snapshot};

/// Declaration and retirement sites in other projects' owner lockfiles.
#[derive(Default)]
pub(super) struct RemoteSites {
	/// Live claims, indexed by remote identity.
	pub(super) claims: BTreeMap<DocumentId, BTreeSet<Location>>,
	/// Tombstone locations, indexed by remote identity.
	pub(super) tombstones: BTreeMap<DocumentId, BTreeSet<Location>>,
}

/// The project and the owner whose lockfile `path` is, or `None` when it is
/// no owner lockfile. The owner is the file's name as written, valid or not.
pub(crate) fn owner_lockfile(
	projects: &BTreeSet<RepoPath>,
	path: &RepoPath,
) -> Option<(RepoPath, String)> {
	if !in_tool_directory(path) {
		return None;
	}

	let project = project_of(projects, path);
	let relative = path.strip_prefix(&project).unwrap_or(path.as_str());
	match lockfile_kind(&RepoPath::new(relative).ok()?)? {
		LockfileKind::Remote { owner } => Some((project, owner)),
		LockfileKind::Local { .. } => None,
	}
}

/// Reads the owner lockfiles of every project but the one `configs`
/// governs, and returns each identity's live and retired locations.
///
/// Only the identities matter here, so nothing else of those projects is
/// read, and none of their configs. An owner lockfile that does not parse
/// is passed over without a diagnostic: it is that project's fault, which
/// its own check reports, and a fault of another project never reaches this
/// one's report.
///
/// # Errors
///
/// Fails when the snapshot cannot read an owner lockfile.
pub(super) fn read<S: Snapshot>(
	snapshot: &S,
	configs: &ConfigSet,
	tracked: &BTreeSet<RepoPath>,
) -> Result<RemoteSites, BackendError> {
	let mut owners: BTreeMap<RepoPath, Vec<RepoPath>> = BTreeMap::new();
	for path in tracked {
		if let Some((project, _)) = owner_lockfile(configs.projects(), path)
			&& &project != configs.project()
		{
			owners.entry(project).or_default().push(path.clone());
		}
	}

	let mut elsewhere = RemoteSites::default();
	for (project, paths) in owners {
		let mut found = read::Found::default();
		read::lockfiles(
			snapshot,
			&paths,
			tracked,
			&project,
			&mut found,
			&mut Vec::new(),
		)?;
		for claim in found.claims {
			let location = claim.location();
			elsewhere
				.claims
				.entry(claim.document)
				.or_default()
				.insert(location);
		}
		for tombstone in found.tombstones {
			let location = tombstone.location_of(tombstone.field.clone());
			elsewhere
				.tombstones
				.entry(tombstone.document)
				.or_default()
				.insert(location);
		}
	}
	Ok(elsewhere)
}
