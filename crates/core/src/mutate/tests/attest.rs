//! `attest`.

use super::{
	BASE, REPOSITORY, REVIEW, REVIEWER, SOURCE, Tree, at, attested, local,
	lockfile, markdown, oid, path, present, review, seal_of, series_config,
};
use crate::claims::DiagnosticKind;
use crate::model::{
	Attestation, DocumentId, Member, PathSource, PatternSource, Review,
	SourceDecl,
};
use crate::mutate::{
	AttestMode, AttestRequest, AttestedEntry, CompletionCheck, Expectation,
	Mismatch, MutateError, Selection, SourceSpec, UntrackRequest, attest,
	attest_with_mode, untrack,
};
use crate::ports::{BytesHash, Canonical, Refusal, Snapshot as _};

/// An attestation of every source of `document`, without expectations.
fn request(document: DocumentId) -> AttestRequest {
	AttestRequest {
		document,
		selection: Selection::All,
		expectations: None,
		reviewer: Some(REVIEWER.to_owned()),
		at: at(),
		reread: false,
	}
}

/// A tree whose `docs/guide.md` declares `/src/a.rs` on-file.
fn on_file() -> Tree {
	Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		(
			"docs/guide.md",
			&markdown("  sources:\n    - path: '/src/a.rs'\n"),
		),
	])
}

/// A tree whose `docs/source-sentry.lock` lists `guide.md` with `/src/a.rs`
/// and the pattern `/db/*.sql`, which matches two files.
fn in_lockfile(members: &str) -> Tree {
	let entry = format!(
		r#"{{"sources": [{{"path": "/src/a.rs"}}, {{"members": [{members}], "pattern": "/db/*.sql"}}]}}"#
	);
	Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("db/1.sql", "one\n"),
		("db/2.sql", "two\n"),
		("docs/guide.md", "# Guide\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("guide.md", &entry)], &[]),
		),
	])
}

/// The declared sources of `document` in `tree`.
fn sources(tree: &Tree, document: &str) -> Vec<SourceDecl> {
	tree.claim(&local(document)).declaration.sources.clone()
}

/// The first pattern source of `document` in `tree`. Lockfiles sort sources
/// by their declared path or pattern, so position says little.
fn pattern_of(tree: &Tree, document: &str) -> PatternSource {
	sources(tree, document)
		.into_iter()
		.find_map(|source| match source {
			SourceDecl::Pattern(pattern) => Some(pattern),
			SourceDecl::Path(_) => None,
		})
		.expect("a pattern source")
}

/// The first path source of `document` in `tree`.
fn path_of(tree: &Tree, document: &str) -> PathSource {
	sources(tree, document)
		.into_iter()
		.find_map(|source| match source {
			SourceDecl::Path(path) => Some(path),
			SourceDecl::Pattern(_) => None,
		})
		.expect("a path source")
}

/// Who confirmed `source`, and when, if it is attested.
fn reviewed(source: &PathSource) -> Option<Review> {
	source
		.attestation
		.as_ref()
		.map(|attestation| attestation.reviewed.clone())
}

#[test]
fn on_file_records_current_oids_and_keeps_other_bytes() {
	let tree = on_file();
	let planned = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("docs/guide.md")),
	)
	.unwrap();
	assert_eq!(planned.plan.writes.len(), 1);
	assert_eq!(planned.plan.writes[0].path, path("docs/guide.md"));
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let text = after.text("docs/guide.md");
	assert!(text.starts_with("---\ntitle: 'Guide'\n"), "{text}");
	assert!(text.ends_with("---\n# Guide\n\nBody.\n"), "{text}");
	let declared = sources(&after, "docs/guide.md");
	let [SourceDecl::Path(source)] = declared.as_slice() else {
		panic!("expected one path source");
	};
	assert_eq!(
		source.attestation,
		Some(Attestation {
			oid: oid(SOURCE),
			reviewed: review(),
		})
	);
	// Without the reread option, the document's own date is untouched.
	assert_eq!(
		after.claim(&local("docs/guide.md")).declaration.reviewed,
		None
	);
	assert_eq!(planned.summary.expectations, [present("src/a.rs", SOURCE)]);
	assert_eq!(planned.summary.review, review());
	assert_eq!(
		planned.summary.sources[0].entries,
		[AttestedEntry {
			path: path("src/a.rs"),
			previous: None,
			recorded: Some(oid(SOURCE)),
		}]
	);
}

