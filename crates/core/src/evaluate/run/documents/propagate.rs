//! `upstream-stale`, `upstream-due` and `fresh`, propagated along the
//! dependency edges.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::super::model::{
	DocumentState, DocumentSubject, SourceState, Subject, SubjectKind,
};
use crate::claims::Inventory;
use crate::model::{DocumentId, Fact};

/// The facts that make the documents that use a document as a source
/// `upstream-stale`.
const PROPAGATING: [Fact; 5] = [
	Fact::Stale,
	Fact::Overdue,
	Fact::Unattested,
	Fact::TimingUnknown,
	Fact::UpstreamStale,
];

/// The facts that make the documents that use a document as a source
/// `upstream-due`.
const PROPAGATING_DUE: [Fact; 2] = [Fact::Due, Fact::UpstreamDue];

/// Adds `upstream-stale` to every document with an upstream document that
/// carries a propagating fact, and `upstream-due` to every document with an
/// upstream document that is due, transitively, then `fresh` to every live
/// document with none of its own facts whose sources could all be compared
/// with their reviews. A document with a source that is missing or cannot be
/// hashed is left with no fact at all, as a sealed record that cannot be
/// checked is: an error says why, and `fresh` would claim more than is known.
///
/// A document's facts are the union over its claims. Each propagation is a
/// breadth-first search over the reversed dependency edges, so it ends even
/// when discovery has reported a cycle.
pub(in crate::evaluate::run) fn propagate(
	subjects: &mut [Subject],
	inventory: &Inventory,
) {
	let mut by_document: BTreeMap<DocumentId, Vec<usize>> = BTreeMap::new();
	for (position, subject) in subjects.iter().enumerate() {
		if let Some(document) = subject.document() {
			by_document
				.entry(document.document.clone())
				.or_default()
				.push(position);
		}
	}
	let mut dependents: BTreeMap<DocumentId, Vec<&DocumentId>> = BTreeMap::new();
	for dependency in &inventory.dependencies {
		dependents
			.entry(DocumentId::Local(dependency.upstream.clone()))
			.or_default()
			.push(&dependency.dependent);
	}

	// Every document that reaches one carrying a seed fact through its
	// sources propagates too.
	let reach = |seeds: &[Fact]| {
		let mut reached: BTreeSet<DocumentId> = by_document
			.iter()
			.filter(|(_, positions)| {
				positions.iter().any(|&position| {
					seeds
						.iter()
						.any(|fact| subjects[position].facts.contains(fact))
				})
			})
			.map(|(document, _)| document.clone())
			.collect();
		let mut queue: VecDeque<DocumentId> = reached.iter().cloned().collect();
		while let Some(upstream) = queue.pop_front() {
			for &dependent in dependents.get(&upstream).into_iter().flatten() {
				if reached.insert(dependent.clone()) {
					queue.push_back(dependent.clone());
				}
			}
		}
		reached
	};
	let stale = reach(&PROPAGATING);
	let due = reach(&PROPAGATING_DUE);

	for dependency in &inventory.dependencies {
		let upstream = DocumentId::Local(dependency.upstream.clone());
		let (is_stale, is_due) =
			(stale.contains(&upstream), due.contains(&upstream));
		if !is_stale && !is_due {
			continue;
		}
		for &position in
			by_document.get(&dependency.dependent).into_iter().flatten()
		{
			let subject = &mut subjects[position];
			if let SubjectKind::Document(DocumentSubject {
				state: DocumentState::Live(live),
				..
			}) = &mut subject.kind
			{
				subject.facts.remove(&Fact::Fresh);
				// A due upstream document is always a stale one too.
				live.stale_upstreams.push(dependency.upstream.clone());
				subject.facts.insert(Fact::UpstreamStale);
				if is_due {
					live.due_upstreams.push(dependency.upstream.clone());
					subject.facts.insert(Fact::UpstreamDue);
				}
			}
		}
	}
	for subject in subjects.iter_mut() {
		if let SubjectKind::Document(DocumentSubject {
			state: DocumentState::Live(live),
			..
		}) = &mut subject.kind
		{
			live.stale_upstreams.sort();
			live.stale_upstreams.dedup();
			live.due_upstreams.sort();
			live.due_upstreams.dedup();
			let compared = live.sources.iter().all(|source| {
				!matches!(source.state, SourceState::Missing | SourceState::Unhashable)
			});

			if subject.facts.is_empty() && compared {
				subject.facts.insert(Fact::Fresh);
			}
		}
	}
}
