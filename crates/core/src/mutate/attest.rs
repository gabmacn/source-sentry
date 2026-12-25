//! `attest`: recording that a person reviewed a document against its
//! sources.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;

use super::expectation::{Expectation, compare};
use super::repo::{Repo, checked_reviewer};
use super::select::{Observed, SourceState, observe};
use super::verify::verify;
use super::{MutateError, Planned, Selection, edits::Edits};
use crate::claims::{
	Attestation, Claim, DiagnosticKind, Inventory, Location, ResolvedSource,
};
use crate::model::{
	Declaration, DocumentId, Lifecycle, Member, ObjectId, RepoPath, Review,
	SourceDecl, resolve_source,
};
use crate::ports::{Canonical, Snapshot};

/// Which selected files receive the review. Both modes check the entire
/// selection, including unchanged files and pattern membership.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttestMode {
	/// Review the changes since each file's last attestation.
	#[default]
	Changes,
	/// Confirm every selected source again, even at the same version.
	Reconfirm,
}

impl AttestMode {
	/// Whether this file takes the current review, including a removal
	/// acknowledged through its pattern.
	#[must_use]
	pub fn reviews(self, entry: &AttestedEntry) -> bool {
		self == Self::Reconfirm || entry.previous != entry.recorded
	}
}

/// What to attest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttestRequest {
	/// The document.
	pub document: DocumentId,
	/// The sources to attest.
	pub selection: Selection,
	/// The expectations the reviewer approved, usually from `diff`. When
	/// given, the snapshot must match them exactly for the selection,
	/// pattern membership included. When `None`, the current state is
	/// recorded.
	pub expectations: Option<Vec<Expectation>>,
	/// The reviewer's name: `--reviewer`, or else the name git's
	/// configuration holds, which the CLI passes in. `None` records an
	/// unknown reviewer.
	pub reviewer: Option<String>,
	/// The instant of the review, which is truncated to the second.
	pub at: Timestamp,
	/// Whether the whole document was reread, which alone updates the
	/// document's own `reviewed`.
	pub reread: bool,
}

/// What an attestation records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttestSummary {
	/// The document.
	pub document: DocumentId,
	/// Where its declaration is written.
	pub declared_in: Location,
	/// Each selected source, including unchanged ones, in declared order.
	pub sources: Vec<AttestedSource>,
	/// The expectations the attestation binds: every file of the selection
	/// and every acknowledged removal, sorted by path.
	pub expectations: Vec<Expectation>,
	/// The review supplied for this operation. Unchanged files keep their
	/// previous reviews unless explicitly reconfirmed.
	pub review: Review,
	/// Whether the document's own `reviewed` was updated.
	pub reread: bool,
	/// The completion recorded for a `living` series entry, when this
	/// attestation completes it.
	pub completed: Option<Review>,
	/// The state to recheck after approval when this is a living entry that
	/// has yet to complete.
	pub completion_check: Option<CompletionCheck>,
}

/// One attested source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttestedSource {
	/// The path or pattern, as declared.
	pub declared: String,
	/// Whether it is a pattern.
	pub pattern: bool,
	/// Its files: the path of a path source, or every current and former
	/// member of a pattern, sorted by path.
	pub entries: Vec<AttestedEntry>,
}

/// One file of an attested source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttestedEntry {
	/// The file.
	pub path: RepoPath,
	/// The oid attested before, or `None` when it was never attested.
	pub previous: Option<ObjectId>,
	/// The oid recorded now, or `None` for a member that left its pattern
	/// and is dropped.
	pub recorded: Option<ObjectId>,
}

/// The errors about the document that `attest` handles itself: a missing
/// source refuses only when it is selected.
const TOLERATED: &[DiagnosticKind] = &[DiagnosticKind::MissingSource];

