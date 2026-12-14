//! Reviews of source changes, reconfirmations and whole-document rereads.

use serde_json::{Value, json};

use crate::support::{TestRepo, document};

const GUIDE: &str = "docs/guide.md";
const LOCK: &str = "docs/source-sentry.lock";

/// A reviewed guide with two paths and a two-member pattern.
fn reviewed_guide() -> TestRepo {
	let repo = TestRepo::init();
	for file in ["src/b.rs", "lib/x.rs", "lib/y.rs"] {
		repo.write(file, "original\n");
	}
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&[
			"track",
			GUIDE,
			"--source",
			"/src/a.rs",
			"--source",
			"/src/b.rs",
			"--pattern",
			"/lib/*.rs",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", GUIDE, "--reread", "--reviewer", "First", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo
}

/// Lockfiles sort sources and members by their declared spelling.
fn guide(repo: &TestRepo) -> Value {
	let lock: Value = serde_json::from_str(&repo.read(LOCK)).unwrap();
	let guide = &lock["documents"]["guide.md"];
	let sources = &guide["sources"];
	assert_eq!(sources[0]["pattern"], "/lib/*.rs");
	assert_eq!(sources[1]["path"], "/src/a.rs");
	assert_eq!(sources[2]["path"], "/src/b.rs");
	guide.clone()
}

#[test]
fn only_changed_and_new_files_take_the_new_review() {
	let repo = reviewed_guide();
	let before = guide(&repo);
	repo.write("src/a.rs", "changed\n");
	repo.write("lib/x.rs", "changed\n");
	repo.write("lib/z.rs", "new\n");
	let run = repo.run(&["attest", GUIDE, "--reviewer", "Second", "--yes"]);
	run.expect_code(0);
	assert!(run.stdout.contains("2 unchanged files"), "{}", run.stdout);
	assert!(!run.stdout.contains("lib/y.rs"));
	assert!(!run.stdout.contains("src/b.rs"));

	let after = guide(&repo);
	let (old, new) = (&before["sources"], &after["sources"]);
	assert_eq!(after["reviewed"], before["reviewed"]);
	assert_eq!(new[2], old[2]);
	assert_eq!(new[0]["reviewed"]["by"], "Second");
	let members = &new[0]["members"];
	assert_eq!(members[1], old[0]["members"][1]);
	for (file, entry) in [
		("src/a.rs", &new[1]),
		("lib/x.rs", &members[0]),
		("lib/z.rs", &members[2]),
	] {
		assert_eq!(entry["reviewed"]["by"], "Second");
		assert_eq!(
			entry["oid"],
			format!("sha1:{}", repo.git(&["hash-object", file]))
		);
	}
}

/// Use the actual command emitted by diff, including unchanged members.
#[test]
fn expectations_still_cover_every_selected_file() {
	let repo = reviewed_guide();
	repo.write("src/a.rs", "changed\n");
	let before = repo.read(LOCK);
	let diff = repo.run(&["diff", GUIDE, "--format", "json"]).json();
	assert_eq!(diff["expectations"].as_array().unwrap().len(), 4);
	let mut args: Vec<_> = diff["attest"]
		.as_array()
		.unwrap()
		.iter()
		.skip(1)
		.map(|arg| arg.as_str().unwrap())
		.collect();
	args.push("--yes");
	let changed =
		format!("/src/a.rs@sha1:{}", repo.git(&["hash-object", "src/a.rs"]));
	repo
		.run(&["attest", GUIDE, "--expect", &changed, "--yes"])
		.expect_code(2);
	assert_eq!(repo.read(LOCK), before);
	repo.write("lib/y.rs", "changed after diff\n");
	repo.run(&args).expect_code(2);
	assert_eq!(repo.read(LOCK), before);
	repo.write("lib/y.rs", "original\n");
	repo.run(&args).expect_code(0);
}

#[test]
fn an_unchanged_selection_only_updates_the_document_on_reread() {
	let repo = reviewed_guide();
	let before = repo.read(LOCK);
	let diff = repo.run(&["diff", GUIDE]);
	diff.expect_code(0);
	assert!(diff.stdout.contains("No source reviews need updating."));
	let command = diff.stdout.lines().last().unwrap();
	assert_eq!(command.matches("--expect").count(), 4);
	assert!(!command.contains("--reconfirm"));
	assert!(!command.contains("--reread"));
	let run = repo.run(&["attest", GUIDE, "--reviewer", "Second", "--yes"]);
	run.expect_code(0);
	assert!(run.stdout.contains("Nothing to change."));
	assert!(!run.stdout.contains("Reviewed by"));
	assert_eq!(repo.read(LOCK), before);
	let initial = guide(&repo);
	repo
		.run(&["attest", GUIDE, "--reread", "--reviewer", "Second", "--yes"])
		.expect_code(0);
	let after = guide(&repo);
	assert_eq!(after["reviewed"]["by"], "Second");
	assert_eq!(after["sources"], initial["sources"]);
}

#[test]
fn reconfirmation_is_limited_to_the_selection_and_combines_with_a_reread() {
	let repo = reviewed_guide();
	let before = guide(&repo);
	repo
		.run(&[
			"attest",
			GUIDE,
			"--source",
			"/src/b.rs",
			"--reconfirm",
			"--reviewer",
			"Second",
			"--yes",
		])
		.expect_code(0);
	let after = guide(&repo);
	assert_eq!(after["sources"][2]["reviewed"]["by"], "Second");
	assert_eq!(after["sources"][1], before["sources"][1]);
	assert_eq!(after["sources"][0], before["sources"][0]);
	assert_eq!(after["reviewed"], before["reviewed"]);

	repo
		.run(&[
			"attest",
			GUIDE,
			"--source",
			"/lib/*.rs",
			"--reconfirm",
			"--reread",
			"--reviewer",
			"Third",
			"--yes",
		])
		.expect_code(0);
	let last = guide(&repo);
	let pattern = &last["sources"][0];
	assert_eq!(last["reviewed"]["by"], "Third");
	assert_eq!(pattern["reviewed"], last["reviewed"]);
	assert_eq!(pattern["members"][0]["reviewed"], last["reviewed"]);
	assert_eq!(pattern["members"][1]["reviewed"], last["reviewed"]);
	assert_eq!(last["sources"][1], after["sources"][1]);
	assert_eq!(last["sources"][2], after["sources"][2]);
}

/// An explicit expectation can name an older blob restored for the review.
#[test]
fn an_explicit_expectation_can_attest_a_restored_revision() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let oid = repo.git(&["rev-parse", "HEAD:src/a.rs"]);
	repo.write("src/a.rs", "fn newer() {}\n");
	repo.commit_at("2026-10-02T10:00:00Z");
	repo.git(&["restore", "--source=HEAD^", "--worktree", "--", "src/a.rs"]);

	let expectation = format!("/src/a.rs@sha1:{oid}");
	repo
		.run(&["attest", "docs/guide.md", "--expect", &expectation, "--yes"])
		.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert_eq!(
		lock["documents"]["guide.md"]["sources"][0]["oid"],
		format!("sha1:{oid}")
	);
}

