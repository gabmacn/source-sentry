//! Copyable diff commands keep shell syntax in file names literal.

use crate::support::TestRepo;

#[test]
fn a_changed_file_counts_once_across_sources() {
	let repo = TestRepo::init();
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--pattern",
			"/src/*.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.write("src/a.rs", "fn changed() {}\n");

	let run = repo.run(&["diff", "docs/guide.md"]);
	run.expect_code(0);
	assert_eq!(
		run.stdout.lines().next(),
		Some("docs/guide.md · 1 file changed since attested")
	);
	assert_eq!(run.stdout.matches("src/a.rs  changed:").count(), 2);
}

#[test]
fn an_unavailable_baseline_only_promises_text_when_there_is_text() {
	let repo = TestRepo::init();
	repo.write("empty.txt", "initial text\n");
	repo.write("items/member.txt", "initial member\n");
	repo.write("binary.dat", "initial bytes\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--source",
			"/empty.txt",
			"--source",
			"/binary.dat",
			"--pattern",
			"/items/*.txt",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");

	// Review working-tree versions that Git has never stored as objects.
	let write = |path: &str, bytes: &[u8]| {
		std::fs::write(repo.path().join(path), bytes).unwrap();
	};
	for path in ["src/a.rs", "empty.txt", "items/member.txt"] {
		write(path, b"reviewed outside Git\n");
	}
	write("binary.dat", &[0xff, 0x01]);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);

	write("src/a.rs", b"all of the current text\n");
	write("empty.txt", b"");
	write("binary.dat", &[0xff, 0x02]);
	repo.git(&["mv", "items/member.txt", "archived.txt"]);

	let run = repo.run(&["diff", "docs/guide.md"]);
	run.expect_code(0);
	assert_eq!(run.stdout.matches("baseline unavailable").count(), 4);
	assert_eq!(
		run.stdout.matches("the whole current file follows").count(),
		1
	);
	for evidence in [
		"+all of the current text",
		"the current file is empty",
		"binary content is not shown",
		"there is no current file to show",
	] {
		assert!(
			run.stdout.contains(evidence),
			"missing {evidence}:\n{}",
			run.stdout
		);
	}
}

/// The printed command is replayable through PowerShell or the POSIX shell.
#[test]
fn printed_diff_commands_quote_special_file_names() {
	for prefix in ["@", ",", "#"] {
		let repo = TestRepo::init();
		let document = format!("{prefix}doc.md");
		let source = format!("{prefix}source.rs");
		repo.write(&document, "# Guide\n");
		repo.write(&source, "hello\n");
		repo.commit_at("2026-10-01T10:00:00Z");
		repo
			.run(&["track", &document, "--source", &source, "--yes"])
			.expect_code(0);
		repo.run(&["attest", &document, "--dry-run"]).expect_code(0);
		let before = repo.read("source-sentry.lock");
		let run = repo.run(&["diff", &document]);
		run.expect_code(0);
		let command = run
			.stdout
			.lines()
			.last()
			.expect("the last line is the attestation command");
		repo
			.run_shell_in(".", &format!("{command} --dry-run"))
			.expect_code(0);
		assert_eq!(repo.read("source-sentry.lock"), before);
	}
}

/// Runs the `attest` array of a JSON diff, with `--yes`, from the
/// document's project root, which the report names.
fn replay(repo: &TestRepo, report: &serde_json::Value) -> crate::support::Run {
	let mut command: Vec<_> = report["attest"]
		.as_array()
		.unwrap()
		.iter()
		.skip(1)
		.map(|word| word.as_str().unwrap())
		.collect();
	command.push("--yes");
	repo.run_in(report["project"].as_str().unwrap(), &command)
}