/// Plans a review of the changes since the previous attestation.
///
/// For each selected path source, records its current canonical oid. For
/// each selected pattern, replaces its members with the files it matches now
/// and their oids, so additions are recorded and removals dropped. A new
/// or changed file gets the new review. An unchanged file keeps its own,
/// independently for each source that cites it. A pattern gets the new
/// review if its membership or a member's oid changed, even when its last
/// member left. To review unchanged sources too, use [`attest_with_mode`]
/// with [`AttestMode::Reconfirm`]. Only `reread` updates the document's
/// own `reviewed`.
/// When the document is an entry of a `living` series, has no `completed`
/// yet, and every source is attested at
/// its current oid once this attestation is recorded, `completed` is set to
/// the same review. An unselected pattern that matches nothing, has no
/// members and was never reviewed withholds completion, as it would refuse
/// an attestation of every source.
///
/// An on-file declaration is rewritten in the document's frontmatter, and a
/// lockfile entry in its lockfile.
///
/// # Errors
///
/// Refuses, planning nothing:
///
/// - when the document is untracked, claimed twice, or has configuration or
///   integrity errors other than a missing source that is not selected;
/// - for a sealed record ([`MutateError::Sealed`]), since `attest` never
///   seals or reseals;
/// - for an invalid reviewer name;
/// - when the selection names no source or an unknown one, or includes a
///   missing path source;
/// - for a selected pattern with no review or attested members that matches
///   nothing ([`MutateError::UnattestedEmptyPattern`]);
/// - for a file without a canonical oid;
/// - when git lists a selected source, or a current or attested member of a
///   selected pattern, as unmerged ([`MutateError::UnmergedSources`]);
/// - when the selection is empty and `reread` is not set
///   ([`MutateError::NothingToAttest`]);
/// - when expectations are given and the snapshot differs from them in any
///   way ([`MutateError::ExpectationMismatch`]);
/// - when the result would not be valid, as [`super`] describes, and when
///   the backend fails.
pub fn attest<S: Snapshot>(
	snapshot: &S,
	inventory: &Inventory,
	request: &AttestRequest,
) -> Result<Planned<AttestSummary>, MutateError> {
	attest_with_mode(snapshot, inventory, request, AttestMode::Changes)
}

/// Plans an attestation with an explicit choice of which reviews to renew.
/// Selection, expectations, completion and rereading work as in [`attest`].
///
/// # Errors
///
/// Refuses under the same conditions as [`attest`].
pub fn attest_with_mode<S: Snapshot>(
	snapshot: &S,
	inventory: &Inventory,
	request: &AttestRequest,
	mode: AttestMode,
) -> Result<Planned<AttestSummary>, MutateError> {
	let repo = Repo::new(snapshot, inventory)?;
	let reviewer = checked_reviewer(request.reviewer.as_deref())?;
	let claim = repo.claim(&request.document)?;
	if claim.is_sealed() {
		return Err(MutateError::Sealed {
			document: claim.document.clone(),
		});
	}
	repo.refuse_errors(&claim.document, TOLERATED)?;
	let observed = observe(&repo, claim, &request.selection)?;
	refuse_unmerged_sources(&repo, claim, &observed)?;
	let expectations = observed.expectations();
	if let Some(given) = &request.expectations {
		let mismatches = compare(&expectations, given);
		if !mismatches.is_empty() {
			return Err(MutateError::ExpectationMismatch {
				document: claim.document.clone(),
				mismatches,
			});
		}
	}

	refuse_new_empty_patterns(claim, &observed)?;
	if observed.sources.is_empty() && !request.reread {
		return Err(MutateError::NothingToAttest {
			document: claim.document.clone(),
		});
	}

	let review = Review::new(request.at, reviewer);
	let mut declaration = claim.declaration.clone();
	let sources = record(
		&inventory.project,
		claim,
		&observed,
		&review,
		mode,
		&mut declaration,
	);
	if request.reread {
		declaration.reviewed = Some(review.clone());
	}
	let selected = observed.sources.iter().map(|source| source.index).collect();
	let completion_check = CompletionCheck::capture(&repo, claim, selected)?;
	let completed = completion_check
		.as_ref()
		.is_some_and(CompletionCheck::completes)
		.then(|| review.clone());
	if let Some(completed) = &completed {
		declaration.completed = Some(completed.clone());
	}

	let mut edits = Edits::default();
	// Even re-emitting the same frontmatter could change its formatting.
	if declaration != claim.declaration {
		edits.set(&repo, claim, Some(declaration))?;
	}
	let plan = edits.finish(&repo)?;
	verify(&repo, &plan)?;
	Ok(Planned {
		plan,
		summary: AttestSummary {
			document: claim.document.clone(),
			declared_in: claim.location(),
			sources,
			expectations,
			review,
			reread: request.reread,
			completed,
			completion_check,
		},
	})
}

