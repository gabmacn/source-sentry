//! Paths that differ only in letter case: possible collisions among tracked
//! paths, and the known spellings of a path that was written in another case.

use std::collections::{BTreeMap, BTreeSet};

use super::{Diagnostic, DiagnosticKind, Location};
use crate::model::RepoPath;

/// A name, or a whole path, with its letter case removed by Unicode
/// lowercasing. Two that fold alike differ only in letter case.
fn folded(name: &str) -> String {
	name.to_lowercase()
}

/// The paths among `known` that differ from `path` only in letter case, in a
/// directory name or in the file name, sorted. None when `known` holds `path`
/// itself, which is then spelled as it is known.
///
/// Every path in `known` is folded, so this is for explaining a refusal that
/// is already certain. Paths are always matched by their exact case.
#[must_use]
pub fn case_variants<'a>(
	path: &RepoPath,
	known: impl IntoIterator<Item = &'a RepoPath>,
) -> Vec<RepoPath> {
	let wanted = folded(path.as_str());
	let mut variants = BTreeSet::new();
	for candidate in known {
		if candidate == path {
			return Vec::new();
		}
		if folded(candidate.as_str()) == wanted {
			variants.insert(candidate.clone());
		}
	}

	variants.into_iter().collect()
}

/// Reports every set of tracked files or directories, in one directory,
/// whose names have the same Unicode lowercase spelling. Those names may
/// collide on case-insensitive filesystems, whose case rules can differ.
///
/// Directories are compared as well as files, and only siblings are
/// compared: `Docs/a.md` and `docs/a.md` are reported once, as the
/// directories `Docs` and `docs`. Case is folded with Unicode lowercasing.
pub(super) fn collisions(
	tracked: &BTreeSet<RepoPath>,
	diagnostics: &mut Vec<Diagnostic>,
) {
	let mut entries = BTreeSet::new();
	for path in tracked {
		let mut current = Some(path.clone());
		while let Some(entry) = current.filter(|entry| !entry.is_root()) {
			current = entry.parent();
			if !entries.insert(entry) {
				// Its ancestors are in already.
				break;
			}
		}
	}
	let mut siblings: BTreeMap<(RepoPath, String), Vec<RepoPath>> =
		BTreeMap::new();
	for entry in entries {
		let parent = entry.parent().unwrap_or(RepoPath::ROOT);
		let folded = folded(entry.file_name().unwrap_or_default());
		siblings.entry((parent, folded)).or_default().push(entry);
	}
	for group in siblings.into_values() {
		let [first, rest @ ..] = group.as_slice() else {
			continue;
		};
		if rest.is_empty() {
			continue;
		}
		let names: Vec<String> =
			group.iter().map(|entry| format!("`{entry}`")).collect();
		diagnostics.push(
			Diagnostic::new(
				DiagnosticKind::CaseCollision,
				Location::file(first.clone()),
				format!(
					"{} have the same Unicode lowercase spelling and may collide \
					 on a case-insensitive filesystem. Rename all but one to make \
					 the paths portable",
					names.join(" and ")
				),
			)
			.with_related(rest.iter().cloned().map(Location::file).collect()),
		);
	}
}