/// Whether the declared source `declared`, a pattern or not, has a file
/// changed since its attestation, in a JSON diff of every source.
fn changed(report: &serde_json::Value, declared: &str, pattern: bool) -> bool {
	report["sources"]
		.as_array()
		.unwrap()
		.iter()
		.find(|source| {
			source["declared"] == declared && source["pattern"] == pattern
		})
		.unwrap_or_else(|| panic!("no source `{declared}` in {report:#}"))["entries"]
		.as_array()
		.unwrap()
		.iter()
		.any(|entry| entry["changed"] == true)
}

/// The JSON `attest` array of an ordinary document records, from the
/// project root, the review of the source that was shown.
#[test]
fn the_json_attest_array_records_the_shown_source() {
	let repo = TestRepo::init();
	repo.write("src/b.rs", "fn b() {}\n");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--source",
			"/src/b.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo
		.run_in(
			"docs",
			&[
				"diff",
				"guide.md",
				"--source",
				"../src/a.rs",
				"--format",
				"json",
			],
		)
		.expect_code(0)
		.json();
	replay(&repo, &report).expect_code(0);
	let after = repo
		.run(&["diff", "docs/guide.md", "--format", "json"])
		.expect_code(0)
		.json();
	assert!(!changed(&after, "/src/a.rs", false), "{after:#}");
	assert!(changed(&after, "/src/b.rs", false), "{after:#}");
}

/// A pattern selected from a subdirectory by a spelling that, from the
/// project root, also names a declared path, is written so that the array
/// selects the pattern alone.
#[test]
fn the_json_attest_array_selects_a_pattern_unambiguously() {
	let repo = TestRepo::init();
	repo.write("docs/a.md", "# A\n");
	repo.write("docs/src/a.rs", "fn documented() {}\n");
	repo
		.run_in(
			"docs",
			&[
				"track",
				"a.md",
				"--pattern",
				"src/a.rs",
				"--source",
				"../src/a.rs",
				"--yes",
			],
		)
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo
		.run_in(
			"docs",
			&["diff", "a.md", "--source", "src/a.rs", "--format", "json"],
		)
		.expect_code(0)
		.json();
	assert_eq!(report["attest"][4], "/docs/src/a.rs", "{report:#}");
	replay(&repo, &report).expect_code(0);
	let after = repo
		.run(&["diff", "docs/a.md", "--format", "json"])
		.expect_code(0)
		.json();
	assert!(!changed(&after, "src/a.rs", true), "{after:#}");
	assert!(changed(&after, "../src/a.rs", false), "{after:#}");
}

/// A pattern without wildcards that names the same file as a declared path
/// can be selected from a subdirectory by its declared spelling. No spelling
/// selects it from the project root, so JSON reports the pattern without a
/// command, while the human output's command and `attest` select it alone.
#[test]
fn json_shows_a_pattern_that_no_spelling_selects_from_the_project_root() {
	for (project, path) in [(".", "/src/a.rs"), ("app", "src/a.rs")] {
		let repo = TestRepo::init();
		repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
		let inside = |file: &str| {
			if project == "." {
				file.to_owned()
			} else {
				format!("{project}/{file}")
			}
		};
		repo.write(&inside("guide.md"), "# Guide\n");
		repo.write(&inside("src/a.rs"), "fn a() {}\n");
		repo.write(&inside("sub/note.txt"), "A note.\n");
		repo
			.run_in(
				project,
				&[
					"track",
					"guide.md",
					"--source",
					path,
					"--pattern",
					"src/a.rs",
					"--yes",
				],
			)
			.expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");

		let directory = inside("sub");
		let diff = ["diff", "../guide.md", "--source", "src/a.rs"];
		let report = repo
			.run_in(&directory, &[&diff[..], &["--format", "json"]].concat())
			.expect_code(0)
			.json();
		let sources = report["sources"].as_array().unwrap();
		assert_eq!(sources.len(), 1, "{report:#}");
		assert!(changed(&report, "src/a.rs", true), "{report:#}");
		assert_eq!(report["expectations"].as_array().unwrap().len(), 1);
		assert!(report["attest"].is_null(), "{report:#}");

		// The file that both sources name still has a command for the path.
		let by_path = repo
			.run_in(
				&directory,
				&[
					"diff",
					"../guide.md",
					"--source",
					"../src/a.rs",
					"--format",
					"json",
				],
			)
			.expect_code(0)
			.json();
		assert!(changed(&by_path, path, false), "{by_path:#}");
		assert!(by_path["attest"].is_array(), "{by_path:#}");

		let shown = repo.run_in(&directory, &diff);
		shown.expect_code(0);
		assert!(
			shown.stdout.contains("\n`src/a.rs` (pattern)\n"),
			"{shown:?}"
		);
		let command = shown.stdout.lines().last().unwrap();
		repo
			.run_shell_in(&directory, &format!("{command} --yes"))
			.expect_code(0);
		let after = repo
			.run_in(project, &["diff", "guide.md", "--format", "json"])
			.expect_code(0)
			.json();
		assert!(!changed(&after, "src/a.rs", true), "{after:#}");
		assert!(changed(&after, path, false), "{after:#}");
	}
}

