//! `init` and `migrate`.

use serde_json::{Value, json};

use crate::support::{AT, TestRepo, document};

const CURRENT_LOCKFILE: &str = r#"{"schema":1,"documents":{},"retired":{}}"#;

#[test]
fn the_first_root_is_a_suggestion_until_the_user_tracks_a_document() {
	let repo = TestRepo::init();
	repo.write("docs/next.md", "# Next\n");
	repo.commit_at(AT);
	let check = repo.run(&["-C", "docs", "check"]);
	check.expect_code(0);
	assert!(
		check.stdout.contains("`source-sentry -C docs init`"),
		"{}",
		check.stdout
	);
	assert_eq!(repo.run(&["check", "--quiet"]).stdout, "");
	assert!(
		!repo
			.run(&["check", "--rev", "HEAD"])
			.stdout
			.contains(" init`")
	);

	for args in [
		&["init"][..],
		&["init", "--all", "--dry-run"],
		&["init", "--all", "--yes"],
	] {
		let preview = repo.run(args);
		preview.expect_code(0);
		for expected in [
			"Candidates (0)",
			"`source-sentry track docs/guide.md`",
			"make `docs` a root",
			"`root: true`",
		] {
			assert!(preview.stdout.contains(expected), "{}", preview.stdout);
		}
	}
	let refused = repo.run(&["init", "docs/guide.md", "--yes"]);
	assert!(
		refused.stderr.contains("`source-sentry init`"),
		"{}",
		refused.stderr
	);
	assert_eq!(repo.git(&["status", "--porcelain"]), "");

	repo
		.run(&["track", "docs/guide.md", "--yes"])
		.expect_code(0);
	let next = repo.run(&["init"]);
	assert!(
		next.stdout.contains("docs/next.md  in root docs"),
		"{}",
		next.stdout
	);
	assert!(!next.stdout.contains("source-sentry track"));
}

#[test]
fn first_steps_respect_scope_eligibility_and_shell_quoting() {
	let repo = TestRepo::init();
	repo.write("README.md", "# Home\n");
	repo.write(
		"docs/source-sentry.yaml",
		"documents:\n  ignore: [guide.md]\n",
	);
	repo.write("docs/a/source-sentry.yaml", "root: false\n");
	repo.write("docs/a/private.md", "# Private\n");
	repo.write("docs/b/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("docs/b/nested.md", "# Nested\n");
	repo.write("docs/.source-sentry/internal.md", "# Internal\n");
	repo.write("docs/my guide.md", "# Public\n");
	let preview = repo.run(&["-C", "docs", "init"]);
	preview.expect_code(0);
	assert!(
		preview
			.stdout
			.contains("`source-sentry -C docs track 'my guide.md'`"),
		"{}",
		preview.stdout
	);
}

#[test]
fn an_untracked_first_document_needs_git_add_before_track() {
	let repo = TestRepo::init();
	repo.git(&["rm", "--cached", "docs/guide.md"]);
	let preview = repo.run(&["-C", "docs", "init"]);
	preview.expect_code(0);
	assert!(
		preview
			.stdout
			.contains("git -C docs --literal-pathspecs add -- guide.md"),
		"{}",
		preview.stdout
	);
	assert!(
		preview
			.stdout
			.contains("`source-sentry -C docs track guide.md`")
	);
	assert_eq!(repo.git(&["ls-files", "docs"]), "");
}

#[test]
fn no_example_is_invented_when_the_only_directory_disables_roots() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: false\n");
	let preview = repo.run(&["init"]);
	preview.expect_code(0);
	assert!(!preview.stdout.contains("track docs/guide.md"));
	assert!(preview.stdout.contains("root: true"), "{}", preview.stdout);
	assert_eq!(repo.run(&["init", "--quiet"]).stdout, "");
}

/// A repository whose `docs/` is a root with two untracked candidates.
fn adoptable() -> TestRepo {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");
	repo.write("docs/other.md", "# Other\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
}

/// Without paths or `--all` nothing is registered, so the options that
/// shape a registration are refused rather than silently ignored.
#[test]
fn registration_options_require_paths_or_all() {
	let repo = adoptable();
	for args in [
		&["init", "--class", "guide"][..],
		&["init", "--owner", "platform"],
		&["init", "--yes"],
		&["init", "--dry-run", "--yes"],
	] {
		let run = repo.run(args);
		run.expect_code(64);
		assert!(run.stderr.contains("--all"), "{args:?}: {}", run.stderr);
	}
	assert_eq!(repo.git(&["status", "--porcelain"]), "");

	repo.run(&["init", "--dry-run"]).expect_code(0);
}

#[test]
fn init_without_paths_only_previews() {
	let repo = adoptable();
	let run = repo.run(&["init"]);
	run.expect_code(0);
	for expected in [
		"Roots  docs",
		"Tracked  none yet",
		"Candidates (2)",
		"docs/guide.md  in root docs",
	] {
		assert!(
			run.stdout.contains(expected),
			"missing {expected:?}:\n{}",
			run.stdout
		);
	}
	assert!(!repo.exists("docs/source-sentry.lock"));
}

#[test]
fn adoption_announces_a_new_lockfile_at_the_existing_root() {
	let repo = adoptable();
	let run = repo.run(&["-C", "docs", "init", "guide.md", "--dry-run"]);
	run.expect_code(0);
	assert!(run.stdout.contains(", a new lockfile)"), "{}", run.stdout);
	assert!(!run.stdout.contains("becomes a root"), "{}", run.stdout);
}

#[test]
fn init_preview_refuses_a_candidate_with_an_unreadable_lockfile() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");
	let path = "docs/source-sentry.lock";
	let contents = r#"{"schema":1,"documents":{"guide.md":{}},"retired":{"#;
	repo.write(path, contents);

	let run = repo.run(&["init"]);
	run.expect_code(3);
	assert!(run.stderr.contains(path), "{}", run.stderr);
	assert!(run.stderr.contains("the lockfile is not valid JSON"));
	assert!(run.stdout.is_empty(), "{}", run.stdout);
	assert_eq!(repo.read(path), contents);
}

