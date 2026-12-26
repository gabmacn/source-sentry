//! Adding sources and settings to a declaration that already exists.

use super::super::MutateError;
use super::super::declare::resolved_pattern;
use super::super::edits::Edits;
use super::super::repo::{Placed, Repo};
use super::super::settings::dropped_classes;
use super::declaration::declaration;
use super::register::patterns_of;
use super::{Pending, TrackRequest};
use crate::claims::Claim;
use crate::config::ConfigSet;
use crate::model::{
	CadenceSetting, Declaration, DocumentId, RepoPath, Schedule, SourceDecl,
	resolve_project_source,
};
use crate::ports::Snapshot;

/// Plans adding `request`'s sources, classes, owners, schedule and url to
/// the declaration of `claim`, where it is.
///
/// Reviews and attestations are kept, and the new sources are unattested,
/// so the document is stale until they are reviewed. Classes and owners are
/// added once each. A grace, cadence or reread schedule replaces only what
/// it names.
///
/// # Errors
///
/// Fails as registration does for the new values, with
/// [`MutateError::DuplicateSource`] for a source already declared, and with
/// [`MutateError::Sealed`] for a record. An on-file declaration that other
/// documents read is extended like any other, as `attest` writes to it.
pub(super) fn extend<S: Snapshot>(
	repo: &Repo<'_, S>,
	configs: &ConfigSet,
	edits: &mut Edits,
	request: &TrackRequest,
	claim: &Claim,
) -> Result<Pending, MutateError> {
	let document = &request.document;
	repo.refuse_errors(document, &[])?;
	if claim.is_sealed() {
		return Err(MutateError::Sealed {
			document: document.clone(),
		});
	}
	let placed = Placed::of(claim)?;
	let addition = declaration(repo, configs, request)?;
	let new_patterns = patterns_of(&addition.sources);
	let mut declaration = claim.declaration.clone();
	add(
		&repo.inventory.project,
		document,
		&mut declaration,
		addition,
	)?;
	let declared_in = claim.location();
	let dropped_classes = dropped_classes(
		configs,
		&placed,
		&declared_in,
		&claim.declaration,
		&declaration,
	);
	edits.place(repo, &placed, Some(declaration))?;
	Ok(Pending {
		inherited: None,
		placed,
		declared_in,
		created: false,
		extended: true,
		dropped_classes,
		new_patterns,
	})
}

/// Adds sources and settings with the same rules for extension and succession.
/// Duplicate sources are refused; classes and owners are added once, and
/// grace, cadence and reread replace only the fields supplied.
pub(super) fn add(
	project: &RepoPath,
	document: &DocumentId,
	declaration: &mut Declaration,
	addition: Declaration,
) -> Result<(), MutateError> {
	for source in addition.sources {
		if let Some(first) = declaration
			.sources
			.iter()
			.find(|existing| same_source(project, document, existing, &source))
		{
			let (first, pattern) = match first {
				SourceDecl::Path(path) => (path.path.clone(), false),
				SourceDecl::Pattern(pattern) => (pattern.pattern.clone(), true),
			};
			return Err(MutateError::DuplicateSource {
				document: document.clone(),
				first,
				declared: match &source {
					SourceDecl::Path(path) => path.path.clone(),
					SourceDecl::Pattern(pattern) => pattern.pattern.clone(),
				},
				pattern,
			});
		}
		declaration.sources.push(source);
	}
	for class in addition.classes {
		if !declaration.classes.contains(&class) {
			declaration.classes.push(class);
		}
	}
	for owner in addition.owners {
		if !declaration.owners.contains(&owner) {
			declaration.owners.push(owner);
		}
	}
	if let Some(added) = addition.schedule {
		let schedule = declaration.schedule.get_or_insert(Schedule {
			cadence: CadenceSetting::Inherit,
			grace: None,
			reread: CadenceSetting::Inherit,
		});
		if added.grace.is_some() {
			schedule.grace = added.grace;
		}
		if !added.cadence.is_inherit() {
			schedule.cadence = added.cadence;
		}
		if !added.reread.is_inherit() {
			schedule.reread = added.reread;
		}
	}
	if addition.url.is_some() {
		declaration.url = addition.url;
	}
	Ok(())
}

/// Whether `existing` and `added` declare the same source of `document`:
/// paths that resolve to the same file, or patterns that are the same
/// pattern once each is resolved from the document.
fn same_source(
	project: &RepoPath,
	document: &DocumentId,
	existing: &SourceDecl,
	added: &SourceDecl,
) -> bool {
	let local = match document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	};
	let resolve =
		|declared: &str| resolve_project_source(project, local, declared).ok();
	match (existing, added) {
		(SourceDecl::Path(existing), SourceDecl::Path(added)) => {
			resolve(&existing.path).is_some()
				&& resolve(&existing.path) == resolve(&added.path)
		}
		(SourceDecl::Pattern(existing), SourceDecl::Pattern(added)) => {
			resolved_pattern(project, local, &existing.pattern)
				== resolved_pattern(project, local, &added.pattern)
		}
		_ => false,
	}
}