#[test]
fn in_a_lockfile_with_matching_expectations() {
	let tree = in_lockfile("");
	let mut request = request(local("docs/guide.md"));
	request.expectations = Some(vec![
		present("db/2.sql", "two\n"),
		present("src/a.rs", SOURCE),
		present("db/1.sql", "one\n"),
	]);
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	assert_eq!(planned.plan.writes[0].path, path("docs/source-sentry.lock"));
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(pattern_of(&after, "docs/guide.md").reviewed, Some(review()));
	assert_eq!(
		pattern_of(&after, "docs/guide.md").members,
		[
			Member {
				oid: oid("one\n"),
				path: "/db/1.sql".to_owned(),
				reviewed: review(),
			},
			Member {
				oid: oid("two\n"),
				path: "/db/2.sql".to_owned(),
				reviewed: review(),
			},
		]
	);
}

/// A removal alone renews the pattern's review. The surviving members
/// keep their own reviewers, even in a legacy pattern without a review.
#[test]
fn a_removal_preserves_the_reviews_of_the_remaining_members() {
	let tree = in_lockfile(
		&[
			attested("/db/0.sql", "zero\n"),
			attested("/db/1.sql", "one\n"),
			attested("/db/2.sql", "two\n"),
		]
		.join(", "),
	);
	let document = "docs/guide.md";
	let before = pattern_of(&tree, document);
	let mut request = request(local(document));
	request.selection = Selection::Sources(vec!["/db/*.sql".to_owned()]);
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	let after = tree.apply(&planned.plan);
	let pattern = pattern_of(&after, document);
	assert_eq!(pattern.reviewed, Some(review()));
	assert_eq!(pattern.members, before.members[1..]);

	request.at = "2026-11-08T12:00:00Z".parse().unwrap();
	request.reviewer = None;
	let again = attest(&after.snapshot, &after.inventory, &request).unwrap();
	assert_eq!(again.plan.writes, Vec::new());
	assert_eq!(again.summary.expectations.len(), 2);
	let renewed = attest_with_mode(
		&after.snapshot,
		&after.inventory,
		&request,
		AttestMode::Reconfirm,
	)
	.unwrap();
	let renewed = after.apply(&renewed.plan);
	let pattern = pattern_of(&renewed, document);
	let anonymous = Review::new(request.at, None);
	assert_eq!(pattern.reviewed.as_ref(), Some(&anonymous));
	assert!(
		pattern
			.members
			.iter()
			.all(|member| member.reviewed == anonymous)
	);
	assert_eq!(renewed.claim(&request.document).declaration.reviewed, None);
}

/// A single file can already be current as a path but stale as a member.
/// Its one expectation guards both baselines, which are renewed separately.
#[test]
fn overlapping_sources_compare_against_their_own_attestations() {
	let entry = format!(
		r#"{{"sources": [{}, {{"pattern": "../src/*.rs", "members": [{}]}}]}}"#,
		attested("/src/a.rs", SOURCE),
		attested("../src/a.rs", "old\n"),
	);
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/guide.md", "# Guide\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("guide.md", &entry)], &[]),
		),
	]);
	let document = "docs/guide.md";
	let planned =
		attest(&tree.snapshot, &tree.inventory, &request(local(document))).unwrap();
	assert_eq!(planned.summary.expectations, [present("src/a.rs", SOURCE)]);
	let after = tree.apply(&planned.plan);
	assert_eq!(path_of(&after, document), path_of(&tree, document));
	let pattern = pattern_of(&after, document);
	assert_eq!(pattern.reviewed, Some(review()));
	assert_eq!(pattern.members[0].reviewed, review());
	assert_eq!(pattern.members[0].oid, oid(SOURCE));
}

/// With no changes, even a noncanonical frontmatter layout stays intact.
#[test]
fn unchanged_sources_leave_frontmatter_alone_until_a_reread() {
	let document = "docs/guide.md";
	let text = markdown(&format!(
		"  sources:\n    - path: ../src/a.rs\n      oid: '{}'\n      reviewed:\n        by: Bruno Costa\n        at: 2026-11-01T00:00:00Z\n",
		oid(SOURCE),
	));
	let tree =
		Tree::new(&[(REPOSITORY, BASE), ("src/a.rs", SOURCE), (document, &text)]);
	let mut request = request(local(document));
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	assert_eq!(planned.plan.writes, Vec::new());
	assert_eq!(planned.summary.expectations, [present("src/a.rs", SOURCE)]);
	request.reread = true;
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(path_of(&after, document), path_of(&tree, document));
	assert_eq!(
		after.claim(&request.document).declaration.reviewed,
		Some(review())
	);
}

