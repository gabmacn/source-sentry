//! Document renames preserve reviews while changing their path identities.

use super::{
	BASE, PLAIN, REVIEW, SOURCE, Tree, at, attested, local, lockfile, markdown,
	oid, path, remote, seal_of, series_config,
};
use crate::adapters::frontmatter;
use crate::claims::{Diagnostic, DiagnosticKind};
use crate::model::SourceDecl;
use crate::model::SourceGlob;
use crate::mutate::{
	MutateError, Planned, RenameRequest, RenameSourceKind, RenameSummary,
	SourceSpec, UntrackRequest, rename, untrack,
};
use crate::ports::Snapshot as _;
use crate::testing::{FakeHistory, FakeSnapshot};

/// Plans a lockfile rename without needing any committed history.
fn plan(
	tree: &Tree,
	old: &str,
	new: &str,
) -> Result<Planned<RenameSummary>, MutateError> {
	rename(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local(old),
			new: local(new),
		},
	)
}

/// The kind of each diagnostic, in order.
fn kinds(diagnostics: &[Diagnostic]) -> Vec<DiagnosticKind> {
	diagnostics
		.iter()
		.map(|diagnostic| diagnostic.kind)
		.collect()
}

/// A missing lockfile document and its already moved destination.
fn moved(declaration: &str, extra: &[(&str, &str)]) -> Tree {
	let lock = lockfile(&[("guide.md", declaration)], &[]);
	let mut files = vec![
		("docs/source-sentry.lock", lock.as_str()),
		("archive/deep/guide.md", PLAIN),
		("src/a.rs", SOURCE),
	];
	files.extend_from_slice(extra);
	Tree::new(&files)
}

/// Stored reviews, a seal and completion survive an authority change; all
/// relative spellings, including pattern members, retain their targets.
#[test]
fn a_sealed_lockfile_document_keeps_every_marker_and_rebases_sources() {
	let declaration = format!(
		r#"{{"reviewed": {REVIEW}, "completed": {REVIEW}, "seal": {}, "sources": [{}, {{"pattern": "../src/*.rs", "members": [{}]}}]}}"#,
		seal_of(PLAIN),
		attested("../src/a.rs", SOURCE),
		attested("/src/a.rs", SOURCE)
	);
	let tree = moved(&declaration, &[]);
	let before = tree.claim(&local("docs/guide.md")).declaration.clone();
	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	assert_eq!(planned.summary.from.file, path("docs/source-sentry.lock"));
	assert_eq!(
		planned.summary.to.file,
		path("archive/deep/source-sentry.lock")
	);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert!(
		!after
			.snapshot
			.paths()
			.unwrap()
			.contains(&path("docs/source-sentry.lock"))
	);
	let renamed = &after.claim(&local("archive/deep/guide.md")).declaration;
	assert_eq!(renamed.reviewed, before.reviewed);
	assert_eq!(renamed.seal, before.seal);
	assert_eq!(renamed.completed, before.completed);
	let mut expected = before;
	expected.renamed = renamed.renamed.clone();
	if let SourceDecl::Path(source) = &mut expected.sources[0] {
		source.path = "../../src/a.rs".to_owned();
	}
	if let SourceDecl::Pattern(source) = &mut expected.sources[1] {
		source.pattern = "../../src/*.rs".to_owned();
	}
	expected
		.sources
		.sort_by(|left, right| left.declared().cmp(right.declared()));
	assert_eq!(*renamed, expected);
}

/// Patterns that differ once resolved still differ after a rename: a
/// relative pattern keeps its target, so it never becomes a second spelling
/// of a rooted one beside it.
#[test]
fn a_rename_never_makes_two_patterns_one() {
	let declaration =
		r#"{"sources": [{"pattern": "src/*.rs"}, {"pattern": "/src/*.rs"}]}"#;
	let lock = lockfile(&[("guide.md", declaration)], &[]);
	let tree = Tree::new(&[
		("docs/source-sentry.lock", lock.as_str()),
		("guide.md", PLAIN),
		("docs/src/a.rs", SOURCE),
		("src/a.rs", SOURCE),
	]);
	let planned = plan(&tree, "docs/guide.md", "guide.md").unwrap();
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let mut patterns: Vec<&str> = after
		.claim(&local("guide.md"))
		.declaration
		.sources
		.iter()
		.map(SourceDecl::declared)
		.collect();
	patterns.sort_unstable();
	assert_eq!(patterns, ["/src/*.rs", "docs/src/*.rs"]);
}

/// A destination's existing nearest lockfile receives the live declaration
/// while every retirement under the old path stays in its original file.
#[test]
fn destination_authority_receives_the_entry_and_old_tombstones_stay() {
	let tombstone = format!(r#"{{"retired": {REVIEW}}}"#);
	let old = lockfile(&[("guide.md", "{}")], &[("guide.md", &tombstone)]);
	let destination = lockfile(&[("other.md", "{}")], &[]);
	let tree = Tree::new(&[
		("docs/source-sentry.lock", &old),
		("archive/source-sentry.lock", &destination),
		("archive/other.md", PLAIN),
		("archive/deep/guide.md", PLAIN),
	]);
	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	assert_eq!(planned.summary.to.file, path("archive/source-sentry.lock"));
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(after.inventory.tombstones.len(), 1);
	assert_eq!(
		after.inventory.tombstones[0].retired,
		tree.inventory.tombstones[0].retired
	);
	assert_eq!(
		after.inventory.tombstones[0].lockfile,
		path("docs/source-sentry.lock")
	);
	assert!(
		after
			.inventory
			.claims_of(&local("docs/guide.md"))
			.next()
			.is_none()
	);
	assert!(after.text("docs/source-sentry.lock").contains("retired"));
}

/// A rename can remain within the same ancestor lockfile.
#[test]
fn a_root_lockfile_keeps_authority_over_the_destination() {
	let tree = Tree::new(&[
		(
			"source-sentry.lock",
			&lockfile(&[("docs/guide.md", "{}")], &[]),
		),
		("archive/deep/guide.md", PLAIN),
	]);
	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	assert_eq!(planned.summary.to.file, path("source-sentry.lock"));
	tree.apply(&planned.plan).assert_clean();
}

/// On-file provenance comes from HEAD; the arrived declaration is rebased
/// without changing other frontmatter keys, line endings or body bytes.
#[test]
fn an_on_file_declaration_travels_and_keeps_other_bytes() {
	let text = markdown(&format!("  reviewed:\n    at: 2026-11-01T00:00:00Z\n    by: Bruno Costa\n  sources:\n    - path: ../src/a.rs\n      oid: '{}'\n      reviewed:\n        at: 2026-11-01T00:00:00Z\n        by: Bruno Costa\n    - pattern: ../src/*.rs\n      members:\n        - path: ../src/a.rs\n          oid: '{}'\n          reviewed:\n            at: 2026-11-01T00:00:00Z\n            by: Bruno Costa\n", oid(SOURCE), oid(SOURCE))).replace('\n', "\r\n");
	let mut history = FakeHistory::new();
	let head = history.commit(at(), &[("docs/guide.md", Some(text.as_bytes()))]);
	let tree = Tree::of(
		FakeSnapshot::working_tree(Some(head))
			.with_file("archive/deep/guide.md", text.as_bytes())
			.with_file("src/a.rs", SOURCE.as_bytes()),
	);
	let planned = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local("docs/guide.md"),
			new: local("archive/deep/guide.md"),
		},
	)
	.unwrap();
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let result = after.text("archive/deep/guide.md");
	assert!(result.starts_with("---\r\ntitle: 'Guide'\r\n"));
	assert!(result.ends_with("---\r\n# Guide\r\n\r\nBody.\r\n"));
	let before = frontmatter::read(&path("docs/guide.md"), text.as_bytes())
		.unwrap()
		.unwrap();
	let declaration = &after.claim(&local("archive/deep/guide.md")).declaration;
	assert_eq!(declaration.reviewed, before.reviewed);
	assert_eq!(declaration.sources[0].declared(), "../../src/a.rs");
	let SourceDecl::Pattern(pattern) = &declaration.sources[1] else {
		panic!("pattern");
	};
	assert_eq!(pattern.members[0].path, "../../src/a.rs");
	assert_eq!(pattern.members[0].oid, oid(SOURCE));
}

