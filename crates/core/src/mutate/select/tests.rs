//! Which sources a selection picks, and which selections are refused.

use crate::claims::discover;
use crate::config::ConfigSet;
use crate::model::DocumentId;
use crate::mutate::{DocumentDiff, MutateError, Selection, SourceSpec, diff};
use crate::testing::{FakeHistory, FakeSnapshot, path};

/// The comparison of `docs/guide.md`, which declares the path `/src/a.rs`
/// and the pattern `/src/a.rs`, spelled alike, then the pattern
/// `/db/*.sql`, for the sources that `selection` names.
fn compare(selection: &Selection) -> Result<DocumentDiff, MutateError> {
	let history = FakeHistory::new();
	let entry = r#"{"sources": [{"path": "/src/a.rs"}, {"pattern": "/src/a.rs"}, {"pattern": "/db/*.sql"}]}"#;
	let lockfile = format!(
		r#"{{"documents": {{"guide.md": {entry}}}, "retired": {{}}, "schema": 1}}"#
	);
	let snapshot = FakeSnapshot::working_tree(None)
		.with_file(
			".source-sentry/source-sentry.yaml",
			b"version: 1\ndefine:\n  classes:\n    internal-docs: {}\n",
		)
		.with_file("src/a.rs", b"a\n")
		.with_file("db/0.sql", b"zero\n")
		.with_file("docs/guide.md", b"# Guide\n")
		.with_file("docs/source-sentry.lock", lockfile.as_bytes());
	let configs = ConfigSet::load(&snapshot).unwrap();
	let inventory = discover(&snapshot, &configs).unwrap();
	diff(
		&snapshot,
		&history,
		&inventory,
		&DocumentId::Local(path("docs/guide.md")),
		selection,
	)
}

/// The declared spelling and kind of each source `selection` picks.
fn picked(selection: &Selection) -> Vec<(String, bool)> {
	compare(selection)
		.unwrap()
		.sources
		.into_iter()
		.map(|source| (source.declared, source.pattern))
		.collect()
}

/// The selector that an unknown name was refused for.
fn unknown(selection: &Selection) -> String {
	match compare(selection) {
		Err(MutateError::UnknownSource { selector, .. }) => selector,
		other => panic!("expected an unknown source, got {other:?}"),
	}
}

#[test]
fn a_given_name_picks_every_source_of_that_spelling() {
	let both = vec![
		("/src/a.rs".to_owned(), false),
		("/src/a.rs".to_owned(), true),
	];

	assert_eq!(
		picked(&Selection::Sources(vec!["/src/a.rs".to_owned()])),
		both
	);
	assert_eq!(
		picked(&Selection::Sources(vec!["/db/*.sql".to_owned()])),
		[("/db/*.sql".to_owned(), true)]
	);
}

#[test]
fn a_declared_name_picks_the_source_of_its_kind_alone() {
	assert_eq!(
		picked(&Selection::Declared(vec![SourceSpec::Path(
			"/src/a.rs".to_owned()
		)])),
		[("/src/a.rs".to_owned(), false)]
	);
	assert_eq!(
		picked(&Selection::Declared(vec![SourceSpec::Pattern(
			"/src/a.rs".to_owned()
		)])),
		[("/src/a.rs".to_owned(), true)]
	);
}

#[test]
fn an_empty_selection_of_either_kind_selects_nothing() {
	for selection in [
		Selection::Sources(Vec::new()),
		Selection::Declared(Vec::new()),
	] {
		assert!(
			matches!(
				compare(&selection),
				Err(MutateError::NothingSelected { .. })
			),
			"{selection:?}"
		);
	}
}

#[test]
fn the_first_unknown_name_is_refused_as_written() {
	assert_eq!(
		unknown(&Selection::Sources(vec![
			"/src/a.rs".to_owned(),
			"/src/b.rs".to_owned(),
			"/src/c.rs".to_owned(),
		])),
		"/src/b.rs"
	);
	// A pattern cannot be named as a path source, even when they are
	// spelled alike.
	assert_eq!(
		unknown(&Selection::Declared(vec![
			SourceSpec::Pattern("/db/*.sql".to_owned()),
			SourceSpec::Path("/db/*.sql".to_owned()),
			SourceSpec::Path("/src/c.rs".to_owned()),
		])),
		"/db/*.sql"
	);
}
