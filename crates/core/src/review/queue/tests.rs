use std::collections::{BTreeMap, BTreeSet};

use super::{
	Checkpoint, Cycle, Document, Key, Reread, Stamp, changed_sources, close,
	outcomes, queue, reread,
};
use crate::model::{DocumentId, Fact, Outcome, RemoteIdentity};
use crate::testing::{fake_oid, path};

/// The key of a local document in the root project.
fn key(name: &str) -> Key {
	Key {
		document: DocumentId::Local(path(name)),
		project: path(""),
	}
}

/// A pending document with `outcome`, due when `due` says so, whose direct
/// upstream documents are `upstreams`.
fn document(outcome: Outcome, due: bool, upstreams: &[&str]) -> Document {
	Document {
		outcome,
		pending: true,
		due,
		reread: Reread::NotDue,
		stamp: Stamp {
			sources: BTreeMap::from([(path("src/a.rs"), Some(fake_oid(b"a")))]),
			upstreams: Vec::new(),
		},
		reports: Vec::new(),
		ancestors: upstreams.iter().map(|name| key(name)).collect(),
	}
}

/// The names of `queue`'s documents, in order.
fn names(queue: &[Key]) -> Vec<String> {
	queue
		.iter()
		.map(|key| match &key.document {
			DocumentId::Local(path) => path.as_str().to_owned(),
			DocumentId::Remote(remote) => format!("{remote:?}"),
		})
		.collect()
}

/// Every due document of `documents`, nothing answered.
fn ordered(documents: &BTreeMap<Key, Document>) -> Result<Vec<String>, Cycle> {
	queue(documents, &BTreeSet::new(), &BTreeMap::new(), false)
		.map(|queue| names(&queue))
}

#[test]
fn rereads_are_classified_by_the_other_pending_facts() {
	let facts = |list: &[Fact]| list.iter().copied().collect::<BTreeSet<_>>();

	assert_eq!(reread(&facts(&[Fact::Stale])), Reread::NotDue);
	assert_eq!(reread(&facts(&[Fact::RereadDue])), Reread::Only);
	assert_eq!(
		reread(&facts(&[Fact::RereadOverdue, Fact::Fresh])),
		Reread::Only
	);
	assert_eq!(reread(&facts(&[Fact::RereadDue, Fact::Stale])), Reread::Due);
	assert!(Reread::Due.is_due() && Reread::Only.is_due());
	assert!(!Reread::NotDue.is_due());
}

#[test]
fn worse_outcomes_come_first_then_the_path_order() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &[])),
		(key("b.md"), document(Outcome::Fail, true, &[])),
		(key("c.md"), document(Outcome::Warn, true, &[])),
	]);

	assert_eq!(
		ordered(&documents),
		Ok(vec!["b.md".into(), "a.md".into(), "c.md".into()])
	);
}

#[test]
fn an_upstream_document_of_the_same_outcome_comes_first() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &["c.md"])),
		(key("b.md"), document(Outcome::Warn, true, &[])),
		(key("c.md"), document(Outcome::Warn, true, &[])),
	]);

	assert_eq!(
		ordered(&documents),
		Ok(vec!["b.md".into(), "c.md".into(), "a.md".into()])
	);
}

#[test]
fn a_worse_downstream_document_still_comes_before_its_upstream() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Fail, true, &["b.md"])),
		(key("b.md"), document(Outcome::Warn, true, &[])),
	]);

	assert_eq!(ordered(&documents), Ok(vec!["a.md".into(), "b.md".into()]));
}

#[test]
fn closing_ancestors_orders_through_an_upstream_of_another_outcome() {
	// `a` waits on `b`, which waits on `c`. `b` is better than both, so only
	// the transitive edge from `a` to `c` puts `c` first.
	let mut documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &["b.md"])),
		(key("b.md"), document(Outcome::Notice, true, &["c.md"])),
		(key("c.md"), document(Outcome::Warn, true, &[])),
	]);
	assert_eq!(
		ordered(&documents),
		Ok(vec!["a.md".into(), "c.md".into(), "b.md".into()])
	);

	close(&mut documents);

	assert_eq!(
		ordered(&documents),
		Ok(vec!["c.md".into(), "a.md".into(), "b.md".into()])
	);
}

#[test]
fn a_cycle_among_equal_outcomes_cannot_be_ordered() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &["b.md"])),
		(key("b.md"), document(Outcome::Warn, true, &["a.md"])),
	]);

	assert_eq!(ordered(&documents), Err(Cycle));
}

