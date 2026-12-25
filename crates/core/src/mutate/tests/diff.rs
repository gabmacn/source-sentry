//! `diff`.

use super::{
	BASE, REPOSITORY, REVIEWER, Tree, at, attested, local, lockfile, oid, path,
	present,
};
use crate::mutate::{
	AttestRequest, Baseline, Current, Expectation, MutateError, Selection,
	SourceSpec, attest, diff, recording_refusal,
};
use crate::ports::{Canonical, Refusal};
use crate::testing::{FakeHistory, FakeSnapshot};

/// A history whose only commit holds `src/a.rs` as `v1` and `db/0.sql`, and
/// a working tree where `src/a.rs` is `v2`, `db/0.sql` is gone and
/// `db/1.sql` is new. `docs/guide.md` was attested against the commit.
fn setup() -> (FakeHistory, Tree) {
	let mut history = FakeHistory::new();
	history.commit(
		"2026-11-01T00:00:00Z".parse().unwrap(),
		&[
			("src/a.rs", Some(b"v1\n".as_slice())),
			("db/0.sql", Some(b"zero\n".as_slice())),
		],
	);
	let entry = format!(
		r#"{{"sources": [{}, {{"members": [{}], "pattern": "/db/*.sql"}}]}}"#,
		attested("/src/a.rs", "v1\n"),
		attested("/db/0.sql", "zero\n"),
	);
	let snapshot = FakeSnapshot::checkout(&history)
		.with_file(REPOSITORY, BASE.as_bytes())
		.with_file("src/a.rs", b"v2\n")
		.without_file("db/0.sql")
		.with_file("db/1.sql", b"one\n")
		.with_file("docs/guide.md", b"# Guide\n")
		.with_file(
			"docs/source-sentry.lock",
			lockfile(&[("guide.md", &entry)], &[]).as_bytes(),
		);
	(history, Tree::of(snapshot))
}

/// An already resolved selection retains the declaration's source kind.
#[test]
fn typed_selection_distinguishes_identically_spelled_sources() {
	let (history, tree) = setup();
	let snapshot = tree.snapshot.with_file(
		"docs/source-sentry.lock",
		lockfile(
			&[(
				"guide.md",
				r#"{"sources": [{"path": "/src/a.rs"}, {"pattern": "/src/a.rs"}]}"#,
			)],
			&[],
		)
		.as_bytes(),
	);
	let tree = Tree::of(snapshot);
	for spec in [
		SourceSpec::Path("/src/a.rs".to_owned()),
		SourceSpec::Pattern("/src/a.rs".to_owned()),
	] {
		let pattern = matches!(spec, SourceSpec::Pattern(_));
		let result = diff(
			&tree.snapshot,
			&history,
			&tree.inventory,
			&local("docs/guide.md"),
			&Selection::Declared(vec![spec]),
		)
		.unwrap();
		assert_eq!(result.sources.len(), 1);
		assert_eq!(result.sources[0].pattern, pattern);
	}
}

#[test]
fn baselines_come_from_history_and_expectations_feed_attest() {
	let (history, tree) = setup();
	let document = local("docs/guide.md");
	let result = diff(
		&tree.snapshot,
		&history,
		&tree.inventory,
		&document,
		&Selection::All,
	)
	.unwrap();

	let source = &result.sources[0];
	assert_eq!(source.declared, "/src/a.rs");
	let [entry] = source.entries.as_slice() else {
		panic!("expected one entry");
	};
	assert_eq!(
		entry.baseline,
		Baseline::Available {
			oid: oid("v1\n"),
			content: b"v1\n".to_vec(),
		}
	);
	assert_eq!(
		entry.current,
		Current::Present {
			oid: oid("v2\n"),
			content: Some(b"v2\n".to_vec()),
		}
	);
	assert!(entry.is_changed());

	let pattern = &result.sources[1];
	assert!(pattern.pattern);
	let [removed, added] = pattern.entries.as_slice() else {
		panic!("expected two entries");
	};
	assert_eq!(removed.path, path("db/0.sql"));
	assert_eq!(removed.current, Current::Missing);
	assert_eq!(added.path, path("db/1.sql"));
	assert_eq!(added.baseline, Baseline::Unattested);

	assert_eq!(
		result.expectations,
		[
			Expectation::Absent {
				path: path("db/0.sql"),
			},
			present("db/1.sql", "one\n"),
			present("src/a.rs", "v2\n"),
		]
	);

	// The developer passes what `diff` emitted to `attest`.
	let request = AttestRequest {
		document,
		selection: Selection::All,
		expectations: Some(result.expectations),
		reviewer: Some(REVIEWER.to_owned()),
		at: at(),
		reread: false,
	};
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	tree.apply(&planned.plan).assert_clean();
}