/// A match the reviewer did not see refuses the attestation.
#[test]
fn an_unseen_pattern_addition_is_a_mismatch() {
	let tree = in_lockfile("");
	let tree = Tree::of(tree.snapshot.with_file("db/3.sql", b"three\n"));
	let mut request = request(local("docs/guide.md"));
	request.expectations = Some(vec![
		present("src/a.rs", SOURCE),
		present("db/1.sql", "one\n"),
		present("db/2.sql", "two\n"),
	]);
	let error = attest(&tree.snapshot, &tree.inventory, &request).unwrap_err();
	let MutateError::ExpectationMismatch { mismatches, .. } = error else {
		panic!("expected a mismatch, got {error:?}");
	};
	assert_eq!(
		mismatches,
		[Mismatch::Unexpected(present("db/3.sql", "three\n"))]
	);
}

#[test]
fn a_changed_or_unselected_expectation_is_a_mismatch() {
	let tree = in_lockfile("");
	let mut request = request(local("docs/guide.md"));
	request.selection = Selection::Sources(vec!["/src/a.rs".to_owned()]);
	request.expectations = Some(vec![
		present("src/a.rs", "an older version\n"),
		present("db/1.sql", "one\n"),
	]);
	let error = attest(&tree.snapshot, &tree.inventory, &request).unwrap_err();
	let MutateError::ExpectationMismatch { mismatches, .. } = error else {
		panic!("expected a mismatch, got {error:?}");
	};
	assert_eq!(
		mismatches,
		[
			Mismatch::Differs {
				expected: present("db/1.sql", "one\n"),
				actual: None,
			},
			Mismatch::Differs {
				expected: present("src/a.rs", "an older version\n"),
				actual: Some(present("src/a.rs", SOURCE)),
			},
		]
	);
}

/// Only a pattern's membership acknowledges a removal, and the
/// expectations must name it.
#[test]
fn a_removal_is_acknowledged_through_the_pattern() {
	let gone = attested("/db/0.sql", "zero\n");
	let tree = in_lockfile(&gone);
	let mut request = request(local("docs/guide.md"));
	request.selection = Selection::Sources(vec!["/db/*.sql".to_owned()]);
	request.expectations = Some(vec![
		present("db/1.sql", "one\n"),
		present("db/2.sql", "two\n"),
	]);
	let error = attest(&tree.snapshot, &tree.inventory, &request).unwrap_err();
	let MutateError::ExpectationMismatch { mismatches, .. } = error else {
		panic!("expected a mismatch, got {error:?}");
	};
	let removal = Expectation::Absent {
		path: path("db/0.sql"),
	};
	assert_eq!(mismatches, [Mismatch::Unexpected(removal.clone())]);

	request.expectations.as_mut().unwrap().push(removal);
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	let entries = &planned.summary.sources[0].entries;
	assert_eq!(entries[0].path, path("db/0.sql"));
	assert_eq!(entries[0].recorded, None);
	let after = tree.apply(&planned.plan);
	assert_eq!(pattern_of(&after, "docs/guide.md").members.len(), 2);
	assert_eq!(pattern_of(&after, "docs/guide.md").reviewed, Some(review()));
	// The path source was not selected, so it stays unattested.
	assert_eq!(path_of(&after, "docs/guide.md").attestation, None);
}

#[test]
fn the_reread_option_alone_updates_the_document_review() {
	let tree = on_file();
	let mut request = request(local("docs/guide.md"));
	request.reread = true;
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	assert!(planned.summary.reread);
	let after = tree.apply(&planned.plan);
	assert_eq!(
		after.claim(&local("docs/guide.md")).declaration.reviewed,
		Some(review())
	);
}