/// Refuses a selection with a file in a merge conflict whose resolution is
/// not staged. A member that has left its pattern counts too: git may still
/// list it as unmerged after it was deleted from disk.
fn refuse_unmerged_sources<S: Snapshot>(
	repo: &Repo<'_, S>,
	claim: &Claim,
	observed: &Observed,
) -> Result<(), MutateError> {
	let files: BTreeSet<&RepoPath> = observed
		.sources
		.iter()
		.flat_map(|source| source.state.files())
		.collect();
	let mut paths = Vec::new();
	for file in files {
		if repo.snapshot.is_unmerged(file)? {
			paths.push(file.clone());
		}
	}

	if paths.is_empty() {
		Ok(())
	} else {
		Err(MutateError::UnmergedSources {
			document: claim.document.clone(),
			paths,
		})
	}
}

/// Refuses a selected pattern that was never attested and matches nothing.
/// A pattern whose members have all gone is an ordinary change.
fn refuse_new_empty_patterns(
	claim: &Claim,
	observed: &Observed,
) -> Result<(), MutateError> {
	for source in &observed.sources {
		if let SourceState::Pattern { matches, members } = &source.state
			&& is_unrecorded_empty_pattern(
				claim,
				source.index,
				matches.is_empty(),
				members.is_empty(),
			) {
			return Err(MutateError::UnattestedEmptyPattern {
				document: claim.document.clone(),
				pattern: source.declared.clone(),
			});
		}
	}
	Ok(())
}

/// Whether the source at `index` is a pattern that was never recorded and
/// matches nothing: it has no members and no review of its own. Attesting it
/// is refused, and while it stays unselected it keeps a `living` series entry
/// from completing.
fn is_unrecorded_empty_pattern(
	claim: &Claim,
	index: usize,
	matches_nothing: bool,
	has_no_members: bool,
) -> bool {
	matches_nothing
		&& has_no_members
		&& !matches!(
			claim.declaration.sources.get(index),
			Some(SourceDecl::Pattern(pattern)) if pattern.reviewed.is_some()
		)
}

/// Records the observed state of each selected source in `declaration`, and
/// describes what changed.
fn record(
	project: &RepoPath,
	claim: &Claim,
	observed: &Observed,
	review: &Review,
	mode: AttestMode,
	declaration: &mut Declaration,
) -> Vec<AttestedSource> {
	let document = match &claim.document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	};
	observed
		.sources
		.iter()
		.filter_map(|source| {
			let entries =
				match (&source.state, declaration.sources.get_mut(source.index)?) {
					(
						SourceState::Path {
							path,
							attestation,
							current,
						},
						SourceDecl::Path(declared),
					) => {
						let entry = AttestedEntry {
							path: path.clone(),
							previous: attestation.as_ref().map(|old| old.oid.clone()),
							recorded: Some(current.clone()),
						};
						if mode.reviews(&entry) {
							declared.attestation = Some(Attestation {
								oid: current.clone(),
								reviewed: review.clone(),
							});
						}
						vec![entry]
					}
					(
						SourceState::Pattern { matches, members },
						SourceDecl::Pattern(declared),
					) => {
						let entries = pattern_entries(matches, members);
						// An already reviewed empty pattern can also be reconfirmed.
						if mode == AttestMode::Reconfirm
							|| entries.iter().any(|entry| mode.reviews(entry))
						{
							declared.reviewed = Some(review.clone());
							declared.members =
								current_members(&entries, members, review, mode, |path| {
									member_spelling(project, document, &declared.pattern, path)
								});
						}
						entries
					}
					// Discovery resolves each declared source as what it is
					// declared as, so the kinds always agree.
					(SourceState::Path { .. }, SourceDecl::Pattern(_))
					| (SourceState::Pattern { .. }, SourceDecl::Path(_)) => return None,
				};
			Some(AttestedSource {
				declared: source.declared.clone(),
				pattern: matches!(source.state, SourceState::Pattern { .. }),
				entries,
			})
		})
		.collect()
}

