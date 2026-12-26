//! `untrack`: removing declared sources from a document's declaration.

use std::collections::BTreeSet;

use jiff::Timestamp;

use super::attest::CompletionCheck;
use super::declare::SourceSpec;
use super::edits::Edits;
use super::repo::{Placement, Repo, checked_reviewer};
use super::verify::verify;
use super::{MutateError, Planned};
use crate::claims::{
	Claim, DiagnosticKind, Inventory, Location, ResolvedSource, case_variants,
};
use crate::model::{
	Declaration, DocumentId, RepoPath, Review, SourceDecl, resolve_project_source,
};
use crate::ports::Snapshot;

/// What to remove.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrackRequest {
	/// The document whose declaration loses sources.
	pub document: DocumentId,
	/// The sources to remove, written as they would be given to `track`: a
	/// path matches the declared path that resolves to the same file, and a
	/// pattern matches the pattern written alike.
	pub sources: Vec<SourceSpec>,
	/// When the removal is recorded, used if it completes a living entry.
	pub at: Timestamp,
	/// The recorder of a series completion, when known.
	pub recorder: Option<String>,
}

/// What `untrack` changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrackSummary {
	/// The document.
	pub document: DocumentId,
	/// Where its declaration lives.
	pub placement: Placement,
	/// The file and field of the declaration.
	pub declared_in: Location,
	/// The sources removed, with the attestations they carried.
	pub removed: Vec<SourceDecl>,
	/// The declaration that remains.
	pub declaration: Declaration,
	/// Whether the removal completes a living-series entry.
	pub completed: bool,
	/// The state to recheck after approval when removal can complete a
	/// living entry.
	pub completion_check: Option<CompletionCheck>,
}

/// The errors about the document that removing sources can resolve: a
/// declared source that is missing or invalid, and the cycles a source
/// creates.
const TOLERATED: &[DiagnosticKind] = &[
	DiagnosticKind::MissingSource,
	DiagnosticKind::InvalidSourcePath,
	DiagnosticKind::LockfileSource,
	DiagnosticKind::InvalidPattern,
	DiagnosticKind::SelfDependency,
	DiagnosticKind::DependencyCycle,
];

/// Plans removing sources from a document's declaration, where it is. The
/// remaining sources keep their attestations, and the document keeps its
/// review. Removing a whole document is `retire`'s job, or deleting its
/// file's frontmatter key.
///
/// # Errors
///
/// Refuses, planning nothing:
///
/// - an untracked or doubly claimed document;
/// - a sealed record ([`MutateError::Sealed`]), whose sources are frozen;
/// - a document with configuration or integrity errors other than those
///   removing a source can resolve;
/// - a source that the declaration does not have
///   ([`MutateError::SourceNotDeclared`]);
/// - a declared source named more than once, in any spelling
///   ([`MutateError::RepeatedSource`]);
/// - a change that would introduce another configuration or integrity
///   error.
///
/// Fails when the backend fails.
pub fn untrack<S: Snapshot>(
	snapshot: &S,
	inventory: &Inventory,
	request: &UntrackRequest,
) -> Result<Planned<UntrackSummary>, MutateError> {
	let repo = Repo::new(snapshot, inventory)?;
	let claim = repo.claim(&request.document)?;
	repo.refuse_errors(&claim.document, TOLERATED)?;
	if claim.is_sealed() {
		return Err(MutateError::Sealed {
			document: claim.document.clone(),
		});
	}

	let declared = &claim.declaration.sources;
	let mut removed = Vec::with_capacity(request.sources.len());
	let mut removed_indices = BTreeSet::new();
	for spec in &request.sources {
		let (index, source) = declared
			.iter()
			.enumerate()
			.find(|(_, source)| {
				names(&inventory.project, &claim.document, source, spec)
			})
			.ok_or_else(|| MutateError::SourceNotDeclared {
				document: claim.document.clone(),
				declared: match spec {
					SourceSpec::Path(path) | SourceSpec::Pattern(path) => path.clone(),
				},
				spellings: declared_spellings(&inventory.project, claim, spec),
			})?;
		if !removed_indices.insert(index) {
			return Err(MutateError::RepeatedSource {
				document: claim.document.clone(),
				declared: source.declared().to_owned(),
			});
		}
		removed.push(source.clone());
	}

	let mut declaration = claim.declaration.clone();
	declaration.sources = declared
		.iter()
		.enumerate()
		.filter(|(index, _)| !removed_indices.contains(index))
		.map(|(_, source)| source.clone())
		.collect();

	let completion_check = if !removed_indices.is_empty()
		&& (!declaration.sources.is_empty() || declaration.reviewed.is_some())
	{
		CompletionCheck::capture(&repo, claim, removed_indices)?
	} else {
		None
	};
	let completed = completion_check
		.as_ref()
		.is_some_and(CompletionCheck::completes);
	if completed {
		let recorder = checked_reviewer(request.recorder.as_deref())?;
		declaration.completed = Some(Review::new(request.at, recorder));
	}

	let placement = Placement::of(claim);
	let mut edits = Edits::default();
	edits.set(&repo, claim, Some(declaration.clone()))?;
	let plan = edits.finish(&repo)?;
	verify(&repo, &plan)?;
	Ok(Planned {
		plan,
		summary: UntrackSummary {
			document: claim.document.clone(),
			placement,
			declared_in: claim.location(),
			removed,
			declaration,
			completed,
			completion_check,
		},
	})
}

/// The source files of `claim` that differ only in letter case from the path
/// that `spec` names, for a refusal of it; none for a pattern.
fn declared_spellings(
	project: &RepoPath,
	claim: &Claim,
	spec: &SourceSpec,
) -> Vec<RepoPath> {
	let SourceSpec::Path(spec) = spec else {
		return Vec::new();
	};
	let document = match &claim.document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	};
	let Ok(path) = resolve_project_source(project, document, spec) else {
		return Vec::new();
	};
	let declared = claim.sources.iter().filter_map(|source| match source {
		ResolvedSource::Path(source) => Some(&source.path),
		ResolvedSource::Pattern(_) => None,
	});

	case_variants(&path, declared)
}

/// Whether `spec` names the declared `source` of `document`.
fn names(
	project: &RepoPath,
	document: &DocumentId,
	source: &SourceDecl,
	spec: &SourceSpec,
) -> bool {
	let resolve = |declared: &str| {
		resolve_project_source(
			project,
			match document {
				DocumentId::Local(path) => Some(path),
				DocumentId::Remote(_) => None,
			},
			declared,
		)
		.ok()
	};
	match (source, spec) {
		(SourceDecl::Path(source), SourceSpec::Path(spec)) => {
			resolve(spec).is_some() && resolve(&source.path) == resolve(spec)
		}
		(SourceDecl::Pattern(source), SourceSpec::Pattern(spec)) => {
			&source.pattern == spec
		}
		_ => false,
	}
}
