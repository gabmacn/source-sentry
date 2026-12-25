//! `rename` against real git moves, including current-directory paths.

use std::fs;

use serde_json::Value;

use crate::support::{AT, TestRepo, document};

/// Reads a lockfile as JSON for comparisons that ignore formatting.
fn lock(repo: &TestRepo, path: &str) -> Value {
	serde_json::from_str(&repo.read(path)).unwrap()
}

/// A confirmed move preserves every review, rebases relative sources and
/// uses the destination lockfile even when invoked from a subdirectory.
#[test]
fn rename_from_a_subdirectory_keeps_reviews_and_changes_authority() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", "docs/guide.md", "--reread", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let before =
		lock(&repo, "docs/source-sentry.lock")["documents"]["guide.md"].clone();
	repo.write("archive/other.md", "# Other\n");
	repo
		.run(&["track", "archive/other.md", "--yes"])
		.expect_code(0);
	fs::create_dir_all(repo.path().join("archive/deep")).unwrap();
	repo.git(&["mv", "docs/guide.md", "archive/deep/renamed.md"]);
	let result = repo.run_in(
		"docs",
		&["rename", "guide.md", "../archive/deep/renamed.md", "--yes"],
	);
	result.expect_code(0);
	assert!(
		result
			.stdout
			.contains("Rename guide.md to ../archive/deep/renamed.md"),
		"{}",
		result.stdout
	);
	assert!(result.stdout.contains("../archive/source-sentry.lock"));
	assert!(!repo.exists("docs/source-sentry.lock"));
	let after =
		lock(&repo, "archive/source-sentry.lock")["documents"]["deep/renamed.md"]
			.clone();
	assert_eq!(after["reviewed"], before["reviewed"]);
	assert_eq!(after["sources"][0]["oid"], before["sources"][0]["oid"]);
	assert_eq!(
		after["sources"][0]["reviewed"],
		before["sources"][0]["reviewed"]
	);
	assert_eq!(after["sources"][0]["path"], "../../src/a.rs");
	let check = repo.run(&["check", "--at", AT, "--format", "json"]);
	assert_eq!(
		document(&check.json(), "archive/deep/renamed.md")["facts"],
		serde_json::json!(["fresh"])
	);
}

#[test]
fn cross_project_rename_preserves_reviewed_brace_pattern_members() {
	let repo = TestRepo::init();
	let old = "draft[1]/guide.md";
	let new = "guide.md";
	repo.write("draft[1]/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write(
		old,
		"---\nsource-sentry:\n  sources:\n    - pattern: '/{../leaf.rs,[a/./b]x}'\n---\n\n# Guide\n",
	);
	for source in ["leaf.rs", "draft[1]/ax", "draft[1]/.x"] {
		repo.write(source, "source\n");
	}
	repo.commit_at(AT);
	repo.run(&["attest", old, "--yes"]).expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	repo.git(&["mv", old, new]);
	repo.run(&["rename", old, new, "--yes"]).expect_code(0);
	let run = repo.run(&["explain", new]);
	let explain = &run.expect_code(0).stdout;
	for source in ["leaf.rs", "draft[1]/ax"] {
		assert!(
			explain.contains(&format!("{source}  fresh, from")),
			"{explain}"
		);
		let impact = repo.run(&["impact", source]);
		assert!(impact.expect_code(0).stdout.contains("direct  guide.md"));
	}
	let impact = repo.run(&["impact", "draft[1]/.x"]);
	assert!(
		impact
			.expect_code(0)
			.stdout
			.contains("No document cites `draft[1]/.x`.")
	);
	assert!(!explain.contains("draft[1]/.x"), "{explain}");
}

/// Dry runs and lack of confirmation leave every record untouched.
#[test]
fn rename_requires_confirmation_and_dry_run_writes_nothing() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["mv", "docs/guide.md", "docs/new.md"]);
	let before = repo.read("docs/source-sentry.lock");
	for options in [&["--dry-run"][..], &["--dry-run", "--yes"], &[]] {
		let mut args = vec!["rename", "docs/guide.md", "docs/new.md"];
		args.extend_from_slice(options);
		let result = repo.run(&args);
		result.expect_code(i32::from(options.is_empty()));
		assert!(
			result
				.stdout
				.contains("Rename docs/guide.md to docs/new.md")
		);
		assert_eq!(repo.read("docs/source-sentry.lock"), before);
	}
}