/// Rebuilds a changed pattern from the same entries the preview describes.
/// Reviews belong to this declaration, even when other sources overlap it.
fn current_members(
	entries: &[AttestedEntry],
	members: &BTreeMap<RepoPath, Attestation>,
	review: &Review,
	mode: AttestMode,
	spelling: impl Fn(&RepoPath) -> String,
) -> Vec<Member> {
	entries
		.iter()
		.filter_map(|entry| {
			let oid = entry.recorded.as_ref()?;
			let reviewed = members
				.get(&entry.path)
				.filter(|_| !mode.reviews(entry))
				.map_or(review, |old| &old.reviewed);
			Some(Member {
				oid: oid.clone(),
				path: spelling(&entry.path),
				reviewed: reviewed.clone(),
			})
		})
		.collect()
}

/// Every current and former member of a pattern, with its old and new oid.
fn pattern_entries(
	matches: &BTreeMap<RepoPath, ObjectId>,
	members: &BTreeMap<RepoPath, Attestation>,
) -> Vec<AttestedEntry> {
	let paths: BTreeSet<&RepoPath> =
		matches.keys().chain(members.keys()).collect();
	paths
		.into_iter()
		.map(|path| AttestedEntry {
			path: path.clone(),
			previous: members.get(path).map(|old| old.oid.clone()),
			recorded: matches.get(path).cloned(),
		})
		.collect()
}

/// How a member of `pattern` is written.
///
/// A member of a `/`-rooted pattern, or of a remote document's pattern, is
/// written from the repository root, such as `/db/0001.sql`. A member of a
/// relative pattern is written relative to the document, climbing with `../`
/// where needed, so that it reads like the pattern it belongs to.
fn member_spelling(
	project: &RepoPath,
	document: Option<&RepoPath>,
	pattern: &str,
	member: &RepoPath,
) -> String {
	let rooted = if pattern.starts_with(":/") {
		format!(":/{}", member.as_str())
	} else if let Some(relative) = member.strip_prefix(project) {
		format!("/{relative}")
	} else {
		format!(":/{}", member.as_str())
	};
	let Some(document) = document else {
		return rooted;
	};
	if pattern.starts_with('/') || pattern.starts_with(":/") {
		return rooted;
	}
	let directory = document.parent().unwrap_or(RepoPath::ROOT);
	let base: Vec<&str> = directory.components().collect();
	let target: Vec<&str> = member.components().collect();
	let shared = base
		.iter()
		.zip(&target)
		.take_while(|(left, right)| left == right)
		.count();
	let mut parts: Vec<&str> = vec![".."; base.len() - shared];
	parts.extend(&target[shared..]);
	let relative = parts.join("/");
	if resolve_source(document, &relative).is_ok_and(|path| &path == member) {
		relative
	} else {
		rooted
	}
}

/// The retained sources and completion decision of a living-series plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionCheck {
	document: DocumentId,
	handled: BTreeSet<usize>,
	state: CompletionState,
}

impl CompletionCheck {
	/// Captures the completion decision, assuming the operation attests or
	/// removes the original declaration indices in `handled`.
	pub(super) fn capture<S: Snapshot>(
		repo: &Repo<'_, S>,
		claim: &Claim,
		handled: BTreeSet<usize>,
	) -> Result<Option<Self>, MutateError> {
		Ok(completion_state(repo, claim, &handled)?.map(|state| Self {
			document: claim.document.clone(),
			handled,
			state,
		}))
	}