#[test]
fn a_document_not_due_waits_unless_later_or_named() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &[])),
		(key("b.md"), document(Outcome::Warn, false, &[])),
	]);
	let none = BTreeMap::new();

	assert_eq!(ordered(&documents), Ok(vec!["a.md".into()]));
	let later = queue(&documents, &BTreeSet::new(), &none, true);
	assert_eq!(
		later.map(|queue| names(&queue)),
		Ok(vec!["a.md".into(), "b.md".into()])
	);
	let named = queue(&documents, &BTreeSet::from([key("b.md")]), &none, false);
	assert_eq!(named.map(|queue| names(&queue)), Ok(vec!["b.md".into()]));
}

#[test]
fn a_document_that_needs_no_review_is_never_queued() {
	let mut fresh = document(Outcome::Pass, true, &[]);
	fresh.pending = false;
	let documents = BTreeMap::from([(key("a.md"), fresh)]);

	let named = queue(
		&documents,
		&BTreeSet::from([key("a.md")]),
		&BTreeMap::new(),
		true,
	);

	assert_eq!(named, Ok(Vec::new()));
}

#[test]
fn a_skip_holds_until_a_source_changes_and_a_review_until_any_evidence_does() {
	let unchanged = document(Outcome::Warn, true, &[]);
	let mut upstream = unchanged.clone();
	upstream.stamp.upstreams.push(path("up.md"));
	let mut source = unchanged.clone();
	source.stamp.sources.insert(path("src/a.rs"), None);
	let stamp = unchanged.stamp.clone();
	let queued = |document: &Document, checkpoint: Checkpoint| {
		let documents = BTreeMap::from([(key("a.md"), document.clone())]);
		let answered = BTreeMap::from([(key("a.md"), checkpoint)]);
		queue(&documents, &BTreeSet::new(), &answered, false)
			.map(|queue| queue.len())
	};

	assert_eq!(
		queued(&unchanged, Checkpoint::Skipped(stamp.clone())),
		Ok(0)
	);
	assert_eq!(queued(&upstream, Checkpoint::Skipped(stamp.clone())), Ok(0));
	assert_eq!(queued(&source, Checkpoint::Skipped(stamp.clone())), Ok(1));
	assert_eq!(
		queued(&unchanged, Checkpoint::Reviewed(stamp.clone())),
		Ok(0)
	);
	assert_eq!(
		queued(&upstream, Checkpoint::Reviewed(stamp.clone())),
		Ok(1)
	);
	assert_eq!(queued(&source, Checkpoint::Reviewed(stamp)), Ok(1));
}

#[test]
fn outcomes_are_counted_worst_first_for_the_queued_documents_alone() {
	let documents = BTreeMap::from([
		(key("a.md"), document(Outcome::Warn, true, &[])),
		(key("b.md"), document(Outcome::Fail, true, &[])),
		(key("c.md"), document(Outcome::Warn, true, &[])),
	]);

	let counted = outcomes(&documents, &[key("a.md"), key("b.md"), key("c.md")]);
	assert_eq!(counted, [(Outcome::Fail, 1), (Outcome::Warn, 2)]);
	assert_eq!(outcomes(&documents, &[key("c.md")]), [(Outcome::Warn, 1)]);
}

#[test]
fn changed_sources_names_each_path_whose_state_or_membership_differs() {
	let old = BTreeMap::from([
		(path("a.rs"), Some(fake_oid(b"a"))),
		(path("b.rs"), Some(fake_oid(b"b"))),
		(path("c.rs"), Some(fake_oid(b"c"))),
	]);
	let new = BTreeMap::from([
		(path("a.rs"), Some(fake_oid(b"a"))),
		(path("b.rs"), None),
		(path("d.rs"), Some(fake_oid(b"d"))),
	]);

	assert_eq!(
		changed_sources(&old, &new),
		BTreeSet::from([path("b.rs"), path("c.rs"), path("d.rs")])
	);
}

#[test]
fn a_remote_identity_belongs_to_the_selected_project() {
	let roots = BTreeSet::from([path(""), path("nested")]);
	let local =
		Key::new(DocumentId::Local(path("nested/a.md")), &roots, &path(""));
	assert_eq!(local.project, path("nested"));

	let remote = DocumentId::Remote(RemoteIdentity::Abstract("video".to_owned()));
	let selected = Key::new(remote, &roots, &path("nested/sub"));
	assert_eq!(selected.project, path("nested"));
}

mod live;
