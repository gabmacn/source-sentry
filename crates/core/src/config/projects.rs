//! Project markers and nearest-project ownership within one repository.

use std::collections::BTreeSet;

use crate::model::RepoPath;
use crate::{CONFIG_NAME, DIR_NAME};

/// The project roots among tracked paths, including the repository root.
#[must_use]
pub fn project_roots(paths: &[RepoPath]) -> BTreeSet<RepoPath> {
	let mut roots = BTreeSet::from([RepoPath::ROOT]);
	roots.extend(paths.iter().filter_map(project_marker));
	roots
}

/// The project root marked by a project config at `path`.
pub(super) fn project_marker(path: &RepoPath) -> Option<RepoPath> {
	root_marked_by(path, CONFIG_NAME)
}

/// The directory whose `.source-sentry/` holds `path`, when `path` is the
/// file `name` directly inside it.
pub(super) fn root_marked_by(path: &RepoPath, name: &str) -> Option<RepoPath> {
	if path.file_name() != Some(name) {
		return None;
	}
	let parent = path.parent()?;
	if parent.file_name() == Some(DIR_NAME) {
		parent.parent()
	} else {
		None
	}
}

/// Reject paths outside the project before looking for a nearer marker.
/// Most paths belong to siblings when checking many projects together.
pub(super) fn owns(
	roots: &BTreeSet<RepoPath>,
	project: &RepoPath,
	path: &RepoPath,
) -> bool {
	path.starts_with(project) && project_of(roots, path) == *project
}

/// The nearest project containing `path`; roots always include the repository.
#[must_use]
pub fn project_of(roots: &BTreeSet<RepoPath>, path: &RepoPath) -> RepoPath {
	roots
		.iter()
		.filter(|root| path.starts_with(root))
		.max_by_key(|root| root.components().count())
		.cloned()
		.unwrap_or(RepoPath::ROOT)
}