/// Existence, git membership, an old declaration, a free destination and
/// local identities are all checked before writing.
#[test]
fn rename_precondition_refusals_are_actionable() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("docs/new.md", "# New\n");
	let before = repo.read("docs/source-sentry.lock");
	let existing = repo.run(&["rename", "docs/guide.md", "docs/new.md", "--yes"]);
	existing.expect_code(2);
	assert!(
		existing.stderr.contains("both") && !existing.stderr.contains("git mv"),
		"{}",
		existing.stderr
	);
	for args in [
		["abstract:guide", "docs/new.md"],
		["docs/missing.md", "docs/new.md"],
		["docs/missing.md", "docs/absent.md"],
	] {
		repo
			.run(&["rename", args[0], args[1], "--yes"])
			.expect_code(2);
	}
	fs::remove_file(repo.path().join("docs/guide.md")).unwrap();
	fs::write(repo.path().join("docs/untracked.md"), "# Guide\n").unwrap();
	let untracked =
		repo.run(&["rename", "docs/guide.md", "docs/untracked.md", "--yes"]);
	untracked.expect_code(2);
	assert!(untracked.stderr.contains("git add -N"));
	let local =
		repo.run_in("docs", &["rename", "guide.md", "untracked.md", "--yes"]);
	local.expect_code(2);
	assert!(
		local
			.stderr
			.contains("cannot rename `guide.md` to `untracked.md`"),
		"{}",
		local.stderr
	);
	assert_eq!(repo.read("docs/source-sentry.lock"), before);
	repo.run(&["track", "docs/new.md", "--yes"]).expect_code(0);
	repo
		.run(&["rename", "docs/guide.md", "docs/new.md", "--yes"])
		.expect_code(2);
}

/// `git mv` is offered only where git accepts it: for a tracked old file and
/// a new path that is free, in a directory that exists.
#[test]
fn rename_offers_git_mv_only_where_git_accepts_it() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	fs::write(repo.path().join("docs/untracked.md"), "# Untracked\n").unwrap();
	let refusal = |old: &str, new: &str| {
		let result = repo.run(&["rename", old, new, "--dry-run"]);
		result.expect_code(2);
		result.stderr
	};

	let offered = refusal("docs/guide.md", "docs/new.md");
	assert!(
		offered.contains("`git mv -- docs/guide.md docs/new.md`"),
		"{offered}"
	);
	for (old, new, advice) in [
		(
			"docs/guide.md",
			"archive/new.md",
			"`git add -N -- archive/new.md`",
		),
		(
			"docs/untracked.md",
			"docs/new.md",
			"`git add -N -- docs/new.md`",
		),
		("docs/guide.md", "docs/untracked.md", "remove it"),
		("docs/guide.md", "src", "`src` is a directory"),
		(
			"docs/guide.md",
			"docs/guide.md",
			"both the old and the new path",
		),
	] {
		let refused = refusal(old, new);
		assert!(
			refused.contains(advice) && !refused.contains("git mv"),
			"{old} to {new}: {refused}"
		);
	}

	repo.git(&["mv", "--", "docs/guide.md", "docs/new.md"]);
	let mistyped = refusal("docs/guide.md", "docs/nwe.md");
	assert!(
		mistyped.contains("`docs/nwe.md` does not exist")
			&& !mistyped.contains("git mv"),
		"{mistyped}"
	);
	fs::write(repo.path().join("docs/copy.md"), "# Guide\n").unwrap();
	let untracked = refusal("docs/guide.md", "docs/copy.md");
	assert!(
		untracked.contains("git add -N") && !untracked.contains("git mv"),
		"{untracked}"
	);
	repo
		.run(&["rename", "docs/guide.md", "docs/new.md", "--yes"])
		.expect_code(0);
}

/// Intent-to-add is sufficient after a filesystem move.
#[test]
fn rename_accepts_an_intent_to_add_destination() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	fs::rename(
		repo.path().join("docs/guide.md"),
		repo.path().join("docs/new.md"),
	)
	.unwrap();
	repo.git(&["add", "-N", "docs/new.md"]);
	assert_eq!(repo.git(&["diff", "--cached", "--name-status", "-M"]), "");

	let help = repo.run(&["rename", "--help"]);
	help.expect_code(0);
	let text = help.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
	assert!(text.contains("including intent-to-add"));

	repo
		.run(&["rename", "docs/guide.md", "docs/new.md", "--yes"])
		.expect_code(0);
	assert!(
		lock(&repo, "docs/source-sentry.lock")["documents"]["new.md"].is_object()
	);
}

