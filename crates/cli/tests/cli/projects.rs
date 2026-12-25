//! Nested projects exercised through the executable and real git snapshots.

use serde_json::Value;

use crate::support::{AT, TestRepo};

/// A nested project with a local document, source and lockfile scan root.
fn nested() -> TestRepo {
	let repo = TestRepo::init();
	repo.write(
		"source-sentry.lock",
		"{\"schema\":1,\"documents\":{},\"retired\":{}}",
	);
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 5}\n",
	);
	repo.write(
		"app/source-sentry.lock",
		"{\"schema\":1,\"documents\":{},\"retired\":{}}",
	);
	repo.write("app/guide.md", "# Nested guide\n");
	repo.write("app/code.rs", "fn nested() {}\n");
	repo
}

/// `check` and `init` cover one project, and `-C` changes relative paths.
#[test]
fn check_and_init_stay_in_the_starting_project() {
	let repo = nested();
	let parent = repo.run(&["check", "--at", AT]);
	assert!(
		parent.stdout.contains("Nested projects not checked: app"),
		"{}",
		parent.stdout
	);
	let child = repo
		.run(&["-C", "app", "check", "--at", AT, "--format", "json"])
		.json();
	let subjects = child["subjects"].as_array().unwrap();
	assert_eq!(subjects.len(), 1);
	assert_eq!(subjects[0]["project"], "app");
	assert_eq!(subjects[0]["path"], "guide.md");
	let preview = repo.run(&["-C", "app", "init"]);
	preview.expect_code(0);
	assert!(preview.stdout.contains("guide.md"));
	assert!(!preview.stdout.contains("docs/guide.md"));
	repo.run(&["--repo", ".", "check"]).expect_code(64);
}

/// Document commands select the target's project from outside it.
#[test]
fn nested_document_commands_and_both_source_roots() {
	let repo = nested();
	repo
		.run(&[
			"track",
			"app/guide.md",
			"--source",
			"/code.rs",
			"--source",
			":/src/a.rs",
			"--pattern",
			"/code*.rs",
			"--yes",
		])
		.expect_code(0);
	repo.git(&["add", "app/source-sentry.lock"]);
	let diff = repo.run(&["diff", "app/guide.md", "--format", "json"]);
	diff.expect_code(0);
	let json = diff.json();
	assert_eq!(json["project"], "app");
	assert_eq!(json["document"], "guide.md");
	assert_eq!(json["sources"][0]["entries"][0]["path"], "code.rs");
	repo
		.run(&["attest", "app/guide.md", "--yes"])
		.expect_code(0);
	repo.git(&["add", "app/source-sentry.lock"]);
	repo
		.run(&["explain", "app/guide.md", "--at", AT])
		.expect_code(0);
	repo
		.run(&["untrack", "app/guide.md", "--source", "/code.rs", "--yes"])
		.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("app/source-sentry.lock")).unwrap();
	assert_eq!(
		lock["documents"]["guide.md"]["sources"]
			.as_array()
			.unwrap()
			.len(),
		2
	);
	for command in ["seal", "retire"] {
		repo
			.run(&[command, "app/guide.md", "--dry-run"])
			.expect_code(0);
	}
}

/// In frontmatter too, `/` starts at the document's project root and `:/` at
/// the repository's, so repeated sources are found by the files they name.
#[test]
fn on_file_sources_are_compared_in_the_documents_project() {
	let repo = nested();
	repo.write("app/src/a.rs", "fn nested() {}\n");
	let guide = |first: &str, second: &str| {
		format!(
			"---\nsource-sentry:\n  sources:\n    - path: \"{first}\"\n    - path: \
			 \"{second}\"\n---\n# Guide\n"
		)
	};

	repo.write("app/guide.md", &guide("/src/a.rs", ":/src/a.rs"));
	let diff = repo.run(&["-C", "app", "diff", "guide.md", "--format", "json"]);
	diff.expect_code(0);
	let json = diff.json();
	let named: Vec<&str> = json["sources"]
		.as_array()
		.unwrap()
		.iter()
		.map(|source| source["entries"][0]["path"].as_str().unwrap())
		.collect();
	assert_eq!(named, ["src/a.rs", "../src/a.rs"], "{json:#}");
	let check = repo.run(&["-C", "app", "check", "--at", AT]);
	assert!(
		!check.stdout.contains("configuration-error"),
		"{}",
		check.stdout
	);

	repo.write("app/guide.md", &guide("/src/a.rs", "src/a.rs"));
	let check = repo.run(&["-C", "app", "check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check.stdout.contains(
			"`source-sentry.sources[1].path` repeats \
			 `source-sentry.sources[0].path`: both name `app/src/a.rs`"
		),
		"{}",
		check.stdout
	);
}

/// Patterns are compared as paths are: once resolved in the document's
/// project, where `/` starts at the project root and `:/` at the
/// repository's.
#[test]
fn on_file_patterns_are_compared_in_the_documents_project() {
	let repo = nested();
	repo.write("app/src/a.rs", "fn nested() {}\n");
	repo.write("src/a.rs", "fn root() {}\n");
	let guide = |first: &str, second: &str| {
		format!(
			"---\nsource-sentry:\n  sources:\n    - pattern: \"{first}\"\n    - \
			 pattern: \"{second}\"\n---\n# Guide\n"
		)
	};

	repo.write("app/guide.md", &guide("/src/*.rs", ":/src/*.rs"));
	let check = repo.run(&["-C", "app", "check", "--at", AT]);
	assert!(
		!check.stdout.contains("configuration-error"),
		"{}",
		check.stdout
	);

	for second in ["src/*.rs", ":/app/src/*.rs"] {
		repo.write("app/guide.md", &guide("/src/*.rs", second));
		let check = repo.run(&["-C", "app", "check", "--at", AT]);
		check.expect_code(3);
		assert!(
			check.stdout.contains(
				"`source-sentry.sources[1].pattern` repeats \
				 `source-sentry.sources[0].pattern`: both name `app/src/*.rs`"
			),
			"`{second}`: {}",
			check.stdout
		);
	}
}

/// Foreign source freshness uses its declaration even when its context differs.
#[test]
fn cross_project_source_documents_propagate_freshness() {
	let repo = nested();
	repo
		.run(&["track", "app/guide.md", "--source", "/code.rs", "--yes"])
		.expect_code(0);
	repo.git(&["add", "app/source-sentry.lock"]);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	repo.git(&["add", "source-sentry.lock"]);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.git(&["add", "source-sentry.lock"]);
	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	let json = run.json();
	let guide = json["subjects"]
		.as_array()
		.unwrap()
		.iter()
		.find(|subject| subject["document"] == "docs/guide.md")
		.unwrap();
	assert!(
		guide["facts"]
			.as_array()
			.unwrap()
			.contains(&Value::String("upstream-stale".to_owned())),
		"{json:#}"
	);
	assert!(
		json["subjects"]
			.as_array()
			.unwrap()
			.iter()
			.all(|subject| subject["project"] == ".")
	);
}

