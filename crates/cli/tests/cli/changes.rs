//! Policy comparisons through the executable and real Git snapshots.

use std::fs;

use serde_json::{Value, json};

use crate::support::{AT, TestRepo};

const CONFIG: &str = ".source-sentry/source-sentry.yaml";
const GUIDE: &str = "docs/guide.md";

fn report(repo: &TestRepo) -> Value {
	repo
		.run(&["changes", "--base", "main", "--format", "json"])
		.expect_code(0)
		.json()
}

/// A clean guide has no current stale fact. The policy change still
/// matters, but only under the selected context and for matching classes.
#[test]
fn passing_documents_show_changed_outcomes_with_scoped_precedence() {
	let repo = TestRepo::init();
	repo.write(
		CONFIG,
		"version: 1
define:
  classes: {public: {}}
  contexts:
    production:
      fallback: warn
      rules:
        - {facts: [stale], outcome: notice}
        - {facts: [due], outcome: fail}
",
	);
	repo.write("docs/other.md", "# Other\n");
	repo
		.run(&["track", "docs/other.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", "docs/other.md", "--yes"])
		.expect_code(0);
	repo
		.run(&[
			"track",
			GUIDE,
			"--source",
			"/src/a.rs",
			"--class",
			"public",
			"--yes",
		])
		.expect_code(0);
	repo.run(&["attest", GUIDE, "--yes"]).expect_code(0);
	repo.commit_at(AT);
	repo.write(
		"docs/source-sentry.yaml",
		"rules:
  production:
    - {facts: [stale, overdue], classes: [public], outcome: fail}
    - {facts: [due], outcome: pass}
",
	);
	assert_eq!(report(&repo)["changes"], json!([]));
	repo
		.run(&["check", "--context", "production"])
		.expect_code(0);
	let args = ["changes", "--base", "main", "--context", "production"];
	let run = repo.run(&args);
	let text = &run.expect_code(0).stdout;
	assert!(text.contains("if stale  notice → fail"), "{text}");
	assert!(text.contains("if overdue  warn → fail"), "{text}");
	assert!(!text.contains("other.md"), "{text}");
	let result = repo
		.run(&[&args[..], &["--quiet", "--format", "json"]].concat())
		.expect_code(0)
		.json();
	assert_eq!(result["context"], "production");
	assert_eq!(
		result["changes"],
		json!([{
			"subject":"document", "document":GUIDE, "remote":false,"kind":"changed",
			"fields":{
				"overdue":{"before":"warn","after":"fail"},
				"stale":{"before":"notice","after":"fail"}
			}
		}])
	);
}

#[test]
fn edits_pattern_members_and_review_metadata_do_not_change_policy() {
	let repo = TestRepo::init();
	repo
		.run(&["track", GUIDE, "--pattern", "/src/*.rs", "--yes"])
		.expect_code(0);
	repo.commit_at(AT);
	repo.write("src/a.rs", "fn revised() {}\n");
	repo.write("src/new.rs", "fn added() {}\n");
	repo.write(GUIDE, "# Rewritten\n");
	assert_eq!(report(&repo)["changes"], json!([]));
	repo
		.run(&[
			"attest",
			GUIDE,
			"--reread",
			"--reconfirm",
			"--reviewer",
			"Ada",
			"--yes",
		])
		.expect_code(0);
	let lock = repo.read("docs/source-sentry.lock");
	assert!(lock.contains("Ada") && lock.contains("new.rs"), "{lock}");
	let text = repo.run(&["changes", "--base", "main"]);
	assert!(
		text
			.expect_code(0)
			.stdout
			.contains("No documentation policy changes.")
	);
	assert_eq!(report(&repo)["changes"], json!([]));
	assert_eq!(repo.read("docs/source-sentry.lock"), lock);
	assert_eq!(
		repo
			.run(&["changes", "--base", "main", "--quiet"])
			.expect_code(0)
			.stdout,
		""
	);
}