/// A `living` series entry completes when every source
/// is attested.
#[test]
fn a_living_series_entry_completes_once_fully_attested() {
	let entry = r#"{"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}"#;
	let tree = Tree::new(&[
		(REPOSITORY, &series_config("living")),
		("src/a.rs", SOURCE),
		("src/b.rs", "fn b() {}\n"),
		("proposals/v1.md", "# v1\n"),
		(
			"proposals/source-sentry.lock",
			&lockfile(&[("v1.md", entry)], &[]),
		),
	]);
	let document = local("proposals/v1.md");

	// One source of two leaves the entry incomplete.
	let mut partial = request(document.clone());
	partial.selection = Selection::Sources(vec!["/src/a.rs".to_owned()]);
	let planned = attest(&tree.snapshot, &tree.inventory, &partial).unwrap();
	assert_eq!(planned.summary.completed, None);
	let tree = tree.apply(&planned.plan);
	assert_eq!(tree.claim(&document).declaration.completed, None);

	// The second completes it, since the first is still fresh.
	let mut rest = request(document.clone());
	rest.selection = Selection::Sources(vec!["/src/b.rs".to_owned()]);
	let planned = attest(&tree.snapshot, &tree.inventory, &rest).unwrap();
	assert_eq!(planned.summary.completed, Some(review()));
	let tree = tree.apply(&planned.plan);
	assert_eq!(tree.claim(&document).declaration.completed, Some(review()));
	tree.assert_clean();

	// Completion is recorded once and never recomputed.
	let mut again = request(document.clone());
	again.at = "2026-12-01T00:00:00Z".parse().unwrap();
	let planned = attest(&tree.snapshot, &tree.inventory, &again).unwrap();
	assert_eq!(planned.summary.completed, None);
	let tree = tree.apply(&planned.plan);
	assert_eq!(tree.claim(&document).declaration.completed, Some(review()));
}

/// A `living` series entry `proposals/v1.md` whose sources, given as JSON, are
/// `/src/b.rs` followed by `pattern`. `src/a.rs` and `src/b.rs` exist.
fn series_entry(pattern: &str) -> Tree {
	let entry = format!(r#"{{"sources": [{{"path": "/src/b.rs"}}{pattern}]}}"#);
	Tree::new(&[
		(REPOSITORY, &series_config("living")),
		("src/a.rs", SOURCE),
		("src/b.rs", "fn b() {}\n"),
		("proposals/v1.md", "# v1\n"),
		(
			"proposals/source-sentry.lock",
			&lockfile(&[("v1.md", &entry)], &[]),
		),
	])
}

/// Attests `/src/b.rs` alone in `tree`, and returns the completion the
/// summary announces and the one the declaration records afterwards.
fn complete_with_b(tree: &Tree) -> (Option<Review>, Option<Review>) {
	let document = local("proposals/v1.md");
	let mut request = request(document.clone());
	request.selection = Selection::Sources(vec!["/src/b.rs".to_owned()]);
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(
		reviewed(&path_of(&after, "proposals/v1.md")),
		Some(review())
	);
	let recorded = after.claim(&document).declaration.completed.clone();
	(planned.summary.completed, recorded)
}

/// A pattern that matches nothing and was never reviewed withholds the
/// completion of a `living` series entry, as it refuses an attestation of
/// every source; the selected source is still attested.
#[test]
fn an_unreviewed_empty_pattern_withholds_completion() {
	let tree = series_entry(r#", {"pattern": "/db/*.sql"}"#);
	assert_eq!(complete_with_b(&tree), (None, None));
	let error = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("proposals/v1.md")),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::UnattestedEmptyPattern { .. }),
		"{error:?}"
	);
}

/// Once the empty pattern has been reviewed, or is removed, the entry
/// completes.
#[test]
fn a_reviewed_or_removed_empty_pattern_lets_the_entry_complete() {
	let reviewed = series_entry(&format!(
		r#", {{"pattern": "/db/*.sql", "reviewed": {REVIEW}}}"#
	));
	assert_eq!(complete_with_b(&reviewed), (Some(review()), Some(review())));
	let removed = series_entry("");
	assert_eq!(complete_with_b(&removed), (Some(review()), Some(review())));
}

/// A pattern whose members are all attested at their current oids counts
/// toward completion.
#[test]
fn a_fresh_pattern_with_members_lets_the_entry_complete() {
	let tree = series_entry(&format!(
		r#", {{"members": [{}], "pattern": "/src/a*.rs", "reviewed": {REVIEW}}}"#,
		attested("/src/a.rs", SOURCE)
	));
	assert_eq!(complete_with_b(&tree), (Some(review()), Some(review())));
}

