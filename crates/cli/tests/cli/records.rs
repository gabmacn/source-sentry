//! `seal` and `retire`.

use serde_json::{Value, json};

use crate::support::{AT, TestRepo, document};

#[test]
fn mutations_report_an_unreadable_lockfile_instead_of_an_untracked_document() {
	let repo = TestRepo::init();
	let file = "docs/source-sentry.lock";
	let contents = r#"{"schema":1,"retired":{},"documents":{"guide.md":{"sources":[{"path":"/src/a.rs"}],"seal":{"at":"2026-01-01T00:00:00Z","by":"Recorder"}}}}"#;
	repo.write(file, contents);

	for command in ["attest", "seal", "retire"] {
		let run = repo.run(&[command, "docs/guide.md", "--yes"]);
		run.expect_code(3);
		assert!(run.stderr.contains(file), "{command}: {}", run.stderr);
		assert!(
			run.stderr.contains("missing field `oid`"),
			"{command}: {}",
			run.stderr
		);
		assert_eq!(repo.read(file), contents);
	}
}

/// A repository whose `records/audit.md` is tracked in `records/source-sentry.lock`
/// and committed.
fn audit() -> TestRepo {
	let repo = TestRepo::init();
	repo.write("records/audit.md", "# Audit\nEverything was fine.\n");
	repo
		.run(&["track", "records/audit.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
}

fn lockfile(repo: &TestRepo) -> Value {
	serde_json::from_str(&repo.read("records/source-sentry.lock")).unwrap()
}

/// A sealed record is fresh while it is intact, and a changed
/// record is an integrity error.
#[test]
fn seal_makes_a_record_that_must_not_change() {
	let repo = audit();
	let run =
		repo.run(&["seal", "records/audit.md", "--by", "Carla Mendes", "--yes"]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("Seal records/audit.md"),
		"{}",
		run.stdout
	);
	let seal = &lockfile(&repo)["documents"]["audit.md"]["seal"];
	assert_eq!(seal["by"], "Carla Mendes");
	assert_eq!(
		seal["oid"],
		format!("sha1:{}", repo.git(&["hash-object", "records/audit.md"]))
	);
	repo.commit_at("2026-10-02T10:00:00Z");

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let record = document(&report, "records/audit.md");
	assert_eq!(record["facts"], json!(["fresh"]));
	assert_eq!(record["record"]["state"], "intact");
	repo.run(&["check", "--at", AT]).expect_code(0);

	repo.write(
		"records/audit.md",
		"# Audit\nEverything was fine, mostly.\n",
	);
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	let mut lines = run.stdout.lines();
	let subject = lines
		.find(|line| line.starts_with("records/audit.md"))
		.unwrap_or_else(|| panic!("{}", run.stdout));
	assert!(subject.ends_with("not judged"), "{subject}");
	assert!(
		lines
			.next()
			.unwrap_or_default()
			.starts_with("      integrity-error  broken-seal"),
		"{}",
		run.stdout
	);

	let again = repo.run(&["seal", "records/audit.md", "--yes"]);
	assert_ne!(again.code, 0, "a record is never resealed");
}

/// `--by` defaults to git's `user.name`.
#[test]
fn seal_records_the_git_user_by_default() {
	let repo = audit();
	repo
		.run(&["seal", "records/audit.md", "--yes"])
		.expect_code(0);
	assert_eq!(
		lockfile(&repo)["documents"]["audit.md"]["seal"]["by"],
		"Test Author"
	);
}

/// Retiring moves the entry to `retired`, keeping its
/// seal, and leaves the document alone.
#[test]
fn retire_leaves_a_tombstone_with_the_seal() {
	let repo = audit();
	repo
		.run(&["seal", "records/audit.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	let sealed = lockfile(&repo)["documents"]["audit.md"]["seal"].clone();

	let run =
		repo.run(&["retire", "records/audit.md", "--by", "Bruno Costa", "--yes"]);
	run.expect_code(0);
	assert!(run.stdout.contains("becomes a tombstone"), "{}", run.stdout);
	assert!(run.stdout.contains("keeps the seal"), "{}", run.stdout);
	assert!(!run.stdout.contains("Could not compare"), "{}", run.stdout);
	let after = lockfile(&repo);
	assert_eq!(after["documents"], json!({}));
	assert_eq!(after["retired"]["audit.md"][0]["seal"], sealed);
	assert_eq!(
		after["retired"]["audit.md"][0]["retired"]["by"],
		"Bruno Costa"
	);
	assert!(
		repo.exists("records/audit.md"),
		"the document is not touched"
	);

	let again = repo.run(&["retire", "records/audit.md", "--yes"]);
	again.expect_code(2);
	assert!(again.stderr.contains("not tracked"), "{}", again.stderr);
}

#[test]
fn retirement_reports_why_a_filtered_record_cannot_be_compared() {
	let repo = audit();
	let path = "records/audit.md";
	let file = "records/source-sentry.lock";
	repo.run(&["seal", path, "--yes"]).expect_code(0);
	let before = repo.read(file);
	let sealed = lockfile(&repo)["documents"]["audit.md"]["seal"].clone();
	let oid = sealed["oid"].as_str().unwrap();

	repo.write(".gitattributes", "records/audit.md filter=custom\n");
	let edited = "# Audit\nAn edit after sealing.\n";
	repo.write(path, edited);
	let check = repo.run(&["check", "--no-cache"]);
	check.expect_code(4);
	assert!(
		check.stdout.contains("unsupported-filter"),
		"{}",
		check.stdout
	);

	let message = format!(
		"Could not compare the record with its seal {oid}: unsupported clean filter custom (.gitattributes:1)"
	);
	let plan = repo.run(&["retire", path, "--dry-run"]);
	plan.expect_code(0);
	assert!(plan.stdout.contains(&message), "{}", plan.stdout);
	assert!(!plan.stdout.contains("keeps the seal"), "{}", plan.stdout);
	assert_eq!(repo.read(file), before);

	let applied = repo.run(&["retire", path, "--yes"]);
	applied.expect_code(0);
	assert!(applied.stdout.contains(&message), "{}", applied.stdout);
	let retired = lockfile(&repo);
	assert_eq!(retired["documents"], json!({}));
	assert_eq!(retired["retired"]["audit.md"][0]["seal"], sealed);
	assert_eq!(repo.read(path), edited);
}

#[test]
fn retirement_reports_that_a_missing_record_cannot_be_compared() {
	let repo = audit();
	let path = "records/audit.md";
	repo.run(&["seal", path, "--yes"]).expect_code(0);
	let sealed = lockfile(&repo)["documents"]["audit.md"]["seal"].clone();
	repo.git(&["mv", path, "audit-moved.md"]);

	let run = repo.run(&["retire", path, "--yes"]);
	run.expect_code(0);
	let oid = sealed["oid"].as_str().unwrap();
	assert!(
		run.stdout.contains(&format!(
			"Could not compare the record with its seal {oid}: the record is missing"
		)),
		"{}",
		run.stdout
	);
	assert_eq!(lockfile(&repo)["retired"]["audit.md"][0]["seal"], sealed);
}

#[test]
fn retiring_a_broken_record_shows_the_sealed_and_current_oids() {
	let repo = audit();
	let path = "records/audit.md";
	let file = "records/source-sentry.lock";
	repo.run(&["seal", path, "--yes"]).expect_code(0);
	let before = repo.read(file);
	let sealed = lockfile(&repo)["documents"]["audit.md"]["seal"].clone();
	let changed = "# Audit\nAn edit after sealing.\n";
	repo.write(path, changed);
	let current = format!("sha1:{}", repo.git(&["hash-object", path]));
	let mismatch = format!(
		"Broken seal: sealed at {}, current oid is {current}.",
		sealed["oid"].as_str().unwrap()
	);

	let dry_run = repo.run(&["retire", path, "--dry-run"]);
	dry_run.expect_code(0);
	assert!(dry_run.stdout.contains(&mismatch), "{}", dry_run.stdout);
	assert_eq!(repo.read(file), before);

	let applied = repo.run(&["retire", path, "--yes"]);
	applied.expect_code(0);
	assert!(applied.stdout.contains(&mismatch), "{}", applied.stdout);
	let retired = lockfile(&repo);
	assert_eq!(retired["documents"], json!({}));
	assert_eq!(retired["retired"]["audit.md"][0]["seal"], sealed);
	assert_eq!(repo.read(path), changed);
}

#[test]
fn removing_the_last_unattested_pattern_completes_the_living_entry() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/source-sentry.yaml",
		"version: 1\nseries:\n  audits:\n    pattern: 'audits/v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n    schedule:\n      grace: 3\n      cadence:\n        dtstart: 2026-01-01\n        rrule: FREQ=MONTHLY\n");
	repo.write("audits/v1.md", "# Audit\n");
	repo.write("data.dat", "data\n");
	repo.write("extra/pending.dat", "pending\n");
	repo.commit_at("2026-01-01T12:00:00Z");
	repo
		.run(&[
			"track",
			"audits/v1.md",
			"--lockfile",
			"--source",
			"data.dat",
			"--pattern",
			"/extra/*.dat",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "audits/v1.md", "--source", "/data.dat", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-01-02T12:00:00Z");
	repo.git(&["mv", "extra/pending.dat", "unused.dat"]);
	let check = ["explain", "audits", "--at", "2026-01-05T00:00:00Z"];
	let removed = repo.run(&[
		"untrack",
		"audits/v1.md",
		"--pattern",
		"/extra/*.dat",
		"--yes",
	]);
	removed.expect_code(0);
	assert!(removed.stdout.contains("This completes the series entry."));
	let pending = repo.run(&check);
	pending.expect_code(0);
	assert!(!pending.stdout.contains("counted from 2026-01-04 UTC"));

	repo.commit_at("2026-01-04T12:00:00Z");
	let committed = repo.run(&check);
	committed.expect_code(0);
	assert!(
		committed.stdout.contains("counted from 2026-01-04 UTC"),
		"{}",
		committed.stdout
	);
	assert!(
		!committed.stdout.contains("missed the window"),
		"{}",
		committed.stdout
	);
}