/// Relative on-file sources can move toward the repository root even when
/// their old spellings temporarily climb above the destination directory.
#[test]
fn rename_rebases_carried_frontmatter_before_validating_its_new_directory() {
	let repo = TestRepo::init();
	repo.write("docs/deep/guide.md", "---\ntitle: Keep me\n---\n# Body\n");
	repo
		.run(&[
			"track",
			"docs/deep/guide.md",
			"--on-file",
			"--source",
			"src/a.rs",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "docs/deep/guide.md", "--reread", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let before = repo.read("docs/deep/guide.md");
	repo.git(&["mv", "docs/deep/guide.md", "guide.md"]);
	repo
		.run(&["rename", "docs/deep/guide.md", "guide.md", "--yes"])
		.expect_code(0);
	let after = repo.read("guide.md");
	assert!(after.contains("title: Keep me\n"));
	assert!(after.ends_with("---\n# Body\n"));
	assert!(after.contains("path: 'src/a.rs'"), "{after}");
	assert!(before.contains("../../src/a.rs"));
	assert!(after.contains("renamed:"));
	assert!(after.contains("from: '/docs/deep/guide.md'"));
	assert!(!repo.exists("source-sentry.lock"));
}

/// Renaming a document within a directory whose name holds glob
/// metacharacters keeps its relative pattern, which still selects only the
/// file beside it.
#[test]
fn rename_within_a_glob_named_directory_keeps_relative_patterns() {
	for directory in ["[draft]", "{draft}"] {
		let repo = TestRepo::init();
		let old = format!("docs/{directory}/v1.md");
		let new = format!("docs/{directory}/v2.md");
		repo.write(
			&old,
			"---\nsource-sentry:\n  sources:\n    - pattern: '*.rs'\n---\n# Draft\n",
		);
		repo.write(&format!("docs/{directory}/a.rs"), "fn a() {}\n");
		repo.write("docs/d/a.rs", "fn d() {}\n");
		repo.write("docs/draft/a.rs", "fn draft() {}\n");
		repo
			.run(&["attest", &old, "--reread", "--yes"])
			.expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");
		repo.git(&["mv", &old, &new]);
		repo.run(&["rename", &old, &new, "--yes"]).expect_code(0);
		let after = repo.read(&new);
		assert!(after.contains("- pattern: '*.rs'"), "{after}");
		assert!(after.contains("path: 'a.rs'"), "{after}");
		repo.commit_at("2026-10-02T10:00:00Z");
		let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
		assert_eq!(
			document(&report, &new)["facts"],
			serde_json::json!(["fresh"])
		);
	}
}

/// Path references and matching reviewed members follow the renamed file;
/// a pattern that ceases to match remains available for review.
#[test]
fn rename_updates_dependents_and_previews_unmatched_patterns() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	for (name, option, source) in [
		("path.txt", "--source", "docs/guide.md"),
		("pattern.txt", "--pattern", "/**/*.md"),
		("old.txt", "--pattern", "/docs/*.md"),
	] {
		repo.write(name, "Reader\n");
		repo
			.run(&["track", name, option, source, "--yes"])
			.expect_code(0);
		repo
			.run(&["attest", name, "--reread", "--yes"])
			.expect_code(0);
	}
	let before = lock(&repo, "source-sentry.lock");
	fs::create_dir_all(repo.path().join("archive")).unwrap();
	repo.git(&["mv", "docs/guide.md", "archive/guide.md"]);
	let result =
		repo.run(&["rename", "docs/guide.md", "archive/guide.md", "--yes"]);
	result.expect_code(0);
	assert!(
		result.stdout.contains("leave it unchanged for `check`"),
		"{}",
		result.stdout
	);
	let after = lock(&repo, "source-sentry.lock");
	assert_eq!(
		after["documents"]["path.txt"]["sources"][0]["path"],
		"archive/guide.md"
	);
	assert_eq!(
		after["documents"]["path.txt"]["sources"][0]["oid"],
		before["documents"]["path.txt"]["sources"][0]["oid"]
	);
	assert_eq!(
		after["documents"]["pattern.txt"]["sources"][0]["members"][0]["path"],
		"/archive/guide.md"
	);
	assert_eq!(
		after["documents"]["old.txt"],
		before["documents"]["old.txt"]
	);
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	assert_eq!(
		document(&report, "pattern.txt")["sources"][0]["state"],
		"fresh"
	);
	assert_eq!(
		document(&report, "old.txt")["sources"][0]["state"],
		"removed"
	);
}

/// The general missing-document hint uses the caller's directory and
/// preserves `-C` when it was supplied.
#[test]
fn missing_document_hints_use_current_directory_and_command_prefix() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["mv", "docs/guide.md", "docs/new.md"]);
	let check = repo.run_in("docs", &["-C", "..", "check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check
			.stdout
			.contains("source-sentry -C .. rename docs/guide.md <new>"),
		"{}",
		check.stdout
	);
}

