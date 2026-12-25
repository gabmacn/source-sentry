//! `explain`.

use serde_json::json;

use crate::support::{AT, TestRepo};

#[test]
fn explain_distinguishes_an_empty_pattern_from_no_source_declaration() {
	let repo = TestRepo::init();
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["track", "docs/guide.md", "--pattern", "/src/*.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.git(&["mv", "src/a.rs", "archive.rs"]);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);

	let run = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("Sources\n  no source files to show"),
		"{}",
		run.stdout
	);
	assert!(run.stdout.contains("empty-pattern"), "{}", run.stdout);
	assert!(
		run.stdout.contains("`/src/*.rs` matches no tracked file"),
		"{}",
		run.stdout
	);
}

/// A declaration in UTF-16 text is not read. `check` and `explain` say so,
/// whether or not the document lies in a documentation root, and both
/// remedies that they name track the document.
#[test]
fn an_unread_utf_16_declaration_is_named_with_its_remedies() {
	let repo = TestRepo::init();
	let declared =
		"---\nsource-sentry:\n  sources:\n    - path: /src/a.rs\n---\n# Guide\n";
	let utf_16: Vec<u8> = format!("\u{FEFF}{declared}")
		.encode_utf16()
		.flat_map(u16::to_le_bytes)
		.collect();
	let reset = |lockfile: bool| {
		std::fs::write(repo.path().join("docs/guide.md"), &utf_16).unwrap();
		repo.git(&["add", "docs/guide.md"]);
		if lockfile {
			repo.write(
				"docs/source-sentry.lock",
				r#"{"schema":1,"documents":{},"retired":{}}"#,
			);
		}
	};
	let warning = "warning  unread-declaration  docs/guide.md";

	// Outside a documentation root, the document is no subject.
	reset(false);
	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(0);
	assert!(check.stdout.contains(warning), "{}", check.stdout);
	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(2);
	assert!(explain.stderr.contains(warning), "{}", explain.stderr);

	reset(true);
	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(1);
	for text in ["unclaimed", warning, "only in UTF-8"] {
		assert!(check.stdout.contains(text), "{text}:\n{}", check.stdout);
	}
	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(0);
	assert!(explain.stdout.contains(warning), "{}", explain.stdout);

	repo
		.run(&["track", "docs/guide.md", "--source", "src/a.rs", "--yes"])
		.expect_code(0);
	let check = repo.run(&["check", "--at", AT]);
	assert!(check.stdout.contains("unattested"), "{}", check.stdout);
	assert!(
		!check.stdout.contains("unread-declaration"),
		"{}",
		check.stdout
	);

	reset(true);
	repo.write("docs/guide.md", declared);
	let check = repo.run(&["check", "--at", AT]);
	assert!(check.stdout.contains("unattested"), "{}", check.stdout);
	assert!(
		!check.stdout.contains("unread-declaration"),
		"{}",
		check.stdout
	);
}

#[test]
fn explain_shows_a_cycle_for_each_document_in_it() {
	let repo = TestRepo::init();
	for name in ["a.md", "b.md", "c.md", "d.md", "unused.md"] {
		repo.write(name, "# Guide\n");
	}
	repo.write(
		"source-sentry.lock",
		r#"{"schema":1,"documents":{
  "a.md":{"sources":[{"pattern":"b*.md"}]},
  "b.md":{"sources":[{"path":"c.md"},{"path":"d.md"}]},
  "c.md":{"sources":[{"path":"a.md"}]},
  "d.md":{"sources":[{"path":"c.md"}]},
  "unused.md":{}
},"retired":{}}"#,
	);
	repo.commit_at("2026-11-01T12:00:00Z");
	// The displayed cycle goes through a, b and c. The longer cycle
	// through d shares their diagnostic.
	for name in ["b.md", "c.md", "a.md", "d.md"] {
		let run = repo.run(&["explain", name, "--at", AT]);
		run.expect_code(3);
		assert!(run.stdout.contains("dependency-cycle"), "{}", run.stdout);
	}
	let quiet = repo.run(&["--quiet", "explain", "d.md", "--at", AT]);
	quiet.expect_code(3);
	assert!(
		quiet.stderr.contains("dependency-cycle"),
		"{}",
		quiet.stderr
	);
	repo
		.run(&["explain", "unused.md", "--at", AT])
		.expect_code(0);
}

