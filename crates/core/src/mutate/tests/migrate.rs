//! Schema migration.

use super::{BASE, REPOSITORY, Tree, lockfile, path};
use crate::mutate::{LockfileSchema, MutateError, migrate};
use crate::ports::PlannedWrite;

#[test]
fn a_current_tree_plans_nothing() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.lock", &lockfile(&[], &[])),
		(".source-sentry/remotes/legal.lock", &lockfile(&[], &[])),
	]);
	let planned = migrate(&tree.snapshot, &tree.inventory).unwrap();
	assert_eq!(planned.plan.writes, [] as [PlannedWrite; 0]);
	assert_eq!(planned.summary.current, 1);
	assert_eq!(
		planned.summary.lockfiles,
		[
			LockfileSchema {
				path: path(".source-sentry/remotes/legal.lock"),
				schema: 1,
			},
			LockfileSchema {
				path: path("docs/source-sentry.lock"),
				schema: 1,
			},
		]
	);
}

/// The schema is read after a leading byte order mark, as the lockfile is.
#[test]
fn a_byte_order_mark_does_not_hide_the_schema() {
	let marked = format!("\u{FEFF}{}", lockfile(&[], &[]));
	let tree =
		Tree::new(&[(REPOSITORY, BASE), ("docs/source-sentry.lock", &marked)]);
	tree.assert_clean();

	let planned = migrate(&tree.snapshot, &tree.inventory).unwrap();
	assert_eq!(planned.plan.writes, [] as [PlannedWrite; 0]);
	assert_eq!(
		planned.summary.lockfiles,
		[LockfileSchema {
			path: path("docs/source-sentry.lock"),
			schema: 1,
		}]
	);
}

#[test]
fn an_unknown_schema_is_refused() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.lock",
			r#"{"documents": {}, "retired": {}, "schema": 2}"#,
		),
	]);
	let error = migrate(&tree.snapshot, &tree.inventory).unwrap_err();
	assert!(
		matches!(error, MutateError::UnknownSchema { found: 2, .. }),
		"{error:?}"
	);
}

#[test]
fn an_invalid_current_lockfile_is_refused() {
	for (path, text) in [
		(
			"docs/source-sentry.lock",
			r#"{"documents": "invalid", "schema": 1}"#,
		),
		(
			".source-sentry/remotes/legal.lock",
			r#"{"documents": {}, "retired": {}, "schema": 1, "extra": true}"#,
		),
	] {
		let tree = Tree::new(&[(REPOSITORY, BASE), (path, text)]);
		let error = migrate(&tree.snapshot, &tree.inventory).unwrap_err();
		assert!(
			matches!(&error, MutateError::InvalidLockfile { path: found, .. } if found.as_str() == path),
			"{path}: {error:?}"
		);
	}
}

#[test]
fn an_unreadable_schema_is_refused() {
	let tree = Tree::new(&[(REPOSITORY, BASE), ("docs/source-sentry.lock", "{")]);
	let error = migrate(&tree.snapshot, &tree.inventory).unwrap_err();
	assert!(
		matches!(error, MutateError::UnreadableSchema { .. }),
		"{error:?}"
	);
}

/// An owner lockfile whose name breaks the owner-name rule is refused, as
/// discovery refuses it, rather than reported current.
#[test]
fn an_owner_lockfile_with_an_invalid_name_is_refused() {
	for owner in ["legal team", "team@other", ".hidden", "con"] {
		let file = format!(".source-sentry/remotes/{owner}.lock");
		let tree = Tree::new(&[(REPOSITORY, BASE), (&file, &lockfile(&[], &[]))]);
		let error = migrate(&tree.snapshot, &tree.inventory).unwrap_err();
		assert!(
			matches!(
				&error,
				MutateError::InvalidOwnerLockfileName { path, owner: found }
					if path.as_str() == file && found == owner
			),
			"{owner}: {error:?}"
		);
	}
}
