//! Usage: invalid command lines exit 64, help and the version exit 0.

use crate::support::{BINARY, TestRepo};

#[test]
fn invalid_usage_exits_64() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	for args in [
		&[][..],
		&["frobnicate"],
		&["check", "--frobnicate"],
		&["check", "--fail-on", "maybe"],
		&["check", "--at", "yesterday"],
		&["check", "--format", "xml"],
		&["changes"],
		&["changes", "--rev", "HEAD"],
		&["--color", "sometimes", "check"],
		&["attest"],
		&["rename"],
		&["rename", "docs/guide.md"],
		&["attest", "docs/guide.md", "--expect", "src/a.rs"],
		&["attest", "docs/guide.md", "--expect", "src/a.rs@sha1:xyz"],
		// Reviews cannot be backdated.
		&["attest", "docs/guide.md", "--at", "2026-10-03T09:30:00Z"],
		&["track", "docs/guide.md", "docs/other.md"],
		&["track", "docs/guide.md", "--from", "on-file"],
		&["track", "docs/guide.md", "--to", "lockfile:docs"],
		&[
			"track",
			"docs/guide.md",
			"--from",
			"elsewhere",
			"--to",
			"on-file",
		],
		&["track", "docs/guide.md", "--on-file", "--remote", "legal"],
		&["track", "docs/guide.md", "--cadence", "2026-12-01"],
		&[
			"track",
			"docs/guide.md",
			"--cadence",
			"soon",
			"FREQ=MONTHLY",
		],
		&[
			"track",
			"docs/guide.md",
			"--cadence",
			"2026-12-01T10:00:00",
			"FREQ=MONTHLY",
		],
		&[
			"track",
			"docs/guide.md",
			"--cadence",
			"20261201",
			"FREQ=MONTHLY",
		],
		&["track", "docs/guide.md", "--class", "Not Kebab"],
		&["track", "abstract:intro-video"],
		&["track", "abstract:"],
		&["init", "docs/guide.md", "--all"],
		&["seal", "../outside.md"],
	] {
		let run = repo.run(args);
		assert_eq!(
			run.code, 64,
			"{args:?} should be a usage error\n--- stdout\n{}\n--- stderr\n{}",
			run.stdout, run.stderr
		);
		assert!(!run.stderr.is_empty(), "{args:?} explains the error");
	}
}

#[test]
fn evaluation_instant_range_errors_explain_the_utc_bounds() {
	let repo = TestRepo::init();
	for at in [
		"9999-12-31T00:00:00Z",
		"9999-12-30T22:00:01Z",
		"9999-12-30T00:02:00-21:59",
	] {
		let run = repo.run(&["check", "--at", at]);
		run.expect_code(64);
		assert!(
			run.stderr.contains(
				"is outside the supported range (-000001-12-31T00:01:00Z through 9999-12-30T22:00:00.999999999Z, in UTC)"
			),
			"{run:?}"
		);
		assert!(!run.stderr.contains("not an RFC 3339 instant"), "{run:?}");
		assert!(!run.stderr.contains("Unix timestamp seconds"), "{run:?}");
	}
	for at in [
		"0000-01-01T00:00:00+23:59",
		"9999-12-30T22:00:00.999999999Z",
		"9999-12-31T00:00:00.999999999+02:00",
	] {
		repo.run(&["check", "--at", at]).expect_code(0);
	}

	let invalid = repo.run(&["check", "--at", "2026-02-30T00:00:00Z"]);
	invalid.expect_code(64);
	assert!(
		invalid.stderr.contains("not an RFC 3339 instant"),
		"{invalid:?}"
	);
}