/// The previews for attesting and removing a source both depend on what
/// the other sources currently cover, even if the entry stays incomplete.
#[test]
fn approval_rechecks_retained_source_contents_and_pattern_membership() {
	let document = local("proposals/v1.md");
	let mut attest_request = request(document.clone());
	attest_request.selection = Selection::Sources(vec!["/src/b.rs".to_owned()]);
	let untrack_request = UntrackRequest {
		document,
		sources: vec![SourceSpec::Path("/src/b.rs".to_owned())],
		at: at(),
		recorder: None,
	};
	let checks = |tree: &Tree| {
		let attest =
			attest(&tree.snapshot, &tree.inventory, &attest_request).unwrap();
		let untrack =
			untrack(&tree.snapshot, &tree.inventory, &untrack_request).unwrap();
		[
			attest.summary.completion_check.unwrap(),
			untrack.summary.completion_check.unwrap(),
		]
	};
	let tree = series_entry(&format!(
		r#", {{"members": [{}], "pattern": "/src/[ac].rs", "reviewed": {REVIEW}}}"#,
		attested("/src/a.rs", SOURCE)
	));
	let stale = Tree::of(tree.snapshot.clone().with_file("src/a.rs", b"changed"));
	let stale_again = Tree::of(
		stale
			.snapshot
			.clone()
			.with_file("src/a.rs", b"changed again"),
	);
	let added =
		Tree::of(tree.snapshot.clone().with_file("src/c.rs", b"new member"));
	let removed = Tree::of(tree.snapshot.clone().without_file("src/a.rs"));
	let other = Tree::of(tree.snapshot.clone().with_file("src/b.rs", b"handled"));
	let matches = |check: &CompletionCheck, fresh: &Tree| {
		check
			.still_matches(&fresh.snapshot, &fresh.inventory)
			.unwrap()
	};

	for check in checks(&tree) {
		assert!(check.completes());
		assert!(matches(&check, &tree));
		assert!(matches(&check, &other));
		assert!(!matches(&check, &stale));
		assert!(!matches(&check, &added));
		assert!(!matches(&check, &removed));
	}
	for check in checks(&stale) {
		assert!(!check.completes());
		assert!(matches(&check, &stale));
		assert!(!matches(&check, &tree));
		assert!(!matches(&check, &stale_again));
	}
}

#[test]
fn a_records_only_entry_never_gets_completed() {
	let entry = r#"{"sources": [{"path": "/src/a.rs"}]}"#;
	let tree = Tree::new(&[
		(REPOSITORY, &series_config("records-only")),
		("src/a.rs", SOURCE),
		("proposals/v1.md", "# v1\n"),
		(
			"proposals/source-sentry.lock",
			&lockfile(&[("v1.md", entry)], &[]),
		),
	]);
	let planned = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("proposals/v1.md")),
	)
	.unwrap();
	assert_eq!(planned.summary.completed, None);
}

/// A relative pattern's members are written relative to the
/// document.
#[test]
fn a_relative_pattern_keeps_relative_members() {
	let entry = r#"{"sources": [{"pattern": "../src/*.rs"}]}"#;
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/guide.md", "# Guide\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("guide.md", entry)], &[]),
		),
	]);
	let planned = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("docs/guide.md")),
	)
	.unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(
		pattern_of(&after, "docs/guide.md").members[0].path,
		"../src/a.rs"
	);
}

/// `attest` never touches a record.
#[test]
fn a_sealed_record_is_refused() {
	let entry = format!(
		r#"{{"seal": {}, "sources": [{}]}}"#,
		seal_of("# Audit\n"),
		attested("/src/a.rs", SOURCE)
	);
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", "changed\n"),
		("audits/a.md", "# Audit\n"),
		(
			"audits/source-sentry.lock",
			&lockfile(&[("a.md", &entry)], &[]),
		),
	]);
	let error = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("audits/a.md")),
	)
	.unwrap_err();
	assert!(matches!(error, MutateError::Sealed { .. }), "{error:?}");
}

/// No oid is guessed for a filtered source.
#[test]
fn a_source_without_a_canonical_oid_is_refused() {
	let tree = on_file();
	let reason = Refusal::UnsupportedFilter {
		filter: "crypt".to_owned(),
		attribute_origin: ".gitattributes:1".to_owned(),
	};
	let tree = Tree::of(
		tree
			.snapshot
			.with_canonical("src/a.rs", Canonical::Refused(reason.clone())),
	);
	let error = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("docs/guide.md")),
	)
	.unwrap_err();
	let MutateError::NotCanonical {
		path: file,
		reason: found,
	} = &error
	else {
		panic!("expected a refusal, got {error:?}");
	};
	assert_eq!(file, &path("src/a.rs"));
	assert_eq!(found, &reason);
	assert!(error.to_string().contains("--rev"), "{error}");
}