#[test]
fn explain_shows_an_on_file_source_error_for_the_document_that_cites_it() {
	let repo = TestRepo::init();
	repo.write("guide.md", "# Guide\n");
	repo.write("cited.md", "---\nsource-sentry: {}\n---\n# Cited\n");
	repo.write(
		"source-sentry.lock",
		r#"{"schema":1,"documents":{"guide.md":{"sources":[{"pattern":"cited*.md"}]}},"retired":{}}"#,
	);
	repo.commit_at("2026-11-01T12:00:00Z");
	for name in ["guide.md", "cited.md"] {
		let run =
			repo.run(&["--quiet", "explain", name, "--rev", "HEAD", "--at", AT]);
		run.expect_code(3);
		assert!(run.stderr.contains("on-file-source"), "{}", run.stderr);
	}
}

#[test]
fn explain_shows_settings_origins_facts_rules_and_the_deadline() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "schedule:\n  grace: 7\n");
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	let run = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	run.expect_code(0);
	let text = &run.stdout;
	for expected in [
		"docs/guide.md",
		"Context default · 2026-11-07 18:00 UTC · working tree on",
		"tracked by its lockfile in docs/source-sentry.lock `documents[\"guide.md\"]`",
		"Facts     overdue (missed review by 2026-10-27 UTC)",
		"Deadline  review by 2026-10-27 UTC: due from 2026-10-27 00:00 UTC, overdue from 2026-10-28 00:00 UTC",
		"grace    7 days",
		"docs/source-sentry.yaml:2 (for directory:docs)",
		"src/a.rs  drifted",
		"counted from 2026-10-20 10:00 UTC",
		"no rule matches, so the fallback of default applies",
	] {
		assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
	}
}

/// A document overdue only through a source whose timing is unknown does
/// not call the other source's deadline missed, and still shows that
/// deadline in full.
#[test]
fn explain_shows_a_future_deadline_beside_unknown_timing() {
	let repo = TestRepo::init();
	repo.guide_with_unknown_timing();

	let run =
		repo.run(&["explain", "docs/guide.md", "--at", "2026-11-16T12:00:00Z"]);
	run.expect_code(0);
	let text = &run.stdout;
	let deadline = "review by 2026-12-15 UTC: due from 2026-12-15 00:00 UTC, \
	                overdue from 2026-12-16 00:00 UTC";
	for expected in [
		"Facts     overdue, timing unknown\n".to_owned(),
		format!("Deadline  {deadline}\n"),
		format!("counted from 2026-11-15 12:00 UTC; {deadline}\n"),
		"changed, timing unknown".to_owned(),
		"first-parent history".to_owned(),
	] {
		assert!(text.contains(&expected), "missing {expected:?} in:\n{text}");
	}
	assert!(!text.contains("missed"), "{text}");
}

#[test]
fn explain_finds_unclaimed_files_and_reports_unknown_subjects() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("docs/new-page.md", "# New\n");
	repo.git(&["add", "docs/new-page.md"]);

	let run = repo.run_in("docs", &["explain", "new-page.md", "--at", AT]);
	run.expect_code(0);
	assert!(
		run
			.stdout
			.contains("unclaimed, found by the scan of root .")
	);
	assert!(run.stdout.contains("unclaimed"), "{}", run.stdout);

	let unknown = repo.run(&["explain", "no-such-thing", "--at", AT]);
	unknown.expect_code(2);
	assert!(
		unknown.stderr.contains("nothing named"),
		"{}",
		unknown.stderr
	);
}