/// In a nested project, a path that shares its rooted spelling with a
/// pattern is told apart without breaking its `:/` repository root.
#[test]
fn the_json_attest_array_keeps_a_rooted_path_in_a_nested_project() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("app/a.md", "# A\n");
	repo.write("app/code.rs", "fn nested() {}\n");
	repo
		.run_in(
			"app",
			&[
				"track",
				"a.md",
				"--source",
				"/code.rs",
				"--pattern",
				"/code.rs",
				"--yes",
			],
		)
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo
		.run_in(
			"app",
			&["diff", "a.md", "--source", "code.rs", "--format", "json"],
		)
		.expect_code(0)
		.json();
	assert_eq!(report["project"], "app");
	assert_eq!(report["attest"][4], ":/./app/code.rs", "{report:#}");
	replay(&repo, &report).expect_code(0);
	let after = repo
		.run_in("app", &["diff", "a.md", "--format", "json"])
		.expect_code(0)
		.json();
	assert!(!changed(&after, "/code.rs", false), "{after:#}");
	assert!(changed(&after, "/code.rs", true), "{after:#}");
}

/// `attest` refuses a selection with a pattern that matches nothing and was
/// never attested, so `diff` gives no command for it, and gives one again
/// for the other sources alone.
#[test]
fn a_selection_that_attest_refuses_gets_no_command() {
	let repo = TestRepo::init();
	repo.write("src/gone.py", "pass\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--pattern",
			"/src/*.py",
			"--yes",
		])
		.expect_code(0);
	repo.git(&["rm", "--quiet", "--cached", "src/gone.py"]);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(2);

	let selections: [(&[&str], bool); 2] =
		[(&[], true), (&["--source", "/src/*.py"], false)];
	for (selection, others) in selections {
		let diff = [&["diff", "docs/guide.md"], selection].concat();
		let run = repo.run(&diff);
		run.expect_code(0);
		assert!(
			!run.stdout.contains("source-sentry attest"),
			"{}",
			run.stdout
		);
		assert!(
			run.stdout.contains("No `attest` command is given"),
			"{}",
			run.stdout
		);
		assert_eq!(
			run.stdout.contains("To review the other sources alone"),
			others,
			"{}",
			run.stdout
		);

		let report = repo
			.run(&[diff.as_slice(), &["--format", "json"]].concat())
			.expect_code(0)
			.json();
		let command = report.as_object().unwrap().get("attest");
		assert_eq!(command, Some(&serde_json::Value::Null), "{report:#}");
	}

	let report = repo
		.run(&[
			"diff",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--format",
			"json",
		])
		.expect_code(0)
		.json();
	replay(&repo, &report).expect_code(0);
}