/// On-file destinations must preserve a committed origin declaration and
/// must not already have an independent declaration at HEAD.
#[test]
fn ambiguous_on_file_origins_are_refused() {
	let original = markdown("  sources:\n    - path: /src/a.rs\n");
	let altered = markdown("  sources: []\n");
	for (committed, arrived, destination) in [
		(false, original.as_str(), false),
		(true, altered.as_str(), false),
		(true, original.as_str(), true),
	] {
		let mut history = FakeHistory::new();
		if committed {
			let mut files = vec![("docs/guide.md", Some(original.as_bytes()))];
			if destination {
				files.push(("archive/guide.md", Some(original.as_bytes())));
			}
			history.commit(at(), &files);
		}
		let tree = Tree::of(
			FakeSnapshot::working_tree(history.head())
				.with_file("archive/guide.md", arrived.as_bytes())
				.with_file("src/a.rs", SOURCE.as_bytes()),
		);
		let result = rename(
			&tree.snapshot,
			&history,
			&tree.configs,
			&tree.inventory,
			&RenameRequest {
				at: at(),
				by: Some(super::REVIEWER.to_owned()),
				old: local("docs/guide.md"),
				new: local("archive/guide.md"),
			},
		);
		assert!(
			matches!(result, Err(MutateError::RenameRefused { .. })),
			"{result:?}"
		);
	}
}

/// An on-file declaration may move only to another declaration-capable
/// file; otherwise it would silently stop being discovered.
#[test]
fn an_on_file_destination_requires_a_declaration_adapter() {
	let original = markdown("  sources: []\n");
	let mut history = FakeHistory::new();
	history.commit(at(), &[("docs/guide.md", Some(original.as_bytes()))]);
	let tree = Tree::of(
		FakeSnapshot::working_tree(history.head())
			.with_file("guide.pdf", original.as_bytes()),
	);
	let result = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local("docs/guide.md"),
			new: local("guide.pdf"),
		},
	);
	assert!(
		matches!(result, Err(MutateError::NotDeclarationCapable { .. })),
		"{result:?}"
	);
}

/// The nearest lockfile of the destination may already list it, so no
/// declaration moves there until that lockfile can be read, wherever the
/// declaration is written, whether or not the document changes directory or
/// project. A lockfile that has no authority over the destination does not
/// matter, even when it has authority over the old path.
#[test]
fn an_unreadable_nearest_lockfile_refuses_the_destination() {
	let declared = markdown("  sources: []\n");
	let attempt = |on_file: bool, broken: &str, new: &str| {
		let old = "docs/guide.md";
		let listed = lockfile(&[("guide.md", "{}")], &[]);
		let mut history = FakeHistory::new();
		let committed = if on_file { declared.as_str() } else { PLAIN };
		let head = history.commit(at(), &[(old, Some(committed.as_bytes()))]);
		let mut snapshot = FakeSnapshot::working_tree(Some(head))
			.with_file("app/.source-sentry/source-sentry.yaml", BASE.as_bytes())
			.with_file(new, committed.as_bytes())
			.with_file(broken, b"{\n<<<<<<< HEAD\n");
		if !on_file {
			snapshot =
				snapshot.with_file("docs/source-sentry.lock", listed.as_bytes());
		}
		let tree = Tree::of(snapshot);
		rename(
			&tree.snapshot,
			&history,
			&tree.configs,
			&tree.inventory,
			&RenameRequest {
				at: at(),
				by: Some(super::REVIEWER.to_owned()),
				old: local(old),
				new: local(new),
			},
		)
	};

	for (on_file, broken, new) in [
		(true, "archive/source-sentry.lock", "archive/guide.md"),
		(true, "archive/source-sentry.lock", "archive/deep/guide.md"),
		(true, "source-sentry.lock", "archive/guide.md"),
		(true, "docs/source-sentry.lock", "docs/manual.md"),
		(true, "app/source-sentry.lock", "app/guide.md"),
		(false, "archive/source-sentry.lock", "archive/guide.md"),
		(false, "app/source-sentry.lock", "app/guide.md"),
	] {
		let result = attempt(on_file, broken, new);
		assert!(
			matches!(
				&result,
				Err(MutateError::InvalidLockfile { path: found, .. })
					if *found == path(broken)
			),
			"{broken}, {new}, on-file {on_file}: {result:?}"
		);
	}

	for (on_file, broken, new) in [
		(true, "docs/source-sentry.lock", "archive/guide.md"),
		(true, "source-sentry.lock", "app/guide.md"),
		(true, "archive/deep/source-sentry.lock", "archive/guide.md"),
		(false, "archive/deep/source-sentry.lock", "archive/guide.md"),
	] {
		let result = attempt(on_file, broken, new);
		assert!(
			result.is_ok(),
			"{broken}, {new}, on-file {on_file}: {result:?}"
		);
	}
}