#[test]
fn explain_shows_and_exits_with_a_clock_that_cannot_be_dated() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-11-03T12:00:00Z");

	// More than 24 hours before the change commit.
	let at = "2026-11-02T00:00:00Z";
	repo.run(&["check", "--at", at]).expect_code(4);
	let run = repo.run(&["explain", "docs/guide.md", "--at", at]);
	run.expect_code(4);
	assert!(run.stdout.contains("Diagnostics"), "{}", run.stdout);
	assert!(run.stdout.contains("future-dated"), "{}", run.stdout);
}

#[test]
fn explain_shows_a_series_completion_clock_error() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  releases:
    pattern: 'records/v(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      cadence:
        dtstart: 2026-10-01
        rrule: FREQ=MONTHLY
",
	);
	let member = "records/v1.md";
	repo.write(member, "# First release\n");
	repo.run(&["track", member, "--yes"]).expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.run(&["seal", member, "--yes"]).expect_code(0);
	repo.commit_at("2026-10-04T10:00:00Z");
	repo.write(member, "# Changed after sealing\n");

	let at = "2026-10-02T10:00:00Z";
	let check = repo.run(&["check", "--at", at]);
	check.expect_code(4);
	assert!(check.stdout.contains("broken-seal"), "{}", check.stdout);
	let evidence =
		"the clock of the completion of `records/v1.md` cannot be dated";
	assert!(check.stdout.contains(evidence), "{}", check.stdout);

	let explain = repo.run(&["explain", "releases", "--at", at]);
	explain.expect_code(4);
	assert!(
		explain.stdout.contains("future-dated"),
		"{}",
		explain.stdout
	);
	assert!(explain.stdout.contains(evidence), "{}", explain.stdout);
	assert!(
		!explain.stdout.contains("broken-seal"),
		"{}",
		explain.stdout
	);

	let quiet = repo.run(&["--quiet", "explain", "releases", "--at", at]);
	quiet.expect_code(4);
	assert!(quiet.stdout.is_empty(), "{:?}", quiet.stdout);
	assert!(quiet.stderr.contains(evidence), "{}", quiet.stderr);
	assert_eq!(quiet.stderr.lines().count(), 1, "{}", quiet.stderr);
}

/// Asserts that `explain` of `subject` shows the error `code` that kept its
/// deadline from being computed, and exits as `check` does.
fn assert_deadline_error(
	repo: &TestRepo,
	subject: &str,
	code: &str,
	exit: i32,
) {
	repo.run(&["check", "--at", AT]).expect_code(exit);

	let run = repo.run(&["explain", subject, "--at", AT]);
	run.expect_code(exit);
	assert_eq!(run.stdout.matches(code).count(), 1, "{}", run.stdout);
	assert!(
		run
			.stdout
			.contains("none: it could not be computed; see Diagnostics"),
		"{}",
		run.stdout
	);
	assert!(!run.stdout.contains("no clock runs"), "{}", run.stdout);

	let quiet = repo.run(&["--quiet", "explain", subject, "--at", AT]);
	quiet.expect_code(exit);
	assert_eq!(quiet.stdout, "");
	assert!(quiet.stderr.contains(code), "{}", quiet.stderr);
	assert_eq!(quiet.stderr.lines().count(), 1, "{}", quiet.stderr);
}

/// Asserts that `explain` of `subject` shows no error, although `check`
/// reports one about another subject.
fn assert_no_deadline_error(repo: &TestRepo, subject: &str) {
	let run = repo.run(&["explain", subject, "--at", AT]);
	run.expect_code(0);
	assert!(!run.stdout.contains("Diagnostics"), "{}", run.stdout);
}