/// A sealed record keeps its exact seal through a move.
#[test]
fn rename_preserves_a_sealed_record() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.run(&["seal", "docs/guide.md", "--yes"]).expect_code(0);
	let before = lock(&repo, "docs/source-sentry.lock");
	repo.git(&["mv", "docs/guide.md", "docs/record.md"]);
	repo
		.run(&[
			"rename",
			"docs/guide.md",
			"docs/record.md",
			"--by",
			"Renaming Agent",
			"--yes",
		])
		.expect_code(0);
	let mut after = lock(&repo, "docs/source-sentry.lock");
	assert_eq!(
		after["documents"]["record.md"]["renamed"][0]["from"],
		"/docs/guide.md"
	);
	assert_eq!(
		after["documents"]["record.md"]["renamed"][0]["by"],
		"Renaming Agent"
	);
	after["documents"]["record.md"]
		.as_object_mut()
		.unwrap()
		.remove("renamed");
	assert_eq!(
		after["documents"]["record.md"],
		before["documents"]["guide.md"]
	);
}

/// Version changes appear in the confirmation plan, and a rename cannot
/// promote a sealed entry into the living head of a series.
#[test]
fn rename_previews_series_positions_and_refuses_a_sealed_head() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/source-sentry.yaml", "version: 1\nseries:\n  proposals:\n    pattern: 'proposals/v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n");
	repo.write("proposals/v1.md", "# First\n");
	repo.write("proposals/v2.md", "# Second\n");
	repo
		.run(&["track", "proposals/v1.md", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", "proposals/v2.md", "--yes"])
		.expect_code(0);
	repo
		.run(&["seal", "proposals/v1.md", "--yes"])
		.expect_code(0);
	repo.git(&["mv", "proposals/v2.md", "proposals/v3.md"]);
	let plan =
		repo.run(&["rename", "proposals/v2.md", "proposals/v3.md", "--dry-run"]);
	plan.expect_code(0);
	assert!(
		plan
			.stdout
			.contains("change series `proposals` (the project) from version 2 to 3"),
		"{}",
		plan.stdout
	);
	repo.git(&["mv", "proposals/v3.md", "proposals/other.md"]);
	let before = repo.read("proposals/source-sentry.lock");
	let refused =
		repo.run(&["rename", "proposals/v2.md", "proposals/other.md", "--yes"]);
	refused.expect_code(3);
	assert!(refused.stderr.contains("sealed head"), "{}", refused.stderr);
	assert_eq!(repo.read("proposals/source-sentry.lock"), before);
}

/// The plan says that a completed entry which leaves its series drops the
/// credit for its window, in a dry run and before confirmation.
#[test]
fn rename_previews_the_window_credit_that_an_entry_loses() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/source-sentry.yaml", "version: 1\nseries:\n  proposals:\n    pattern: 'proposals/v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n    schedule:\n      cadence: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}\n");
	repo.write("proposals/v1.md", "# First\n");
	repo.write("proposals/v2.md", "# Second\n");
	repo.write("proposals/source-sentry.lock", r#"{"schema":1,"documents":{"v1.md":{},"v2.md":{"completed":{"at":"2026-10-01T10:00:00Z","by":"Ana"}}},"retired":{}}"#);
	repo.commit_at("2026-10-01T10:00:00Z");
	let note = "stop counting towards the cadence of series `proposals` (the \
	            project): the window that this document completed loses its credit";

	repo.git(&["mv", "proposals/v2.md", "proposals/v3.md"]);
	let within =
		repo.run(&["rename", "proposals/v2.md", "proposals/v3.md", "--dry-run"]);
	within.expect_code(0);
	assert!(!within.stdout.contains(note), "{}", within.stdout);

	repo.git(&["mv", "proposals/v3.md", "proposals/other.md"]);
	for confirmation in ["--dry-run", "--yes"] {
		let plan = repo.run(&[
			"rename",
			"proposals/v2.md",
			"proposals/other.md",
			confirmation,
		]);
		plan.expect_code(0);
		assert!(plan.stdout.contains(note), "{}", plan.stdout);
	}
}

/// Moving the only entry of a living series out of its pattern is refused
/// whether its declaration is in a lockfile or in its own frontmatter, which
/// has already travelled with the file; a move within the series is not.
#[test]
fn rename_refuses_to_move_the_sole_living_head_out_of_its_series() {
	for placement in [&["--on-file"][..], &[]] {
		let repo = TestRepo::init();
		repo.write(".source-sentry/source-sentry.yaml", "version: 1\nseries:\n  proposals:\n    pattern: 'proposals/v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n");
		repo.write("proposals/v1.md", "# First\n");
		let mut track = vec!["track", "proposals/v1.md", "--yes"];
		track.extend_from_slice(placement);
		repo.run(&track).expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");
		repo.git(&["mv", "proposals/v1.md", "proposals/other.md"]);
		let before = repo.read("proposals/other.md");
		let refused =
			repo.run(&["rename", "proposals/v1.md", "proposals/other.md", "--yes"]);
		refused.expect_code(3);
		assert!(
			refused.stderr.contains("would leave it with no head"),
			"{placement:?}: {}",
			refused.stderr
		);
		assert_eq!(repo.read("proposals/other.md"), before);

		repo.git(&["mv", "proposals/other.md", "proposals/v2.md"]);
		repo
			.run(&["rename", "proposals/v1.md", "proposals/v2.md", "--yes"])
			.expect_code(0);
	}
}

/// An empty rename list records no rename. A written rename marker is
/// refused in an owner lockfile, as `seal` and `completed` are there.
#[test]
fn a_rename_marker_in_an_owner_lockfile_is_refused() {
	let repo = TestRepo::init();
	repo
		.run(&[
			"track",
			"abstract:video",
			"--remote",
			"legal",
			"--source",
			":/src/a.rs",
			"--yes",
		])
		.expect_code(0);
	repo.run(&["check", "--at", AT]).expect_code(1);
	let file = ".source-sentry/remotes/legal.lock";
	let mut lockfile = lock(&repo, file);
	lockfile["documents"]["abstract:video"]["renamed"] = serde_json::json!([]);
	repo.write(file, &serde_json::to_string_pretty(&lockfile).unwrap());
	repo.run(&["migrate"]).expect_code(0);
	repo.run(&["check", "--at", AT]).expect_code(1);

	lockfile["documents"]["abstract:video"]["renamed"] = serde_json::json!([
		{"at": "2026-11-07T00:00:00Z", "by": null, "from": "/src/a.rs"}
	]);
	repo.write(file, &serde_json::to_string_pretty(&lockfile).unwrap());
	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check.stdout.contains(
			"`documents[\"abstract:video\"].renamed` is not allowed in a remote \
			 lockfile: remote documents cannot be renamed"
		),
		"{}",
		check.stdout
	);
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let diagnostics = report["diagnostics"].as_array().unwrap();
	assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
	assert_eq!(diagnostics[0]["code"], "invalid-lockfile");
	assert_eq!(
		diagnostics[0]["location"]["field"],
		"documents[\"abstract:video\"].renamed"
	);
}

