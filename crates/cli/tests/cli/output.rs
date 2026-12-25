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

/// A declaration edited by hand can name an owner with a line break or an
/// escape sequence. It is an error, which quotes the name with escapes instead
/// of letting it pass for another line or reach the terminal as a command.
#[test]
fn a_declared_owner_with_control_characters_is_refused_escaped() {
	const LOCK: &str = "docs/source-sentry.lock";
	let repo = TestRepo::init();
	repo
		.run(&[
			"track",
			GUIDE,
			"--source",
			"/src/a.rs",
			"--owner",
			"ops",
			"--yes",
		])
		.expect_code(0);
	let lock = repo.read(LOCK);

	for (written, shown) in [
		(r"\u001b[31mred", r"\u{1b}[31mred"),
		(r"ops\n\nremoved  other.md", r"ops\n\nremoved  other.md"),
	] {
		repo.write(LOCK, &lock.replace("\"ops\"", &format!("\"{written}\"")));
		let run = repo.run(&["check", "--at", AT, "--color", "always"]);
		let text = &run.expect_code(3).stdout;

		assert!(text.contains("invalid-lockfile"), "{text}");
		assert!(
			text.contains(&format!(
				"`{shown}` is not a valid owner identifier. Remove its control \
				 characters, such as line breaks and tabs"
			)),
			"{text}"
		);
		assert!(!text.contains("\u{1b}[31mred"), "{text}");
		assert!(
			!text.lines().any(|line| line.starts_with("removed")),
			"{text}"
		);
	}

	// The advice corrects the file.
	repo.write(LOCK, &lock);
	let run = repo.run(&["check", "--at", AT]);
	assert!(!run.stdout.contains("invalid-lockfile"), "{}", run.stdout);
}

/// `track` and `init` refuse to declare an owner with a control character,
/// as they refuse a blank one, and quote it with escapes.
#[test]
fn a_given_owner_with_control_characters_is_refused_escaped() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");

	let commands: [&[&str]; 2] = [
		&["track", GUIDE, "--source", "/src/a.rs", "--yes"],
		&["init", "--all", "--yes"],
	];
	for command in commands {
		repo
			.run(&[command, &["--owner", " "]].concat())
			.expect_code(2);

		let run = repo.run(&[command, &["--owner", "ops\nforged"]].concat());
		run.expect_code(2);
		assert_eq!(
			run.stderr,
			"error: `ops\\nforged` is not a valid owner identifier. Remove its \
			 control characters, such as line breaks and tabs\n"
		);
	}

	assert!(!repo.exists("docs/source-sentry.lock"));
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

/// A series pattern is a regular expression, which accepts literal control
/// characters.
#[test]
fn series_patterns_with_control_characters_are_shown_escaped() {
	const SHOWN: &str = r"(\u{7}\nforged)?";
	let repo = TestRepo::init();
	repo.commit_at(AT);
	repo.write(
		"docs/source-sentry.yaml",
		r#"series:
  notes: {pattern: "(?<version>\\d+)(\a\nforged)?\\.md", version-kind: integer, lifecycle: living}
"#,
	);
	repo.write("docs/1.md", "One\n");

	let commands: [&[&str]; 2] =
		[&["changes", "--base", "main"], &["explain", "notes"]];
	for command in commands {
		let run = repo.run(&[command, &["--color", "always"]].concat());
		let text = &run.stdout;

		assert!(text.contains(SHOWN), "{command:?}: {text}{}", run.stderr);
		assert!(!text.contains('\u{7}'), "{command:?}: {text}");
		assert!(
			!text.lines().any(|line| line.starts_with("forged")),
			"{command:?}: {text}"
		);
	}
}

/// The preview of `track` shows a url on its line.
#[test]
fn track_shows_a_url_with_control_characters_escaped() {
	let repo = TestRepo::init();

	let run = repo.run(&[
		"track",
		"abstract:video",
		"--source",
		"/src/a.rs",
		"--remote",
		"team",
		"--url",
		"https://example.invalid/\u{1b}[31mred\nforged",
		"--dry-run",
		"--color",
		"always",
	]);

	let text = &run.expect_code(0).stdout;
	assert!(
		text.contains(
			r#"  url      "https://example.invalid/\u{1b}[31mred\nforged""#
		),
		"{text}"
	);
}

/// A refusal quotes the name it refuses, so it escapes that name too.
#[test]
fn refusals_escape_the_control_characters_of_a_refused_name() {
	const NAME: &str = "red\u{1b}[31m\nforged";
	const SHOWN: &str = r"red\u{1b}[31m\nforged";
	let repo = TestRepo::init();
	repo
		.run(&["track", GUIDE, "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	let remote = format!("abstract:{NAME}");
	let outside = format!("../../{NAME}");
	let pattern = format!("{NAME}/*");

	let commands: [&[&str]; 10] = [
		&["attest", GUIDE, "--reviewer", NAME, "--yes"],
		&["track", "abstract:video", "--remote", NAME, "--yes"],
		&["explain", NAME],
		&["impact", NAME],
		&["diff", NAME],
		&["explain", &remote],
		&["explain", &outside],
		&["diff", GUIDE, "--source", NAME],
		&["diff", GUIDE, "--source", &pattern],
		&["untrack", GUIDE, "--pattern", &pattern, "--yes"],
	];
	for command in commands {
		let run = repo.run(&[command, &["--color", "always"]].concat());
		let text = &run.stderr;

		assert_ne!(run.code, 0, "{command:?}: {text}");
		assert!(text.contains(SHOWN), "{command:?}: {text}");
		assert!(!text.contains("\u{1b}[31m\n"), "{command:?}: {text}");
		assert!(
			!text.lines().any(|line| line.starts_with("forged")),
			"{command:?}: {text}"
		);
	}
}
