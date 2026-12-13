//! Declarations left in enclosing lockfiles when a new project appears.

use std::collections::BTreeSet;

use super::{Claim, Diagnostic, DiagnosticKind, Location, LockfileKind, read};
use crate::LOCKFILE_NAME;
use crate::config::{ConfigSet, project_of};
use crate::model::{DocumentId, RepoPath, directory};
use crate::ports::{BackendError, Snapshot};

/// Reports a stranded declaration with the lockfile that should receive
/// it, or the project root when the move would create a lockfile.
pub(super) fn declaration(
	claim: &Claim,
	path: &RepoPath,
	tracked: &BTreeSet<RepoPath>,
	configs: &ConfigSet,
) -> Diagnostic {
	let project = project_of(configs.projects(), path);
	let nearest = destination(path, &project, tracked);
	let from = claim.declared_in.parent().unwrap_or(RepoPath::ROOT);
	let to = nearest
		.as_ref()
		.and_then(RepoPath::parent)
		.unwrap_or(project);

	Diagnostic::new(
		DiagnosticKind::OutsideAuthority,
		claim.location(),
		format!(
			"`{path}` is declared outside its project. From the repository root, \
			 run `source-sentry track {path} --from lockfile:{} --to lockfile:{}` \
			 to move the declaration into its project",
			directory(&from),
			directory(&to)
		),
	)
	.with_related(nearest.into_iter().map(Location::file).collect())
	.about(claim.document.clone())
}

/// The nearest tracked local lockfile above `path` within its own project.
/// An enclosing project can find the destination without reading its
/// contents or importing any of that project's claims.
fn destination(
	path: &RepoPath,
	project: &RepoPath,
	tracked: &BTreeSet<RepoPath>,
) -> Option<RepoPath> {
	std::iter::successors(path.parent(), RepoPath::parent)
		.take_while(|directory| directory.starts_with(project))
		.filter_map(|directory| directory.join(LOCKFILE_NAME).ok())
		.find(|lockfile| {
			tracked.contains(lockfile)
				&& lockfile
					.strip_prefix(project)
					.and_then(|relative| RepoPath::new(relative).ok())
					.and_then(|relative| read::lockfile_kind(&relative))
					.is_some_and(|kind| matches!(kind, LockfileKind::Local { .. }))
		})
}

/// Reads only enclosing lockfiles that can contain this project's documents.
/// Unrelated outer entries stay outside this project's inventory. An
/// enclosing lockfile that does not parse could hide declarations of this
/// project's documents, so its diagnostic joins `diagnostics`.
pub(super) fn read<S: Snapshot>(
	snapshot: &S,
	configs: &ConfigSet,
	tracked: &BTreeSet<RepoPath>,
	found: &mut read::Found,
	diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), BackendError> {
	for path in tracked.iter().filter(|path| {
		path.file_name() == Some(LOCKFILE_NAME)
			&& !configs.owns(path)
			&& path
				.parent()
				.is_some_and(|directory| configs.project().starts_with(&directory))
	}) {
		let project = project_of(configs.projects(), path);
		let mut outer = read::Found::default();
		let mut problems = Vec::new();
		read::lockfiles(
			snapshot,
			std::slice::from_ref(path),
			tracked,
			&project,
			&mut outer,
			&mut problems,
		)?;
		if outer.lockfiles.iter().any(|lockfile| !lockfile.parsed) {
			diagnostics.extend(problems);
			continue;
		}
		outer.claims.retain(|claim| matches!(&claim.document, DocumentId::Local(path) if configs.owns(path)));
		outer.tombstones.retain(|tombstone| matches!(&tombstone.document, DocumentId::Local(path) if configs.owns(path)));
		if outer.claims.is_empty() && outer.tombstones.is_empty() {
			continue;
		}
		found.lockfiles.extend(outer.lockfiles);
		found.claims.extend(outer.claims);
		found.tombstones.extend(outer.tombstones);
	}
	Ok(())
}