/// A config's cadence or reread schedule that gives no due date is reported
/// at the config, which names no document: `explain` shows the error for
/// each document that needs the date, and for no other.
#[test]
fn explain_shows_a_config_schedule_without_a_due_date() {
	for rule in ["cadence", "reread"] {
		let repo = TestRepo::init();
		repo.write(
			"docs/source-sentry.yaml",
			&format!(
				"schedule:\n  {rule}:\n    dtstart: 2026-01-02\n    rrule: \
				 FREQ=YEARLY;INTERVAL=500\n"
			),
		);
		repo.write("docs/guide.md", "---\nsource-sentry: {}\n---\n# Guide\n");
		repo.write("docs/other.md", "---\nsource-sentry: {}\n---\n# Other\n");
		repo.write(
			"docs/own.md",
			&format!(
				"---\nsource-sentry:\n  schedule:\n    {rule}: null\n---\n# Own\n"
			),
		);
		repo.commit_at("2026-10-01T10:00:00Z");

		if rule == "cadence" {
			assert_deadline_error(&repo, "docs/guide.md", "invalid-schedule", 3);
			assert_deadline_error(&repo, "docs/other.md", "invalid-schedule", 3);
		} else {
			// The review of a document never reviewed keeps its own deadline.
			let run = repo.run(&["explain", "docs/guide.md", "--at", AT]);
			run.expect_code(3);
			assert!(run.stdout.contains("invalid-schedule"), "{}", run.stdout);
			assert!(run.stdout.contains("review at once"), "{}", run.stdout);
		}
		assert_no_deadline_error(&repo, "docs/own.md");
	}
}

/// A grace period that leaves the calendar is an operational error of the
/// document that sets it alone.
#[test]
fn explain_shows_a_deadline_outside_the_calendar() {
	let repo = TestRepo::init();
	repo.write(
		"docs/guide.md",
		"---\nsource-sentry:\n  schedule:\n    grace: 4294967295\n---\n# Guide\n",
	);
	repo.write("docs/other.md", "---\nsource-sentry: {}\n---\n# Other\n");
	repo.commit_at("2026-10-01T10:00:00Z");

	assert_deadline_error(&repo, "docs/guide.md", "date-out-of-range", 4);
	for args in [&["check"][..], &["explain", "docs/guide.md"]] {
		let run = repo.run(&[args, &["--at", AT]].concat());
		assert!(run.stdout.contains("docs/guide.md:4"), "{}", run.stdout);
		assert!(
			run.stdout.contains("Shorten the grace period"),
			"{}",
			run.stdout
		);
	}
	assert_no_deadline_error(&repo, "docs/other.md");
}

/// A series' cadence without a due date is an error of that series alone.
#[test]
fn explain_shows_a_series_cadence_without_a_due_date() {
	let series = |name: &str, rule: &str| {
		format!(
			"  {name}:\n    pattern: '{name}-(?P<version>\\d+)\\.md'\n    \
			 version-kind: integer\n    lifecycle: records-only\n    schedule:\n      \
			 cadence:\n        dtstart: 2026-01-02\n        rrule: {rule}\n"
		)
	};
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		&format!(
			"version: 1\nseries:\n{}{}",
			series("logs", "FREQ=YEARLY;INTERVAL=500"),
			series("notes", "FREQ=YEARLY")
		),
	);
	repo.commit_at("2026-10-01T10:00:00Z");

	assert_deadline_error(&repo, "logs", "invalid-schedule", 3);
	assert_no_deadline_error(&repo, "notes");
}

/// The value of the row called `name` in the output of `explain`.
fn row<'a>(text: &'a str, name: &str) -> &'a str {
	text
		.lines()
		.find_map(|line| line.trim_start().strip_prefix(name))
		.unwrap_or_else(|| panic!("no {name} row in:\n{text}"))
		.trim()
}

/// A series has a fact only when something is wrong, so a series that passes
/// has none: `explain` says so, and does not call it unjudged.
#[test]
fn explain_gives_a_passing_series_no_facts() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  logs:
    pattern: 'logs-(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      cadence:
        dtstart: 2030-01-01
        rrule: FREQ=YEARLY
