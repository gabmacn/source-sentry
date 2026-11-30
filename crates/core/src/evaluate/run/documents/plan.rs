//! Planning a claim: its settings and schedule, a sealed record checked
//! against its seal, and the clocks a live document needs.

use std::collections::BTreeMap;

use super::super::clocks::Requests;
use super::super::hashing::Hashes;
use super::super::history::{Condition, Query, Site};
use super::super::model::{
	RecordCheck, RecordState, SourceReport, SourceState, Timing,
};
use super::super::scopes::Scopes;
use super::lineage::{Elsewhere, lineage, retired_lineage, sites};
use super::{Body, DeclaredClock, DocumentPlan, Pending};
use crate::claims::{
	Attestation, Claim, Diagnostic, DiagnosticKind, Inventory, Location,
	Presence, ResolvedPath, ResolvedPattern, ResolvedSource,
};
use crate::model::{Declaration, DocumentId, ObjectId, RepoPath, SourceDecl};

/// What planning reads and writes. Plans borrow from the inventory, for
/// `'i`, while the planner's other borrows last only as long as it does.
pub(in crate::evaluate::run) struct Planner<'i, 'm, 'c> {
	pub(in crate::evaluate::run) inventory: &'i Inventory,
	pub(in crate::evaluate::run) hashes: &'m Hashes,
	pub(in crate::evaluate::run) scopes: &'m mut Scopes<'c>,
	pub(in crate::evaluate::run) requests: &'m mut Requests,
	pub(in crate::evaluate::run) diagnostics: &'m mut Vec<Diagnostic>,
	/// The projects whose declarations are read for a source that the
	/// inventory does not track.
	pub(in crate::evaluate::run) elsewhere: &'m Elsewhere<'m>,
	/// Whether reread schedules are evaluated, which they are not for the
	/// documents another project cites.
	pub(in crate::evaluate::run) rereads: bool,
}

