//! `init`.

use super::{BASE, REPOSITORY, Tree, local, markdown, path};
use crate::claims::Unclaimed;
use crate::model::{ClassName, Declaration};
use crate::mutate::Registered;
use crate::mutate::{
	Candidates, InitRequest, MutateError, Placement, init, init_preview,
	recheck_init,
};
use crate::ports::{PlannedWrite, Precondition};

/// A repository whose `docs` is a root by config, with two unclaimed
/// documents and one on-file document, and a file outside every root.
fn adoption() -> Tree {
	Tree::new(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.yaml", "root: true\n"),
		("docs/a.md", "# A\n"),
		("docs/guides/b.md", "# B\n"),
		("docs/c.md", &markdown("  classes: ['privacy']\n")),
		("notes/x.md", "# X\n"),
	])
}

#[test]
fn the_preview_lists_roots_claims_and_candidates() {
	let tree = adoption();
	let preview = init_preview(&tree.configs, &tree.inventory);
	assert_eq!(preview.roots, [path("docs")]);
	assert_eq!(preview.claims.len(), 1);
	assert_eq!(preview.claims[0].document, local("docs/c.md"));
	assert_eq!(preview.claims[0].placement, Placement::OnFile);
	assert_eq!(
		preview.candidates,
		[
			Unclaimed {
				inherit_from: None,
				path: path("docs/a.md"),
				root: path("docs"),
			},
			Unclaimed {
				inherit_from: None,
				path: path("docs/guides/b.md"),
				root: path("docs"),
			},
		]
	);
}

/// Candidates are registered unattested, in one lockfile at their
/// root, and never reviewed.
#[test]
fn every_candidate_is_registered_unattested() {
	let tree = adoption();
	let request = InitRequest {
		classes: vec![ClassName::new("internal-docs").unwrap()],
		..InitRequest::default()
	};
	let planned =
		init(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
	let [write] = planned.plan.writes.as_slice() else {
		panic!("expected one lockfile");
	};
	assert_eq!(write.path, path("docs/source-sentry.lock"));
	assert_eq!(write.precondition, Precondition::Absent);
	assert_eq!(planned.summary.registered.len(), 2);
	assert!(
		planned
			.summary
			.registered
			.iter()
			.all(|registered| registered.created)
	);

	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(after.inventory.unclaimed, [] as [Unclaimed; 0]);
	let expected = Declaration {
		classes: vec![ClassName::new("internal-docs").unwrap()],
		..Declaration::default()
	};
	assert_eq!(after.claim(&local("docs/a.md")).declaration, expected);
	assert_eq!(
		after.claim(&local("docs/guides/b.md")).declaration,
		expected
	);
}

#[test]
fn chosen_candidates_only() {
	let tree = adoption();
	let request = InitRequest {
		candidates: Candidates::Only(vec![path("docs/a.md")]),
		..InitRequest::default()
	};
	let planned =
		init(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(after.inventory.unclaimed.len(), 1);
	assert_eq!(after.inventory.unclaimed[0].path, path("docs/guides/b.md"));

	let request = InitRequest {
		candidates: Candidates::Only(vec![path("notes/x.md")]),
		..InitRequest::default()
	};
	let error =
		init(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap_err();
	assert!(
		matches!(error, MutateError::NotACandidate { .. }),
		"{error:?}"
	);
}

/// `init` refuses the owners that `track` refuses.
#[test]
fn an_owner_with_a_control_character_is_refused() {
	let tree = adoption();
	let request = InitRequest {
		owners: vec!["ops\nforged".to_owned()],
		..InitRequest::default()
	};

	let error =
		init(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap_err();

	assert!(
		matches!(&error, MutateError::InvalidOwner { owner } if owner == "ops\nforged"),
		"{error:?}"
	);
}

#[test]
fn nothing_to_adopt_plans_nothing() {
	let tree = Tree::new(&[(REPOSITORY, BASE), ("notes/x.md", "# X\n")]);
	let planned = init(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&InitRequest::default(),
	)
	.unwrap();
	assert_eq!(planned.plan.writes, [] as [PlannedWrite; 0]);
	assert_eq!(planned.summary.registered, [] as [Registered; 0]);
}

#[test]
fn adoption_refuses_a_candidate_that_gains_a_claim_while_it_waits() {
	let tree = adoption();
	let planned = init(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&InitRequest::default(),
	)
	.unwrap();
	let edited = Tree::of(
		tree
			.snapshot
			.with_file("docs/a.md", b"---\nsource-sentry: {}\n---\n# A\n"),
	);

	let error =
		recheck_init(&edited.snapshot, &edited.inventory, &planned).unwrap_err();

	assert!(
		matches!(error, MutateError::NotACandidate { ref path, .. } if path.as_str() == "docs/a.md"),
		"{error:?}"
	);
}

#[test]
fn adoption_keeps_the_approved_candidates_after_unrelated_edits() {
	let tree = adoption();
	let planned = init(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&InitRequest::default(),
	)
	.unwrap();
	let edited = Tree::of(
		tree
			.snapshot
			.with_file("docs/a.md", b"# Edited A\n")
			.with_file("docs/new.md", b"# New candidate\n"),
	);

	recheck_init(&edited.snapshot, &edited.inventory, &planned).unwrap();
	let applied = edited.apply(&planned.plan);

	applied.assert_clean();
	assert_eq!(applied.text("docs/a.md"), "# Edited A\n");
	assert_eq!(applied.inventory.unclaimed[0].path, path("docs/new.md"));
}