#[test]
fn help_and_version_exit_0() {
	let repo = TestRepo::init();
	for args in [
		&["--help"][..],
		&["-h"],
		&["help"],
		&["check", "--help"],
		&["changes", "--help"],
		&["help", "track"],
		&["rename", "--help"],
		&["--version"],
		&["-V"],
	] {
		let run = repo.run(args);
		assert_eq!(run.code, 0, "{args:?}: {}", run.stderr);
		assert!(!run.stdout.is_empty(), "{args:?} prints to stdout");
	}
	let help = repo.run(&["check", "--help"]);
	assert!(help.stdout.contains("--fail-on"), "{}", help.stdout);
	assert!(help.stdout.contains("64"), "the exit codes are listed");
	// The mark is for terminals; redirected help is plain text.
	let top = repo.run(&["--help"]);
	assert!(!top.stdout.contains('█'), "{}", top.stdout);
}

#[test]
fn color_never_keeps_help_and_usage_plain_even_when_the_shell_forces_color() {
	for (args, code, expected) in [
		(&["--color", "never", "--help"][..], 0, "Usage:"),
		(&["--color", "never", "help", "review"], 0, "Usage:"),
		(&["review", "--color=never", "--help"], 0, "Usage:"),
		(
			&["--color", "never", "review", "--bad"],
			64,
			"unexpected argument",
		),
		(
			&["review", "--color=never", "--bad"],
			64,
			"unexpected argument",
		),
	] {
		let output = std::process::Command::new(BINARY)
			.args(args)
			.env_remove("NO_COLOR")
			.env("CLICOLOR_FORCE", "1")
			.output()
			.unwrap();
		let stdout = String::from_utf8(output.stdout).unwrap();
		let stderr = String::from_utf8(output.stderr).unwrap();

		assert_eq!(output.status.code(), Some(code), "{args:?}");
		assert!(if code == 0 { &stdout } else { &stderr }.contains(expected));
		assert!(
			!stdout.contains('\x1b') && !stderr.contains('\x1b'),
			"{args:?}"
		);
	}
}

#[test]
fn quiet_help_describes_the_output_the_option_keeps() {
	let repo = TestRepo::init();
	for command in ["check", "completions"] {
		let help = repo.run(&[command, "--help"]);
		help.expect_code(0);
		let text = help.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
		assert!(
			text
				.contains("keeping errors, requested output and terminal interactions"),
			"{command}: {text}"
		);
	}

	let ordinary = repo.run(&["completions", "bash"]);
	let quiet = repo.run(&["--quiet", "completions", "bash"]);
	ordinary.expect_code(0);
	quiet.expect_code(0);
	assert_eq!(quiet.stdout, ordinary.stdout);
}

/// The JSON `attest` array is written to run from the document's project
/// root, which in a nested project is not the repository root.
#[test]
fn diff_help_names_where_the_json_attest_array_runs() {
	let repo = TestRepo::init();
	let help = repo.run(&["diff", "--help"]);
	help.expect_code(0);
	let text = help.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
	assert!(
		text.contains(
			"The JSON `attest` array runs from the document's project root"
		),
		"{}",
		help.stdout
	);
}

#[test]
fn outside_a_repository_the_check_cannot_run() {
	let directory = tempfile::tempdir().unwrap();
	let output = std::process::Command::new(env!("CARGO_BIN_EXE_source-sentry"))
		.args(["check", "--at", crate::support::AT])
		.current_dir(directory.path())
		.env("GIT_CEILING_DIRECTORIES", directory.path())
		.output()
		.unwrap();
	assert_eq!(output.status.code(), Some(4));
}

#[test]
fn completions_print_without_a_repository() {
	let directory = tempfile::tempdir().unwrap();
	let run = |shell: &str| {
		std::process::Command::new(env!("CARGO_BIN_EXE_source-sentry"))
			.args(["completions", shell])
			.current_dir(directory.path())
			.env("GIT_CEILING_DIRECTORIES", directory.path())
			.output()
			.unwrap()
	};
	for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
		let output = run(shell);
		assert_eq!(output.status.code(), Some(0), "{shell}");
		let script = String::from_utf8(output.stdout).unwrap();
		assert!(script.contains("source-sentry"), "{shell}: {script}");
		assert!(output.stderr.is_empty(), "{shell}");
	}
	assert_eq!(run("tcsh").status.code(), Some(64));
}
