//! Output as a reader receives it. Free text is escaped where it is shown,
//! and a command whose standard output has no reader exits 4 and says so on
//! standard error, whatever its result.

use crate::support::{AT, TestRepo};

const GUIDE: &str = "docs/guide.md";

/// What standard error says when standard output cannot be written.
const WRITE_ERROR: &str =
	"error: could not write the output to standard output: ";

/// A repository whose guide is stale: its source changed after review, so
/// `check --fail-on warn` exits non-zero.
fn stale_guide() -> TestRepo {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() { changed() }\n");
	repo.commit_at("2026-10-03T10:00:00Z");
	repo
}

/// Asserts that a run ended because its output could not be written.
#[track_caller]
fn assert_write_failure(run: &crate::support::Run) {
	run.expect_code(4);
	let lines: Vec<&str> = run.stderr.lines().collect();
	assert_eq!(lines.len(), 1, "{}", run.stderr);
	assert!(lines[0].starts_with(WRITE_ERROR), "{}", run.stderr);
	assert!(
		lines[0].len() > WRITE_ERROR.len(),
		"the system's reason follows: {}",
		run.stderr
	);
}

#[test]
fn a_json_report_that_cannot_be_written_exits_4() {
	let repo = stale_guide();
	let args = ["check", "--at", AT, "--fail-on", "warn", "--format", "json"];
	let ordinary = repo.run(&args);
	assert_ne!(ordinary.code, 0, "{}", ordinary.stdout);
	assert_ne!(ordinary.code, 4, "{}", ordinary.stderr);
	assert_write_failure(&repo.run_without_reader(&args));
}

#[test]
fn a_passing_json_report_that_cannot_be_written_exits_4() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	let args = ["check", "--at", AT, "--format", "json"];
	repo.run(&args).expect_code(0);
	assert_write_failure(&repo.run_without_reader(&args));
}

#[test]
fn human_output_that_cannot_be_written_exits_4() {
	let repo = stale_guide();
	repo
		.run(&["explain", "docs/guide.md", "--at", AT])
		.expect_code(0);
	assert_write_failure(&repo.run_without_reader(&[
		"explain",
		"docs/guide.md",
		"--at",
		AT,
	]));
}

#[test]
fn help_and_version_that_cannot_be_written_exit_4() {
	let repo = TestRepo::init();
	for args in [&["--help"][..], &["check", "--help"], &["--version"]] {
		assert_write_failure(&repo.run_without_reader(args));
	}
}

#[test]
fn output_that_is_read_keeps_the_commands_exit_code() {
	let repo = stale_guide();
	let run =
		repo.run(&["check", "--at", AT, "--fail-on", "warn", "--format", "json"]);
	assert!(matches!(run.code, 1 | 2), "{}", run.stdout);
	assert_eq!(run.json()["exit-code"], run.code, "{}", run.stdout);
	assert_eq!(run.stderr, "");
}

#[test]
fn a_write_requires_its_plan_to_be_printed() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");
	let index = std::fs::read(repo.path().join(".git/index")).unwrap();

	let run = repo.run_without_reader(&["init", "--all", "--yes"]);

	assert_write_failure(&run);
	assert!(!repo.exists("docs/source-sentry.lock"));
	assert_eq!(
		std::fs::read(repo.path().join(".git/index")).unwrap(),
		index
	);
}

/// A declaration can name an owner with a line break or an escape sequence.
/// Every report shows it on its own line, quoted with escapes, instead of
/// letting it pass for another line or reach the terminal as a command.
#[test]
fn owners_with_control_characters_are_shown_escaped() {
	const SHOWN: &str =
		r#""\u{1b}[31mred", "ops\n\nremoved  other.md", security"#;
	let repo = TestRepo::init();
	repo
		.run(&["track", GUIDE, "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at(AT);
	let owners = ["\u{1b}[31mred", "ops\n\nremoved  other.md", "security"];
	repo
		.run(&[
			"track", GUIDE, "--owner", owners[0], "--owner", owners[1], "--owner",
			owners[2], "--yes",
		])
		.expect_code(0);

	let commands: [&[&str]; 3] = [
		&["changes", "--base", "main"],
		&["explain", GUIDE],
		&["impact", "src/a.rs"],
	];
	for command in commands {
		let run = repo.run(&[command, &["--color", "always"]].concat());
		let text = &run.stdout;

		assert!(text.contains(SHOWN), "{command:?}: {text}");
		assert!(!text.contains("\u{1b}[31mred"), "{command:?}: {text}");
		assert!(
			!text.lines().any(|line| line.starts_with("removed")),
			"{command:?}: {text}"
		);
	}
}

/// The summary that `track` asks to confirm escapes owners as reports do.
#[test]
fn track_shows_an_owner_with_control_characters_escaped() {
	let repo = TestRepo::init();

	let run = repo.run(&[
		"track",
		GUIDE,
		"--source",
		"/src/a.rs",
		"--owner",
		"ops\nforged",
		"--yes",
	]);

	let text = &run.expect_code(0).stdout;
	assert!(text.contains(r#"  owners   "ops\nforged""#), "{text}");
}

/// A lockfile edited by hand can name a reviewer that `attest` refuses.
#[test]
fn explain_shows_a_reviewer_with_control_characters_escaped() {
	const LOCK: &str = "docs/source-sentry.lock";
	let repo = TestRepo::init();
	repo.write(
		"docs/source-sentry.yaml",
		"schedule: {reread: {rrule: FREQ=YEARLY, dtstart: 2026-01-01}}\n",
	);
	repo
		.run(&["track", GUIDE, "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", GUIDE, "--reread", "--reviewer", "Ada", "--yes"])
		.expect_code(0);
	let lock = repo.read(LOCK);
	assert!(lock.contains("\"Ada\""), "{lock}");
	repo.write(LOCK, &lock.replace("\"Ada\"", r#""Ada\nforged""#));

	let run = repo.run(&["explain", GUIDE]);

	let text = &run.stdout;
	assert!(text.contains(r#" by "Ada\nforged""#), "{text}");
}