	/// Whether the approved operation would give the entry its first
	/// completion marker.
	pub(super) fn completes(&self) -> bool {
		self.state.completes
	}

	/// Recomputes the completion decision with a fresh snapshot and its
	/// inventory. The decision, per-source membership and canonical state
	/// must all agree with the preview, even when it showed no completion.
	/// The write plan still guards the bytes of the approved declaration.
	/// # Errors
	/// Fails when the backend cannot read the retained sources.
	pub fn still_matches<S: Snapshot>(
		&self,
		snapshot: &S,
		inventory: &Inventory,
	) -> Result<bool, MutateError> {
		let mut claims = inventory.claims_of(&self.document);
		let (Some(claim), None) = (claims.next(), claims.next()) else {
			return Ok(false);
		};
		let repo = Repo::new(snapshot, inventory)?;
		Ok(
			completion_state(&repo, claim, &self.handled)?.as_ref()
				== Some(&self.state),
		)
	}
}

/// The decision and the source inputs it rests on. Canonical values are
/// stored once per file, even when several sources cover it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CompletionState {
	sources: Vec<ResolvedSource>,
	canonical: BTreeMap<RepoPath, Canonical>,
	completes: bool,
}

/// Evaluates a pending living entry after the caller attests or removes
/// `handled`. A pattern must attest every current match and still needs
/// review evidence when empty.
fn completion_state<S: Snapshot>(
	repo: &Repo<'_, S>,
	claim: &Claim,
	handled: &BTreeSet<usize>,
) -> Result<Option<CompletionState>, MutateError> {
	if claim.declaration.completed.is_some() || claim.is_sealed() {
		return Ok(None);
	}
	let DocumentId::Local(path) = &claim.document else {
		return Ok(None);
	};
	let living = repo
		.inventory
		.series_of(path)
		.is_some_and(|(series, _)| series.series.lifecycle == Lifecycle::Living);
	if !living {
		return Ok(None);
	}

	let sources: Vec<_> = claim
		.sources
		.iter()
		.filter(|source| !handled.contains(&source.index()))
		.cloned()
		.collect();
	let mut files = BTreeSet::new();
	for source in &sources {
		match source {
			ResolvedSource::Path(source) if source.exists => {
				files.insert(source.path.clone());
			}
			ResolvedSource::Pattern(source) => {
				files.extend(source.matches.iter().flatten().cloned());
			}
			ResolvedSource::Path(_) => {}
		}
	}
	let files: Vec<RepoPath> = files.into_iter().collect();
	let values = repo.canonical(&files)?;
	let canonical = files.into_iter().zip(values).collect();

	// A source that discovery could not resolve can never count as attested.
	let completes = sources.len() + handled.len()
		== claim.declaration.sources.len()
		&& sources
			.iter()
			.all(|source| is_fresh(claim, source, &canonical));
	Ok(Some(CompletionState {
		sources,
		canonical,
		completes,
	}))
}

/// Whether an unselected source is attested at its current oid. A pattern
/// that matches nothing and was never recorded is not.
fn is_fresh(
	claim: &Claim,
	source: &ResolvedSource,
	current: &BTreeMap<RepoPath, Canonical>,
) -> bool {
	let attested = |path: &RepoPath, attestation: Option<&Attestation>| {
		matches!(
			(current.get(path), attestation),
			(Some(Canonical::Oid(oid)), Some(attestation)) if *oid == attestation.oid
		)
	};
	match source {
		ResolvedSource::Path(source) => {
			attested(&source.path, source.attestation.as_ref())
		}
		ResolvedSource::Pattern(source) => {
			source.matches.as_ref().is_some_and(|matches| {
				!is_unrecorded_empty_pattern(
					claim,
					source.index,
					matches.is_empty(),
					source.members.is_empty(),
				) && matches.iter().eq(source.members.keys())
					&& matches
						.iter()
						.all(|path| attested(path, source.members.get(path)))
			})
		}
	}
}
