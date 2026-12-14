//! What the rules read from a real evaluation: fake histories and
//! snapshots, real configs, real discovery and a real `check`.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;

use super::super::{
	Document, Key, NotJudged, Reread, close, is_due, is_pending, live, queue,
	queue_by_source,
};
use crate::claims::{Inventory, discover};
use crate::config::ConfigSet;
use crate::evaluate::{Evaluation, check};
use crate::model::{DocumentId, Fact, RepoPath};
use crate::testing::{FakeHistory, FakeSnapshot, fake_oid, path};

/// The configs and the inventory of a snapshot, as a session reads them.
struct Read {
	configs: ConfigSet,
	inventory: Inventory,
}

/// A source, or a seal, of the fake oid of `content`, in a lockfile's JSON.
fn oid(content: &str) -> String {
	fake_oid(content.as_bytes()).to_string()
}

/// A path source attested at `content`, in a lockfile's JSON.
fn attested(source: &str, content: &str) -> String {
	format!(
		r#"{{"path": "{source}", "oid": "{}", "reviewed": {{"at": "2026-01-01T00:00:00Z", "by": null}}}}"#,
		oid(content)
	)
}

/// A history that holds, from 1 January, `src/a.rs` and five documents:
/// `a.md` cites `src/a.rs`, `b.md` cites `a.md`, `c.md` cites `b.md`,
/// `d.md` cites `src/a.rs`, and `e.md`, a sealed record, cites `src/a.rs`.
/// On 3 January `src/a.rs` changes, so `a.md` and `d.md` are stale, `b.md`
/// and `c.md` wait on them, and the record stays as it was.
fn setup() -> (FakeHistory, FakeSnapshot, Read) {
	let documents = [
		("a.md", attested("/src/a.rs", "v1")),
		("b.md", attested("/docs/a.md", "# A\n")),
		("c.md", attested("/docs/b.md", "# B\n")),
		("d.md", attested("/src/a.rs", "v1")),
	]
	.iter()
	.map(|(name, source)| format!(r#""{name}": {{"sources": [{source}]}}"#))
	.chain(std::iter::once(format!(
		r#""e.md": {{"seal": {{"at": "2026-01-01T00:00:00Z", "by": null, "oid": "{}"}}, "sources": [{}]}}"#,
		oid("# E\n"),
		attested("/src/a.rs", "v1")
	)))
	.collect::<Vec<_>>()
	.join(", ");
	let lockfile = format!(
		r#"{{"documents": {{{documents}}}, "retired": {{}}, "schema": 1}}"#
	);
	let mut history = FakeHistory::new();
	history.commit(
		"2026-01-01T00:00:00Z".parse().unwrap(),
		&[
			(
				".source-sentry/source-sentry.yaml",
				Some(
					b"version: 1\ndefine:\n  classes:\n    internal-docs: {}\n"
						.as_slice(),
				),
			),
			("src/a.rs", Some(b"v1".as_slice())),
			("docs/a.md", Some(b"# A\n".as_slice())),
			("docs/b.md", Some(b"# B\n".as_slice())),
			("docs/c.md", Some(b"# C\n".as_slice())),
			("docs/d.md", Some(b"# D\n".as_slice())),
			("docs/e.md", Some(b"# E\n".as_slice())),
			("docs/source-sentry.lock", Some(lockfile.as_bytes())),
		],
	);
	history.commit(
		"2026-01-03T00:00:00Z".parse().unwrap(),
		&[("src/a.rs", Some(b"v2".as_slice()))],
	);
	let snapshot = FakeSnapshot::checkout(&history);
	let configs = ConfigSet::load(&snapshot).unwrap();
	let inventory = discover(&snapshot, &configs).unwrap();
	(history, snapshot, Read { configs, inventory })
}

/// Evaluates the setup on 10 January under `context`.
fn evaluate(
	(history, snapshot, read): &(FakeHistory, FakeSnapshot, Read),
	context: Option<&str>,
) -> Evaluation {
	let at: Timestamp = "2026-01-10T00:00:00Z".parse().unwrap();
	check(
		snapshot,
		history,
		&read.configs,
		&read.inventory,
		at,
		context,
	)
	.unwrap()
}

/// The key of the local document `file` in the root project.
fn key(file: &str) -> Key {
	Key {
		document: DocumentId::Local(path(file)),
		project: path(""),
	}
}

/// Every live document of the setup's evaluation under `default`.
fn documents(
	tree: &(FakeHistory, FakeSnapshot, Read),
) -> BTreeMap<Key, Document> {
	let evaluation = evaluate(tree, Some("default"));
	let read = &tree.2;
	live(
		&evaluation,
		&read.inventory,
		read.configs.projects(),
		read.configs.project(),
	)
	.unwrap()
	.into_iter()
	.map(|live| (live.key, live.document))
	.collect()
}

#[test]
fn each_fact_is_pending_and_due_as_the_queue_needs() {
	let table = [
		(Fact::Fresh, false, false),
		(Fact::Stale, true, false),
		(Fact::Due, true, true),
		(Fact::Overdue, true, true),
		(Fact::RereadDue, true, true),
		(Fact::RereadOverdue, true, true),
		(Fact::Unattested, true, false),
		(Fact::Unclaimed, false, false),
		(Fact::UpstreamStale, true, false),
		(Fact::UpstreamDue, true, true),
		(Fact::TimingUnknown, false, false),
		(Fact::Missed, false, false),
		(Fact::AwaitingSeal, false, false),
	];

	for (fact, pending, due) in table {
		assert_eq!((is_pending(fact), is_due(fact)), (pending, due), "{fact:?}");
	}
}

#[test]
fn live_documents_carry_their_evidence_and_records_stay_out() {
	let documents = documents(&setup());

	let keys: Vec<&Key> = documents.keys().collect();
	assert_eq!(
		keys,
		[
			&key("docs/a.md"),
			&key("docs/b.md"),
			&key("docs/c.md"),
			&key("docs/d.md")
		]
	);

	let a = &documents[&key("docs/a.md")];
	assert!(a.pending && a.due);
	assert_eq!(a.reread, Reread::NotDue);
	assert_eq!(
		a.stamp.sources,
		BTreeMap::from([(path("src/a.rs"), Some(fake_oid(b"v2")))])
	);
	assert_eq!(a.stamp.upstreams, Vec::<RepoPath>::new());
	assert_eq!(a.reports.len(), 1);

	let b = &documents[&key("docs/b.md")];
	assert!(b.pending && b.due);
	assert_eq!(
		b.stamp.sources,
		BTreeMap::from([(path("docs/a.md"), Some(fake_oid(b"# A\n")))])
	);
	assert_eq!(b.stamp.upstreams, [path("docs/a.md")]);

	let c = &documents[&key("docs/c.md")];
	assert_eq!(
		c.ancestors,
		BTreeSet::from([key("docs/a.md"), key("docs/b.md")])
	);
}

#[test]
fn the_queue_puts_each_upstream_document_before_its_dependants() {
	let mut documents = documents(&setup());
	close(&mut documents);

	let queued =
		queue(&documents, &BTreeSet::new(), &BTreeMap::new(), false).unwrap();

	let at = |file: &str| queued.iter().position(|queued| *queued == key(file));
	assert_eq!(queued.len(), 4, "{queued:?}");
	assert!(at("docs/a.md") < at("docs/b.md"), "{queued:?}");
	assert!(at("docs/b.md") < at("docs/c.md"), "{queued:?}");
}

/// A and D cite the same change. B still has to precede C even when
/// the file C compares would come first.
#[test]
fn source_order_keeps_dependencies_and_includes_upstream_only_reviews() {
	let mut documents = documents(&setup());
	close(&mut documents);
	let by_source = |docs: &BTreeMap<Key, Document>| {
		queue_by_source(docs, &BTreeSet::new(), &BTreeMap::new(), false).unwrap()
	};
	assert_eq!(
		by_source(&documents),
		["docs/a.md", "docs/d.md", "docs/b.md", "docs/c.md"].map(key)
	);
	let mut earlier = documents[&key("docs/a.md")].reports[0].clone();
	earlier.path = path("a.rs");
	documents
		.get_mut(&key("docs/c.md"))
		.unwrap()
		.reports
		.push(earlier);
	assert_eq!(
		by_source(&documents),
		["docs/a.md", "docs/d.md", "docs/b.md", "docs/c.md"].map(key)
	);
}

/// A live document without an outcome cannot be queued: the first one, in
/// the evaluation's order, is named. Every live document is judged under
/// some context, so the test takes the judgements away itself.
#[test]
fn the_first_live_document_without_an_outcome_is_named() {
	let tree = setup();
	let mut evaluation = evaluate(&tree, Some("default"));
	let read = &tree.2;
	let unjudged = [path("docs/c.md"), path("docs/b.md")];
	for subject in &mut evaluation.subjects {
		let local =
			subject
				.document()
				.and_then(|document| match &document.document {
					DocumentId::Local(path) => Some(path.clone()),
					DocumentId::Remote(_) => None,
				});
		if local.is_some_and(|path| unjudged.contains(&path)) {
			subject.judgement = None;
		}
	}

	let refused = live(
		&evaluation,
		&read.inventory,
		read.configs.projects(),
		read.configs.project(),
	);

	assert_eq!(
		refused.map(|live| live.len()),
		Err(NotJudged {
			document: DocumentId::Local(path("docs/b.md"))
		})
	);
}