/// A dependant's human report names the deadline of a cited document of
/// another project that is due, as it does for one of its own project.
#[test]
fn a_due_document_of_another_project_is_named_with_its_deadline() {
	let repo = nested();
	repo
		.run(&["track", "app/guide.md", "--source", "/code.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let own = repo.run(&["-C", "app", "check", "--at", AT]);
	assert!(
		own.stdout.contains("missed review by 2026-10-06 UTC"),
		"{}",
		own.stdout
	);
	let run = repo.run(&["check", "--at", AT]);
	assert!(
		run
			.stdout
			.contains("its source app/guide.md is due (review by 2026-10-06 UTC)"),
		"{}",
		run.stdout
	);
	assert!(!run.stdout.contains("waits on"), "{}", run.stdout);
}

#[test]
fn a_report_follows_an_upstream_due_chain_into_another_project() {
	let repo = nested();
	repo.write("app/relay.md", "# Relay\n");
	for (document, source) in [
		("app/guide.md", "/code.rs"),
		("app/relay.md", "/guide.md"),
		("docs/guide.md", "/app/relay.md"),
	] {
		repo
			.run(&["track", document, "--source", source, "--yes"])
			.expect_code(0);
	}
	for document in ["app/relay.md", "docs/guide.md"] {
		repo.run(&["attest", document, "--yes"]).expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(1);
	assert!(run.stdout.contains(
		"its source app/relay.md waits on app/guide.md, which is due (review by 2026-10-06 UTC)"
	), "{}", run.stdout);
}

/// Keep following a citation that is itself due and list a shared cause once.
#[test]
fn a_report_names_each_due_document_once_across_citation_paths() {
	let repo = nested();
	for document in ["app/leaf.md", "docs/left.md", "docs/right.md"] {
		repo.write(document, "# Guide\n");
	}
	repo
		.run(&[
			"track",
			"app/leaf.md",
			"--source",
			"/code.rs",
			"--grace",
			"7",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&[
			"track",
			"app/guide.md",
			"--source",
			"/code.rs",
			"--source",
			"/leaf.md",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "app/guide.md", "--source", "/leaf.md", "--yes"])
		.expect_code(0);
	for (document, sources) in [
		("docs/left.md", &["/app/guide.md"][..]),
		("docs/right.md", &["/app/leaf.md"][..]),
		("docs/guide.md", &["/docs/left.md", "/docs/right.md"][..]),
	] {
		let mut args = vec!["track", document, "--yes"];
		for source in sources {
			args.extend(["--source", source]);
		}
		repo.run(&args).expect_code(0);
		repo.run(&["attest", document, "--yes"]).expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(1);
	let mut lines = run.stdout.lines();
	assert!(lines.any(
		|line| line.contains("docs/guide.md") && line.contains("upstream-due")
	));
	let details: Vec<_> = lines
		.take_while(|line| line.starts_with("      "))
		.collect();
	assert_eq!(details.len(), 2, "{}", run.stdout);
	assert!(details[0].contains("its source docs/left.md waits on app/guide.md, which is due (review by 2026-10-06 UTC) and app/leaf.md, which is due (review by 2026-10-08 UTC)"), "{}", run.stdout);
	assert!(
		details[1].contains("its source docs/right.md"),
		"{}",
		run.stdout
	);
	assert_eq!(
		details.join("\n").matches("app/leaf.md").count(),
		1,
		"{}",
		run.stdout
	);
}

/// Invalid nested configs report their own project and relative diagnostic file.
#[test]
fn diagnostics_carry_project_locations() {
	let repo = nested();
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nunknown: true\n",
	);
	let json = repo
		.run(&["-C", "app", "check", "--format", "json"])
		.expect_code(3)
		.json();
	assert_eq!(json["diagnostics"][0]["location"]["project"], "app");
	assert_eq!(
		json["diagnostics"][0]["location"]["file"],
		".source-sentry/source-sentry.yaml"
	);
}

/// An unknown context in a nested project points at that project's own
/// config, in both formats.
#[test]
fn an_unknown_context_points_at_the_nested_projects_config() {
	let repo = nested();
	let check = |format: &str| {
		repo.run(&[
			"-C",
			"app",
			"check",
			"--at",
			AT,
			"--context",
			"nonexistent",
			"--format",
			format,
		])
	};
	let json = check("json").expect_code(3).json();
	let location = &json["diagnostics"][0]["location"];
	assert_eq!(
		json["diagnostics"][0]["code"], "unknown-context",
		"{json:#}"
	);
	assert_eq!(location["project"], "app", "{json:#}");
	assert_eq!(location["file"], ".source-sentry/source-sentry.yaml");
	assert_eq!(location["field"], "define.contexts");
	let human = check("human");
	human.expect_code(3);
	assert!(
		human.stdout.contains(
			"unknown-context  .source-sentry/source-sentry.yaml `define.contexts`"
		),
		"{}",
		human.stdout
	);
}

/// A context that only one project declares stops judgement in the other
/// alone: `explain` shows the error, and exits 3, only for a subject of the
/// project that lacks it.
#[test]
fn explain_shows_an_unknown_context_only_in_the_project_that_lacks_it() {
	let repo = nested();
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1
schedule: {grace: 5}
define:
  contexts:
    strict:
      fallback: fail
",
	);
	repo.write("docs/root.md", "# Root\n");
	repo.git(&["add", "."]);

	let nested =
		repo.run(&["explain", "app/guide.md", "--at", AT, "--context", "strict"]);
	nested.expect_code(0);
	assert!(!nested.stdout.contains("Diagnostics"), "{}", nested.stdout);
	assert!(!nested.stdout.contains("not judged"), "{}", nested.stdout);

	let root =
		repo.run(&["explain", "docs/root.md", "--at", AT, "--context", "strict"]);
	root.expect_code(3);
	assert!(
		root
			.stdout
			.contains("context `strict` is not declared in the project's config"),
		"{}",
		root.stdout
	);
}

/// Messages about a nested project's contexts and settings name the
/// project's config, where its contexts and project-wide settings are
/// written.
#[test]
fn messages_in_a_nested_project_name_the_projects_config() {
	let repo = nested();
	let unknown =
		repo.run(&["-C", "app", "check", "--at", AT, "--context", "nonexistent"]);
	unknown.expect_code(3);
	assert!(
		unknown.stdout.contains(
			"context `nonexistent` is not declared in the project's config; \
			 choose one of `default`"
		),
		"{}",
		unknown.stdout
	);
	repo.write("app/docs/source-sentry.yaml", "time-zone: 'UTC'\n");
	let misplaced = repo.run(&["-C", "app", "check", "--at", AT]);
	misplaced.expect_code(3);
	assert!(
		misplaced.stderr.contains(
			"Set `time-zone` in the project's config, \
			 .source-sentry/source-sentry.yaml"
		),
		"{}",
		misplaced.stderr
	);
}

/// A message about the config at `.source-sentry/source-sentry.yaml` calls
/// it a project config, in the repository's root project as in a nested one.
#[test]
fn messages_call_the_config_of_any_project_a_project_config() {
	let repo = nested();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nroot: true\n",
	);
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 5}\nunknown: 1\n",
	);
	for (arguments, message) in [
		(
			&["check", "--at", AT][..],
			"a project config cannot set `root`",
		),
		(
			&["-C", "app", "check", "--at", AT][..],
			"A project config allows `version`, `time-zone`, `define`, \
			 `imports`, `classes`, `owners`, `schedule`, `documents`, `rules` \
			 or `series`",
		),
	] {
		let output = repo.run(arguments);
		output.expect_code(3);
		assert!(output.stderr.contains(message), "{}", output.stderr);
		assert!(
			!output.stderr.contains("repository config"),
			"{}",
			output.stderr
		);
	}
}