/// A moved file may be placed inside a directory at its former path.
#[test]
fn rename_accepts_a_directory_at_the_old_path() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["mv", "docs/guide.md", "docs/interim.md"]);
	fs::create_dir(repo.path().join("docs/guide.md")).unwrap();
	repo.git(&["mv", "docs/interim.md", "docs/guide.md/new.md"]);

	repo
		.run(&["rename", "docs/guide.md", "docs/guide.md/new.md", "--yes"])
		.expect_code(0);
	let after = lock(&repo, "docs/source-sentry.lock");
	assert!(after["documents"]["guide.md"].is_null());
	assert!(after["documents"]["guide.md/new.md"].is_object());
}

/// A moved file may replace the directory that contained it.
#[test]
fn rename_accepts_a_file_at_the_former_parent_path() {
	let repo = TestRepo::init();
	repo.write("chapter.md/old.md", "# Old\n");
	repo
		.run(&["track", "chapter.md/old.md", "--lockfile", ".", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "chapter.md/old.md", "interim.md"]);
	fs::rename(
		repo.path().join("chapter.md"),
		repo.path().join("empty-chapter"),
	)
	.unwrap();
	repo.git(&["mv", "interim.md", "chapter.md"]);

	repo
		.run(&["rename", "chapter.md/old.md", "chapter.md", "--yes"])
		.expect_code(0);
	let after = lock(&repo, "source-sentry.lock");
	assert!(after["documents"]["chapter.md/old.md"].is_null());
	assert!(after["documents"]["chapter.md"].is_object());
}