/// An old path without a declaration may be listed by its nearest lockfile
/// when that cannot be read, so the refusal names the lockfile to correct. A
/// readable lockfile, or an unreadable one without authority over the old
/// path, leaves the document undeclared.
#[test]
fn an_unreadable_lockfile_of_the_old_path_is_named() {
	let attempt = |lock: &str, contents: &str| {
		let tree = Tree::new(&[(lock, contents), ("archive/guide.md", PLAIN)]);
		plan(&tree, "docs/deep/guide.md", "archive/guide.md")
	};
	let conflict = "{\n<<<<<<< HEAD\n";

	for lock in ["docs/deep/source-sentry.lock", "docs/source-sentry.lock"] {
		let result = attempt(lock, conflict);
		assert!(
			matches!(
				&result,
				Err(MutateError::InvalidLockfile { path: found, .. })
					if *found == path(lock)
			),
			"{lock}: {result:?}"
		);
	}

	for (lock, contents) in [
		("docs/source-sentry.lock", lockfile(&[], &[])),
		("other/source-sentry.lock", conflict.to_owned()),
	] {
		let result = attempt(lock, &contents);
		assert!(
			matches!(&result, Err(MutateError::RenameRefused { .. })),
			"{lock}: {result:?}"
		);
	}
}

/// Dependents may be declared in frontmatter or sealed lockfile entries;
/// updating their source metadata preserves every review and seal.
#[test]
fn on_file_and_sealed_dependents_follow_the_renamed_source() {
	let on_file = markdown(&format!(
		"  sources:\n    - path: docs/guide.md\n      oid: '{}'\n      reviewed:\n        at: 2026-11-01T00:00:00Z\n        by: Bruno Costa\n",
		oid(PLAIN)
	));
	let sealed = format!(
		r#"{{"seal": {}, "sources": [{}]}}"#,
		seal_of(PLAIN),
		attested("docs/guide.md", PLAIN)
	);
	let tree = moved(
		"{}",
		&[
			("reader.md", &on_file),
			("record.txt", PLAIN),
			(
				"source-sentry.lock",
				&lockfile(&[("record.txt", &sealed)], &[]),
			),
		],
	);
	let before = tree.claim(&local("record.txt")).declaration.seal.clone();
	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	for document in ["reader.md", "record.txt"] {
		let SourceDecl::Path(source) =
			&after.claim(&local(document)).declaration.sources[0]
		else {
			panic!("path");
		};
		assert_eq!(source.path, "archive/deep/guide.md");
		assert_eq!(
			source
				.attestation
				.as_ref()
				.map(|attestation| &attestation.oid),
			Some(&oid(PLAIN))
		);
	}
	assert_eq!(after.claim(&local("record.txt")).declaration.seal, before);
}