/// Cross-project renames preserve reviews while rewriting both rooted source kinds.
#[test]
fn rename_across_projects_previews_sources_and_settings() {
	let repo = nested();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\ntime-zone: Europe/Madrid\ndefine:\n  contexts:\n    default:\n      fallback: fail\nschedule: {grace: 5}\ndocuments:\n  adapters:\n    - match: '*.md'\n      adapter: opaque\n");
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
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "docs/guide.md", "app/moved.md"]);
	let plan =
		repo.run(&["rename", "docs/guide.md", "app/moved.md", "--dry-run"]);
	plan.expect_code(0);
	assert!(
		plan
			.stdout
			.contains("time-zone changes: UTC -> Europe/Madrid"),
		"{}",
		plan.stdout
	);
	assert!(plan.stdout.contains("contexts changes:"), "{}", plan.stdout);
	assert!(
		plan.stdout.contains("adapter changes: md-utf8 -> opaque"),
		"{}",
		plan.stdout
	);
	assert!(
		plan.stdout.contains("`/src/a.rs` -> `:/src/a.rs`"),
		"{}",
		plan.stdout
	);
	assert!(
		plan.stdout.contains("grace changes: 0 days"),
		"{}",
		plan.stdout
	);
	repo
		.run(&["rename", "docs/guide.md", "app/moved.md", "--yes"])
		.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("app/source-sentry.lock")).unwrap();
	let sources = lock["documents"]["moved.md"]["sources"].as_array().unwrap();
	assert!(sources.iter().any(
		|source| source["path"] == ":/src/a.rs" && source["reviewed"].is_object()
	));
	assert!(
		sources
			.iter()
			.any(|source| source["pattern"] == ":/src/*.rs"
				&& source["members"][0]["path"] == ":/src/a.rs")
	);
}

/// A destination must declare every explicit class used by the moved declaration.
#[test]
fn rename_refuses_a_class_absent_from_the_destination() {
	let repo = nested();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  classes:\n    legal: {}\n",
	);
	repo
		.run(&["track", "docs/guide.md", "--class", "legal", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "docs/guide.md", "app/moved.md"]);
	let run = repo.run(&["rename", "docs/guide.md", "app/moved.md", "--dry-run"]);
	run.expect_code(2);
	assert!(
		run
			.stderr
			.contains("destination project app does not define class `legal`"),
		"{}",
		run.stderr
	);
}

/// Adding a marker strands outer declarations until a placement move repairs them.
#[test]
fn track_from_repairs_a_new_project_boundary_and_refuses_outward_placement() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 9}\n",
	);
	repo.write("app/guide.md", "# Guide\n");
	repo
		.run(&[
			"track",
			"app/guide.md",
			"--lockfile",
			".",
			"--source",
			"/src/a.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 5}\n",
	);
	for (directory, expected) in [
		(
			".",
			"track app/guide.md --from lockfile:. --to lockfile:app",
		),
		("app", "track guide.md --from lockfile:.. --to lockfile:."),
	] {
		let run = repo.run_in(directory, &["check", "--at", AT]);
		run.expect_code(3);
		assert!(run.stdout.contains(expected), "{}", run.stdout);
	}
	let selected = repo.run_in("app", &["-C", "..", "check", "--at", AT]);
	selected.expect_code(3);
	assert!(
		selected.stdout.contains(
			"source-sentry -C .. track app/guide.md --from lockfile:. --to lockfile:app"
		),
		"{}",
		selected.stdout
	);
	let args = [
		"track",
		"app/guide.md",
		"--from",
		"lockfile:.",
		"--to",
		"lockfile:app",
		"--dry-run",
	];
	let plan = repo.run(&args);
	plan.expect_code(0);
	assert!(
		plan.stdout.contains("`/src/a.rs` -> `:/src/a.rs`"),
		"{}",
		plan.stdout
	);
	assert!(
		plan.stdout.contains("grace changes: 9 days"),
		"{}",
		plan.stdout
	);
	let mut apply = args;
	apply[6] = "--yes";
	repo.run(&apply).expect_code(0);
	let run = repo.run(&[
		"track",
		"app/guide.md",
		"--from",
		"lockfile:app",
		"--to",
		"lockfile:.",
		"--dry-run",
	]);
	run.expect_code(2);
	assert!(
		run.stderr.contains("git mv")
			&& run.stderr.contains("source-sentry rename"),
		"{}",
		run.stderr
	);
}

/// Remote owners can move between explicitly selected project roots.
#[test]
fn remote_moves_keep_identity_and_rewrite_project_rooted_sources() {
	let repo = nested();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 9}\n",
	);
	repo
		.run(&[
			"track",
			"abstract:video",
			"--remote",
			"team",
			"--source",
			"/src/a.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let plan = repo.run(&[
		"track",
		"abstract:video",
		"--from",
		"remote:team",
		"--to",
		"remote:team@app",
		"--dry-run",
	]);
	plan.expect_code(0);
	assert!(
		plan.stdout.contains("projects: . -> app"),
		"{}",
		plan.stdout
	);
	assert!(
		plan.stdout.contains("`/src/a.rs` -> `:/src/a.rs`"),
		"{}",
		plan.stdout
	);
	repo
		.run(&[
			"track",
			"abstract:video",
			"--from",
			"remote:team",
			"--to",
			"remote:team@app",
			"--yes",
		])
		.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("app/.source-sentry/remotes/team.lock"))
			.unwrap();
	assert_eq!(
		lock["documents"]["abstract:video"]["sources"][0]["path"],
		":/src/a.rs"
	);
	repo
		.run_in("app", &["diff", "abstract:video"])
		.expect_code(0);
	let invalid = repo.run(&[
		"track",
		"abstract:video",
		"--from",
		"remote:team@app",
		"--to",
		"remote:other@app/docs",
		"--dry-run",
	]);
	invalid.expect_code(2);
	assert!(
		invalid.stderr.contains("nearest project root is `app`"),
		"{}",
		invalid.stderr
	);
}