/// A removal acknowledgement retains source review evidence without a reread.
#[test]
fn acknowledging_the_last_pattern_removal_keeps_the_document_reviewed() {
	let repo = emptied_pattern();
	for revision in [&[][..], &["--rev", "HEAD"][..]] {
		let mut args =
			vec!["check", "--format", "json", "--at", "2026-02-10T12:00:00Z"];
		args.extend_from_slice(revision);
		let pending = repo.run(&args);
		pending.expect_code(1);
		let report = pending.json();
		let guide = document(&report, "guide.md");

		assert_eq!(guide["facts"], json!(["stale", "due", "overdue"]));
		assert_eq!(guide["deadline"]["due"], "2026-02-02");
		assert_eq!(guide["sources"][0]["state"], "removed");
		assert_eq!(
			guide["sources"][0]["clock"]["since"],
			"2026-01-03T12:00:00Z"
		);
	}
	repo
		.run(&[
			"attest",
			"guide.md",
			"--expect",
			"/src/a.rs@absent",
			"--reviewer",
			"QA",
			"--yes",
		])
		.expect_code(0);
	assert_reviewed_empty_pattern(&repo);
	repo.commit_at("2026-01-04T12:00:00Z");
	assert_reviewed_empty_pattern(&repo);
}

/// A previously reviewed empty pattern permits an explicit whole-document reread.
#[test]
fn rereading_an_emptied_pattern_succeeds_after_acknowledgement() {
	let repo = emptied_pattern();
	repo
		.run(&[
			"attest",
			"guide.md",
			"--expect",
			"/src/a.rs@absent",
			"--reviewer",
			"QA",
			"--yes",
		])
		.expect_code(0);
	let before: Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	repo
		.run(&[
			"attest",
			"guide.md",
			"--reread",
			"--reviewer",
			"Editor",
			"--yes",
		])
		.expect_code(0);
	let lockfile: Value = serde_json::from_str(&repo.read("source-sentry.lock"))
		.expect("lockfile JSON");
	let declaration = &lockfile["documents"]["guide.md"];
	assert_eq!(declaration["reviewed"]["by"], "Editor");
	assert_eq!(
		declaration["sources"],
		before["documents"]["guide.md"]["sources"]
	);
}