/// Exercise resolution through a preset, directory override, on-file
/// declaration and paired owner. Commit comparisons must ignore a broken
/// working-tree config and use the same base direction.
#[test]
fn schedules_resolve_per_document_and_commit() {
	let repo = TestRepo::init();
	let preset = ".source-sentry/presets/team.yaml";
	repo.write(CONFIG, "version: 1\nimports: [team]\n");
	repo.write(preset, "owners: [ops, docs]\nschedule: {grace: 3}\n");
	repo.write(
		"docs/fixed.md",
		"---\nsource-sentry:\n  schedule: {grace: 8, reread: null}\n---\n# Fixed\n",
	);
	repo.write(
		".source-sentry/remotes/media.yaml",
		"schedule: {grace: 12}\n",
	);
	repo
		.run(&[
			"track",
			"abstract:tour",
			"--remote",
			"media",
			"--source",
			"/src/a.rs",
			"--yes",
		])
		.expect_code(0);
	repo.reviewed_guide();
	let first = repo.git(&["rev-parse", "HEAD"]);
	fs::write(
		repo.path().join(preset),
		"# New location\nowners: [docs, ops]\nschedule: {grace: 3}\n",
	)
	.unwrap();
	assert_eq!(report(&repo)["changes"], json!([]));
	fs::write(
		repo.path().join(preset),
		"owners: [docs, ops]
schedule:
  grace: 1
  reread: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}
",
	)
	.unwrap();
	let working = report(&repo);
	assert_eq!(working["schema"], 1);
	assert_eq!(working["project"], ".");
	assert_eq!(working["base"]["commit"], format!("sha1:{first}"));
	assert_eq!(working["revision"]["kind"], "working-tree");
	let changes = &working["changes"];
	assert_eq!(changes.as_array().unwrap().len(), 2, "{changes}");
	assert_eq!(changes[0]["document"], GUIDE);
	assert_eq!(changes[0]["fields"]["grace"], json!({"before":3,"after":1}));
	assert_eq!(
		changes[0]["fields"]["reread"]["after"],
		json!({"dtstart":"2026-01-01","rrule":"FREQ=MONTHLY"})
	);
	assert_eq!(changes[1]["document"], "abstract:tour");
	assert_eq!(changes[1]["remote"], true);
	assert_eq!(
		changes[1]["fields"],
		json!({"reread":changes[0]["fields"]["reread"]})
	);
	repo.commit_at(AT);
	repo.write(CONFIG, "invalid: true\n");
	let committed = repo
		.run(&[
			"changes", "--base", &first, "--rev", "HEAD", "--format", "json",
		])
		.expect_code(0)
		.json();
	assert_eq!(committed["revision"]["kind"], "commit");
	assert_eq!(&committed["changes"], changes);
}

#[test]
fn compares_resolved_selectors_and_keeps_project_and_display_paths_distinct() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("app/src/b.rs", "fn b() {}\n");
	let guide = "app/docs/guide.md";
	repo.write(
		guide,
		"---
source-sentry:
  sources:
    - path: ../src/b.rs
    - pattern: ../src/*.rs
---
",
	);
	repo.commit_at(AT);
	repo.write(
		guide,
		"---
source-sentry:
  sources:
    - pattern: /src/*.rs
    - path: :/app/src/b.rs
---
",
	);
	let args = ["-C", "app", "changes", "-C", "docs", "--base", "main"];
	let json_args = [&args[..], &["--format", "json"]].concat();
	assert_eq!(
		repo.run(&json_args).expect_code(0).json()["changes"],
		json!([])
	);
	repo.write(
		guide,
		"---
source-sentry:
  sources:
    - path: /src/b.rs
    - path: :/src/a.rs
    - pattern: /src/**/*.rs
---
",
	);
	assert_eq!(report(&repo)["changes"], json!([]));
	let run = repo.run(&args);
	let text = &run.expect_code(0).stdout;
	assert!(text.contains("changed  guide.md"), "{text}");
	assert!(text.contains("+ source  ../../src/a.rs"), "{text}");
	assert!(!text.contains("b.rs"), "{text}");
	assert!(text.contains("- pattern  /src/*.rs"), "{text}");
	let result = repo.run(&json_args).expect_code(0).json();
	assert_eq!(result["project"], "app");
	assert_eq!(result["changes"][0]["document"], GUIDE);
	assert_eq!(
		result["changes"][0]["fields"],
		json!({
			"sources":{"before":["src/b.rs"],"after":["src/b.rs","../src/a.rs"]},
			"patterns":{"before":["/src/*.rs"],"after":["/src/**/*.rs"]}
		})
	);
}