/// A directory spelling remains available as a series name in the starting project.
#[test]
fn explain_series_names_do_not_select_a_nested_project_directory() {
	let repo = nested();
	repo.write(
		".source-sentry/source-sentry.yaml",
		r"version: 1
series:
  app:
    pattern: 'docs/v(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: records-only
",
	);
	repo.write("docs/v1.md", "# Version\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	for revision in [false, true] {
		let mut args = vec!["explain", "app", "--at", AT];
		if revision {
			args.extend(["--rev", "HEAD"]);
		}
		let run = repo.run(&args);
		run.expect_code(0);
		assert!(run.stdout.contains("app"), "{}", run.stdout);
	}
}

/// A lockfile entry reviewed on 1 November 2026.
const REVIEWED: &str =
	"{\"reviewed\":{\"at\":\"2026-11-01T12:00:00Z\",\"by\":\"Reviewer\"}}";

/// A lockfile holding `documents`, each reviewed.
fn reviewed_lockfile(documents: &[&str]) -> String {
	let entries: Vec<String> = documents
		.iter()
		.map(|document| format!("\"{document}\":{REVIEWED}"))
		.collect();
	format!(
		"{{\"schema\":1,\"documents\":{{{}}},\"retired\":{{}}}}",
		entries.join(",")
	)
}

/// The lines of `text` that report `outside-authority`.
fn outside_authority_lines(text: &str) -> Vec<&str> {
	text
		.lines()
		.filter(|line| line.contains("outside-authority"))
		.collect()
}

#[test]
fn stranded_declaration_advice_uses_the_nearest_lockfile_in_its_project() {
	let repo = nested();
	repo.write("app/child/stranded.md", "# Stranded\n");
	repo.write("app/child/source-sentry.lock", &reviewed_lockfile(&[]));
	repo.write(
		"source-sentry.lock",
		&reviewed_lockfile(&["app/child/stranded.md"]),
	);
	repo.commit_at("2026-11-01T12:00:00Z");
	for (prefix, path, from, to) in [
		(
			&[][..],
			"app/child/stranded.md",
			"lockfile:.",
			"lockfile:app/child",
		),
		(
			&["-C", "app"][..],
			"child/stranded.md",
			"lockfile:..",
			"lockfile:child",
		),
	] {
		let mut check = prefix.to_vec();
		check.extend(["check", "--at", AT]);
		let run = repo.run(&check);
		run.expect_code(3);
		let lines = outside_authority_lines(&run.stdout);
		assert_eq!(lines.len(), 1, "{}", run.stdout);
		assert!(
			lines[0].contains(&format!("track {path} --from {from} --to {to}`")),
			"{}",
			run.stdout
		);

		let mut dry_run = prefix.to_vec();
		dry_run.extend(["track", path, "--from", from, "--to", to, "--dry-run"]);
		repo.run(&dry_run).expect_code(0);
	}
}

/// A declaration that an outer lockfile still holds for a document of a
/// nested project is an error, not a tracked document. `explain` shows that
/// error with the exit code `check` gives, for a document that others cite
/// too.
#[test]
fn a_stranded_declaration_is_explained_by_its_error() {
	let repo = nested();
	repo.write("app/child/cited.md", "# Cited\n");
	repo.write("app/child/stranded.md", "# Stranded\n");
	repo.write(
		"app/source-sentry.lock",
		r#"{"schema":1,"documents":{"guide.md":{"sources":[
			{"path":"child/cited.md"}
		]}},"retired":{}}"#,
	);
	repo.write(
		"source-sentry.lock",
		&reviewed_lockfile(&["app/child/cited.md", "app/child/stranded.md"]),
	);
	repo.commit_at("2026-11-01T12:00:00Z");

	for (prefix, directory) in [(&[][..], "app/"), (&["-C", "app"][..], "")] {
		for (file, citing) in [("cited.md", true), ("stranded.md", false)] {
			let path = format!("{directory}child/{file}");
			let explain = [prefix, &["explain", &path, "--at", AT]].concat();
			let run = repo.run(&explain);
			run.expect_code(3);
			let text = &run.stdout;
			assert!(text.starts_with(&path), "{text}");
			assert_eq!(outside_authority_lines(text).len(), 1, "{text}");
			assert!(
				outside_authority_lines(text)[0]
					.contains(&format!("track {path} --from")),
				"{text}"
			);
			assert_eq!(
				text.contains("cited directly by 1 document"),
				citing,
				"{text}"
			);
			assert!(
				text.contains("not evaluated, because of the errors below"),
				"{text}"
			);

			let quiet = repo.run(&[&["--quiet"], explain.as_slice()].concat());
			quiet.expect_code(3);
			assert_eq!(quiet.stdout, "");
			assert_eq!(
				outside_authority_lines(&quiet.stderr).len(),
				1,
				"{}",
				quiet.stderr
			);
		}
	}

	repo
		.run(&["explain", "app/child/other.md", "--at", AT])
		.expect_code(2);
}

/// A document outside every documentation root whose on-file declaration
/// cannot be read is neither tracked nor unclaimed, so the error about its
/// declaration explains it.
#[test]
fn an_unreadable_declaration_outside_every_root_is_explained_by_its_error() {
	let repo = TestRepo::init();
	repo.write(
		"notes/page.md",
		"---\nsource-sentry:\n  sources: 3\n---\n# Page\n",
	);
	repo.commit_at("2026-11-01T12:00:00Z");

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check.stdout.contains("invalid-declaration"),
		"{}",
		check.stdout
	);

	let explain = repo.run(&["explain", "notes/page.md", "--at", AT]);
	explain.expect_code(3);
	assert!(
		explain.stdout.contains("invalid-declaration"),
		"{}",
		explain.stdout
	);
}

