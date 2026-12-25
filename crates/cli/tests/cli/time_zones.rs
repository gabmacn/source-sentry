//! Dates and times in human output: they are those of the project's time
//! zone, and name it. JSON and lockfiles keep instants in UTC.

use serde_json::Value;

use crate::support::{AT, TestRepo, document};

/// Asserts that `text` has every one of `expected`.
fn assert_shows(text: &str, expected: &[&str]) {
	for expected in expected {
		assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
	}
}

/// `at`, an instant in RFC 3339, as shown in a project of Pacific/Kiritimati.
fn in_kiritimati(at: &Value) -> String {
	let at: jiff::Timestamp = at.as_str().unwrap().parse().unwrap();
	let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(14));
	let local = at.to_zoned(zone);
	let format = if local.second() == 0 {
		"%Y-%m-%d %H:%M UTC+14"
	} else {
		"%Y-%m-%d %H:%M:%S UTC+14"
	};
	local.strftime(format).to_string()
}

/// A change made late in the evening in UTC belongs to the next day in
/// Germany. Its deadline is the day on which the clocks go back, so each
/// instant names the offset in force at it.
#[test]
fn check_and_explain_follow_daylight_saving_time() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Europe/Berlin\nschedule: {grace: 1}\n",
	);
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-23T22:30:00Z");

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(1);
	assert_shows(
		&check.stdout,
		&[
			"Context default · 2026-11-07 19:00 CET (Europe/Berlin) · working tree",
			"overdue (missed review by 2026-10-25 CET)",
			", counted from 2026-10-24 CEST\n",
		],
	);

	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(0);
	assert_shows(
		&explain.stdout,
		&[
			"Context default · 2026-11-07 19:00 CET (Europe/Berlin) · working tree",
			"Deadline  review by 2026-10-25 CET: due from 2026-10-25 00:00 CEST, \
			 overdue from 2026-10-26 00:00 CET\n",
			", counted from 2026-10-24 00:30 CEST; review by 2026-10-25 CET",
		],
	);
	assert!(!explain.stdout.contains("UTC"), "{}", explain.stdout);

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let guide = document(&report, "docs/guide.md");
	assert_eq!(guide["deadline"]["due"], "2026-10-25");
	assert_eq!(guide["deadline"]["due-from"], "2026-10-24T22:00:00Z");
}

/// The previews of `seal` and `retire`, the refusal to seal twice and the
/// windows of a series are dated in the project's time zone, while the
/// lockfile keeps UTC.
#[test]
fn records_and_series_are_dated_in_the_time_zone_of_the_project() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
time-zone: Pacific/Kiritimati
series:
  audits:
    pattern: 'records/audit-(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      cadence:
        dtstart: 2026-10-01
        rrule: 'FREQ=MONTHLY'
",
	);
	repo.write("records/audit-1.md", "first\n");
	repo
		.run(&["track", "records/audit-1.md", "--lockfile", ".", "--yes"])
		.expect_code(0);
	let sealed = repo.run(&["seal", "records/audit-1.md", "--yes"]);
	sealed.expect_code(0);
	repo.commit_at("2026-10-12T12:00:00Z");

	let lock: Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let at = &lock["documents"]["records/audit-1.md"]["seal"]["at"];
	assert!(at.as_str().unwrap().ends_with('Z'), "{at}");
	let shown = in_kiritimati(at);
	assert_shows(&sealed.stdout, &[&format!(" at {shown}\n")]);
	let again = repo.run(&["seal", "records/audit-1.md", "--yes"]);
	again.expect_code(2);
	assert_shows(&again.stderr, &[&format!("already sealed at {shown}. ")]);

	let explain = repo.run(&["explain", "audits", "--at", AT]);
	explain.expect_code(0);
	assert_shows(
		&explain.stdout,
		&[
			"· 2026-11-08 08:00 UTC+14 (Pacific/Kiritimati) ·",
			", counted from 2026-10-13 UTC+14\n",
			"cadence date 2026-11-01 UTC+14, last day 2026-11-01 UTC+14: ",
		],
	);

	let retired = repo.run(&["retire", "records/audit-1.md", "--yes"]);
	retired.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let tombstone = &lock["retired"]["records/audit-1.md"][0]["retired"]["at"];
	assert_shows(
		&retired.stdout,
		&[&format!(" at {}\n", in_kiritimati(tombstone))],
	);
}

/// The header has the zone of the project checked, and the deadline of a
/// document that it cites has the zone of that document's project.
#[test]
fn each_project_keeps_its_own_time_zone() {
	let repo = TestRepo::init();
	let empty = "{\"schema\":1,\"documents\":{},\"retired\":{}}";
	for (file, contents) in [
		(
			".source-sentry/source-sentry.yaml",
			"version: 1\ntime-zone: Europe/Berlin\n",
		),
		("source-sentry.lock", empty),
		(
			"app/.source-sentry/source-sentry.yaml",
			"version: 1\ntime-zone: Pacific/Kiritimati\nschedule: {grace: 5}\n",
		),
		("app/source-sentry.lock", empty),
		("app/guide.md", "# Nested guide\n"),
		("app/code.rs", "fn nested() {}\n"),
	] {
		repo.write(file, contents);
	}
	for (document, source) in [
		("app/guide.md", "/code.rs"),
		("docs/guide.md", "/app/guide.md"),
	] {
		repo
			.run(&["track", document, "--source", source, "--yes"])
			.expect_code(0);
	}
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T11:00:00Z");

	let nested = repo.run(&["-C", "app", "check", "--at", AT]);
	assert_shows(
		&nested.stdout,
		&[
			"· 2026-11-08 08:00 UTC+14 (Pacific/Kiritimati) ·",
			"missed review by 2026-10-07 UTC+14",
			"unattested since 2026-10-02 UTC+14",
		],
	);
	let root = repo.run(&["check", "--at", AT]);
	assert_shows(
		&root.stdout,
		&[
			"· 2026-11-07 19:00 CET (Europe/Berlin) ·",
			"its source app/guide.md is due (review by 2026-10-07 UTC+14)",
		],
	);
}

/// An invalid time zone is reported, and what is shown falls back to UTC.
#[test]
fn an_invalid_time_zone_falls_back_to_utc() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Mars/Olympus\n",
	);

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	assert_shows(
		&run.stdout,
		&["· 2026-11-07 18:00 UTC · working tree", "invalid-time-zone"],
	);
}