/// While a source is in a merge conflict, `attest` refuses it and `diff`
/// gives no `attest` command. Both print the command that stages the
/// resolution, after which the review is recorded.
#[test]
fn an_unmerged_source_is_reviewed_once_its_resolution_is_staged() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["switch", "--quiet", "--create", "topic"]);
	repo.write("src/a.rs", "fn topic() {}\n");
	repo.commit_at("2026-10-03T10:00:00Z");
	repo.git(&["switch", "--quiet", "main"]);
	repo.write("src/a.rs", "fn main() {}\n");
	repo.commit_at("2026-10-04T10:00:00Z");
	let ours = repo.git(&["rev-parse", "main:src/a.rs"]);
	let theirs = repo.git(&["rev-parse", "topic:src/a.rs"]);
	repo.git(&["rm", "--quiet", "--cached", "src/a.rs"]);
	repo.git_input(
		&["update-index", "--index-info"],
		&format!("100644 {ours} 2\tsrc/a.rs\n100644 {theirs} 3\tsrc/a.rs\n"),
	);
	std::fs::write(repo.path().join("src/a.rs"), "fn resolved() {}\n").unwrap();
	let stage = "git --literal-pathspecs add -- ../src/a.rs";

	let refused = repo.run_in("docs", &["attest", "guide.md", "--yes"]);
	refused.expect_code(2);
	assert!(
		refused.stderr.contains(&format!("`{stage}`")),
		"{refused:?}"
	);
	let shown = repo.run_in("docs", &["diff", "guide.md"]);
	shown.expect_code(0);
	assert!(shown.stdout.contains("+fn resolved() {}"), "{shown:?}");
	assert!(shown.stdout.contains(&format!("`{stage}`")), "{shown:?}");
	assert!(shown.stdout.contains("No `attest` command"), "{shown:?}");
	let report = repo.run(&["diff", "docs/guide.md", "--format", "json"]);
	assert!(report.json()["attest"].is_null(), "{report:?}");

	repo.run_shell_in("docs", stage).expect_code(0);
	let report = repo.run(&["diff", "docs/guide.md", "--format", "json"]);
	assert!(report.json()["attest"].is_array(), "{report:?}");
	repo
		.run_in("docs", &["attest", "guide.md", "--yes"])
		.expect_code(0);
}

/// `attest` cannot replace a file that an unsupported git filter converts.
/// When that file holds the declaration, `diff` still shows the changes, and
/// it gives no command. A filter on a document whose lockfile holds the
/// declaration does not matter.
#[test]
fn a_declaration_that_cannot_be_written_gets_no_command() {
	let repo = TestRepo::init();
	repo.write(
		"docs/on-file.md",
		"---\nsource-sentry:\n  sources:\n    - path: \"/src/a.rs\"\n---\n# Page\n",
	);
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.write(".gitattributes", "docs/*.md filter=secret\n");

	let run = repo.run(&["diff", "docs/on-file.md"]);
	run.expect_code(0);
	let text = &run.stdout;
	assert!(text.contains("never attested; now"), "{text}");
	assert!(!text.contains("source-sentry attest"), "{text}");
	assert!(!text.contains("To review the other sources"), "{text}");
	assert!(text.contains("No `attest` command is given"), "{text}");
	assert!(
		text.contains("unsupported clean filter secret (.gitattributes:1)"),
		"{text}"
	);
	let report = repo
		.run(&["diff", "docs/on-file.md", "--format", "json"])
		.expect_code(0)
		.json();
	let command = report.as_object().unwrap().get("attest");
	assert_eq!(command, Some(&serde_json::Value::Null), "{report:#}");
	repo
		.run(&["attest", "docs/on-file.md", "--yes"])
		.expect_code(4);

	let report = repo
		.run(&["diff", "docs/guide.md", "--format", "json"])
		.expect_code(0)
		.json();
	replay(&repo, &report).expect_code(0);

	repo.write("src/a.rs", "fn changed() {}\n");
	repo.write(".gitattributes", "docs/source-sentry.lock filter=secret\n");
	let report = repo
		.run(&["diff", "docs/guide.md", "--format", "json"])
		.expect_code(0)
		.json();
	assert!(report["attest"].is_null(), "{report:#}");
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(4);
}
