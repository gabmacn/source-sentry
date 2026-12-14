//! Which live documents a review session presents, in what order, and which
//! earlier answers suppress a repeat question.

use std::collections::{BTreeMap, BTreeSet};

use crate::claims::Inventory;
use crate::config::project_of;
use crate::evaluate::{DocumentState, Evaluation, SourceReport, Subject};
use crate::model::{DocumentId, Fact, ObjectId, Outcome, RepoPath};

/// A document identity qualified by its owning project.
///
/// Keys order by document, then by project: the queue takes the first
/// available document in this order at each step.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
	/// The document's path or remote identity.
	pub document: DocumentId,
	/// Its project root in the repository.
	pub project: RepoPath,
}

impl Key {
	/// Qualifies a local path by ownership and a remote identity by selection:
	/// `roots` are every project root, and `selected` is the path whose
	/// project owns a remote identity.
	#[must_use]
	pub fn new(
		document: DocumentId,
		roots: &BTreeSet<RepoPath>,
		selected: &RepoPath,
	) -> Self {
		let project = match &document {
			DocumentId::Local(path) => project_of(roots, path),
			DocumentId::Remote(_) => project_of(roots, selected),
		};
		Self { document, project }
	}
}

/// Allows ordinary document I/O to use the underlying identity explicitly.
impl std::ops::Deref for Key {
	type Target = DocumentId;
	fn deref(&self) -> &DocumentId {
		&self.document
	}
}

/// The current canonical states of every source, including pattern removals:
/// `None` for a file that is missing or could not be hashed.
pub type Sources = BTreeMap<RepoPath, Option<ObjectId>>;

/// Evidence relevant to whether an answered document needs another review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
	/// Direct source contents and membership.
	pub sources: Sources,
	/// Direct upstream documents that still require review.
	pub upstreams: Vec<RepoPath>,
}

/// A live document in a completed, valid evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
	/// Its outcome in the selected context.
	outcome: Outcome,
	/// Whether its facts require review, independently of the outcome.
	pub pending: bool,
	/// Whether it is due, for a change or for its reread, or one of its
	/// upstream documents is: a pending document that is not due can wait
	/// for its review day.
	pub due: bool,
	/// Whether its reread is due, and whether it is all the document is
	/// pending for.
	pub reread: Reread,
	/// The evidence for suppressing unchanged repeat questions.
	pub stamp: Stamp,
	/// Each source file as the evaluation found it: its state, and when it
	/// came to differ from its review.
	pub reports: Vec<SourceReport>,
	/// Every transitive upstream, used to order equal outcomes.
	ancestors: BTreeSet<Key>,
}

impl Document {
	/// Its outcome in the selected context.
	#[must_use]
	pub fn outcome(&self) -> Outcome {
		self.outcome
	}

	/// Every upstream document that can affect this document's eligibility.
	#[must_use]
	pub fn ancestors(&self) -> &BTreeSet<Key> {
		&self.ancestors
	}
}

#[cfg(test)]
impl Document {
	/// A pending document due for a change, without sources or upstream
	/// documents, for tests of other rules.
	pub(super) fn fixture(reread: Reread) -> Self {
		Self {
			outcome: Outcome::Warn,
			pending: true,
			due: true,
			reread,
			stamp: Stamp {
				sources: BTreeMap::new(),
				upstreams: Vec::new(),
			},
			reports: Vec::new(),
			ancestors: BTreeSet::new(),
		}
	}
}

/// Lets the queue read a frontend's own record of a document, which holds
/// the rules' reading of it beside what the frontend shows.
impl AsRef<Self> for Document {
	fn as_ref(&self) -> &Self {
		self
	}
}

/// Lets [`close`] complete a frontend's own record of a document.
impl AsMut<Self> for Document {
	fn as_mut(&mut self) -> &mut Self {
		self
	}
}

/// How a document's reread figures in its review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reread {
	/// Its reread is not due.
	NotDue,
	/// Its reread is due, or overdue, beside other work.
	Due,
	/// Its reread is due, or overdue, and it is all the document is pending
	/// for. An answer given to every document at once never records it.
	Only,
}

impl Reread {
	/// Whether the reread is due, alone or beside other work.
	#[must_use]
	pub fn is_due(self) -> bool {
		self != Self::NotDue
	}
}

/// Whether a fact requires review.
fn is_pending(fact: Fact) -> bool {
	matches!(
		fact,
		Fact::Stale
			| Fact::Due
			| Fact::Overdue
			| Fact::RereadDue
			| Fact::RereadOverdue
			| Fact::Unattested
			| Fact::UpstreamStale
			| Fact::UpstreamDue
	)
}