/// A document declared both in its own project and in the project above
/// fails two authority checks that give the same advice: the advice is
/// printed once, and the summary and the JSON report still count both.
#[test]
fn the_same_advice_for_one_declaration_is_printed_once() {
	let repo = nested();
	repo.write("app/source-sentry.lock", &reviewed_lockfile(&["guide.md"]));
	repo.write("source-sentry.lock", &reviewed_lockfile(&["app/guide.md"]));
	repo.git(&["add", "."]);
	repo.commit_at("2026-11-01T12:00:00Z");
	let advice = "configuration-error  outside-authority  \
	              ../source-sentry.lock:1  `guide.md` is declared outside its \
	              project. Run `source-sentry -C app track guide.md --from \
	              lockfile:.. --to lockfile:.` to move the declaration into its \
	              project";

	let run = repo.run(&["-C", "app", "check", "--at", AT]);
	run.expect_code(3);
	let lines = outside_authority_lines(&run.stdout);
	assert_eq!(lines.len(), 1, "{}", run.stdout);
	assert_eq!(lines[0].trim(), advice, "{}", run.stdout);
	assert!(
		run.stdout.contains("· 2 configuration errors ·"),
		"{}",
		run.stdout
	);

	let quiet = repo.run(&["-C", "app", "--quiet", "check", "--at", AT]);
	quiet.expect_code(3);
	assert_eq!(
		outside_authority_lines(&quiet.stderr),
		[advice],
		"{}",
		quiet.stderr
	);

	let explain = repo.run(&["-C", "app", "explain", "guide.md", "--at", AT]);
	explain.expect_code(3);
	assert_eq!(
		outside_authority_lines(&explain.stdout).len(),
		1,
		"{}",
		explain.stdout
	);

	let json = repo
		.run(&["-C", "app", "check", "--at", AT, "--format", "json"])
		.expect_code(3)
		.json();
	let messages: Vec<&Value> = json["diagnostics"]
		.as_array()
		.unwrap()
		.iter()
		.filter(|diagnostic| diagnostic["code"] == "outside-authority")
		.map(|diagnostic| &diagnostic["message"])
		.collect();
	assert_eq!(messages.len(), 2, "{json}");
	assert_eq!(messages[0], messages[1], "{json}");
	assert_eq!(json["summary"]["errors"]["configuration"], 2, "{json}");
}

/// Authority failures that give different advice each keep their line.
#[test]
fn different_advice_is_printed_for_each_declaration() {
	let repo = nested();
	repo.write("app/notes.md", "# Notes\n");
	repo.write(
		"source-sentry.lock",
		&reviewed_lockfile(&["app/guide.md", "app/notes.md"]),
	);
	repo.git(&["add", "."]);
	repo.commit_at("2026-11-01T12:00:00Z");
	let run = repo.run(&["-C", "app", "check", "--at", AT]);
	run.expect_code(3);
	let lines = outside_authority_lines(&run.stdout);
	assert_eq!(lines.len(), 2, "{}", run.stdout);
	assert!(lines[0].contains("track guide.md"), "{}", run.stdout);
	assert!(lines[1].contains("track notes.md"), "{}", run.stdout);
}

/// An invalid context of a project whose document is only cited is never
/// reported to the citing project, whose commands go on; in that project
/// itself, it stops `check` and the commands that write alike.
#[test]
fn an_invalid_context_of_a_cited_project_does_not_reach_the_citing_one() {
	let repo = nested();
	repo
		.run(&["track", "app/guide.md", "--source", "/code.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", "app/guide.md", "--yes"])
		.expect_code(0);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	repo.write(
		"app/.source-sentry/presets/unused.yaml",
		"define:\n  contexts:\n    broken:\n      fallback: warn\n      rules:\n        \
		 - facts: []\n          outcome: fail\n",
	);
	repo.write("docs/notes.md", "# Notes\n");
	repo.write("app/notes.md", "# Notes\n");
	repo.commit_at("2026-11-01T12:00:00Z");

	let citing = repo.run(&["check", "--at", AT, "--format", "json"]);
	citing.expect_code(1);
	assert!(
		!citing.stdout.contains("invalid-context"),
		"{}",
		citing.stdout
	);
	repo
		.run(&["attest", "docs/guide.md", "--dry-run"])
		.expect_code(0);
	repo
		.run(&["track", "docs/notes.md", "--on-file", "--dry-run"])
		.expect_code(0);

	let cited = repo.run(&["-C", "app", "check", "--at", AT]);
	cited.expect_code(3);
	assert!(cited.stdout.contains("invalid-context"), "{}", cited.stdout);
	let track =
		repo.run(&["-C", "app", "track", "notes.md", "--on-file", "--yes"]);
	track.expect_code(3);
	assert!(track.stderr.contains("invalid-context"), "{}", track.stderr);
}

/// Of another project, `check` reports the errors that concern the cited
/// document: its configuration errors and the errors met while hashing the
/// cited document's sources. A fault in an unrelated document there neither
/// reaches the report nor changes the exit code.
#[test]
fn a_cited_documents_errors_reach_the_citing_report() {
	let repo = nested();
	repo.write("app/other.md", "# Other\n");
	repo.write("app/other.rs", "fn other() {}\n");
	for (document, source) in
		[("app/guide.md", "/code.rs"), ("app/other.md", "/other.rs")]
	{
		repo
			.run(&["track", document, "--source", source, "--yes"])
			.expect_code(0);
		repo.git(&["add", "app/source-sentry.lock"]);
		repo.run(&["attest", document, "--yes"]).expect_code(0);
		repo.git(&["add", "app/source-sentry.lock"]);
	}
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	repo.git(&["add", "source-sentry.lock"]);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.git(&["add", "source-sentry.lock"]);
	let check = || repo.run(&["check", "--at", AT, "--format", "json"]);
	let codes = |json: &Value| -> Vec<String> {
		json["diagnostics"]
			.as_array()
			.unwrap()
			.iter()
			.map(|diagnostic| diagnostic["code"].as_str().unwrap().to_owned())
			.collect()
	};
	let healthy = check().expect_code(0).json();
	assert_eq!(codes(&healthy), Vec::<String>::new(), "{healthy:#}");

	repo.git(&["config", "filter.custom.clean", "cat"]);
	repo.write(".gitattributes", "app/other.rs filter=custom\n");
	let direct = repo
		.run(&["-C", "app", "check", "--at", AT, "--format", "json"])
		.expect_code(4)
		.json();
	assert_eq!(codes(&direct), ["unsupported-filter"], "{direct:#}");
	let unrelated = check().expect_code(0).json();
	assert_eq!(codes(&unrelated), Vec::<String>::new(), "{unrelated:#}");

	repo.write(".gitattributes", "app/code.rs filter=custom\n");
	let cited = check().expect_code(4).json();
	assert_eq!(codes(&cited), ["unsupported-filter"], "{cited:#}");
	assert_eq!(cited["diagnostics"][0]["location"]["project"], "app");
	assert_eq!(cited["diagnostics"][0]["location"]["file"], "code.rs");

	repo.write(".gitattributes", "");
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Not/AZone\n",
	);
	let zone = check().expect_code(3).json();
	assert_eq!(codes(&zone), ["invalid-time-zone"], "{zone:#}");
	assert_eq!(zone["diagnostics"][0]["location"]["project"], "app");
}