impl<'i> Planner<'i, '_, '_> {
	/// Plans `claim`: resolves its settings and schedule, checks a sealed
	/// record against its seal, and asks for every clock a live document
	/// needs.
	pub(in crate::evaluate::run) fn document(
		&mut self,
		claim: &'i Claim,
	) -> DocumentPlan<'i> {
		let (settings, scoped) = self.scopes.of_claim(claim);
		if let Some(seal) = &claim.declaration.seal {
			let check = self.record(claim, &seal.oid);
			return DocumentPlan {
				claim,
				settings,
				scoped,
				schedule: None,
				reread: None,
				body: Body::Record(check),
			};
		}
		let schedule = self.scopes.schedule(&settings);
		let reread = if self.rereads {
			self.scopes.reread(&settings)
		} else {
			None
		};
		let unattested = is_unattested(&claim.declaration);
		// A document never reread counts its reread schedule from its
		// declaration, as an unattested document counts its review.
		let never_reread = reread.is_some() && claim.declaration.reviewed.is_none();
		let sites = sites(claim, self.inventory, self.scopes);
		let declared = if unattested || never_reread {
			let slot = self.requests.start(Query {
				project: self.inventory.project.clone(),
				projects: self.inventory.projects.clone(),
				renamed: claim.declaration.renamed.clone(),
				document: claim.document.clone(),
				sites: sites.clone(),
				condition: Condition::Declared,
			});
			if unattested {
				DeclaredClock::Unattested(slot)
			} else {
				DeclaredClock::NeverReread(slot)
			}
		} else {
			DeclaredClock::Unneeded
		};
		let mut sources = Vec::new();
		for source in &claim.sources {
			match source {
				ResolvedSource::Path(source) => {
					sources.push(self.path(claim, source, &sites, unattested));
				}
				ResolvedSource::Pattern(source) => {
					self.pattern(claim, source, &sites, unattested, &mut sources);
				}
			}
		}
		DocumentPlan {
			claim,
			settings,
			scoped,
			schedule,
			reread,
			body: Body::Live { declared, sources },
		}
	}

	/// Checks a sealed record's canonical oid against its seal.
	fn record(&mut self, claim: &Claim, seal: &ObjectId) -> RecordCheck {
		let state = match (&claim.document, claim.presence) {
			(DocumentId::Local(path), Presence::Present) => {
				match self.hashes.oid(path) {
					Some(actual) if actual == seal => RecordState::Intact,
					Some(actual) => {
						self
							.diagnostics
							.push(broken_seal(claim, path, seal, actual));
						RecordState::Broken {
							actual: actual.clone(),
						}
					}
					None => RecordState::Unhashable,
				}
			}
			// A missing record has discovery's diagnostic; a remote document
			// cannot be sealed, as its lockfile rejects seals.
			(DocumentId::Local(_), Presence::Missing | Presence::Unknown)
			| (DocumentId::Remote(_), _) => RecordState::Missing,
		};
		RecordCheck {
			seal: seal.clone(),
			state,
		}
	}

	/// Plans a path source.
	fn path(
		&mut self,
		claim: &Claim,
		source: &ResolvedPath,
		sites: &[Site],
		unattested: bool,
	) -> Pending {
		let field = format!("{}.sources[{}].path", claim.field, source.index);
		let attested = source.attestation.as_ref().map(|found| found.oid.clone());
		let current = self.hashes.oid(&source.path).cloned();
		let (state, slot) = if !source.exists {
			(SourceState::Missing, None)
		} else if let Some(current) = &current {
			match &attested {
				Some(attested) if attested == current => (SourceState::Fresh, None),
				Some(attested) => {
					let lineage = self.lineage(&source.path);
					(
						SourceState::Drifted,
						Some(self.requests.drift(
							&source.path,
							attested,
							Some(current),
							lineage,
						)),
					)
				}
				None => (
					SourceState::Unattested,
					(!unattested).then(|| {
						self.requests.start(Query {
							project: self.inventory.project.clone(),
							projects: self.inventory.projects.clone(),
							renamed: claim.declaration.renamed.clone(),
							document: claim.document.clone(),
							sites: sites.to_vec(),
							condition: Condition::PathSource(source.path.clone()),
						})
					}),
				),
			}
		} else {
			(SourceState::Unhashable, None)
		};
		Pending {
			report: SourceReport {
				index: source.index,
				pattern: None,
				declared: declared(claim, source.index, source.path.as_str()),
				path: source.path.clone(),
				attested,
				current,
				state,
				timing: Timing::Idle,
			},
			slot,
			field,
		}
	}

	/// Plans each current match and attested member of a pattern source. A new
	/// match is an unattested source, whose clock starts where the pattern was
	/// declared and the file existed. A removed member is a change, searched
	/// as drift towards an absent path, so its deletion never resets the clock
	/// of an earlier change.
	fn pattern(
		&mut self,
		claim: &Claim,
		source: &ResolvedPattern,
		sites: &[Site],
		unattested: bool,
		sources: &mut Vec<Pending>,
	) {
		let field = format!("{}.sources[{}].pattern", claim.field, source.index);
		// Every current match, with its attestation if it has one, and every
		// attested member that no longer matches, by path.
		let mut paths: BTreeMap<&RepoPath, Membership<'_>> = source
			.matches
			.iter()
			.flatten()
			.map(|path| (path, Membership::Matched(source.members.get(path))))
			.collect();
		for (path, attestation) in &source.members {
			paths
				.entry(path)
				.or_insert(Membership::Removed(attestation));
		}
		for (path, membership) in paths {
			let (attestation, current) = match membership {
				Membership::Matched(attestation) => {
					(attestation, self.hashes.oid(path).cloned())
				}
				Membership::Removed(attestation) => (Some(attestation), None),
			};
			let attested = attestation.map(|found| found.oid.clone());
			let (state, slot) = match (membership, &attested, &current) {
				(Membership::Removed(found), _, _) => {
					let lineage = self.lineage(path);
					(
						SourceState::Removed,
						Some(self.requests.drift(path, &found.oid, None, lineage)),
					)
				}
				(Membership::Matched(_), _, None) => (SourceState::Unhashable, None),
				(Membership::Matched(_), Some(attested), Some(current))
					if attested == current =>
				{
					(SourceState::Fresh, None)
				}
				(Membership::Matched(_), Some(attested), Some(current)) => {
					let lineage = self.lineage(path);
					(
						SourceState::Drifted,
						Some(self.requests.drift(path, attested, Some(current), lineage)),
					)
				}
				(Membership::Matched(_), None, Some(_)) => (
					SourceState::Added,
					(!unattested).then(|| {
						self.requests.start(Query {
							project: self.inventory.project.clone(),
							projects: self.inventory.projects.clone(),
							renamed: claim.declaration.renamed.clone(),
							document: claim.document.clone(),
							sites: sites.to_vec(),
							condition: Condition::Pattern {
								pattern: source.glob.clone(),
								member: path.clone(),
							},
						})
					}),
				),
			};
			sources.push(Pending {
				report: SourceReport {
					index: source.index,
					pattern: Some(source.glob.clone()),
					declared: declared(claim, source.index, &source.glob),
					path: path.clone(),
					attested,
					current,
					state,
					timing: Timing::Idle,
				},
				slot,
				field: field.clone(),
			});
		}
	}

	/// The query that reads the declaration of the document at `path`, when
	/// it is a renamed or a retired document, so that a drift search follows
	/// it to its earlier paths. The document is looked up in the evaluated
	/// inventory, then in the project that owns it among [`Elsewhere`]'s.
	fn lineage(&mut self, path: &RepoPath) -> Option<Query> {
		let document = DocumentId::Local(path.clone());
		match self.inventory.claims_of(&document).next() {
			Some(claim) => lineage(claim, self.inventory, self.scopes),
			None => retired_lineage(&document, self.inventory)
				.or_else(|| self.elsewhere.lineage(&document)),
		}
	}
}