/// Whether a fact makes a document due: for a change, for its reread, or
/// through an upstream document.
fn is_due(fact: Fact) -> bool {
	matches!(
		fact,
		Fact::Due
			| Fact::Overdue
			| Fact::RereadDue
			| Fact::RereadOverdue
			| Fact::UpstreamDue
	)
}

/// How the reread figures among `facts`.
fn reread(facts: &BTreeSet<Fact>) -> Reread {
	let rereads =
		|fact: Fact| matches!(fact, Fact::RereadDue | Fact::RereadOverdue);
	if !facts.iter().any(|&fact| rereads(fact)) {
		Reread::NotDue
	} else if facts.iter().all(|&fact| rereads(fact) || !is_pending(fact)) {
		Reread::Only
	} else {
		Reread::Due
	}
}

/// A live document of one project's evaluation, as [`live`] reads it.
#[derive(Debug)]
pub struct Live<'e> {
	/// Its identity, qualified by its project.
	pub key: Key,
	/// What the rules make of it.
	pub document: Document,
	/// The subject it was read from, for a frontend to describe.
	pub subject: &'e Subject,
}

/// A live document that the evaluation did not judge under its context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotJudged {
	/// The document.
	pub document: DocumentId,
}

/// The live documents of one project's evaluation, in its order of
/// subjects. Sealed records never enter it. `inventory` is the project's
/// inventory, which gives each document's upstream documents within the
/// project. The evaluation supplies the full graph, including any cited
/// projects. `roots` and `selected` qualify identities as [`Key::new`] does.
///
/// # Errors
///
/// Fails with [`NotJudged`] for the first live document that has no outcome.
pub fn live<'e>(
	evaluation: &'e Evaluation,
	inventory: &Inventory,
	roots: &BTreeSet<RepoPath>,
	selected: &RepoPath,
) -> Result<Vec<Live<'e>>, NotJudged> {
	let dependencies = if evaluation.cited.is_empty() {
		&inventory.dependencies
	} else {
		&evaluation.dependencies
	};
	let mut upstreams = BTreeMap::<_, Vec<_>>::new();
	for edge in dependencies {
		upstreams
			.entry(&edge.dependent)
			.or_default()
			.push(&edge.upstream);
	}

	let mut documents = Vec::new();
	for subject in &evaluation.subjects {
		let Some(document) = subject.document() else {
			continue;
		};
		let DocumentState::Live(live) = &document.state else {
			continue;
		};
		let outcome = subject.outcome().ok_or_else(|| NotJudged {
			document: document.document.clone(),
		})?;

		let mut ancestors = BTreeSet::new();
		let mut visit = vec![document.document.clone()];
		while let Some(next) = visit.pop() {
			for &path in upstreams.get(&next).into_iter().flatten() {
				let upstream = DocumentId::Local(path.clone());
				if ancestors.insert(upstream.clone()) {
					visit.push(upstream);
				}
			}
		}

		documents.push(Live {
			key: Key::new(document.document.clone(), roots, selected),
			document: Document {
				outcome,
				reports: live.sources.clone(),
				pending: subject.facts.iter().copied().any(is_pending),
				due: subject.facts.iter().copied().any(is_due),
				reread: reread(&subject.facts),
				stamp: Stamp {
					sources: live
						.sources
						.iter()
						.map(|source| (source.path.clone(), source.current.clone()))
						.collect(),
					upstreams: live.stale_upstreams.clone(),
				},
				ancestors: ancestors
					.into_iter()
					.map(|document| Key::new(document, roots, selected))
					.collect(),
			},
			subject,
		});
	}
	Ok(documents)
}

/// Completes every document's ancestors across the projects read, so that
/// each holds every transitive upstream document.
pub fn close<D: AsRef<Document> + AsMut<Document>>(
	documents: &mut BTreeMap<Key, D>,
) {
	let edges: BTreeMap<_, _> = documents
		.iter()
		.map(|(key, document)| (key.clone(), document.as_ref().ancestors.clone()))
		.collect();

	for document in documents.values_mut() {
		let document = document.as_mut();
		let mut visit: Vec<_> = document.ancestors.iter().cloned().collect();
		while let Some(next) = visit.pop() {
			for upstream in edges.get(&next).into_iter().flatten() {
				if document.ancestors.insert(upstream.clone()) {
					visit.push(upstream.clone());
				}
			}
		}
	}
}

/// How many of `queue`'s documents have each outcome, worst first.
#[must_use]
pub fn outcomes<D: AsRef<Document>>(
	documents: &BTreeMap<Key, D>,
	queue: &[Key],
) -> Vec<(Outcome, usize)> {
	let mut counts = BTreeMap::new();
	for id in queue {
		if let Some(document) = documents.get(id) {
			*counts.entry(document.as_ref().outcome).or_insert(0_usize) += 1;
		}
	}
	counts.into_iter().rev().collect()
}