",
	);
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["explain", "logs", "--at", AT]);
	run.expect_code(0);
	assert_eq!(row(&run.stdout, "Outcome"), "pass");
	assert_eq!(row(&run.stdout, "Facts"), "none");
	assert!(!run.stdout.contains("not judged"), "{}", run.stdout);
}

/// Whether a series is due is unknown when an error keeps its cadence from
/// being computed: neither `explain` nor `check` judges it, and it does not
/// count as passing.
#[test]
fn a_series_without_windows_is_not_judged() {
	for (grace, rule, code, exit) in [
		(4_000_000, "FREQ=MONTHLY", "date-out-of-range", 4),
		(0, "FREQ=YEARLY;INTERVAL=500", "invalid-schedule", 3),
	] {
		let repo = TestRepo::init();
		repo.write(
			".source-sentry/source-sentry.yaml",
			&format!(
				r"version: 1
series:
  logs:
    pattern: 'logs-(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      grace: {grace}
      cadence:
        dtstart: 2026-01-02
        rrule: {rule}
"
			),
		);
		repo.commit_at("2026-10-01T10:00:00Z");

		let run = repo.run(&["explain", "logs", "--at", AT]);
		run.expect_code(exit);
		assert!(run.stdout.contains(code), "{}", run.stdout);
		assert_eq!(row(&run.stdout, "Facts"), "not judged", "{code}");
		assert!(
			row(&run.stdout, "Outcome").starts_with("not judged"),
			"{}",
			run.stdout
		);

		let check = repo.run(&["check", "--at", AT]);
		check.expect_code(exit);
		assert!(
			check.stdout.contains("\nrepository: logs  not judged\n"),
			"{}",
			check.stdout
		);
		assert!(check.stdout.contains("\n0 passing"), "{}", check.stdout);
	}
}

/// A completion that cannot be dated credits no window, and a further credit
/// never makes a series due, overdue or missed that was none of them. A
/// series without facts therefore has none whatever the date is.
#[test]
fn explain_gives_no_facts_to_a_series_whose_undated_entry_is_not_needed() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  releases:
    pattern: 'records/v(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      cadence:
        dtstart: 2026-11-01
        rrule: FREQ=MONTHLY
",
	);
	let member = "records/v1.md";
	repo.write(member, "# First release\n");
	repo.run(&["track", member, "--yes"]).expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.run(&["seal", member, "--yes"]).expect_code(0);
	repo.commit_at("2026-10-04T10:00:00Z");

	// More than 24 hours before the commit that seals the entry.
	let at = "2026-10-02T10:00:00Z";
	let run = repo.run(&["explain", "releases", "--at", at]);
	run.expect_code(4);
	assert!(run.stdout.contains("future-dated"), "{}", run.stdout);
	assert_eq!(row(&run.stdout, "Facts"), "none");
}

/// A context the project does not declare stops every subject in it being
/// judged: `explain` shows that error under a document, an unclaimed file
/// and a series, and exits 3 as `check` does.
#[test]
fn explain_shows_and_exits_with_an_unknown_context() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  versions:
    pattern: 'docs/v(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
