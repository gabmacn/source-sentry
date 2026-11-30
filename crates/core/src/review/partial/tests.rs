use std::collections::BTreeSet;

use super::{narrowed, selection};
use crate::claims::{Inventory, discover};
use crate::config::ConfigSet;
use crate::model::DocumentId;
use crate::mutate::{DocumentDiff, Expectation, Selection, SourceSpec, diff};
use crate::testing::{FakeHistory, FakeSnapshot, fake_oid, path};

/// A source attested at `content`, in a lockfile's JSON.
fn attested(source: &str, content: &str) -> String {
	format!(
		r#"{{"oid": "{}", "path": "{source}", "reviewed": {{"at": "2026-11-01T00:00:00Z", "by": "Bruno Costa"}}}}"#,
		fake_oid(content.as_bytes())
	)
}

/// A history whose only commit holds `src/a.rs` as `v1`, `db/0.sql` and
/// `db/1.txt`, and a working tree where `src/a.rs` is `v2`, `db/0.sql` is
/// gone and `db/2.sql` is new. `docs/guide.md` declares `/src/a.rs`, then
/// `/db/*.sql`, whose attested members are `db/0.sql` and `db/1.txt`, and
/// then `/db/*.txt`, which matches `db/1.txt` now. `db/1.txt` has therefore
/// left the first pattern while the second one still includes it.
fn setup() -> (FakeHistory, FakeSnapshot, Inventory) {
	let mut history = FakeHistory::new();
	history.commit(
		"2026-11-01T00:00:00Z".parse().unwrap(),
		&[
			("src/a.rs", Some(b"v1\n".as_slice())),
			("db/0.sql", Some(b"zero\n".as_slice())),
			("db/1.txt", Some(b"one\n".as_slice())),
		],
	);
	let entry = format!(
		r#"{{"sources": [{}, {{"members": [{}, {}], "pattern": "/db/*.sql"}}, {{"members": [], "pattern": "/db/*.txt"}}]}}"#,
		attested("/src/a.rs", "v1\n"),
		attested("/db/0.sql", "zero\n"),
		attested("/db/1.txt", "one\n"),
	);
	let lockfile = format!(
		r#"{{"documents": {{"guide.md": {entry}}}, "retired": {{}}, "schema": 1}}"#
	);
	let snapshot = FakeSnapshot::checkout(&history)
		.with_file(
			".source-sentry/source-sentry.yaml",
			b"version: 1\ndefine:\n  classes:\n    internal-docs: {}\n",
		)
		.with_file("src/a.rs", b"v2\n")
		.without_file("db/0.sql")
		.with_file("db/2.sql", b"two\n")
		.with_file("docs/guide.md", b"# Guide\n")
		.with_file("docs/source-sentry.lock", lockfile.as_bytes());
	let configs = ConfigSet::load(&snapshot).unwrap();
	let inventory = discover(&snapshot, &configs).unwrap();
	(history, snapshot, inventory)
}

/// The comparison of the guide's sources that `selection` names.
fn compare(
	(history, snapshot, inventory): &(FakeHistory, FakeSnapshot, Inventory),
	selection: &Selection,
) -> DocumentDiff {
	diff(
		snapshot,
		history,
		inventory,
		&DocumentId::Local(path("docs/guide.md")),
		selection,
	)
	.unwrap()
}

#[test]
fn narrowing_binds_what_a_comparison_of_the_picked_sources_binds() {
	let tree = setup();
	let whole = compare(&tree, &Selection::All);
	assert_eq!(whole.sources.len(), 3);

	for picked in [
		vec![0],
		vec![1],
		vec![2],
		vec![0, 1],
		vec![1, 2],
		vec![0, 1, 2],
	] {
		let picked: BTreeSet<usize> = picked.into_iter().collect();
		let chosen = selection(&whole, &picked);

		assert_eq!(
			narrowed(&whole, &picked),
			compare(&tree, &chosen),
			"picked {picked:?}"
		);
	}
}

#[test]
fn a_former_member_is_absent_unless_another_picked_source_includes_it() {
	let tree = setup();
	let whole = compare(&tree, &Selection::All);
	let left = Expectation::Absent {
		path: path("db/1.txt"),
	};
	let kept = Expectation::Present {
		path: path("db/1.txt"),
		oid: fake_oid(b"one\n"),
	};

	let alone = narrowed(&whole, &BTreeSet::from([1]));
	let together = narrowed(&whole, &BTreeSet::from([1, 2]));

	assert!(alone.expectations.contains(&left));
	assert!(!together.expectations.contains(&left));
	assert!(together.expectations.contains(&kept));
}

#[test]
fn a_selection_names_each_picked_source_by_its_spelling_and_kind() {
	let tree = setup();
	let whole = compare(&tree, &Selection::All);

	assert_eq!(
		selection(&whole, &BTreeSet::from([0, 2, 7])),
		Selection::Declared(vec![
			SourceSpec::Path("/src/a.rs".to_owned()),
			SourceSpec::Pattern("/db/*.txt".to_owned()),
		])
	);
}
