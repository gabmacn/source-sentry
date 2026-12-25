//! Planning a claim: its settings and schedule, a sealed record checked
//! against its seal, and the clocks a live document needs.

use std::collections::{BTreeMap, BTreeSet};

use super::super::clocks::{Requests, Slot};
use super::super::hashing::Hashes;
use super::super::history::{
	Condition, PatternMembership, Query, Site, TombstoneLineage,
};
use super::super::model::{
	RecordCheck, RecordState, SourceReport, SourceState, Timing,
	UnattestedPattern,
};
use super::super::scopes::Scopes;
use super::lineage::{
	Elsewhere, lineage, removed_lineage, retired_lineage, sites,
};
use super::{Body, DeclaredClock, DocumentPlan, Pending};
use crate::claims::{
	Attestation, Claim, Diagnostic, DiagnosticKind, Inventory, Location,
	Presence, ResolvedPath, ResolvedPattern, ResolvedSource,
};
use crate::model::{
	Declaration, DocumentId, ObjectId, RepoPath, SourceDecl, SourceGlob,
};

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
	/// needs. A missing document has nothing to review or reread, so none of
	/// its clocks count, and it gets no deadline.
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
		let is_missing = claim.presence == Presence::Missing;
		let schedule = self.scopes.schedule(&settings);
		let reread = if self.rereads && !is_missing {
			self.scopes.reread(&settings)
		} else {
			None
		};
		let unattested = is_unattested(&claim.declaration);
		// A document never reread counts its reread schedule from its
		// declaration, as an unattested document counts its review.
		let never_reread = reread.is_some() && claim.declaration.reviewed.is_none();
		let sites = sites(claim, self.inventory, self.scopes);
		let declared = if (unattested && !is_missing) || never_reread {
			let slot = self.requests.start(Query {
				project: self.inventory.project.clone(),
				projects: self.inventory.projects.clone(),
				renamed: claim.declaration.renamed.clone(),
				tombstone: TombstoneLineage::None,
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
		let mut unattested_patterns = Vec::new();
		for source in &claim.sources {
			match source {
				ResolvedSource::Path(source) => {
					sources.push(self.path(claim, source, &sites, unattested));
				}
				ResolvedSource::Pattern(source)
					if is_unattested_and_empty(claim, source) =>
				{
					unattested_patterns
						.push(self.empty_pattern(claim, source, &sites, unattested));
				}
				ResolvedSource::Pattern(source) => {
					self.pattern(claim, source, &sites, unattested, &mut sources);
				}
			}
		}
		if is_missing {
			for pending in &mut sources {
				pending.slot = None;
			}
			for (_, slot) in &mut unattested_patterns {
				*slot = None;
			}
		}
		DocumentPlan {
			claim,
			settings,
			scoped,
			schedule,
			reread,
			body: Body::Live {
				declared,
				sources,
				unattested_patterns,
			},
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
					let obligation = self.obligation(
						claim,
						sites,
						Condition::PathSource {
							path: source.path.clone(),
							lineage: lineage.map(Box::new),
						},
					);
					(
						SourceState::Drifted,
						Some(self.requests.drift(
							&source.path,
							attested,
							Some(current),
							obligation,
						)),
					)
				}
				None => (
					SourceState::Unattested,
					(!unattested).then(|| {
						let lineage = self.lineage(&source.path);
						let obligation = self.obligation(
							claim,
							sites,
							Condition::PathSource {
								path: source.path.clone(),
								lineage: lineage.map(Box::new),
							},
						);
						self.requests.start(obligation)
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
				history: Vec::new(),
			},
			slot,
			field,
		}
	}

	/// Plans a pattern source that matches no file and was never reviewed. It
	/// is an unattested source, whose clock starts where it was declared, as a
	/// path source's does.
	fn empty_pattern(
		&mut self,
		claim: &Claim,
		source: &ResolvedPattern,
		sites: &[Site],
		unattested: bool,
	) -> (UnattestedPattern, Option<Slot>) {
		let slot = (!unattested).then(|| {
			let obligation = self.obligation(
				claim,
				sites,
				Condition::PatternSource {
					pattern: source.glob.clone(),
				},
			);
			self.requests.start(obligation)
		});

		let pattern = UnattestedPattern {
			index: source.index,
			pattern: source.glob.clone(),
			declared: declared(claim, source.index, &source.glob),
			timing: Timing::Idle,
		};
		(pattern, slot)
	}

	/// Plans each current match and attested member of a pattern source. A new
	/// match is an unattested source, whose clock starts where the pattern, or
	/// an earlier spelling of it that matched the file, was declared and the
	/// file existed. A removed member is a change, searched as drift, so
	/// deletion or exclusion by the pattern never resets the clock of an
	/// earlier change.
	fn pattern(
		&mut self,
		claim: &Claim,
		source: &ResolvedPattern,
		sites: &[Site],
		unattested: bool,
		sources: &mut Vec<Pending>,
	) {
		let field = format!("{}.sources[{}].pattern", claim.field, source.index);
		let paths = pattern_members(source);
		let glob = if paths
			.values()
			.any(|membership| matches!(membership, Membership::Removed(_)))
		{
			self.written_pattern(claim, source)
		} else {
			None
		};
		let declared_globs = declared_globs(claim);

		for (path, membership) in paths {
			let (attestation, current) = match membership {
				Membership::Matched(attestation) => {
					(attestation, self.hashes.oid(path).cloned())
				}
				Membership::Removed(attestation) => (Some(attestation), None),
			};
			let attested = attestation.map(|found| found.oid.clone());
			let (state, slot) = match (membership, attestation, &current) {
				(Membership::Matched(_), _, None) | (_, None, None) => {
					(SourceState::Unhashable, None)
				}
				(Membership::Matched(_), Some(attestation), Some(current))
					if attestation.oid == *current =>
				{
					(SourceState::Fresh, None)
				}
				(_, Some(attestation), current) => {
					let removed = matches!(membership, Membership::Removed(_));
					let lineage = self
						.lineage(path)
						.or_else(|| removed.then(|| removed_lineage(path, self.inventory)));
					let membership = match membership {
						Membership::Removed(_)
							if glob.as_ref().is_some_and(|glob| !glob.is_match(path)) =>
						{
							PatternMembership::Excluded(attestation.clone())
						}
						_ => PatternMembership::Recorded(attestation.clone()),
					};
					let obligation = self.obligation(
						claim,
						sites,
						Condition::Pattern {
							pattern: source.glob.clone(),
							member: path.clone(),
							lineage: lineage.map(Box::new),
							membership,
						},
					);
					(
						if removed {
							SourceState::Removed
						} else {
							SourceState::Drifted
						},
						Some(self.requests.drift(
							path,
							&attestation.oid,
							current.as_ref(),
							obligation,
						)),
					)
				}
				(_, None, Some(_)) => (
					SourceState::Added,
					(!unattested).then(|| {
						let obligation = self.obligation(
							claim,
							sites,
							Condition::Pattern {
								pattern: source.glob.clone(),
								member: path.clone(),
								lineage: None,
								membership: PatternMembership::New(declared_globs.clone()),
							},
						);
						self.requests.start(obligation)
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
					history: Vec::new(),
				},
				slot,
				field: field.clone(),
			});
		}
	}

	/// Reuses the declaration's original scope when testing whether an
	/// unmatched member was excluded by the glob or is simply absent.
	fn written_pattern(
		&self,
		claim: &Claim,
		source: &ResolvedPattern,
	) -> Option<SourceGlob> {
		let SourceDecl::Pattern(written) =
			claim.declaration.sources.get(source.index)?
		else {
			return None;
		};
		let document = match &claim.document {
			DocumentId::Local(path) => Some(path),
			DocumentId::Remote(_) => None,
		};
		SourceGlob::compile_project(
			&self.inventory.project,
			document,
			&written.pattern,
		)
		.ok()
	}

	/// The declaring document's history, with the condition for one source.
	fn obligation(
		&self,
		claim: &Claim,
		sites: &[Site],
		condition: Condition,
	) -> Query {
		Query {
			project: self.inventory.project.clone(),
			projects: self.inventory.projects.clone(),
			renamed: claim.declaration.renamed.clone(),
			tombstone: TombstoneLineage::None,
			document: claim.document.clone(),
			sites: sites.to_vec(),
			condition,
		}
	}

	/// The query that reads the declaration of the document at `path`, when
	/// it is a renamed or a retired document, so that a drift search follows
	/// it to its earlier paths. The document is looked up in the evaluated
	/// inventory, then in the project that owns it among [`Elsewhere`]'s.
	fn lineage(&mut self, path: &RepoPath) -> Option<Query> {
		let document = DocumentId::Local(path.clone());
		self
			.inventory
			.claims_of(&document)
			.next()
			.and_then(|claim| lineage(claim, self.inventory, self.scopes))
			.or_else(|| retired_lineage(&document, self.inventory))
			.or_else(|| self.elsewhere.lineage(&document))
	}
}

/// How a path relates to a pattern source.
#[derive(Clone, Copy)]
enum Membership<'a> {
	/// The pattern matches it now, with its attestation if it was attested.
	Matched(Option<&'a Attestation>),
	/// It was attested and is either absent or excluded by the current glob.
	Removed(&'a Attestation),
}

/// Every current match and every attested member that no longer matches,
/// sorted by path.
fn pattern_members(
	source: &ResolvedPattern,
) -> BTreeMap<&RepoPath, Membership<'_>> {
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
	paths
}

/// Every pattern `claim` declares, resolved against the repository root.
fn declared_globs(claim: &Claim) -> BTreeSet<String> {
	claim
		.sources
		.iter()
		.filter_map(|source| match source {
			ResolvedSource::Pattern(source) => Some(source.glob.clone()),
			ResolvedSource::Path(_) => None,
		})
		.collect()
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

/// Whether a pattern source matches no file and was never reviewed.
fn is_unattested_and_empty(claim: &Claim, source: &ResolvedPattern) -> bool {
	source.matches.as_ref().is_some_and(BTreeSet::is_empty)
		&& matches!(
			claim.declaration.sources.get(source.index),
			Some(SourceDecl::Pattern(written)) if written.is_unattested()
		)
}

/// Whether a declaration has never been reviewed: no document-level
/// `reviewed`, no reviewed pattern and no attested source or member.
fn is_unattested(declaration: &Declaration) -> bool {
	declaration.reviewed.is_none()
		&& declaration.sources.iter().all(|source| match source {
			SourceDecl::Path(source) => source.attestation.is_none(),
			SourceDecl::Pattern(source) => source.is_unattested(),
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
