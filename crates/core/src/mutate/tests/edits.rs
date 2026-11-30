//! Tests of the check that a written lockfile parses back unchanged.

use crate::adapters::lockfile::LocalLockfile;
use crate::model::Declaration;
use crate::mutate::MutateError;
use crate::mutate::edits::round_tripped;
use crate::testing::path;

/// A lockfile in `docs` that tracks `docs/a.md` with `declaration`.
fn tracking(declaration: Declaration) -> LocalLockfile {
	let mut lockfile = LocalLockfile::new(path("docs"));
	lockfile.documents.insert(path("docs/a.md"), declaration);
	lockfile
}

#[test]
fn a_lockfile_that_parses_back_equal_is_written() {
	let lockfile = tracking(Declaration::default());

	let bytes = round_tripped(
		&path("docs/source-sentry.lock"),
		b"bytes".to_vec(),
		&lockfile,
		&lockfile.clone(),
	);

	assert_eq!(bytes.unwrap(), b"bytes");
}

#[test]
fn other_values_under_the_same_keys_fail_the_round_trip() {
	let written = tracking(Declaration::default());
	let reread = tracking(Declaration {
		owners: vec!["Carla".to_owned()],
		..Declaration::default()
	});

	let error = round_tripped(
		&path("docs/source-sentry.lock"),
		b"bytes".to_vec(),
		&written,
		&reread,
	)
	.unwrap_err();

	assert!(
		matches!(&error, MutateError::RoundTrip { path: at } if *at == path("docs/source-sentry.lock")),
		"expected a round-trip error, got {error:?}"
	);
}
