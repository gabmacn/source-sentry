//! Unclaimed files: eligible files inside a root that nothing claims.

use std::collections::BTreeSet;

use super::{Claim, Directories, Inventory, Unclaimed, is_source_sentry_file};
use crate::config::{ConfigSet, RootStatus};
use crate::model::{DocumentId, RepoPath};

impl Inventory {
	/// The first eligible document in `paths` whose registration would
	/// normally create a documentation root. These are suggestions for a
	/// project without roots, never candidates for automatic registration.
	/// The caller can offer paths outside the index separately. Only
	/// `track` can validate a registration against the actual snapshot.
	pub fn first_root_document<'a>(
		&self,
		configs: &ConfigSet,
		paths: impl IntoIterator<Item = &'a RepoPath>,
	) -> Option<&'a RepoPath> {
		let mut directories = Directories::new(configs);
		paths.into_iter().find(|path| {
			!is_source_sentry_file(path)
				&& configs.owns(path)
				&& directories.of(path).eligibility(path).is_eligible()
				&& path.parent().is_some_and(|parent| {
					matches!(
						configs.root_status(&parent),
						RootStatus::DirectoryConfig | RootStatus::NotRoot
					)
				})
				&& self.lockfile_for(path).is_none()
				&& !self.claims.iter().any(|claim| {
					matches!(&claim.document, DocumentId::Local(file) if file == *path)
				})
		})
	}
}

/// Every tracked file that is unclaimed, sorted by path.
///
/// A file is unclaimed when all of the following hold:
///
/// - a root's scan covers it: the nearest root above it is
///   [`ConfigSet::root_of`], so a scan stops where a nested root begins and
///   continues through a directory with `root: false`;
/// - it is eligible as a document under its directory's settings
///   (`include` minus `ignore`);
/// - no declaration anywhere claims it, valid or not, so a path that only a
///   tombstone names counts once it exists again;
/// - it is not Source Sentry's own: not under `.source-sentry/`, and not a
///   lockfile or a directory config.
///
/// Remote documents have no path, so they are never unclaimed.
pub(super) fn scan(
	tracked: &BTreeSet<RepoPath>,
	claims: &[Claim],
	configs: &ConfigSet,
	directories: &mut Directories<'_>,
) -> Vec<Unclaimed> {
	let claimed: BTreeSet<&RepoPath> = claims
		.iter()
		.filter_map(|claim| match &claim.document {
			DocumentId::Local(path) => Some(path),
			DocumentId::Remote(_) => None,
		})
		.collect();
	let mut unclaimed = Vec::new();
	for path in tracked {
		if is_source_sentry_file(path) || claimed.contains(path) {
			continue;
		}
		let Some(root) = configs.root_of(path) else {
			continue;
		};
		if directories.of(path).eligibility(path).is_eligible() {
			unclaimed.push(Unclaimed {
				inherit_from: None,
				path: path.clone(),
				root,
			});
		}
	}
	unclaimed
}