/// Tracked documents are counted by placement, not listed.
#[test]
fn the_preview_counts_tracked_documents() {
	let repo = adoptable();
	repo.run(&["init", "docs/guide.md", "--yes"]).expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	let run = repo.run(&["init"]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("Tracked  1 (1 lockfile:docs)"),
		"{}",
		run.stdout
	);
	assert!(!run.stdout.contains("docs/guide.md"), "{}", run.stdout);
	assert!(
		run.stdout.contains("docs/other.md  in root docs"),
		"{}",
		run.stdout
	);
}

/// Adoption registers documents as unattested, never as
/// reviewed.
#[test]
fn init_registers_candidates_as_unattested() {
	let repo = adoptable();
	repo
		.run(&["init", "docs/guide.md", "--owner", "platform", "--yes"])
		.expect_code(0);
	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert_eq!(
		lockfile["documents"],
		json!({"guide.md": {"owners": ["platform"]}})
	);

	// The new lockfile is marked intent-to-add, so a second run
	// sees it without `git add`.
	let listed = repo.git(&["ls-files", "--", "docs/source-sentry.lock"]);
	assert_eq!(listed.trim(), "docs/source-sentry.lock");
	repo.run(&["init", "--all", "--yes"]).expect_code(0);
	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert!(
		lockfile["documents"]["other.md"].is_object(),
		"{lockfile:#}"
	);

	repo.commit_at("2026-10-02T10:00:00Z");
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	assert_eq!(
		document(&report, "docs/other.md")["facts"],
		json!(["due", "overdue", "unattested"])
	);

	let nothing = repo.run(&["init", "--all", "--yes"]);
	nothing.expect_code(0);
	assert!(
		nothing.stdout.contains("Nothing to change."),
		"{}",
		nothing.stdout
	);
}

#[test]
fn migrate_reports_current_lockfiles() {
	let repo = adoptable();
	repo.run(&["init", "--all", "--yes"]).expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	let run = repo.run(&["migrate"]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("docs/source-sentry.lock  schema 1"),
		"{}",
		run.stdout
	);
	assert!(run.stdout.contains("Nothing to change."), "{}", run.stdout);
}