/// A pattern that matches nothing and was never attested is not recorded.
#[test]
fn a_new_empty_pattern_is_refused() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		(
			"docs/guide.md",
			&markdown("  sources:\n    - pattern: '/db/*.sql'\n"),
		),
	]);
	for reread in [false, true] {
		let mut request = request(local("docs/guide.md"));
		request.reread = reread;
		let error = attest(&tree.snapshot, &tree.inventory, &request).unwrap_err();
		assert!(
			matches!(error, MutateError::UnattestedEmptyPattern { .. }),
			"{error:?}"
		);
	}
}

/// Selecting an overlapping path leaves the pattern and its members untouched.
#[test]
fn attesting_an_overlapping_path_keeps_the_pattern_review() {
	let entry = format!(
		r#"{{"sources": [{{"path": "/db/1.sql"}}, {{
			"pattern": "/db/*.sql",
			"reviewed": {{"at": "2026-01-01T00:00:00Z", "by": "Earlier reviewer"}},
			"members": [{}]
		}}]}}"#,
		attested("/db/1.sql", "old\n"),
	);
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("db/1.sql", "new\n"),
		("docs/guide.md", "# Guide\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("guide.md", &entry)], &[]),
		),
	]);
	let before = pattern_of(&tree, "docs/guide.md");
	let mut request = request(local("docs/guide.md"));
	request.selection = Selection::Sources(vec!["/db/1.sql".to_owned()]);
	let planned = attest(&tree.snapshot, &tree.inventory, &request).unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(pattern_of(&after, "docs/guide.md"), before);
	assert_eq!(reviewed(&path_of(&after, "docs/guide.md")), Some(review()));
	request.selection = Selection::Sources(vec!["/db/*.sql".to_owned()]);
	let planned = attest(&after.snapshot, &after.inventory, &request).unwrap();
	let after = after.apply(&planned.plan);
	let pattern = pattern_of(&after, "docs/guide.md");
	assert_eq!(pattern.reviewed, Some(review()));
	assert_eq!(pattern.members[0].reviewed, review());
	assert_eq!(pattern.members[0].oid, oid("new\n"));
}

/// An explicitly named source that is missing is an error, but
/// only when it is selected.
#[test]
fn a_missing_source_refuses_only_when_selected() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		(
			"docs/guide.md",
			&markdown(
				"  sources:\n    - path: '/src/a.rs'\n    - path: '/src/gone.rs'\n",
			),
		),
	]);
	let document = local("docs/guide.md");
	let error =
		attest(&tree.snapshot, &tree.inventory, &request(document.clone()))
			.unwrap_err();
	assert!(
		matches!(error, MutateError::MissingSource { .. }),
		"{error:?}"
	);

	let mut selected = request(document);
	selected.selection = Selection::Sources(vec!["/src/a.rs".to_owned()]);
	assert!(attest(&tree.snapshot, &tree.inventory, &selected).is_ok());
}

#[test]
fn other_refusals() {
	let tree = on_file();
	let document = local("docs/guide.md");

	let mut unknown = request(document.clone());
	unknown.selection = Selection::Sources(vec!["/src/b.rs".to_owned()]);
	let error = attest(&tree.snapshot, &tree.inventory, &unknown).unwrap_err();
	assert!(
		matches!(error, MutateError::UnknownSource { .. }),
		"{error:?}"
	);

	let mut email = request(document.clone());
	email.reviewer = Some("ana@example.com".to_owned());
	let error = attest(&tree.snapshot, &tree.inventory, &email).unwrap_err();
	assert!(
		matches!(error, MutateError::InvalidReviewer { .. }),
		"{error:?}"
	);

	let error =
		attest(&tree.snapshot, &tree.inventory, &request(local("src/a.rs")))
			.unwrap_err();
	assert!(matches!(error, MutateError::NotTracked { .. }), "{error:?}");

	let empty = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/guide.md", &markdown("  classes: ['privacy']\n")),
	]);
	let error = attest(
		&empty.snapshot,
		&empty.inventory,
		&request(document.clone()),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::NothingToAttest { .. }),
		"{error:?}"
	);
	let mut reread = request(document);
	reread.reread = true;
	assert!(attest(&empty.snapshot, &empty.inventory, &reread).is_ok());
}