/// Example frontmatter in an opaque file cannot serve as on-file provenance.
#[test]
fn rename_refuses_on_file_provenance_from_an_opaque_old_path() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndocuments:\n  adapters:\n    - {match: '*.txt', adapter: opaque}\n",
	);
	let sample = "---\nsource-sentry: {sources: []}\n---\n# Sample\n";
	repo.write("old.txt", sample);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "old.txt", "new.md"]);

	let refusal = repo.run(&["rename", "old.txt", "new.md", "--yes"]);
	refusal.expect_code(2);
	assert!(
		refusal.stderr.contains("old path has no live declaration"),
		"{}",
		refusal.stderr
	);
	assert_eq!(repo.read("new.md"), sample);
}

/// A sealed record retains an unmatched member as historical evidence.
#[test]
fn rename_previews_frozen_membership_for_sealed_records() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("record.md", "# Record\n");
	repo
		.run(&["track", "record.md", "--pattern", "docs/*.md", "--yes"])
		.expect_code(0);
	repo.run(&["attest", "record.md", "--yes"]).expect_code(0);
	repo.run(&["seal", "record.md", "--yes"]).expect_code(0);
	repo.commit_at("2026-10-03T10:00:00Z");
	let before = lock(&repo, "source-sentry.lock");
	repo.git(&["mv", "docs/guide.md", "moved.md"]);

	let run = repo.run(&["rename", "docs/guide.md", "moved.md", "--yes"]);
	run.expect_code(0);
	assert!(
		run
			.stdout
			.contains("Keep the sealed record's reviewed member"),
		"{}",
		run.stdout
	);
	assert!(
		!run.stdout.contains("leave it unchanged for"),
		"{}",
		run.stdout
	);
	let after = lock(&repo, "source-sentry.lock");
	assert_eq!(
		before["documents"]["record.md"],
		after["documents"]["record.md"]
	);

	let check = repo.run(&["check", "--at", AT, "--format", "json"]);
	check.expect_code(0);
	let report = check.json();
	assert_eq!(report["diagnostics"], serde_json::json!([]));
	assert_eq!(document(&report, "record.md")["record"]["state"], "intact");
}

/// A junction is a directory to Git for Windows, so a document moved below
/// one is found there, and the junction itself is no document.
#[cfg(windows)]
#[test]
fn rename_finds_a_document_below_a_junction() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--lockfile", ".", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let outside = repo.outer().join("moved-docs");
	fs::rename(repo.path().join("docs"), &outside).unwrap();
	let made = std::process::Command::new("cmd")
		.args(["/c", "mklink", "/J"])
		.args([&repo.path().join("docs"), &outside])
		.output()
		.unwrap();
	assert!(made.status.success());
	fs::rename(outside.join("guide.md"), outside.join("renamed.md")).unwrap();
	repo.git(&["add", "--all"]);

	let refused = repo.run(&["rename", "docs/guide.md", "docs", "--yes"]);
	refused.expect_code(2);
	assert!(
		refused.stderr.contains("`docs` is a directory"),
		"{}",
		refused.stderr
	);
	repo
		.run(&["rename", "docs/guide.md", "docs/renamed.md", "--yes"])
		.expect_code(0);
	assert!(
		lock(&repo, "source-sentry.lock")["documents"]["docs/renamed.md"]
			.is_object()
	);
}