#[test]
fn migrate_diagnoses_duplicate_schema_keys_in_both_orders() {
	let repo = TestRepo::init();
	let path = "source-sentry.lock";
	for (first, second) in [(1, 2), (2, 1)] {
		let contents = format!(
			r#"{{"documents":{{}},"retired":{{}},"schema":{first},"schema":{second}}}"#
		);
		repo.write(path, &contents);

		let run = repo.run(&["migrate", "--yes"]);
		run.expect_code(3);
		assert!(run.stderr.contains(path), "{}", run.stderr);
		assert!(
			run
				.stderr
				.contains(r#"has the key "schema" more than once"#),
			"{}",
			run.stderr
		);
		assert_eq!(repo.read(path), contents);
	}
}

#[test]
fn local_lockfiles_cannot_declare_owner_lockfiles_as_documents() {
	let repo = TestRepo::init();
	let owner_lockfile = ".source-sentry/remotes/docs.lock";
	repo.write(owner_lockfile, CURRENT_LOCKFILE);
	let local = "source-sentry.lock";
	let contents = r#"{"schema":1,"retired":{},"documents":{".source-sentry/remotes/docs.lock":{}}}"#;
	repo.write(local, contents);

	for args in [&["check"][..], &["migrate", "--yes"]] {
		let run = repo.run(args);
		run.expect_code(3);
		let output = format!("{}{}", run.stdout, run.stderr);
		assert!(output.contains(owner_lockfile), "{output}");
		assert!(
			output.contains("a lockfile declares documents, never other lockfiles"),
			"{output}"
		);
		assert_eq!(repo.read(local), contents);
	}
}

#[test]
fn migrate_refuses_a_lockfile_with_an_unknown_cadence_frequency() {
	let repo = TestRepo::init();
	repo.write(
		"docs/source-sentry.lock",
		r#"{"schema":1,"retired":{},"documents":{"guide.md":{"owners":["\ud83d\ude00"],"schedule":{"cadence":{"dtstart":"2026-01-01","rrule":"FREQ=UNKNOWN"}}}}}"#,
	);

	let run = repo.run(&["migrate", "--yes"]);
	run.expect_code(3);
	assert!(
		run.stderr.contains("docs/source-sentry.lock"),
		"{}",
		run.stderr
	);
	assert!(run.stderr.contains("FREQ=UNKNOWN"), "{}", run.stderr);
	assert!(!run.stdout.contains("is current"));
}

#[test]
fn migrate_refuses_a_lockfile_with_a_finite_cadence() {
	let repo = TestRepo::init();
	repo.write(
		"docs/source-sentry.lock",
		r#"{"schema":1,"retired":{},"documents":{"guide.md":{"schedule":{"cadence":{"dtstart":"2026-12-01","rrule":"FREQ=DAILY;COUNT=2"}}}}}"#,
	);

	let run = repo.run(&["migrate"]);
	run.expect_code(3);
	assert!(run.stderr.contains("FREQ=DAILY;COUNT=2"), "{}", run.stderr);
	assert!(run.stderr.contains("never end"), "{}", run.stderr);
}

#[test]
fn migrate_checks_other_projects_owner_lockfiles_only_from_their_project() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("other/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("source-sentry.lock", CURRENT_LOCKFILE);
	repo.write("app/source-sentry.lock", CURRENT_LOCKFILE);
	let owner_lockfile = ".source-sentry/remotes/legal.lock";
	repo.write(
		&format!("other/{owner_lockfile}"),
		r#"{"schema":9,"documents":{},"retired":{}}"#,
	);

	for args in [&["migrate"][..], &["migrate", "-C", "app"]] {
		let run = repo.run(args);
		run.expect_code(0);
		assert!(run.stdout.contains("source-sentry.lock  schema 1"));
		assert!(!run.stdout.contains(owner_lockfile));
	}

	let run = repo.run(&["migrate", "-C", "other"]);
	run.expect_code(3);
	assert!(
		run
			.stderr
			.contains(&format!("{owner_lockfile} uses lockfile schema 9"))
	);
}

#[test]
fn migrate_checks_a_nested_local_lockfile_from_its_own_project() {
	let repo = TestRepo::init();
	repo.write("source-sentry.lock", CURRENT_LOCKFILE);
	repo.write("nested/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write(
		"nested/source-sentry.lock",
		r#"{"schema":99,"documents":{},"retired":{}}"#,
	);

	let run = repo.run(&["migrate"]);
	run.expect_code(0);
	assert!(!run.stdout.contains("nested/source-sentry.lock"));

	let run = repo.run(&["migrate", "-C", "nested"]);
	run.expect_code(3);
	assert!(
		run
			.stderr
			.contains("source-sentry.lock uses lockfile schema 99")
	);
}

#[test]
fn migrate_refuses_a_hidden_owner_lockfile_in_a_nested_project() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("app/.source-sentry/remotes/.bad.lock", CURRENT_LOCKFILE);

	let run = repo.run(&["-C", "app", "migrate", "--dry-run"]);
	run.expect_code(3);
	assert!(run.stderr.contains(".source-sentry/remotes/.bad.lock"));
}

#[test]
fn migrate_names_the_committed_owner_lockfile_with_an_invalid_name() {
	let repo = TestRepo::init();
	let file = ".source-sentry/remotes/legal team.lock";
	repo.write(file, CURRENT_LOCKFILE);
	repo.commit_at(AT);

	let run = repo.run(&["migrate", "--dry-run"]);
	run.expect_code(3);
	assert!(run.stderr.contains(file), "{}", run.stderr);
	assert!(run.stderr.contains("Rename the owner lockfile"));
}

#[test]
fn migrate_classifies_a_staged_invalid_owner_file_as_a_configuration_error() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/remotes/legal team.lock", CURRENT_LOCKFILE);

	repo.run(&["migrate"]).expect_code(3);
	repo.run(&["check"]).expect_code(3);
}

#[test]
fn bare_remote_extensions_are_refused_as_empty_owner_names() {
	for (name, contents) in [(".lock", CURRENT_LOCKFILE), (".yaml", "{}")] {
		let repo = TestRepo::init();
		let file = format!(".source-sentry/remotes/{name}");
		repo.write(&file, contents);
		repo.commit_at(AT);

		for command in ["check", "migrate"] {
			let run = repo.run(&[command]);
			run.expect_code(3);
			let output = format!("{}\n{}", run.stdout, run.stderr);
			assert!(output.contains(&file), "{output}");
			assert!(output.contains("empty owner name"), "{output}");
		}
	}
}