/// Editing the moved document does not invent reviews of its new content;
/// dependent baselines stay at the oid that was actually reviewed.
#[test]
fn edited_content_keeps_the_old_review_oid() {
	let dependent =
		format!(r#"{{"sources": [{}]}}"#, attested("/docs/guide.md", PLAIN));
	let tree = Tree::new(&[
		(
			"source-sentry.lock",
			&lockfile(&[("docs/guide.md", "{}"), ("reader.txt", &dependent)], &[]),
		),
		("reader.txt", PLAIN),
		("archive/guide.md", "Changed content\n"),
	]);
	let planned = plan(&tree, "docs/guide.md", "archive/guide.md").unwrap();
	let after = tree.apply(&planned.plan);
	let SourceDecl::Path(source) =
		&after.claim(&local("reader.txt")).declaration.sources[0]
	else {
		panic!("path");
	};
	assert_eq!(
		source
			.attestation
			.as_ref()
			.map(|attestation| &attestation.oid),
		Some(&oid(PLAIN))
	);
}

/// Existing sources must not become self-dependencies at the new path.
#[test]
fn a_new_self_dependency_is_refused() {
	let tree = moved(r#"{"sources": [{"path": "/archive/deep/guide.md"}]}"#, &[]);
	let Err(MutateError::WouldIntroduce { diagnostics }) =
		plan(&tree, "docs/guide.md", "archive/deep/guide.md")
	else {
		panic!("self dependency must refuse");
	};
	assert!(
		diagnostics
			.iter()
			.any(|diagnostic| diagnostic.kind == DiagnosticKind::SelfDependency)
	);
}

/// Rooted dependent sources, relative dependent sources and remote sources
/// all follow the new path without losing their baseline or review.
#[test]
fn dependent_path_sources_keep_their_reviews() {
	let dependent = format!(
		r#"{{"reviewed": {REVIEW}, "sources": [{}]}}"#,
		attested("guide.md", PLAIN)
	);
	let remote_declaration =
		format!(r#"{{"sources": [{}]}}"#, attested("/docs/guide.md", PLAIN));
	let tree = Tree::new(&[
		(
			"docs/source-sentry.lock",
			&lockfile(
				&[
					("guide.md", "{}"),
					("other.md", &dependent),
					("rooted.md", &remote_declaration),
				],
				&[],
			),
		),
		("docs/other.md", PLAIN),
		("docs/rooted.md", PLAIN),
		("archive/guide.md", PLAIN),
		(
			".source-sentry/remotes/legal.lock",
			&lockfile(&[("abstract:video", &remote_declaration)], &[]),
		),
	]);
	let planned = plan(&tree, "docs/guide.md", "archive/guide.md").unwrap();
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let dependent = &after.claim(&local("docs/other.md")).declaration;
	assert_eq!(dependent.sources[0].declared(), "../archive/guide.md");
	assert_eq!(
		after.claim(&local("docs/rooted.md")).declaration.sources[0].declared(),
		"/archive/guide.md"
	);
	for source in &dependent.sources {
		let SourceDecl::Path(source) = source else {
			panic!("path");
		};
		assert_eq!(
			source
				.attestation
				.as_ref()
				.map(|attestation| &attestation.oid),
			Some(&oid(PLAIN))
		);
	}
	assert_eq!(
		after.claim(&remote("abstract:video")).declaration.sources[0].declared(),
		"/archive/guide.md"
	);
}

/// Reviewed members follow a rename only while the pattern still matches.
/// The unchanged pattern keeps the removed member for `check` to report.
#[test]
fn pattern_reviews_follow_matching_destinations_only() {
	let declaration = format!(
		r#"{{"sources": [{{"pattern": "/**/*.md", "members": [{}]}}, {{"pattern": "/docs/*.md", "members": [{}]}}]}}"#,
		attested("/docs/guide.md", PLAIN),
		attested("/docs/guide.md", PLAIN)
	);
	let tree = moved(
		"{}",
		&[
			("reader.txt", PLAIN),
			(
				"source-sentry.lock",
				&lockfile(&[("reader.txt", &declaration)], &[]),
			),
		],
	);
	let before = tree.claim(&local("reader.txt")).declaration.clone();
	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	assert!(
		planned
			.summary
			.sources
			.iter()
			.any(|source| source.kind == RenameSourceKind::UnmatchedPattern)
	);
	let after = tree.apply(&planned.plan);
	let sources = &after.claim(&local("reader.txt")).declaration.sources;
	let SourceDecl::Pattern(matching) = &sources[0] else {
		panic!("pattern");
	};
	assert_eq!(matching.members[0].path, "/archive/deep/guide.md");
	assert_eq!(matching.members[0].oid, oid(PLAIN));
	assert_eq!(sources[1], before.sources[1]);
}

/// Conflicting pattern baselines are never silently overwritten.
#[test]
fn a_reviewed_destination_member_refuses_the_rename() {
	let declaration = format!(
		r#"{{"sources": [{{"pattern": "/**/*.md", "members": [{}, {}]}}]}}"#,
		attested("/docs/guide.md", PLAIN),
		attested("/archive/deep/guide.md", "different\n")
	);
	let tree = moved(
		"{}",
		&[
			(
				"source-sentry.lock",
				&lockfile(&[("reader.txt", &declaration)], &[]),
			),
			("reader.txt", PLAIN),
		],
	);
	assert!(matches!(
		plan(&tree, "docs/guide.md", "archive/deep/guide.md"),
		Err(MutateError::RenameMemberConflict { .. })
	));
}

/// A sealed document can move only with its sealed content.
#[test]
fn a_changed_record_is_refused() {
	let tree = moved(&format!(r#"{{"seal": {}}}"#, seal_of("different\n")), &[]);
	let Err(MutateError::WouldIntroduce { diagnostics }) =
		plan(&tree, "docs/guide.md", "archive/deep/guide.md")
	else {
		panic!("broken seal must refuse");
	};
	assert!(
		diagnostics
			.iter()
			.any(|diagnostic| diagnostic.kind == DiagnosticKind::BrokenSeal)
	);
}

/// Joining, leaving and changing a version are previewed from parsed series
/// membership, including after the old file has disappeared.
#[test]
fn series_changes_are_described() {
	let config = series_config("records-only");
	for (old, new, before, after) in [
		("docs/guide.md", "proposals/v1.md", None, Some("1")),
		("proposals/v1.md", "docs/guide.md", Some("1"), None),
		("proposals/v1.md", "proposals/v2.md", Some("1"), Some("2")),
	] {
		let tree = Tree::new(&[
			(".source-sentry/source-sentry.yaml", &config),
			("source-sentry.lock", &lockfile(&[(old, "{}")], &[])),
			(new, PLAIN),
		]);
		let planned = plan(&tree, old, new).unwrap();
		assert_eq!(
			planned
				.summary
				.series_before
				.map(|series| series.version.to_string()),
			before.map(str::to_owned)
		);
		assert_eq!(
			planned
				.summary
				.series_after
				.map(|series| series.version.to_string()),
			after.map(str::to_owned)
		);
	}
}

/// A completed entry that leaves a series with a cadence loses the credit
/// for its window, which the summary says. The credit stays with an entry
/// that remains in the series, and one that is not complete, or whose series
/// has no cadence, has none to lose.
#[test]
fn a_completed_entry_that_leaves_its_series_loses_its_credit() {
	let completed = format!(r#"{{"completed": {REVIEW}}}"#);
	let sealed = format!(r#"{{"seal": {}}}"#, seal_of(PLAIN));
	let cadence =
		"schedule:\n  cadence: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}\n";
	let own = "    schedule:\n      cadence: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}\n";
	let removed = "    schedule:\n      cadence: null\n";

	for (lifecycle, schedule, declaration, new, expected) in [
		("living", own, &completed, "docs/guide.md", true),
		("living", cadence, &completed, "docs/guide.md", true),
		("records-only", own, &sealed, "docs/guide.md", true),
		("living", own, &completed, "proposals/v2.md", false),
		("living", own, &"{}".to_owned(), "docs/guide.md", false),
		("living", "", &completed, "docs/guide.md", false),
		(
			"living",
			&format!("{removed}{cadence}"),
			&completed,
			"docs/guide.md",
			false,
		),
	] {
		let config = format!("{}{schedule}", series_config(lifecycle));
		let lock = lockfile(
			&[("proposals/v0.md", "{}"), ("proposals/v1.md", declaration)],
			&[],
		);
		let tree = Tree::new(&[
			(".source-sentry/source-sentry.yaml", &config),
			("source-sentry.lock", &lock),
			("proposals/v0.md", PLAIN),
			(new, PLAIN),
		]);

		let planned = plan(&tree, "proposals/v1.md", new)
			.unwrap_or_else(|error| panic!("{config}: {error}"));

		assert_eq!(planned.summary.loses_credit, expected, "{config} to {new}");
	}
}

/// A rename cannot promote a sealed predecessor to the living head.
#[test]
fn a_rename_that_exposes_a_sealed_head_is_refused() {
	let declaration = format!(r#"{{"seal": {}}}"#, seal_of(PLAIN));
	let tree = Tree::new(&[
		(
			".source-sentry/source-sentry.yaml",
			&series_config("living"),
		),
		(
			"source-sentry.lock",
			&lockfile(
				&[("proposals/v1.md", &declaration), ("proposals/v2.md", "{}")],
				&[],
			),
		),
		("proposals/v1.md", PLAIN),
		("archive/guide.md", PLAIN),
	]);
	let Err(MutateError::WouldIntroduce { diagnostics }) =
		plan(&tree, "proposals/v2.md", "archive/guide.md")
	else {
		panic!("sealed head must refuse");
	};
	assert!(
		diagnostics
			.iter()
			.any(|diagnostic| diagnostic.kind == DiagnosticKind::SealedHead)
	);
}

/// Moving the only entry of a living series out of its pattern would leave
/// the series without a head, which only retiring the series allows.
#[test]
fn moving_the_sole_living_head_out_of_its_series_is_refused() {
	let tree = Tree::new(&[
		(
			".source-sentry/source-sentry.yaml",
			&series_config("living"),
		),
		(
			"source-sentry.lock",
			&lockfile(&[("proposals/v1.md", "{}")], &[]),
		),
		("proposals/other.md", PLAIN),
	]);
	let Err(MutateError::WouldIntroduce { diagnostics }) =
		plan(&tree, "proposals/v1.md", "proposals/other.md")
	else {
		panic!("a living series must keep its head");
	};
	let [diagnostic] = diagnostics.as_slice() else {
		panic!("one refusal expected: {diagnostics:?}");
	};
	assert_eq!(diagnostic.kind, DiagnosticKind::MissingHead);
	assert_eq!(diagnostic.document, Some(local("proposals/v1.md")));
	assert_eq!(
		diagnostic.location.file,
		path(".source-sentry/source-sentry.yaml")
	);
	assert!(
		diagnostic.message.contains(
			"`proposals/v1.md` is the living head of the series `proposals`"
		) && diagnostic.message.contains("requires retiring the series"),
		"{}",
		diagnostic.message
	);
}

/// A head may move when the series keeps an entry, within its pattern or
/// through another member, and records-only series need no head.
#[test]
fn a_series_that_keeps_a_head_or_needs_none_allows_the_rename() {
	for (lifecycle, members, old, new) in [
		(
			"living",
			&["proposals/v1.md"][..],
			"proposals/v1.md",
			"proposals/v2.md",
		),
		(
			"living",
			&["proposals/v1.md", "proposals/v2.md"],
			"proposals/v2.md",
			"proposals/other.md",
		),
		(
			"living",
			&["proposals/v1.md", "proposals/v2.md"],
			"proposals/v1.md",
			"proposals/other.md",
		),
		(
			"records-only",
			&["proposals/v1.md"],
			"proposals/v1.md",
			"proposals/other.md",
		),
	] {
		let entries: Vec<_> =
			members.iter().map(|member| (*member, "{}")).collect();
		let lock = lockfile(&entries, &[]);
		let config = series_config(lifecycle);
		let mut files = vec![
			(".source-sentry/source-sentry.yaml", config.as_str()),
			("source-sentry.lock", lock.as_str()),
			(new, PLAIN),
		];
		files.extend(
			members
				.iter()
				.filter(|member| **member != old)
				.map(|member| (*member, PLAIN)),
		);
		let tree = Tree::new(&files);
		let planned = plan(&tree, old, new).unwrap_or_else(|error| {
			panic!("{lifecycle} rename of {old} to {new}: {error}")
		});
		tree.apply(&planned.plan).assert_clean();
	}
}

/// Plans the rename of `old`, an on-file document committed at `HEAD`, to
/// `new` after `git mv`, beside `files` and a series of `lifecycle`.
fn plan_on_file(
	lifecycle: &str,
	files: &[(&str, &str)],
	old: &str,
	new: &str,
) -> (Tree, Result<Planned<RenameSummary>, MutateError>) {
	let declared = markdown("  sources: []\n");
	let mut history = FakeHistory::new();
	let head = history.commit(at(), &[(old, Some(declared.as_bytes()))]);
	let snapshot = files.iter().fold(
		FakeSnapshot::working_tree(Some(head))
			.with_file(
				".source-sentry/source-sentry.yaml",
				series_config(lifecycle).as_bytes(),
			)
			.with_file(new, declared.as_bytes()),
		|snapshot, (file, contents)| snapshot.with_file(file, contents.as_bytes()),
	);
	let tree = Tree::of(snapshot);
	let result = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local(old),
			new: local(new),
		},
	);
	(tree, result)
}

/// An on-file head has left the series before `rename` runs, since its
/// declaration travels with the file. Moving the only entry of a living
/// series out of its pattern is refused all the same, with the refusal of a
/// lockfile entry.
#[test]
fn moving_the_sole_on_file_living_head_out_of_its_series_is_refused() {
	let (_, result) =
		plan_on_file("living", &[], "proposals/v1.md", "proposals/other.md");
	let Err(MutateError::WouldIntroduce { diagnostics }) = result else {
		panic!("a living series must keep its head: {result:?}");
	};
	let [diagnostic] = diagnostics.as_slice() else {
		panic!("one refusal expected: {diagnostics:?}");
	};
	assert_eq!(diagnostic.kind, DiagnosticKind::MissingHead);
	assert_eq!(diagnostic.document, Some(local("proposals/v1.md")));
	assert_eq!(
		diagnostic.location.file,
		path(".source-sentry/source-sentry.yaml")
	);
	assert!(
		diagnostic.message.contains(
			"`proposals/v1.md` is the living head of the series `proposals`"
		) && diagnostic.message.contains("requires retiring the series"),
		"{}",
		diagnostic.message
	);
}

/// `rename` runs after the file has moved: an on-file head still at its old
/// path is refused before any series is changed.
#[test]
fn an_on_file_head_not_yet_moved_is_refused() {
	let declared = markdown("  sources: []\n");
	let mut history = FakeHistory::new();
	let head =
		history.commit(at(), &[("proposals/v1.md", Some(declared.as_bytes()))]);
	let tree = Tree::of(
		FakeSnapshot::working_tree(Some(head))
			.with_file(
				".source-sentry/source-sentry.yaml",
				series_config("living").as_bytes(),
			)
			.with_file("proposals/v1.md", declared.as_bytes()),
	);
	let result = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local("proposals/v1.md"),
			new: local("proposals/other.md"),
		},
	);
	assert!(
		matches!(result, Err(MutateError::RenameRefused { .. })),
		"{result:?}"
	);
}

/// Moving an on-file head out of its series when an older entry remains
/// makes that entry the head, which is checked as for a lockfile entry: a
/// sealed one refuses the rename.
#[test]
fn moving_an_on_file_head_out_cannot_expose_a_sealed_head() {
	let declaration = format!(r#"{{"seal": {}}}"#, seal_of(PLAIN));
	let lock = lockfile(&[("proposals/v1.md", &declaration)], &[]);
	let (_, result) = plan_on_file(
		"living",
		&[("source-sentry.lock", &lock), ("proposals/v1.md", PLAIN)],
		"proposals/v2.md",
		"archive/guide.md",
	);
	let Err(MutateError::WouldIntroduce { diagnostics }) = result else {
		panic!("sealed head must refuse: {result:?}");
	};
	assert!(
		diagnostics
			.iter()
			.any(|diagnostic| diagnostic.kind == DiagnosticKind::SealedHead),
		"{diagnostics:?}"
	);
}

/// An on-file head may move within its series, out of a series that keeps
/// another entry, or out of a records-only series.
#[test]
fn an_on_file_head_that_leaves_a_head_or_needs_none_may_move() {
	let lock = lockfile(&[("proposals/v1.md", "{}")], &[]);
	let earlier = [
		("source-sentry.lock", lock.as_str()),
		("proposals/v1.md", PLAIN),
	];
	for (lifecycle, files, old, new) in [
		("living", &[][..], "proposals/v1.md", "proposals/v2.md"),
		(
			"living",
			&earlier[..],
			"proposals/v2.md",
			"proposals/other.md",
		),
		(
			"records-only",
			&[][..],
			"proposals/v1.md",
			"proposals/other.md",
		),
	] {
		let (tree, result) = plan_on_file(lifecycle, files, old, new);
		let planned = result.unwrap_or_else(|error| {
			panic!("{lifecycle} rename of {old} to {new}: {error}")
		});
		tree.apply(&planned.plan).assert_clean();
	}
}

/// The kinds of the errors that discovery reports, each of which must
/// concern `document`.
fn errors_about(tree: &Tree, document: &str) -> Vec<DiagnosticKind> {
	tree
		.inventory
		.diagnostics
		.iter()
		.filter(|diagnostic| diagnostic.severity().is_fatal())
		.map(|diagnostic| {
			assert_eq!(diagnostic.document, Some(local(document)), "{diagnostic:?}");
			diagnostic.kind
		})
		.collect()
}

/// A source that moved in the same change as its document stays declared
/// with its review, and can then be removed under the new path.
#[test]
fn a_missing_source_is_carried_and_can_then_be_removed() {
	let declaration = format!(
		r#"{{"sources": [{}, {}]}}"#,
		attested("../src/a.rs", SOURCE),
		attested("../src/gone.rs", SOURCE)
	);
	let tree = moved(&declaration, &[]);

	let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md").unwrap();
	let after = tree.apply(&planned.plan);
	assert_eq!(
		errors_about(&after, "archive/deep/guide.md"),
		[DiagnosticKind::MissingSource]
	);
	let SourceDecl::Path(source) = &after
		.claim(&local("archive/deep/guide.md"))
		.declaration
		.sources[1]
	else {
		panic!("path");
	};
	assert_eq!(source.path, "../../src/gone.rs");
	assert_eq!(
		source
			.attestation
			.as_ref()
			.map(|attestation| &attestation.oid),
		Some(&oid(SOURCE))
	);

	let removed = untrack(
		&after.snapshot,
		&after.inventory,
		&UntrackRequest {
			document: local("archive/deep/guide.md"),
			sources: vec![SourceSpec::Path("../../src/gone.rs".to_owned())],
			at: at(),
			recorder: None,
		},
	)
	.unwrap();
	after.apply(&removed.plan).assert_clean();
}

/// Errors of the document's own sources that `untrack` can resolve are
/// carried, since `untrack` cannot run before the rename.
#[test]
fn errors_of_the_documents_own_sources_are_carried() {
	for (source, kind) in [
		(r#"{"path": "/src/gone.rs"}"#, DiagnosticKind::MissingSource),
		(
			r#"{"path": "/source-sentry.lock"}"#,
			DiagnosticKind::LockfileSource,
		),
		(r#"{"pattern": "/src/["}"#, DiagnosticKind::InvalidPattern),
		(r#"{"path": "guide.md"}"#, DiagnosticKind::SelfDependency),
	] {
		let tree = moved(&format!(r#"{{"sources": [{source}]}}"#), &[]);
		let planned = plan(&tree, "docs/guide.md", "archive/deep/guide.md")
			.unwrap_or_else(|error| panic!("{source}: {error}"));
		let after = tree.apply(&planned.plan);
		assert_eq!(
			errors_about(&after, "archive/deep/guide.md"),
			[kind],
			"{source}"
		);
	}
}

/// A declaration that travelled with its file already reports its missing
/// source at the new path, which the rename does not introduce.
#[test]
fn a_missing_source_of_an_on_file_document_is_carried() {
	let declared = markdown("  sources: [{path: /src/gone.rs}]\n");
	let mut history = FakeHistory::new();
	let head =
		history.commit(at(), &[("docs/guide.md", Some(declared.as_bytes()))]);
	let tree = Tree::of(
		FakeSnapshot::working_tree(Some(head))
			.with_file("docs/renamed.md", declared.as_bytes()),
	);

	let planned = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local("docs/guide.md"),
			new: local("docs/renamed.md"),
		},
	)
	.unwrap();

	assert_eq!(
		errors_about(&tree.apply(&planned.plan), "docs/renamed.md"),
		[DiagnosticKind::MissingSource]
	);
}

/// Plans moving `old`, which declares `sources`, to `new` in a repository
/// that also holds `src/a.rs`. The declaration is written in a root lockfile
/// or, when `on_file` is set, in the document, committed at the old path.
fn plan_with_sources(
	on_file: bool,
	sources: &str,
	old: &str,
	new: &str,
) -> (Tree, Result<Planned<RenameSummary>, MutateError>) {
	let mut history = FakeHistory::new();
	let tree = if on_file {
		let declared = markdown(&format!("  sources: {sources}\n"));
		let head = history.commit(at(), &[(old, Some(declared.as_bytes()))]);
		Tree::of(
			FakeSnapshot::working_tree(Some(head))
				.with_file(new, declared.as_bytes())
				.with_file("src/a.rs", SOURCE.as_bytes()),
		)
	} else {
		let entry = format!(r#"{{"sources": {sources}}}"#);
		let lock = lockfile(&[(old, &entry)], &[]);
		Tree::new(&[
			("source-sentry.lock", &lock),
			(new, PLAIN),
			("src/a.rs", SOURCE),
		])
	};

	let result = rename(
		&tree.snapshot,
		&history,
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: Some(super::REVIEWER.to_owned()),
			old: local(old),
			new: local(new),
		},
	);
	(tree, result)
}

/// A source whose target becomes the document itself is a new error, even
/// though an on-file declaration, once moved, already resolves it to itself
/// at the new path. An error of another source does not hide it.
#[test]
fn a_self_dependency_that_the_rename_creates_is_refused() {
	for (sources, old, new) in [
		(r#"[{"path": "gone.md"}]"#, "d/a.md", "d/gone.md"),
		(r#"[{"path": "/d/gone.md"}]"#, "d/a.md", "d/gone.md"),
		(r#"[{"path": "../e/b.md"}]"#, "d/a.md", "e/b.md"),
		(r#"[{"pattern": "g*.md"}]"#, "d/a.md", "d/gone.md"),
		(r#"[{"pattern": "/e/*.md"}]"#, "d/a.md", "e/b.md"),
		(
			r#"[{"path": "/d/gone.md"}, {"pattern": "/d/a*.md"}]"#,
			"d/a.md",
			"d/gone.md",
		),
	] {
		for on_file in [false, true] {
			let (_, result) = plan_with_sources(on_file, sources, old, new);
			let Err(MutateError::WouldIntroduce { diagnostics }) = result else {
				panic!("{sources}, on-file {on_file} must refuse: {result:?}");
			};
			let kinds: Vec<_> = diagnostics
				.iter()
				.map(|diagnostic| diagnostic.kind)
				.collect();
			assert_eq!(
				kinds,
				[DiagnosticKind::SelfDependency],
				"{sources}, on-file {on_file}"
			);
		}
	}
}

/// An error that a source had at the old path stays with it, wherever the
/// declaration is written and whatever its spelling means at the new path
/// before it is re-expressed.
#[test]
fn source_errors_of_the_old_path_are_carried_in_both_modes() {
	for (sources, old, new, kind) in [
		(
			r#"[{"path": "b.md"}]"#,
			"d/a.md",
			"e/b.md",
			DiagnosticKind::MissingSource,
		),
		(
			r#"[{"path": "../source-sentry.lock"}]"#,
			"d/a.md",
			"e/f/b.md",
			DiagnosticKind::LockfileSource,
		),
		(
			r#"[{"pattern": "/src/["}]"#,
			"d/a.md",
			"e/b.md",
			DiagnosticKind::InvalidPattern,
		),
		(
			r#"[{"path": "a.md"}]"#,
			"d/a.md",
			"e/b.md",
			DiagnosticKind::SelfDependency,
		),
		(
			r#"[{"pattern": "*.md"}]"#,
			"d/a.md",
			"d/b.md",
			DiagnosticKind::SelfDependency,
		),
	] {
		for on_file in [false, true] {
			let (tree, result) = plan_with_sources(on_file, sources, old, new);
			let planned = result.unwrap_or_else(|error| {
				panic!("{sources}, on-file {on_file}: {error}")
			});
			assert_eq!(
				errors_about(&tree.apply(&planned.plan), new),
				[kind],
				"{sources}, on-file {on_file}"
			);
		}
	}
}

/// A cycle that existed before the rename is not introduced by it, whichever
/// of its documents is renamed.
#[test]
fn a_cycle_that_existed_before_the_rename_is_kept() {
	for (old, new, other) in [("a.md", "c.md", "b.md"), ("b.md", "c.md", "a.md")]
	{
		let lock = lockfile(
			&[
				("a.md", r#"{"sources": [{"path": "b.md"}]}"#),
				("b.md", r#"{"sources": [{"path": "a.md"}]}"#),
			],
			&[],
		);
		let tree =
			Tree::new(&[("source-sentry.lock", &lock), (new, PLAIN), (other, PLAIN)]);

		let planned = plan(&tree, old, new)
			.unwrap_or_else(|error| panic!("rename of {old}: {error}"));

		assert_eq!(
			errors_about(&tree.apply(&planned.plan), other),
			[DiagnosticKind::DependencyCycle]
		);
	}
}

/// A document that cites the renamed one through a pattern was in a cycle
/// with it before the rename when the pattern matched the old path, though
/// the file has left that path. A pattern that matches only the new path
/// creates the cycle, which is refused.
#[test]
fn a_cycle_through_a_pattern_is_kept_only_if_it_matched_the_old_path() {
	let attempt = |pattern: &str, marker: Option<&str>| {
		let citing = format!(r#"{{"sources": [{{"pattern": "{pattern}"}}]}}"#);
		let docs = lockfile(
			&[("a.md", r#"{"sources": [{"path": ":/other/b.md"}]}"#)],
			&[],
		);
		let other = lockfile(&[("b.md", &citing)], &[]);
		let mut files = vec![
			("docs/source-sentry.lock", docs.as_str()),
			("other/source-sentry.lock", &other),
			("docs/c.md", PLAIN),
			("other/b.md", PLAIN),
		];
		files.extend(marker.map(|marker| (marker, BASE)));
		let tree = Tree::new(&files);
		plan(&tree, "docs/a.md", "docs/c.md").map(|_| ())
	};

	for marker in [None, Some("other/.source-sentry/source-sentry.yaml")] {
		for pattern in [":/docs/*.md", "../docs/?.md"] {
			attempt(pattern, marker)
				.unwrap_or_else(|error| panic!("{pattern}, {marker:?}: {error}"));
		}

		let result = attempt(":/docs/c*.md", marker);
		let Err(MutateError::WouldIntroduce { diagnostics }) = result else {
			panic!("{marker:?}: a new cycle must refuse: {result:?}");
		};
		assert!(
			diagnostics
				.iter()
				.all(|diagnostic| diagnostic.kind == DiagnosticKind::DependencyCycle),
			"{diagnostics:?}"
		);
	}
}

/// A destination already invalid in discovery cannot be adopted by rename,
/// which reports its errors as existing ones.
#[test]
fn duplicate_versions_refuse_even_if_the_destination_was_already_unclaimed() {
	let tree = Tree::new(&[
		(
			".source-sentry/source-sentry.yaml",
			&series_config("records-only"),
		),
		(
			"source-sentry.lock",
			&lockfile(&[("docs/guide.md", "{}")], &[]),
		),
		("proposals/v1.md", PLAIN),
		("proposals/v01.md", PLAIN),
	]);
	let result = plan(&tree, "docs/guide.md", "proposals/v01.md");
	let Err(MutateError::DocumentHasErrors {
		document,
		diagnostics,
	}) = result
	else {
		panic!("the duplicate version must refuse: {result:?}");
	};
	assert_eq!(document, local("proposals/v01.md"));
	assert_eq!(kinds(&diagnostics), [DiagnosticKind::DuplicateVersion]);
}

/// Two series whose patterns overlap at `proposals/v<digits>-x.md`. The
/// first also matches versions that its kind cannot read.
const LOOSE_SERIES: &str = "series:\n  proposals:\n    pattern: 'proposals/v(?P<version>[^/]+)\\.md'\n    version-kind: integer\n    lifecycle: records-only\n  extras:\n    pattern: 'proposals/v(?P<version>\\d+)-x\\.md'\n    version-kind: integer\n    lifecycle: records-only\n";

/// `check` advises renaming a file whose version is invalid or shared, or
/// that matches two series, so the rename that resolves the error is
/// accepted. One after which the document still has such an error is
/// refused, names the new path, and gives the error once, however many
/// members it concerns.
#[test]
fn a_rename_resolves_a_series_error_of_the_old_path() {
	let config = format!("{BASE}{LOOSE_SERIES}");
	let plan_beside = |old: &str, new: &str, others: &[&str]| {
		let entries: Vec<_> = others
			.iter()
			.chain([&old])
			.map(|document| (*document, "{}"))
			.collect();
		let lock = lockfile(&entries, &[]);
		let mut files = vec![
			(".source-sentry/source-sentry.yaml", config.as_str()),
			("source-sentry.lock", &lock),
			(new, PLAIN),
		];
		files.extend(others.iter().map(|other| (*other, PLAIN)));
		let tree = Tree::new(&files);
		let result = plan(&tree, old, new);
		(tree, result)
	};

	for (old, new, others) in [
		("proposals/vdraft.md", "proposals/v2.md", &[][..]),
		("proposals/v1-x.md", "proposals/v2.md", &[]),
		("proposals/v01.md", "proposals/v2.md", &["proposals/v1.md"]),
		("proposals/v1.md", "proposals/v2.md", &["proposals/v01.md"]),
		("proposals/vdraft.md", "docs/guide.md", &[]),
	] {
		let (tree, result) = plan_beside(old, new, others);
		assert!(tree.inventory.has_errors(), "{old}");
		let planned = result.unwrap_or_else(|error| panic!("{old}: {error}"));
		tree.apply(&planned.plan).assert_clean();
	}

	for (old, new, others, kind) in [
		(
			"proposals/vdraft.md",
			"proposals/vnext.md",
			&[][..],
			DiagnosticKind::InvalidVersion,
		),
		(
			"proposals/vdraft.md",
			"proposals/v1-x.md",
			&[],
			DiagnosticKind::SeriesOverlap,
		),
		(
			"proposals/v01.md",
			"proposals/v001.md",
			&["proposals/v1.md"],
			DiagnosticKind::DuplicateVersion,
		),
		(
			"proposals/vdraft.md",
			"proposals/v2.md",
			&["proposals/v02.md"],
			DiagnosticKind::DuplicateVersion,
		),
		(
			"proposals/v3.md",
			"proposals/v2.md",
			&["proposals/v002.md", "proposals/v02.md"],
			DiagnosticKind::DuplicateVersion,
		),
	] {
		let (_, result) = plan_beside(old, new, others);
		let Err(MutateError::DocumentHasErrors {
			document,
			diagnostics,
		}) = result
		else {
			panic!("{old} to {new} must refuse: {result:?}");
		};
		assert_eq!(document, local(new));
		assert_eq!(kinds(&diagnostics), [kind], "{old} to {new}");
	}
}

/// Renaming one of three files with the same version leaves the other two,
/// whose error was there before.
#[test]
fn a_rename_out_of_a_larger_group_of_equal_versions_is_accepted() {
	for old in ["proposals/v001.md", "proposals/v01.md", "proposals/v1.md"] {
		let members = ["proposals/v001.md", "proposals/v01.md", "proposals/v1.md"];
		let mut files = vec![
			(
				".source-sentry/source-sentry.yaml",
				series_config("records-only"),
			),
			(
				"source-sentry.lock",
				lockfile(&members.map(|member| (member, "{}")), &[]),
			),
			("proposals/v2.md", PLAIN.to_owned()),
		];
		files.extend(
			members
				.into_iter()
				.filter(|member| *member != old)
				.map(|member| (member, PLAIN.to_owned())),
		);
		let files: Vec<_> = files
			.iter()
			.map(|(file, contents)| (*file, contents.as_str()))
			.collect();
		let tree = Tree::new(&files);

		let planned = plan(&tree, old, "proposals/v2.md")
			.unwrap_or_else(|error| panic!("{old}: {error}"));

		let after = tree.apply(&planned.plan);
		assert!(after.inventory.diagnostics.iter().all(|diagnostic| {
			diagnostic.document != Some(local("proposals/v2.md"))
		}));
	}
}

/// The old file must be absent and declared; the new one must be present
/// and unclaimed. Remote identities are refused by the core too.
#[test]
fn invalid_rename_preconditions_are_refused() {
	let tree = moved("{}", &[("docs/existing.md", PLAIN)]);
	for (old, new) in [
		(local("docs/existing.md"), local("archive/deep/guide.md")),
		(local("docs/guide.md"), local("missing.md")),
		(local("unknown.md"), local("archive/deep/guide.md")),
		(remote("abstract:video"), local("archive/deep/guide.md")),
		(local("docs/guide.md"), remote("abstract:video")),
	] {
		assert!(
			rename(
				&tree.snapshot,
				&FakeHistory::new(),
				&tree.configs,
				&tree.inventory,
				&RenameRequest {
					at: at(),
					by: Some(super::REVIEWER.to_owned()),
					old,
					new
				}
			)
			.is_err()
		);
	}
	let both = plan(&tree, "docs/existing.md", "archive/deep/guide.md")
		.unwrap_err()
		.to_string();
	assert!(
		both.contains("git tracks both files") && !both.contains("git mv"),
		"{both}"
	);
	let claimed = moved(
		"{}",
		&[(
			"archive/deep/source-sentry.lock",
			&lockfile(&[("guide.md", "{}")], &[]),
		)],
	);
	assert!(matches!(
		plan(&claimed, "docs/guide.md", "archive/deep/guide.md"),
		Err(MutateError::RenameRefused { .. })
	));
}

/// A destination directory whose name holds glob metacharacters is taken
/// literally, so patterns that only climb out of it are re-expressed; a
/// pattern that would have to name such a directory refuses the plan.
#[test]
fn a_glob_named_directory_is_never_spelled_in_a_pattern() {
	for (declared, expected) in [
		("/src/*.rs", "/src/*.rs"),
		("../src/*.rs", "../../src/*.rs"),
	] {
		let tree = moved(
			&format!(r#"{{"sources": [{{"pattern": "{declared}"}}]}}"#),
			&[("archive/[draft]/guide.md", PLAIN)],
		);
		let planned =
			plan(&tree, "docs/guide.md", "archive/[draft]/guide.md").unwrap();
		let after = tree.apply(&planned.plan);
		after.assert_clean();
		let declaration =
			&after.claim(&local("archive/[draft]/guide.md")).declaration;
		assert_eq!(declaration.sources[0].declared(), expected);
	}
	let lock = lockfile(
		&[("[draft]/guide.md", r#"{"sources": [{"pattern": "*.rs"}]}"#)],
		&[],
	);
	let tree = Tree::new(&[
		("docs/source-sentry.lock", &lock),
		("docs/[draft]/a.rs", SOURCE),
		("docs/guide.md", PLAIN),
	]);
	let error =
		plan(&tree, "docs/[draft]/guide.md", "docs/guide.md").unwrap_err();
	assert!(
		matches!(error, MutateError::CannotRenameSource { .. }),
		"{error}"
	);
	assert!(
		error.to_string().contains(
			"cannot re-express source `*.rs`: the directory `docs/[draft]` \
			 contains glob metacharacters"
		),
		"{error}"
	);
}

/// A relative pattern stays as written when its document is renamed within
/// a directory whose name holds glob metacharacters, and selects the same
/// file there rather than files the name would match as glob syntax.
#[test]
fn a_rename_within_a_glob_named_directory_keeps_relative_patterns() {
	for (directory, decoy) in
		[("[draft]", "docs/d/a.rs"), ("{draft}", "docs/draft/a.rs")]
	{
		let old = format!("docs/{directory}/v1.md");
		let new = format!("docs/{directory}/v2.md");
		let beside = format!("docs/{directory}/a.rs");
		let lock = lockfile(
			&[(old.as_str(), r#"{"sources": [{"pattern": "*.rs"}]}"#)],
			&[],
		);
		let tree = Tree::new(&[
			("source-sentry.lock", &lock),
			(&beside, SOURCE),
			(decoy, SOURCE),
			(&new, PLAIN),
		]);
		let planned = plan(&tree, &old, &new)
			.unwrap_or_else(|error| panic!("{directory}: {error}"));
		let after = tree.apply(&planned.plan);
		after.assert_clean();
		let declaration = &after.claim(&local(&new)).declaration;
		assert_eq!(declaration.sources[0].declared(), "*.rs");
		let tracked = after.snapshot.paths().unwrap().into_iter().collect();
		assert_eq!(
			SourceGlob::compile(Some(&path(&new)), "*.rs")
				.unwrap()
				.expand(&tracked),
			std::iter::once(path(&beside)).collect()
		);
	}
}