#[test]
fn an_unclaimed_file_can_become_tracked_or_leave_a_root() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");
	repo.write("docs/old.md", "# Unclaimed\n");
	repo.commit_at(AT);
	repo.write(
		"docs/source-sentry.yaml",
		"root: true\ndocuments: {ignore: [old.md]}\n",
	);
	repo.write("docs/new.md", "# New\n");
	repo
		.run(&["track", GUIDE, "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	let changes = &report(&repo)["changes"];
	assert_eq!(changes.as_array().unwrap().len(), 3, "{changes}");
	assert_eq!(
		changes[0]["fields"]["tracking"],
		json!({"before":"unclaimed","after":"live"})
	);
	assert_eq!(changes[1]["kind"], "added");
	assert_eq!(changes[1]["document"], "docs/new.md");
	assert_eq!(changes[2]["kind"], "removed");
	assert_eq!(changes[2]["document"], "docs/old.md");
}

#[test]
fn project_selection_must_agree_at_both_revisions() {
	let repo = TestRepo::init();
	repo.commit_at(AT);
	repo.write("docs/.source-sentry/source-sentry.yaml", "version: 1\n");
	let run = repo.run_in("docs", &["changes", "--base", "main"]);
	assert!(
		run.expect_code(3).stderr.contains("different projects"),
		"{run:?}"
	);
	assert_eq!(run.stdout, "");
	// The working tree's new boundary does not affect a committed pair.
	let run = repo.run_in(
		"docs",
		&[
			"changes", "--base", "main", "--rev", "HEAD", "--format", "json",
		],
	);
	assert_eq!(run.expect_code(0).json()["project"], ".");
}

#[test]
fn broken_inputs_never_look_like_an_empty_policy() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	for (args, code, side) in [
		(&["changes", "--base", "no-such-ref"][..], 4, "base"),
		(
			&["changes", "--base", "main", "--rev", "no-such-ref"],
			4,
			"target",
		),
		(
			&["changes", "--base", "main", "--context", "unknown"],
			3,
			"base",
		),
	] {
		let run = repo.run(args);
		assert!(run.expect_code(code).stderr.contains(side), "{run:?}");
		assert_eq!(run.stdout, "");
	}
	repo.write("docs/source-sentry.lock", "not a lockfile\n");
	let invalid =
		repo.run(&["changes", "--base", "main", "--format", "json", "--quiet"]);
	assert!(invalid.expect_code(3).stderr.contains("target snapshot"));
	assert!(invalid.stderr.contains("invalid-lockfile"));
	assert_eq!(invalid.stdout, "");
	repo.git(&["checkout", "--", "docs"]);
	repo.write(CONFIG, "invalid: true\n");
	repo.commit_at(AT);
	let invalid = repo.run(&["changes", "--base", "main", "--rev", "HEAD~1"]);
	assert!(invalid.expect_code(3).stderr.contains("base snapshot"));
	assert_eq!(invalid.stdout, "");
}

/// A branch that repairs `main` is compared with it. The errors belong to the
/// base, whose policy is still known, so the exit code stays 0.
#[test]
fn a_repair_of_a_broken_base_is_compared() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	fs::remove_file(repo.path().join("src/a.rs")).unwrap();
	repo.commit_at(AT);
	let same = repo.run(&["changes", "--base", "main"]);
	assert!(
		same.expect_code(3).stderr.contains("target snapshot"),
		"{same:?}"
	);

	repo.write("src/b.rs", "fn b() {}\n");
	repo
		.run(&["untrack", GUIDE, "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", GUIDE, "--source", "/src/b.rs", "--yes"])
		.expect_code(0);
	let run = repo.run(&["changes", "--base", "main"]);
	let text = &run.expect_code(0).stdout;
	assert!(text.contains("- source  src/a.rs"), "{text}");
	assert!(text.contains("+ source  src/b.rs"), "{text}");
	assert!(
		text.contains("  + source  src/b.rs\n\nErrors in the base"),
		"{text}"
	);
	assert!(
		text.contains("missing-source  docs/source-sentry.lock"),
		"{text}"
	);
	assert!(
		text.ends_with("0 added · 1 changed · 0 removed\n"),
		"{text}"
	);
	let report = report(&repo);
	assert_eq!(report["base-errors"][0]["code"], "missing-source");
	assert_eq!(report["not-compared"], json!([]));

	let quiet = repo.run(&["changes", "--base", "main", "--quiet"]);
	assert_eq!(quiet.expect_code(0).stdout, "");
	assert!(
		quiet
			.stderr
			.contains("base snapshot: configuration-error  missing-source"),
		"{quiet:?}"
	);
}

/// What an unreadable lockfile of the base asked for is unknown, so the
/// report never reads as if nothing had changed.
#[test]
fn an_unreadable_part_of_the_base_is_named() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	let lockfile = repo.read("docs/source-sentry.lock");
	repo.write("docs/source-sentry.lock", "not a lockfile\n");
	repo.commit_at(AT);
	repo.write("docs/source-sentry.lock", &lockfile);

	let run = repo.run(&["changes", "--base", "main"]);
	let text = &run.expect_code(0).stdout;
	assert!(
		text.contains("No documentation policy changes in what could be compared."),
		"{text}"
	);
	assert!(
		text.contains(
			"docs/source-sentry.lock and the documents that only it declared"
		),
		"{text}"
	);
	assert!(text.contains("\n  docs/guide.md\n"), "{text}");
	assert!(text.contains("invalid-lockfile"), "{text}");
	assert_eq!(
		report(&repo)["not-compared"],
		json!([
			{"subject":"lockfile","lockfile":"docs/source-sentry.lock"},
			{"subject":"document","document":GUIDE,"remote":false}
		])
	);
}