/// The plan carries the hash of the bytes each rewritten file was read as,
/// the bytes its new contents were computed from.
#[test]
fn a_plan_carries_the_hash_of_the_bytes_it_was_read_from() {
	for (tree, file) in [
		(on_file(), "docs/guide.md"),
		(in_lockfile(""), "docs/source-sentry.lock"),
	] {
		let planned = attest(
			&tree.snapshot,
			&tree.inventory,
			&request(local("docs/guide.md")),
		)
		.unwrap();
		let [write] = planned.plan.writes.as_slice() else {
			panic!("expected one write, got {:?}", planned.plan.writes);
		};
		assert_eq!(write.path, path(file));
		let read = tree.snapshot.read(&path(file)).unwrap();
		assert_eq!(
			write.precondition.read_hash(),
			Some(BytesHash::of(&read)),
			"{file}"
		);
	}
}

/// A file saved after the plan was made refuses the plan, even when git
/// would store the saved bytes as the object the plan expects, such as other
/// line endings; the file as it was read does not.
#[test]
fn a_save_after_planning_refuses_the_plan_even_as_the_same_object() {
	let tree = on_file();
	let planned = attest(
		&tree.snapshot,
		&tree.inventory,
		&request(local("docs/guide.md")),
	)
	.unwrap();
	let document = path("docs/guide.md");
	let read = tree.text("docs/guide.md");
	let saved = Tree::of(
		tree
			.snapshot
			.clone()
			.with_file(document.as_str(), read.replace('\n', "\r\n").as_bytes())
			.with_canonical(document.as_str(), Canonical::Oid(oid(&read))),
	);

	assert_eq!(saved.try_apply(&planned.plan).err(), Some(document));
	assert!(tree.try_apply(&planned.plan).is_ok());
}

/// Two attestations in a row each read the lockfile as the one before left
/// it, so the second is not refused because of the first. A plan made before
/// the first was applied is.
#[test]
fn consecutive_attestations_are_each_planned_from_a_fresh_read() {
	let entry = r#"{"sources": [{"path": "/src/a.rs"}]}"#;
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/guide.md", "# Guide\n"),
		("docs/other.md", "# Other\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("guide.md", entry), ("other.md", entry)], &[]),
		),
	]);
	let plan = |tree: &Tree, document: &str| {
		attest(&tree.snapshot, &tree.inventory, &request(local(document)))
			.unwrap()
			.plan
	};
	let early = plan(&tree, "docs/other.md");
	let first = tree.apply(&plan(&tree, "docs/guide.md"));

	assert_eq!(
		first.try_apply(&early).err(),
		Some(path("docs/source-sentry.lock"))
	);
	let second = first.apply(&plan(&first, "docs/other.md"));
	second.assert_clean();
	for document in ["docs/guide.md", "docs/other.md"] {
		let declared = sources(&second, document);
		let [SourceDecl::Path(source)] = declared.as_slice() else {
			panic!("expected one path source of {document}");
		};
		assert_eq!(reviewed(source), Some(review()), "{document}");
	}
}

/// Two entries with the same version are refused alike, whichever of them
/// the error is about.
#[test]
fn every_entry_with_a_duplicate_version_is_refused() {
	let tree = Tree::new(&[
		(REPOSITORY, &series_config("living")),
		("proposals/v02.md", "# Two\n"),
		("proposals/v2.md", "# Two\n"),
		(
			"proposals/source-sentry.lock",
			&lockfile(&[("v02.md", "{}"), ("v2.md", "{}")], &[]),
		),
	]);
	for document in ["proposals/v02.md", "proposals/v2.md"] {
		let result = attest(
			&tree.snapshot,
			&tree.inventory,
			&AttestRequest {
				reread: true,
				..request(local(document))
			},
		);
		let Err(MutateError::DocumentHasErrors { diagnostics, .. }) = result else {
			panic!("{document} must be refused: {result:?}");
		};
		assert_eq!(diagnostics.len(), 1, "{document}");
		assert_eq!(diagnostics[0].kind, DiagnosticKind::DuplicateVersion);
	}
}