/// How a path relates to a pattern source.
#[derive(Clone, Copy)]
enum Membership<'a> {
	/// The pattern matches it now, with its attestation if it was attested.
	Matched(Option<&'a Attestation>),
	/// It was attested, but the pattern no longer matches it, because the
	/// snapshot lacks it.
	Removed(&'a Attestation),
}

/// The path or pattern that `claim` declares at `index`, as written, or
/// `fallback` when the declaration has no source there.
fn declared(claim: &Claim, index: usize, fallback: &str) -> String {
	claim
		.declaration
		.sources
		.get(index)
		.map_or(fallback, SourceDecl::declared)
		.to_owned()
}

/// Whether a declaration has never been reviewed: no document-level
/// `reviewed`, no reviewed pattern and no attested source or member.
fn is_unattested(declaration: &Declaration) -> bool {
	declaration.reviewed.is_none()
		&& declaration.sources.iter().all(|source| match source {
			SourceDecl::Path(source) => source.attestation.is_none(),
			SourceDecl::Pattern(source) => {
				source.reviewed.is_none() && source.members.is_empty()
			}
		})
}

/// The diagnostic for a record that no longer matches its seal.
fn broken_seal(
	claim: &Claim,
	path: &RepoPath,
	seal: &ObjectId,
	actual: &ObjectId,
) -> Diagnostic {
	let location = claim.location_of(format!("{}.seal", claim.field));
	Diagnostic::new(
		DiagnosticKind::BrokenSeal,
		location,
		format!(
			"the record `{path}` was sealed at {seal} but is now {actual}. A record \
			 must not change once written: restore the sealed version, or write a \
			 new record that supersedes it"
		),
	)
	.with_related(vec![Location::file(path.clone())])
	.about(claim.document.clone())
}