#[test]
fn check_and_explain_report_an_invalid_config_of_a_cited_plain_source() {
	let repo = nested();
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
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");

	let check = || repo.run(&["check", "--at", AT, "--format", "json"]);
	let explain = || repo.run(&["explain", "app/code.rs", "--at", AT]);
	check().expect_code(0);
	let healthy = explain();
	healthy.expect_code(0);
	assert!(
		healthy
			.stdout
			.contains("a source, cited directly by 1 document"),
		"{}",
		healthy.stdout
	);

	let config = "app/.source-sentry/source-sentry.yaml";
	repo.write(config, "version: wrong\n");

	let report = check().expect_code(3).json();
	let diagnostic = &report["diagnostics"][0];
	assert_eq!(diagnostic["code"], "invalid-config", "{report:#}");
	assert_eq!(diagnostic["location"]["project"], "app", "{report:#}");
	assert_eq!(
		diagnostic["location"]["file"], ".source-sentry/source-sentry.yaml",
		"{report:#}"
	);

	let explain = explain();
	explain.expect_code(3);
	let output = format!("{}{}", explain.stdout, explain.stderr);
	assert!(output.contains(config), "{output}");
	assert!(output.contains("`wrong` is not a whole number"), "{output}");
}

#[test]
fn explain_lists_readable_direct_citations_when_the_sources_config_is_invalid()
{
	let repo = nested();
	repo.write("docs/overview.md", "# Overview\n");
	for (document, source) in [
		("docs/guide.md", "/app/code.rs"),
		("docs/overview.md", "/docs/guide.md"),
		("app/guide.md", "/code.rs"),
	] {
		repo
			.run(&["track", document, "--source", source, "--yes"])
			.expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");

	let config = "app/.source-sentry/source-sentry.yaml";
	repo.write(config, "version: wrong\n");

	let args = ["explain", "app/code.rs", "--at", AT];
	let partial = repo.run(&args);
	partial.expect_code(3);
	for expected in [
		"Cited by",
		"docs/guide.md",
		"declared as /app/code.rs",
		"The citation search was incomplete because the configs for project `app` could not be loaded.",
	] {
		assert!(partial.stdout.contains(expected), "{}", partial.stdout);
	}
	for omitted in ["app/guide.md", "docs/overview.md", config] {
		assert!(!partial.stdout.contains(omitted), "{}", partial.stdout);
	}
	assert!(partial.stderr.contains("the configs are invalid"));
	assert!(partial.stderr.contains(config));
	assert!(partial.stderr.contains("`wrong` is not a whole number"));

	let quiet = repo.run(&[&["--quiet"], args.as_slice()].concat());
	quiet.expect_code(3);
	assert!(quiet.stdout.is_empty(), "{}", quiet.stdout);
	assert_eq!(quiet.stderr, partial.stderr);

	let nested = repo.run_in("app", &["explain", "code.rs", "--at", AT]);
	nested.expect_code(3);
	assert!(
		nested
			.stdout
			.contains("no document in the searched projects cites it"),
		"{}",
		nested.stdout
	);
	assert!(nested.stdout.contains("project `.`"), "{}", nested.stdout);

	let committed = repo.run(&[args.as_slice(), &["--rev", "HEAD"]].concat());
	committed.expect_code(0);
	for document in ["docs/guide.md", "app/guide.md"] {
		assert!(committed.stdout.contains(document), "{}", committed.stdout);
	}
}

#[test]
fn a_new_owner_lockfile_leaves_a_project_without_documentation_roots() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	let run = repo.run(&[
		"-C",
		"app",
		"track",
		"abstract:new",
		"--remote",
		"legal",
		"--yes",
	]);
	run.expect_code(0);
	assert!(run.stdout.contains(", a new lockfile)"), "{}", run.stdout);
	assert!(!run.stdout.contains("becomes a root"), "{}", run.stdout);

	let preview = repo.run(&["-C", "app", "init"]);
	preview.expect_code(0);
	assert!(
		preview.stdout.contains("Roots  none yet"),
		"{}",
		preview.stdout
	);
	assert!(
		preview.stdout.contains("Tracked  1 (1 remote:legal)"),
		"{}",
		preview.stdout
	);
}

#[test]
fn document_commands_name_the_other_project_that_tracks_a_remote() {
	let repo = TestRepo::init();
	for project in ["app", "legal"] {
		repo.write(
			&format!("{project}/.source-sentry/source-sentry.yaml"),
			"version: 1\n",
		);
	}
	repo.write("legal/src.txt", "A source\n");
	repo
		.run(&[
			"-C",
			"legal",
			"track",
			"abstract:policy",
			"--remote",
			"team",
			"--source",
			"src.txt",
			"--yes",
		])
		.expect_code(0);

	for args in [
		&["diff", "abstract:policy"][..],
		&[
			"untrack",
			"abstract:policy",
			"--source",
			":/legal/src.txt",
			"--dry-run",
		],
	] {
		let run = repo.run_in("app", args);
		run.expect_code(2);
		assert!(
			run.stderr.contains("is tracked in another project"),
			"{}",
			run.stderr
		);
		assert!(
			run
				.stderr
				.contains("../legal/.source-sentry/remotes/team.lock"),
			"{}",
			run.stderr
		);
	}
	repo
		.run_in("legal", &["diff", "abstract:policy"])
		.expect_code(0);
}

/// One remote identity may be tracked in only one owner lockfile in the
/// repository: `track` refuses a second project's claim, and `check` reports
/// one that arrives otherwise, as from a merge, in both projects. A move
/// between projects leaves one claim.
#[test]
fn a_remote_identity_tracked_in_two_projects_is_a_double_claim() {
	let repo = TestRepo::init();
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	let track = [
		"track",
		"abstract:video",
		"--remote",
		"legal",
		"--source",
		":/src/a.rs",
		"--yes",
	];
	repo.run(&track).expect_code(0);
	let moved = repo.run(&[
		"track",
		"abstract:video",
		"--from",
		"remote:legal",
		"--to",
		"remote:team@app",
		"--yes",
	]);
	moved.expect_code(0);
	// The document is unattested, a warning, and only `app` tracks it.
	repo.run_in(".", &["check", "--at", AT]).expect_code(0);
	repo.run_in("app", &["check", "--at", AT]).expect_code(1);

	let refused = repo.run(&track);
	refused.expect_code(2);
	assert!(
		refused.stderr.contains(
			"`abstract:video` is already tracked \
			 (app/.source-sentry/remotes/team.lock"
		),
		"{}",
		refused.stderr
	);
	assert!(!repo.exists(".source-sentry/remotes/legal.lock"));

	let team = repo.read("app/.source-sentry/remotes/team.lock");
	repo.write(".source-sentry/remotes/legal.lock", &team);
	for (start, own, other) in [
		(
			".",
			".source-sentry/remotes/legal.lock",
			"app/.source-sentry/remotes/team.lock",
		),
		(
			"app",
			"app/.source-sentry/remotes/team.lock",
			".source-sentry/remotes/legal.lock",
		),
	] {
		let check = repo.run_in(start, &["check", "--at", AT]);
		check.expect_code(3);
		let output = format!("{}{}", check.stdout, check.stderr);
		assert!(output.contains("double-claim"), "{output}");
		assert!(
			output.contains(&format!(
				"`abstract:video` is claimed 2 times: in {own} at \
				 `documents[\"abstract:video\"]`, and in {other} at"
			)),
			"{output}"
		);
		let report = repo
			.run_in(start, &["check", "--at", AT, "--format", "json"])
			.json();
		let diagnostics = report["diagnostics"].as_array().unwrap();
		assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
		assert_eq!(diagnostics[0]["code"], "double-claim");
		let related = diagnostics[0]["related"].as_array().unwrap();
		assert_eq!(related.len(), 1, "{related:#?}");
		let project = if start == "." { "app" } else { "." };
		assert_eq!(related[0]["project"], project);
	}
}