/// A blob missing from the object database is reported, not
/// guessed.
#[test]
fn a_missing_blob_is_baseline_unavailable() {
	let (mut history, tree) = setup();
	history.forget_blob(&oid("v1\n"));
	let result = diff(
		&tree.snapshot,
		&history,
		&tree.inventory,
		&local("docs/guide.md"),
		&Selection::Sources(vec!["/src/a.rs".to_owned()]),
	)
	.unwrap();
	assert_eq!(result.sources.len(), 1);
	assert_eq!(
		result.sources[0].entries[0].baseline,
		Baseline::Unavailable { oid: oid("v1\n") }
	);
	assert_eq!(result.expectations, [present("src/a.rs", "v2\n")]);
}

#[test]
fn an_untracked_document_is_refused() {
	let (history, tree) = setup();
	let error = diff(
		&tree.snapshot,
		&history,
		&tree.inventory,
		&local("docs/other.md"),
		&Selection::All,
	)
	.unwrap_err();
	assert!(matches!(error, MutateError::NotTracked { .. }), "{error:?}");
}

/// `attest` refuses a selection with a file that git lists as unmerged: a
/// path source, a match of a pattern, or an attested member that was deleted
/// from disk. `diff` still shows it, and says that it is refused.
#[test]
fn unmerged_sources_are_shown_and_not_attested() {
	let document = local("docs/guide.md");
	for (file, source, other) in [
		("src/a.rs", "/src/a.rs", "/db/*.sql"),
		("db/1.sql", "/db/*.sql", "/src/a.rs"),
		("db/0.sql", "/db/*.sql", "/src/a.rs"),
	] {
		let (history, tree) = setup();
		let tree = Tree::of(tree.snapshot.with_conflict(file));
		let compare = |selection: &Selection| {
			diff(
				&tree.snapshot,
				&history,
				&tree.inventory,
				&document,
				selection,
			)
			.unwrap()
		};
		let review = |selection: Selection, expectations| {
			attest(
				&tree.snapshot,
				&tree.inventory,
				&AttestRequest {
					document: document.clone(),
					selection,
					expectations,
					reviewer: Some(REVIEWER.to_owned()),
					at: at(),
					reread: false,
				},
			)
		};

		let shown = compare(&Selection::All);
		let refused: Vec<&str> = shown
			.sources
			.iter()
			.filter(|source| source.is_refused())
			.map(|source| source.declared.as_str())
			.collect();
		assert_eq!(refused, [source]);
		for expectations in [None, Some(shown.expectations)] {
			let result = review(Selection::All, expectations);
			assert!(
				matches!(&result, Err(MutateError::UnmergedSources { paths, .. })
					if paths == &[path(file)]),
				"{file}: {result:?}"
			);
		}

		let selection = Selection::Sources(vec![other.to_owned()]);
		assert!(!compare(&selection).sources[0].is_refused());
		review(selection, None).unwrap();
	}
}

/// `attest` replaces the file that holds the declaration, so it refuses one
/// without a canonical oid, and `recording_refusal` says so with the same
/// error. Another file's filter does not matter to it.
#[test]
fn a_declaration_file_without_an_oid_cannot_record_a_review() {
	let document = local("docs/guide.md");
	for (file, is_refused) in
		[("docs/source-sentry.lock", true), ("docs/guide.md", false)]
	{
		let (_, tree) = setup();
		let tree = Tree::of(tree.snapshot.with_canonical(
			file,
			Canonical::Refused(Refusal::UnsupportedFilter {
				filter: "secret".to_owned(),
				attribute_origin: ".gitattributes:1".to_owned(),
			}),
		));

		let refusal =
			recording_refusal(&tree.snapshot, &tree.inventory, &document).unwrap();
		assert_eq!(refusal.is_some(), is_refused, "{file}: {refusal:?}");
		let result = attest(
			&tree.snapshot,
			&tree.inventory,
			&AttestRequest {
				document: document.clone(),
				selection: Selection::All,
				expectations: None,
				reviewer: Some(REVIEWER.to_owned()),
				at: at(),
				reread: false,
			},
		);
		assert_eq!(
			result.err().map(|error| error.to_string()),
			refusal.map(|error| error.to_string()),
			"{file}"
		);
	}
}
