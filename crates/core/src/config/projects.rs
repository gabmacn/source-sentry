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
	let parent = path.parent()?;
	if path.file_name() == Some(name) && parent.file_name() == Some(DIR_NAME) {
		parent.parent()
	} else {
		None
	}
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