/// A reviewed pattern with its only member deleted in a dated commit.
fn emptied_pattern() -> TestRepo {
	let repo = TestRepo::init();
	repo.git(&["rm", "-f", "docs/guide.md"]);
	repo.write("guide.md", "# Guide\n");
	repo.commit_at("2026-01-01T12:00:00Z");
	repo
		.run(&[
			"track",
			"guide.md",
			"--pattern",
			"/src/*.rs",
			"--grace",
			"30",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "guide.md", "--reviewer", "QA", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-01-02T12:00:00Z");
	repo.git(&["rm", "src/a.rs"]);
	repo.commit_at("2026-01-03T12:00:00Z");
	repo
}

/// Only the empty-pattern warning remains, without document reread evidence.
fn assert_reviewed_empty_pattern(repo: &TestRepo) {
	let run =
		repo.run(&["check", "--format", "json", "--at", "2026-02-10T12:00:00Z"]);
	run.expect_code(0);
	let report = run.json();
	let guide = document(&report, "guide.md");
	assert_eq!(guide["facts"], json!(["fresh"]));
	assert!(guide["deadline"].is_null());
	assert!(guide["unattested"].is_null());
	let diagnostics = report["diagnostics"].as_array().expect("diagnostics");
	assert_eq!(diagnostics.len(), 1);
	assert_eq!(diagnostics[0]["code"], "empty-pattern");
	let lockfile: Value = serde_json::from_str(&repo.read("source-sentry.lock"))
		.expect("lockfile JSON");
	let declaration = &lockfile["documents"]["guide.md"];
	assert!(declaration.get("reviewed").is_none());
	assert_eq!(declaration["sources"][0]["reviewed"]["by"], "QA");
	assert!(declaration["sources"][0].get("members").is_none());
	let diff = repo.run(&["diff", "guide.md"]);
	diff.expect_code(0);
	assert!(diff.stdout.contains("its previous review is retained"));
	assert!(!diff.stdout.contains("was never attested"));
	let diff = repo.run(&["diff", "guide.md", "--format", "json"]);
	diff.expect_code(0);
	let diff = diff.json();
	assert_eq!(
		diff["sources"][0]["reviewed"],
		declaration["sources"][0]["reviewed"]
	);
	assert_eq!(diff["sources"][0]["entries"], json!([]));
	assert_eq!(diff["expectations"], json!([]));
}