",
	);
	repo.write("docs/v1.md", "# Version\n");
	repo.reviewed_guide();
	repo.write("docs/new-page.md", "# New\n");
	repo.git(&["add", "docs/new-page.md"]);
	repo
		.run(&["check", "--at", AT, "--context", "prodution"])
		.expect_code(3);
	let subjects = ["docs/guide.md", "docs/new-page.md", "versions"];

	for subject in subjects {
		let run =
			repo.run(&["explain", subject, "--at", AT, "--context", "prodution"]);
		run.expect_code(3);
		let text = &run.stdout;
		let (_, diagnostics) = text
			.split_once("\nDiagnostics\n")
			.unwrap_or_else(|| panic!("no diagnostics for {subject} in:\n{text}"));
		assert!(
			diagnostics.contains(
				"unknown-context  .source-sentry/source-sentry.yaml \
				 `define.contexts`  context `prodution` is not declared"
			),
			"{subject}:\n{text}"
		);
	}

	// Under the default context, the same subjects carry no diagnostics.
	for subject in subjects {
		let run = repo.run(&["explain", subject, "--at", AT]);
		run.expect_code(0);
		assert!(!run.stdout.contains("Diagnostics"), "{}", run.stdout);
	}
}

#[test]
fn a_plain_source_uses_its_own_projects_context() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  contexts:\n    ci:\n      fallback: pass\n",
	);
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("app/code.rs", "fn app() {}\n");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/code.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	let normal = repo.run(&["explain", "app/code.rs", "--at", AT]);
	normal.expect_code(0);
	assert!(
		normal
			.stdout
			.contains("a source, cited directly by 1 document"),
		"{}",
		normal.stdout
	);
	let args = ["explain", "app/code.rs", "--context", "ci", "--at", AT];
	let run = repo.run(&args);
	run.expect_code(3);
	assert!(run.stdout.contains("Cited by"), "{}", run.stdout);
	assert!(run.stdout.contains("docs/guide.md"), "{}", run.stdout);
	let evidence = "unknown-context  app/.source-sentry/source-sentry.yaml";
	assert!(run.stdout.contains(evidence), "{}", run.stdout);
	assert!(
		run.stdout.contains("context `ci` is not declared"),
		"{}",
		run.stdout
	);

	let quiet = repo.run(&[&["--quiet"], args.as_slice()].concat());
	quiet.expect_code(3);
	assert!(quiet.stdout.is_empty(), "{}", quiet.stdout);
	assert!(quiet.stderr.contains(evidence), "{}", quiet.stderr);

	let missing =
		repo.run(&["explain", "app/absent.rs", "--context", "ci", "--at", AT]);
	missing.expect_code(3);
	assert!(missing.stderr.contains(evidence), "{}", missing.stderr);
}

/// Under `--quiet`, `explain` still prints the errors that set its exit
/// code, as `check` does, and nothing else.
#[test]
fn quiet_explain_prints_its_errors() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["rm", "--quiet", "src/a.rs"]);
	repo.commit_at("2026-10-20T10:00:00Z");

	let run = repo.run(&["--quiet", "explain", "docs/guide.md", "--at", AT]);
	run.expect_code(3);
	assert_eq!(run.stdout, "");
	assert!(run.stderr.contains("missing-source"), "{}", run.stderr);
	assert_eq!(run.stderr.lines().count(), 1, "{}", run.stderr);
}

/// A source that cannot be hashed is reported once by `check`, at the
/// file; `explain` shows that error under each document that names the
/// source, and exits 4 as `check` does.
#[test]
fn explain_shows_a_source_that_cannot_be_hashed() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["config", "filter.custom.clean", "cat"]);
	repo.write(".gitattributes", "src/a.rs filter=custom\n");

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(4);
	assert_eq!(check.stdout.matches("unsupported-filter").count(), 1);

	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(4);
	let (_, diagnostics) = explain
		.stdout
		.split_once("\nDiagnostics\n")
		.unwrap_or_else(|| panic!("no diagnostics in:\n{}", explain.stdout));
	assert!(
		diagnostics.contains("unsupported-filter  src/a.rs"),
		"{}",
		explain.stdout
	);
	// A source that cannot be hashed leaves the document with no fact: it is
	// not judged, and never called fresh.
	assert!(explain.stdout.contains("not judged"), "{}", explain.stdout);
	assert!(!explain.stdout.contains("fresh"), "{}", explain.stdout);

	let json = repo.run(&["check", "--at", AT, "--format", "json"]);
	json.expect_code(4);
	let report = json.json();
	let guide = report["subjects"]
		.as_array()
		.unwrap()
		.iter()
		.find(|subject| subject["document"] == "docs/guide.md")
		.unwrap_or_else(|| panic!("{report:#}"));
	assert_eq!(guide["facts"], serde_json::json!([]), "{report:#}");
}