/// `check` refuses an owner lockfile whose name `track` could not write.
#[test]
fn owner_lockfiles_with_names_the_commands_cannot_write_are_refused() {
	for owner in ["legal team", "über", ".hidden"] {
		let repo = TestRepo::init();
		repo.write(".source-sentry/source-sentry.yaml", "version: 1\n");
		repo.write(
			&format!(".source-sentry/remotes/{owner}.lock"),
			r#"{"schema":1,"documents":{"abstract:a":{}},"retired":{}}"#,
		);
		repo.commit_at("2026-10-01T10:00:00Z");

		let report = repo
			.run(&["check", "--at", AT, "--format", "json"])
			.expect_code(3)
			.json();
		let diagnostics = report["diagnostics"].as_array().unwrap();
		assert_eq!(diagnostics.len(), 1, "{report:#}");
		assert_eq!(diagnostics[0]["code"], "invalid-lockfile", "{report:#}");
		assert_eq!(
			diagnostics[0]["location"]["file"],
			format!(".source-sentry/remotes/{owner}.lock"),
			"{report:#}"
		);
		assert_eq!(
			diagnostics[0]["message"],
			format!(
				"`{owner}` cannot name an owner lockfile. Rename the owner lockfile \
				 and its paired config; owner names use ASCII letters, digits, `-`, \
				 `_` and `.`, not starting with `.`"
			),
			"{report:#}"
		);
		assert_eq!(report["subjects"], serde_json::json!([]), "{report:#}");
	}
}

/// Both moves report a destination config that already fails to load.
#[test]
fn moves_report_existing_destination_config_errors() {
	let repo = nested();
	repo
		.run(&["track", "abstract:video", "--remote", "team", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "docs/guide.md", "app/moved.md"]);
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nnonsense: true\n",
	);
	let remote = repo.run(&[
		"track",
		"abstract:video",
		"--from",
		"remote:team",
		"--to",
		"remote:team@app",
		"--yes",
	]);
	let rename = repo.run(&["rename", "docs/guide.md", "app/moved.md", "--yes"]);
	for refusal in [remote, rename] {
		refusal.expect_code(3);
		assert!(
			refusal.stderr.contains("the configs are invalid"),
			"{}",
			refusal.stderr
		);
		assert!(
			refusal
				.stderr
				.contains("app/.source-sentry/source-sentry.yaml"),
			"{}",
			refusal.stderr
		);
		assert!(refusal.stderr.contains("nonsense"), "{}", refusal.stderr);
	}
}

/// Moves validate policy in their destination project before writing.
#[test]
fn moves_refuse_an_invalid_destination_context() {
	let repo = nested();
	repo
		.run(&["track", "abstract:video", "--remote", "team", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "docs/guide.md", "app/moved.md"]);
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\ndefine: {contexts: {bad: {fallback: warn, rules: [{facts: [], outcome: fail}]}}}\n",
	);
	let local_before = repo.read("source-sentry.lock");
	let remote_before = repo.read(".source-sentry/remotes/team.lock");
	let remote = repo.run(&[
		"track",
		"abstract:video",
		"--from",
		"remote:team",
		"--to",
		"remote:team@app",
		"--yes",
	]);
	let rename = repo.run(&["rename", "docs/guide.md", "app/moved.md", "--yes"]);
	for refusal in [remote, rename] {
		refusal.expect_code(3);
		assert!(
			refusal.stderr.contains("context `bad` is invalid"),
			"{}",
			refusal.stderr
		);
		assert!(
			refusal
				.stderr
				.contains("app/.source-sentry/source-sentry.yaml"),
			"{}",
			refusal.stderr
		);
	}
	assert_eq!(repo.read("source-sentry.lock"), local_before);
	assert_eq!(repo.read(".source-sentry/remotes/team.lock"), remote_before);
	assert!(!repo.exists("app/.source-sentry/remotes/team.lock"));
}

/// A write cannot add a cycle even when its endpoints were already cyclic.
#[test]
fn track_rejects_a_new_edge_in_an_existing_cross_project_cycle() {
	for c_was_cyclic in [false, true] {
		let repo = nested();
		for name in ["a.md", "app/b.md", "app/c.md"] {
			repo.write(name, "# Guide\n");
		}
		repo.write(
			"source-sentry.lock",
			r#"{"schema":1,"documents":{"a.md":{"sources":[{"path":"/app/b.md"}]}},"retired":{}}"#,
		);
		let before = r#"{"schema":1,"documents":{"b.md":{"sources":[{"path":":/a.md"}]},"c.md":{"sources":[{"path":":/a.md"}]}},"retired":{}}"#;
		// When c was already cyclic, a cited it as well. The existing
		// shortest witness still went through b.
		if c_was_cyclic {
			repo.write(
				"source-sentry.lock",
				r#"{"schema":1,"documents":{"a.md":{"sources":[{"path":"/app/b.md"},{"path":"/app/c.md"}]}},"retired":{}}"#,
			);
		}
		repo.write("app/source-sentry.lock", before);
		repo.commit_at("2026-10-01T10:00:00Z");

		let refusal =
			repo.run_in("app", &["track", "b.md", "--source", "c.md", "--yes"]);
		refusal.expect_code(3);
		assert!(
			refusal.stderr.contains("`app/b.md` → `app/c.md`"),
			"{}",
			refusal.stderr
		);
		assert_eq!(repo.read("app/source-sentry.lock"), before);
	}
}

