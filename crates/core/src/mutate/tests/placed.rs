//! A document paired with where its declaration lives.

use super::{local, remote};
use crate::claims::Location;
use crate::mutate::repo::{LockfileEntry, Placed};
use crate::mutate::{MutateError, Placement, Target};
use crate::testing::path;

/// Each placement that fits its document's kind pairs with it, and gives
/// back the document, the placement and where the declaration is written.
#[test]
fn a_placement_that_fits_the_document_pairs_with_it() {
	let on_file = Placed::new(&local("docs/a.md"), Placement::OnFile).unwrap();
	assert_eq!(on_file, Placed::OnFile(path("docs/a.md")));
	assert_eq!(
		on_file.location().unwrap(),
		Location::field(path("docs/a.md"), "source-sentry")
	);

	let lockfile = Placement::Lockfile {
		directory: path("docs"),
	};
	let in_lockfile = Placed::new(&local("docs/a.md"), lockfile.clone()).unwrap();
	assert!(matches!(
		&in_lockfile,
		Placed::Lockfile(LockfileEntry::Local { path: found, .. }) if *found == path("docs/a.md")
	));
	assert_eq!(
		(in_lockfile.document(), in_lockfile.placement()),
		(local("docs/a.md"), lockfile)
	);
	assert_eq!(
		in_lockfile.location().unwrap(),
		Location::field(path("docs/source-sentry.lock"), "documents[\"a.md\"]")
	);

	let owner = Placement::Remote {
		project: path(""),
		owner: "legal".to_owned(),
	};
	let in_owner = Placed::new(&remote("abstract:a"), owner.clone()).unwrap();
	assert_eq!(
		(in_owner.document(), in_owner.placement()),
		(remote("abstract:a"), owner)
	);
	assert_eq!(
		in_owner.location().unwrap(),
		Location::field(
			path(".source-sentry/remotes/legal.lock"),
			"documents[\"abstract:a\"]"
		)
	);
}

/// A placement that does not fit its document's kind is refused.
#[test]
fn a_placement_that_does_not_fit_the_document_is_refused() {
	let owner = Placement::Remote {
		project: path(""),
		owner: "legal".to_owned(),
	};
	for (document, placement) in [
		(local("docs/a.md"), owner),
		(remote("abstract:a"), Placement::OnFile),
		(
			remote("abstract:a"),
			Placement::Lockfile {
				directory: path("docs"),
			},
		),
	] {
		let error = Placed::new(&document, placement.clone()).unwrap_err();
		assert!(
			matches!(
				&error,
				MutateError::TargetMismatch { document: found, target }
					if *found == document && *target == Target::from(&placement)
			),
			"{document}: {error:?}"
		);
	}
}
