//! `retire`: replacing a lockfile entry with a tombstone.

use jiff::Timestamp;

use super::edits::Edits;
use super::repo::{
	LockfileEntry, Placed, Repo, checked_reviewer, lockfile_path,
	remote_lockfile_path,
};
use super::verify::verify;
use super::{MutateError, Planned};
use crate::claims::{Claim, DiagnosticKind, Inventory, Presence};
use crate::model::{DocumentId, ObjectId, RepoPath, Retired, Review};
use crate::ports::{Refusal, Snapshot};

/// What to retire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetireRequest {
	/// The document: a local or a remote lockfile entry.
	pub document: DocumentId,
	/// Who retires it, which the CLI passes in as it does for `attest`.
	pub by: Option<String>,
	/// When, which is truncated to the second.
	pub at: Timestamp,
}

/// What retiring records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetireSummary {
	/// The retired document.
	pub document: DocumentId,
	/// The lockfile that holds the tombstone.
	pub lockfile: RepoPath,
	/// The tombstone, which keeps the seal, completion and rename chain.
	pub tombstone: Retired,
	/// The record's current canonical oid, when it differs from the seal.
	pub broken_seal_oid: Option<ObjectId>,
	/// Why the record could not be compared with its seal, if it has one.
	pub seal_comparison_failure: Option<SealComparisonFailure>,
}

/// Why a retirement plan could not compare a record with its seal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SealComparisonFailure {
	/// The record is absent from the snapshot.
	Missing,
	/// The backend refused to compute a canonical oid for the record.
	Refused {
		/// The record's path, for rendering the reason.
		path: RepoPath,
		/// Why the backend computed no oid.
		reason: Refusal,
	},
	/// The backend failed while computing the record's oid.
	Backend(String),
}

/// The errors about the document that retiring resolves, because it removes
/// the entry that has them: a listed document that is missing (the remedy
/// that discovery suggests), and problems with its sources and classes.
const TOLERATED: &[DiagnosticKind] = &[
	DiagnosticKind::MissingDocument,
	DiagnosticKind::MissingRecord,
	DiagnosticKind::MissingSource,
	DiagnosticKind::InvalidSourcePath,
	DiagnosticKind::InvalidPattern,
	DiagnosticKind::SelfDependency,
	DiagnosticKind::UndeclaredClass,
	DiagnosticKind::DependencyCycle,
];

/// Plans retiring a document: its lockfile entry moves from `documents` to
/// `retired`, keeping its seal, completion and rename chain alongside
/// earlier tombstones.
/// A broken or unverifiable seal is reported in the summary and can be retired.
/// Local and remote lockfiles work alike. The document itself is not touched;
/// deleting it is a separate change.
///
/// # Errors
///
/// Refuses, planning nothing:
///
/// - an untracked or doubly claimed document;
/// - an on-file document ([`MutateError::OnFileRetire`]), which needs no
///   tombstone, because deleting the file removes its claim;
/// - a document with configuration or integrity errors other than those
///   retiring resolves: being missing, and problems with its sources or
///   classes;
/// - the living head of a `living` series ([`MutateError::RetireLivingHead`]),
///   naming the config that defines the series;
/// - an invalid name for who retires it.
///
/// Fails when the backend cannot plan or verify the lockfile write.
pub fn retire<S: Snapshot>(
	snapshot: &S,
	inventory: &Inventory,
	request: &RetireRequest,
) -> Result<Planned<RetireSummary>, MutateError> {
	let repo = Repo::new(snapshot, inventory)?;
	let by = checked_reviewer(request.by.as_deref())?;
	let claim = repo.claim(&request.document)?;
	let Placed::Lockfile(entry) = Placed::of(claim)? else {
		return Err(MutateError::OnFileRetire {
			document: claim.document.clone(),
		});
	};
	repo.refuse_errors(&claim.document, TOLERATED)?;
	if let DocumentId::Local(path) = &claim.document
		&& let Some(series) = repo.living_head(path)
	{
		return Err(MutateError::RetireLivingHead {
			document: claim.document.clone(),
			series: series.series.name.clone(),
			config: series.series.origin.file().cloned(),
		});
	}

	let (broken_seal_oid, seal_comparison_failure) = compare_seal(&repo, claim)?;

	let tombstone = Retired {
		retired: Review::new(request.at, by),
		seal: claim.declaration.seal.clone(),
		completed: claim.declaration.completed.clone(),
		renamed: (!claim.declaration.renamed.is_empty())
			.then(|| claim.declaration.renamed.clone()),
	};

	let mut edits = Edits::default();
	let lockfile = match &entry {
		LockfileEntry::Local { path, directory } => {
			let lockfile = edits.local(&repo, directory)?;
			lockfile.documents.remove(path);
			insert_tombstone(
				lockfile.retired.entry(path.clone()).or_default(),
				tombstone.clone(),
			);
			lockfile_path(directory)
		}
		LockfileEntry::Remote {
			identity,
			project,
			owner,
		} => {
			let lockfile = edits.remote(&repo, project, owner)?;
			lockfile.documents.remove(identity);
			insert_tombstone(
				lockfile.retired.entry(identity.clone()).or_default(),
				tombstone.clone(),
			);
			remote_lockfile_path(project, owner)?
		}
	};
	let plan = edits.finish(&repo)?;
	verify(&repo, &plan)?;
	Ok(Planned {
		plan,
		summary: RetireSummary {
			document: claim.document.clone(),
			lockfile,
			tombstone,
			broken_seal_oid,
			seal_comparison_failure,
		},
	})
}

/// Inspects the record for the preview. Retirement writes only the lockfile,
/// so failure to hash the record does not prevent planning the write.
fn compare_seal<S: Snapshot>(
	repo: &Repo<'_, S>,
	claim: &Claim,
) -> Result<(Option<ObjectId>, Option<SealComparisonFailure>), MutateError> {
	let (DocumentId::Local(path), Some(seal)) =
		(&claim.document, &claim.declaration.seal)
	else {
		return Ok((None, None));
	};
	if claim.presence == Presence::Missing {
		return Ok((None, Some(SealComparisonFailure::Missing)));
	}

	let failure = match repo.oid(path) {
		Ok(actual) => return Ok(((actual != seal.oid).then_some(actual), None)),
		Err(MutateError::NotCanonical { path, reason }) => {
			SealComparisonFailure::Refused { path, reason }
		}
		Err(MutateError::Backend(error)) => {
			SealComparisonFailure::Backend(format!("{error}: {}", error.source))
		}
		Err(error) => return Err(error),
	};
	Ok((None, Some(failure)))
}

/// Adds a tombstone in retirement order, after existing equal instants.
/// A clock that moves backwards cannot make the written list invalid.
fn insert_tombstone(tombstones: &mut Vec<Retired>, tombstone: Retired) {
	let index = tombstones
		.partition_point(|previous| previous.retired.at <= tombstone.retired.at);
	tombstones.insert(index, tombstone);
}