/// The dependencies of the documents to queue contain a cycle, so no order
/// puts every upstream document first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cycle;

/// Orders eligible documents by decreasing outcome, then topologically
/// within each outcome, taking the first available path at each step.
/// A document is eligible when it is pending, among `selected` unless that
/// is empty, and not suppressed by its checkpoint in `answered`. A pending
/// document that is not due is eligible only when `later` says so, or when
/// it was selected by name.
///
/// # Errors
///
/// Fails with [`Cycle`] when the eligible documents of one outcome depend
/// on one another in a cycle.
pub fn queue<D: AsRef<Document>>(
	documents: &BTreeMap<Key, D>,
	selected: &BTreeSet<Key>,
	answered: &BTreeMap<Key, Checkpoint>,
	later: bool,
) -> Result<Vec<Key>, Cycle> {
	ordered(documents, selected, answered, later, false)
}

/// Queues the same documents as [`queue`], with the same outcome and
/// dependency priorities. Breaks ties by the first changed file in path
/// order, then by its reviewed and current object names, then by document.
/// Documents without file changes follow their peers.
///
/// # Errors
///
/// Fails with [`Cycle`] under the same conditions as [`queue`].
pub fn queue_by_source<D: AsRef<Document>>(
	documents: &BTreeMap<Key, D>,
	selected: &BTreeSet<Key>,
	answered: &BTreeMap<Key, Checkpoint>,
	later: bool,
) -> Result<Vec<Key>, Cycle> {
	ordered(documents, selected, answered, later, true)
}

/// Only the order in which ready peers are considered changes with the
/// presentation. An upstream still blocks a peer even if it sorts later.
fn ordered<D: AsRef<Document>>(
	documents: &BTreeMap<Key, D>,
	selected: &BTreeSet<Key>,
	answered: &BTreeMap<Key, Checkpoint>,
	later: bool,
	by_source: bool,
) -> Result<Vec<Key>, Cycle> {
	let mut rest: Vec<_> = documents
		.iter()
		.map(|(id, document)| (id, document.as_ref()))
		.filter(|(id, document)| eligible(id, document, selected, answered, later))
		.map(|(id, _)| id)
		.collect();
	if by_source {
		rest.sort_by_cached_key(|id| {
			let first = documents[*id]
				.as_ref()
				.reports
				.iter()
				.filter(|report| report.state.is_stale())
				.map(|report| (&report.path, &report.attested, &report.current))
				.min();
			(first.is_none(), first)
		});
	}

	let outcome = |id: &Key| documents[id].as_ref().outcome;
	let mut waiting: BTreeSet<_> = rest.iter().copied().collect();
	let mut queue = Vec::with_capacity(rest.len());
	while !rest.is_empty() {
		let worst = rest.iter().copied().map(outcome).max();
		let next = rest.iter().position(|id| {
			Some(outcome(id)) == worst
				&& !documents[*id].as_ref().ancestors.iter().any(|upstream| {
					waiting.contains(upstream) && Some(outcome(upstream)) == worst
				})
		});
		let Some(index) = next else {
			return Err(Cycle);
		};
		let next = rest.remove(index);
		waiting.remove(next);
		queue.push(next.clone());
	}
	Ok(queue)
}

/// Whether one document qualifies for the queue, independent of its order.
#[must_use]
pub fn eligible(
	id: &Key,
	document: &Document,
	selected: &BTreeSet<Key>,
	answered: &BTreeMap<Key, Checkpoint>,
	later: bool,
) -> bool {
	let named = selected.contains(id);
	document.pending
		&& (document.due || later || named)
		&& (selected.is_empty() || named)
		&& !answered
			.get(id)
			.is_some_and(|answer| answer.suppresses(document))
}

/// Why a document's unchanged state must not be presented again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkpoint {
	/// `n` suppresses another question until a direct source changes.
	Skipped(Stamp),
	/// An attestation suppresses its resulting state, even if still pending.
	Reviewed(Stamp),
}

impl Checkpoint {
	/// Whether another prompt would repeat the answer without new evidence.
	fn suppresses(&self, document: &Document) -> bool {
		match self {
			Self::Skipped(stamp) => stamp.sources == document.stamp.sources,
			Self::Reviewed(stamp) => stamp == &document.stamp,
		}
	}
}

/// The source paths whose contents or membership differ between checkpoints.
#[must_use]
pub fn changed_sources(old: &Sources, new: &Sources) -> BTreeSet<RepoPath> {
	old
		.keys()
		.chain(new.keys())
		.filter(|path| old.get(*path) != new.get(*path))
		.cloned()
		.collect()
}

#[cfg(test)]
mod tests;