/// `explain` names a pattern source as its declaration writes it, as `diff`
/// does: `/src/*.rs` in a nested project, whose `/` is that project's root,
/// whether it runs from the nested project or from the repository root.
#[test]
fn explain_names_a_pattern_as_declared() {
	let repo = TestRepo::init();
	repo.write("nested/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("nested/doc.md", "# Nested\n");
	repo.write("nested/src/b.rs", "fn b() {}\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run_in(
			"nested",
			&["track", "doc.md", "--pattern", "/src/*.rs", "--yes"],
		)
		.expect_code(0);
	repo
		.run(&["track", "docs/guide.md", "--pattern", "/src/*.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");

	for (directory, document, member) in [
		("nested", "doc.md", "src/b.rs"),
		(".", "nested/doc.md", "nested/src/b.rs"),
		(".", "docs/guide.md", "src/a.rs"),
	] {
		let run = repo.run_in(directory, &["explain", document, "--at", AT]);
		let line = run
			.stdout
			.lines()
			.find(|line| line.trim_start().starts_with(member))
			.unwrap_or_else(|| panic!("no {member} in:\n{}", run.stdout));
		assert!(line.ends_with(", from /src/*.rs"), "{document}: {line}");
	}
}

/// A repository with the living series `plan`, whose entries are
/// `docs/plan-<version>.md`, and the lockfile `docs/source-sentry.lock`.
fn plans(entries: &[&str], lockfile: &str) -> TestRepo {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  plan:
    pattern: 'docs/plan-(?P<version>.+)\.md'
    version-kind: integer
    lifecycle: living
",
	);
	for entry in entries {
		repo.write(entry, "# Plan\n");
	}
	repo.write("docs/source-sentry.lock", lockfile);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
}

/// A living series without its newest entry has nothing to judge: neither
/// report gives it a fact, a deadline, a window or an outcome, and it does
/// not count as passing.
#[test]
fn a_living_series_without_its_newest_entry_is_not_judged() {
	let repo = plans(
		&["docs/plan-1.md"],
		r#"{"schema":1,"documents":{"plan-1.md":{},"plan-2.md":{}},"retired":{}}"#,
	);
	let config = repo.read(".source-sentry/source-sentry.yaml");
	for schedule in [
		"",
		"    schedule:\n      cadence:\n        dtstart: 2026-01-01\n        \
		 rrule: FREQ=MONTHLY\n",
	] {
		repo.write(
			".source-sentry/source-sentry.yaml",
			&format!("{config}{schedule}"),
		);

		let check = repo.run(&["check", "--at", AT]);
		check.expect_code(3);
		assert!(
			check.stdout.lines().any(|line| {
				line.starts_with("repository: plan  ") && line.ends_with("not judged")
			}),
			"{}",
			check.stdout
		);
		assert!(check.stdout.contains(" 0 passing"), "{}", check.stdout);

		let report = repo
			.run(&["check", "--at", AT, "--format", "json"])
			.expect_code(3)
			.json();
		let series = report["subjects"]
			.as_array()
			.unwrap()
			.iter()
			.find(|subject| subject["name"] == "plan")
			.unwrap();
		assert_eq!(series["facts"], json!([]), "{series:#}");
		assert_eq!(series["missed"], json!([]), "{series:#}");
		assert_eq!(series["judgement"], json!(null), "{series:#}");
		assert_eq!(series["outcome"], json!(null), "{series:#}");

		let explain = repo.run(&["explain", "plan", "--at", AT]);
		explain.expect_code(3);
		assert_eq!(row(&explain.stdout, "Facts"), "not judged");
		assert_eq!(row(&explain.stdout, "Deadline"), "none: no clock runs");
		assert!(
			row(&explain.stdout, "Outcome").starts_with("not judged"),
			"{}",
			explain.stdout
		);
		assert!(!explain.stdout.contains("Windows"), "{}", explain.stdout);
	}
}

/// Entries with the same version all have the error, whichever of them comes
/// first, and whether or not they are tracked.
#[test]
fn a_duplicate_version_is_shown_for_every_entry_that_has_it() {
	let repo = plans(
		&["docs/plan-02.md", "docs/plan-002.md", "docs/plan-2.md"],
		r#"{"schema":1,"documents":{"plan-02.md":{},"plan-2.md":{}},"retired":{}}"#,
	);
	let error = "duplicate-version  docs/plan-002.md  `docs/plan-002.md`, \
	             `docs/plan-02.md`, `docs/plan-2.md` all have version 2";

	for entry in ["docs/plan-002.md", "docs/plan-02.md", "docs/plan-2.md"] {
		let run = repo.run(&["explain", entry, "--at", AT]);
		run.expect_code(3);
		assert!(run.stdout.contains(error), "{}", run.stdout);
	}

	// `check` shows it under each tracked entry, and counts it once.
	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(3);
	assert_eq!(check.stdout.matches(error).count(), 2, "{}", check.stdout);
	assert!(
		check.stdout.contains("1 configuration error ·"),
		"{}",
		check.stdout
	);
}

/// A series has its own errors: `explain` shows them and exits as `check`
/// does. Other errors of its entries are left to the entries.
#[test]
fn explain_shows_the_errors_of_a_series() {
	let sealed = r#"{"schema":1,"documents":{"plan-1.md":{"seal":{"at":"2026-10-01T10:00:00Z","by":null,"oid":"sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709"}}},"retired":{}}"#;
	let missing =
		r#"{"schema":1,"documents":{"plan-1.md":{},"plan-2.md":{}},"retired":{}}"#;
	let none = r#"{"schema":1,"documents":{},"retired":{}}"#;
	for (entries, lockfile, code) in [
		(&["docs/plan-1.md"][..], sealed, "sealed-head"),
		(&["docs/plan-1.md"], missing, "missing-head"),
		(
			&["docs/plan-1.md", "docs/plan-01.md", "docs/plan-2.md"],
			none,
			"duplicate-version",
		),
	] {
		let repo = plans(entries, lockfile);
		repo.run(&["check", "--at", AT]).expect_code(3);

		let run = repo.run(&["explain", "plan", "--at", AT]);
		run.expect_code(3);
		let errors: Vec<&str> = run
			.stdout
			.lines()
			.filter(|line| line.contains("-error  "))
			.collect();
		assert_eq!(errors.len(), 1, "{}", run.stdout);
		assert!(errors[0].contains(code), "{}", run.stdout);
	}

	let healthy = plans(&["docs/plan-1.md", "docs/plan-2.md"], none);
	let run = healthy.run(&["explain", "plan", "--at", AT]);
	run.expect_code(0);
	assert!(!run.stdout.contains("Diagnostics"), "{}", run.stdout);
}

#[test]
fn explain_marks_the_retired_entries_of_a_series() {
	let repo = plans(
		&["docs/plan-2.md"],
		r#"{"schema":1,"documents":{"plan-2.md":{}},"retired":{"plan-1.md":[{"retired":{"at":"2026-10-01T10:00:00Z","by":null}}]}}"#,
	);

	let run = repo.run(&["explain", "plan", "--at", AT]);
	run.expect_code(0);
	assert!(
		run.stdout.contains(
			"\nMembers\n  docs/plan-1.md  version 1, retired\n  \
			 docs/plan-2.md  version 2\n"
		),
		"{}",
		run.stdout
	);
}