/// An extension cannot close a dependency cycle through another project.
#[test]
fn track_rejects_a_cycle_through_a_sibling_project() {
	let repo = nested();
	repo.write("other/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("other/second.md", "# Second\n");
	repo.run(&["track", "app/guide.md", "--yes"]).expect_code(0);
	repo
		.run(&[
			"track",
			"other/second.md",
			"--source",
			":/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	let before = repo.read("app/source-sentry.lock");
	let refusal = repo.run(&[
		"track",
		"app/guide.md",
		"--source",
		":/other/second.md",
		"--yes",
	]);
	refusal.expect_code(3);
	assert!(
		refusal.stderr.contains("sources of each other in a cycle"),
		"{}",
		refusal.stderr
	);
	assert_eq!(repo.read("app/source-sentry.lock"), before);

	repo.write("other/on-file.md", "# On-file\n");
	repo
		.run(&["track", "other/on-file.md", "--on-file", "--yes"])
		.expect_code(0);
	let refusal = repo.run(&[
		"track",
		"app/guide.md",
		"--source",
		":/other/on-file.md",
		"--yes",
	]);
	refusal.expect_code(3);
	assert!(
		refusal
			.stderr
			.contains("`other/on-file.md` is a source of `app/guide.md`"),
		"{}",
		refusal.stderr
	);
	assert_eq!(repo.read("app/source-sentry.lock"), before);
}

/// A document cited by a sibling cannot be registered or moved on-file.
#[test]
fn a_sibling_projects_source_cannot_be_tracked_on_file() {
	let repo = nested();
	repo.write("other/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("other/citing.md", "# Citing\n");
	repo
		.run(&[
			"track",
			"other/citing.md",
			"--source",
			":/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	let bytes = repo.read("app/guide.md");
	let register = repo.run(&["track", "app/guide.md", "--on-file", "--dry-run"]);
	repo.run(&["track", "app/guide.md", "--yes"]).expect_code(0);
	let before = repo.read("app/source-sentry.lock");
	let relocate = repo.run(&[
		"-C",
		"app",
		"track",
		"guide.md",
		"--from",
		"lockfile:.",
		"--to",
		"on-file",
		"--yes",
	]);
	register.expect_code(3);
	assert!(
		register
			.stderr
			.contains("`app/guide.md` is a source of `other/citing.md`"),
		"{}",
		register.stderr
	);
	relocate.expect_code(3);
	assert!(
		relocate
			.stderr
			.contains("`app/guide.md` is a source of `other/citing.md`"),
		"{}",
		relocate.stderr
	);
	assert_eq!(repo.read("app/guide.md"), bytes);
	assert_eq!(repo.read("app/source-sentry.lock"), before);
}

/// A rename cannot complete a cycle through a foreign pattern match.
#[test]
fn rename_rejects_a_cycle_closed_by_a_nested_projects_pattern() {
	let repo = nested();
	repo.write("a-old.md", "# Old\n");
	repo.write("a-new-control.md", "# Pattern control\n");
	repo
		.run(&["track", "a-old.md", "--source", ":/app/guide.md", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", "app/guide.md", "--pattern", ":/a-new*.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["mv", "a-old.md", "a-new.md"]);
	let before = repo.read("source-sentry.lock");
	let refusal = repo.run(&["rename", "a-old.md", "a-new.md", "--yes"]);
	refusal.expect_code(3);
	assert!(
		refusal.stderr.contains("sources of each other in a cycle"),
		"{}",
		refusal.stderr
	);
	assert_eq!(repo.read("source-sentry.lock"), before);
}

/// Moving a root declaration on-file is refused when a nested project cites it.
#[test]
fn a_nested_projects_source_cannot_move_on_file() {
	let repo = nested();
	repo.write("guide.md", "# Root guide\n");
	repo.run(&["track", "guide.md", "--yes"]).expect_code(0);
	repo
		.run(&["track", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo
		.run(&["track", "app/guide.md", "--source", ":/guide.md", "--yes"])
		.expect_code(0);
	let before = repo.read("source-sentry.lock");
	let run = repo.run(&[
		"track",
		"guide.md",
		"--from",
		"lockfile:.",
		"--to",
		"on-file",
		"--yes",
	]);
	run.expect_code(3);
	assert!(
		run
			.stderr
			.contains("`guide.md` is a source of `app/guide.md`"),
		"{}",
		run.stderr
	);
	assert_eq!(repo.read("source-sentry.lock"), before);
	assert_eq!(repo.read("guide.md"), "# Root guide\n");
}

/// A project whose directory name holds glob characters treats its own
/// patterns as any other project does: `changes` names them from its root,
/// and their rooted spelling selects them.
#[test]
fn a_project_with_a_glob_name_knows_its_own_patterns() {
	let repo = TestRepo::init();
	let guide = "pkg[1]/docs/guide.md";
	let declaring = |pattern: &str| {
		format!("---\nsource-sentry:\n  sources:\n    - pattern: {pattern}\n---\n")
	};
	repo.write("pkg[1]/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("pkg[1]/src/b.rs", "fn b() {}\n");
	repo.write(guide, &declaring("../src/*.rs"));
	repo.commit_at(AT);

	repo
		.run_in(
			"pkg[1]",
			&["diff", "docs/guide.md", "--source", "/src/*.rs"],
		)
		.expect_code(0);

	repo.write(guide, &declaring("../src/**/*.rs"));
	let args = ["changes", "--base", "HEAD"];
	let text = repo.run_in("pkg[1]", &args).expect_code(0).stdout.clone();
	assert!(text.contains("- pattern  /src/*.rs"), "{text}");
	assert!(text.contains("+ pattern  /src/**/*.rs"), "{text}");
	let json = repo
		.run_in("pkg[1]", &[&args[..], &["--format", "json"]].concat())
		.expect_code(0)
		.json();
	assert_eq!(
		json["changes"][0]["fields"]["patterns"],
		serde_json::json!({"before": ["/src/*.rs"], "after": ["/src/**/*.rs"]})
	);
}

/// A move into a project whose directory name holds glob characters roots
/// the patterns below it at the project. A pattern whose class only looks
/// like that name keeps matching the files it matched.
#[test]
fn a_move_into_a_project_with_a_glob_name_keeps_what_patterns_match() {
	let repo = TestRepo::init();
	repo.write("pkg[1]/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("pkg[1]/src/b.rs", "fn b() {}\n");
	repo.write("pkg1/lib/c.rs", "fn c() {}\n");
	repo.write(
		"moved.md",
		"---\nsource-sentry:\n  sources:\n    - pattern: /pkg[[]1[]]/src/*.rs\n    - pattern: /pkg[1]/lib/*.rs\n---\n",
	);
	repo.commit_at(AT);
	repo.git(&["mv", "moved.md", "pkg[1]/moved.md"]);

	repo
		.run(&["rename", "moved.md", "pkg[1]/moved.md", "--yes"])
		.expect_code(0);

	let text = repo.read("pkg[1]/moved.md");
	assert!(text.contains("pattern: '/src/*.rs'"), "{text}");
	assert!(text.contains("pattern: ':/pkg[1]/lib/*.rs'"), "{text}");
}
