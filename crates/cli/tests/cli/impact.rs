//! `impact`, and the citations `explain` shows, through the executable and
//! real git snapshots.

use std::fs;

use serde_json::Value;

use crate::support::{AT, TestRepo, document};

/// `docs/guide.md` against the pattern `/src/*.rs`, `docs/overview.md`
/// citing it, and `docs/old.md` sealed against `src/a.rs`, all committed.
fn chain() -> TestRepo {
	let repo = TestRepo::init();
	repo.write("docs/overview.md", "# Overview\n");
	repo.write("docs/old.md", "# Old\n");
	for (document, option, source) in [
		("docs/guide.md", "--pattern", "/src/*.rs"),
		("docs/overview.md", "--source", "/docs/guide.md"),
		("docs/old.md", "--source", "/src/a.rs"),
	] {
		repo
			.run(&["track", document, option, source, "--yes"])
			.expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.run(&["attest", "docs/old.md", "--yes"]).expect_code(0);
	repo.run(&["seal", "docs/old.md", "--yes"]).expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo
}

/// The documents of a JSON answer, as `(project, document, depth)`.
fn documents(json: &Value) -> Vec<(String, String, u64)> {
	json["documents"]
		.as_array()
		.unwrap()
		.iter()
		.map(|document| {
			(
				document["project"].as_str().unwrap().to_owned(),
				document["document"].as_str().unwrap().to_owned(),
				document["depth"].as_u64().unwrap(),
			)
		})
		.collect()
}

fn entry(project: &str, document: &str, depth: u64) -> (String, String, u64) {
	(project.to_owned(), document.to_owned(), depth)
}

/// The reverse query must include the entire recursive arm, including
/// its zero-directory match and newly proposed files.
#[test]
fn impact_follows_recursive_brace_arms() {
	let repo = TestRepo::init();
	repo.write("src/sub/a.rs", "fn a() {}\n");
	repo.git(&["add", "src/sub/a.rs"]);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"/src/{**,sub}/a.rs",
			"--yes",
		])
		.expect_code(0);

	for source in ["src/a.rs", "src/new/deep/a.rs"] {
		let answer = repo
			.run(&["impact", source, "--format", "json"])
			.expect_code(0)
			.json();
		assert_eq!(
			documents(&answer),
			[entry(".", "docs/guide.md", 1)],
			"{source}"
		);
	}
}

/// Registration and prospective impact use the same normalized brace arms.
#[test]
fn impact_follows_normalized_brace_arms() {
	let repo = TestRepo::init();
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"/src/{./a.rs,/other.txt}",
			"--yes",
		])
		.expect_code(0);

	for source in ["src/a.rs", "src/other.txt"] {
		let answer = repo
			.run(&["impact", source, "--format", "json"])
			.expect_code(0)
			.json();
		assert_eq!(
			documents(&answer),
			[entry(".", "docs/guide.md", 1)],
			"{source}"
		);
	}
}

/// One list: direct matches, then the documents citing them, then sealed
/// records; and the files nothing cites.
#[test]
fn the_answer_lists_direct_then_cited_documents_then_records() {
	let repo = chain();
	let run = repo.run(&["impact", "src/a.rs", "src/none.txt"]);
	run.expect_code(0);
	let text = &run.stdout;
	let direct = text.find("direct  docs/guide.md").expect(text);
	let via = text.find("via     docs/overview.md").expect(text);
	let sealed = text.find("sealed  docs/old.md").expect(text);
	assert!(direct < via && via < sealed, "{text}");
	assert!(text.contains("src/a.rs, declared as /src/*.rs"), "{text}");
	assert!(
		text.contains("cites docs/guide.md, 2 steps from a file"),
		"{text}"
	);
	assert!(
		text.contains(
			"a sealed record never changes, so these files do not affect it"
		),
		"{text}"
	);
	assert!(text.contains("No document cites `src/none.txt`."), "{text}");
	assert!(
		text.ends_with(
			"1 direct · 1 through other documents · 1 sealed record · exit 0\n"
		),
		"{text}"
	);

	let json = repo
		.run(&["impact", "src/a.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(
		documents(&json),
		[
			entry(".", "docs/guide.md", 1),
			entry(".", "docs/overview.md", 2),
			entry(".", "docs/old.md", 1),
		]
	);
	let guide = &json["documents"][0];
	assert_eq!(guide["reached"]["kind"], "direct");
	assert_eq!(guide["reached"]["matches"][0]["path"], "src/a.rs");
	assert_eq!(guide["reached"]["matches"][0]["source"], "/src/*.rs");
	assert_eq!(guide["sealed"], false);
	assert_eq!(guide["mode"], "lockfile");
	assert_eq!(guide["owner"], Value::Null);
	assert_eq!(json["documents"][1]["reached"]["kind"], "via");
	assert_eq!(json["documents"][1]["reached"]["document"], "docs/guide.md");
	assert_eq!(json["documents"][2]["sealed"], true);
	assert_eq!(json["inputs"][0]["matched"], true);
	assert_eq!(json["schema"], 1);
	assert_eq!(json["revision"]["kind"], "working-tree");
	assert_eq!(json["not-searched"], Value::Array(Vec::new()));

	// The settings are those `check` reports for the same document.
	let check = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	assert_eq!(
		guide["settings"],
		document(&check, "docs/guide.md")["settings"]
	);

	let quiet = repo.run(&["impact", "src/none.txt"]);
	quiet.expect_code(0);
	assert!(
		quiet.stdout.contains("No document cites `src/none.txt`."),
		"{}",
		quiet.stdout
	);
}

/// When no document cites any input, each file named as an argument is
/// still listed, and the files from standard input are still counted, once.
#[test]
fn unmatched_inputs_are_reported_when_nothing_matches() {
	let repo = chain();
	let named = repo.run(&["impact", "src/none.txt", "src/other.txt"]);
	named.expect_code(0);
	for file in ["src/none.txt", "src/other.txt"] {
		assert!(
			named
				.stdout
				.contains(&format!("No document cites `{file}`.")),
			"{}",
			named.stdout
		);
	}
	assert!(
		!named.stdout.contains("No document in the searched"),
		"{}",
		named.stdout
	);
	let counted =
		repo.run_with_input(&["impact", "-"], b"src/none.txt\nsrc/other.txt\n");
	counted.expect_code(0);
	assert!(
		counted
			.stdout
			.contains("\n2 files are cited by no document.\n"),
		"{}",
		counted.stdout
	);
	assert!(
		!counted.stdout.contains("No document in the searched"),
		"{}",
		counted.stdout
	);
	// Beside a listed file, the count is of the other files.
	let both =
		repo.run_with_input(&["impact", "src/none.txt", "-"], b"src/other.txt\n");
	assert!(
		both.stdout.contains(
			"No document cites `src/none.txt`.\n1 other file is cited by no \
			 document.\n"
		),
		"{}",
		both.stdout
	);
}

/// A file a pattern would take and a deleted source both count, and a
/// deleted source, which `check` refuses as a configuration error, does not
/// stop the query.
#[test]
fn new_and_deleted_files_count() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.write("docs/api.md", "# API\n");
	repo
		.run(&["track", "docs/api.md", "--pattern", "/src/**", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["rm", "--quiet", "src/a.rs"]);
	assert_eq!(repo.run(&["check", "--at", AT]).code, 3);
	let json = repo
		.run(&["impact", "src/a.rs", "src/new/b.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(
		documents(&json),
		[entry(".", "docs/api.md", 1), entry(".", "docs/guide.md", 1)]
	);
	assert_eq!(json["diagnostics"], Value::Array(Vec::new()));
}

/// `--changed` takes `git status`'s files, untracked ones included one by
/// one; `--staged` only the index's; `-` reads standard input, by line or
/// by NUL.
#[test]
fn inputs_come_from_git_and_from_standard_input() {
	let repo = chain();
	// Written without staging, unlike `TestRepo::write`.
	let unstaged = |file: &str, contents: &str| {
		let full = repo.path().join(file);
		fs::create_dir_all(full.parent().unwrap()).unwrap();
		fs::write(full, contents).unwrap();
	};
	unstaged("src/a.rs", "fn a() { changed() }\n");
	unstaged("src/new/deep.rs", "fn deep() {}\n");
	unstaged("src/fresh.rs", "fn fresh() {}\n");
	let inputs = |run: &crate::support::Run| -> Vec<String> {
		run.json()["inputs"]
			.as_array()
			.unwrap()
			.iter()
			.map(|input| input["path"].as_str().unwrap().to_owned())
			.collect()
	};
	let changed = repo.run(&["impact", "--changed", "--format", "json"]);
	changed.expect_code(0);
	assert_eq!(
		inputs(&changed),
		["src/a.rs", "src/fresh.rs", "src/new/deep.rs"]
	);
	let nothing = repo.run(&["impact", "--staged", "--format", "json"]);
	assert_eq!(inputs(&nothing), Vec::<String>::new());
	repo.git(&["add", "src/fresh.rs"]);
	let staged = repo.run(&["impact", "--staged", "--format", "json"]);
	assert_eq!(inputs(&staged), ["src/fresh.rs"]);
	assert_eq!(documents(&staged.json())[0], entry(".", "docs/guide.md", 1));
	// A clean query is still an answer.
	repo.commit_at("2026-10-03T10:00:00Z");
	repo.git(&["add", "--all"]);
	repo.commit_at("2026-10-03T11:00:00Z");
	repo.run(&["impact", "--changed"]).expect_code(0);

	// Standard input: repository-relative, from any directory.
	let lines = repo.run_with_input(
		&["-C", "docs", "impact", "-", "--format", "json"],
		b"src/a.rs\r\n\r\nsrc/none.txt\n",
	);
	lines.expect_code(0);
	// Relative to the project, which `docs/` is not: not `docs/src/a.rs`.
	assert_eq!(inputs(&lines), ["src/a.rs", "src/none.txt"]);
	let nul = repo
		.run_with_input(&["impact", "-", "-z", "--format", "json"], b"src/a.rs\0");
	assert_eq!(inputs(&nul), ["src/a.rs"]);
	repo
		.run_with_input(&["impact", "-"], b"\"src/\\303\\251.rs\"\n")
		.expect_code(64);
	repo.run_with_input(&["impact", "-"], b"").expect_code(0);
	// An unmatched path from standard input is displayed from the
	// effective directory, just like a matched path.
	let counted = repo.run_with_input(
		&["-C", "docs", "impact", "-"],
		b"src/a.rs\nsrc/none.txt\n",
	);
	assert!(
		counted
			.stdout
			.contains("1 other file is cited by no document.\n  ../src/none.txt\n"),
		"{}",
		counted.stdout
	);
}

#[test]
fn uncited_lists_the_rest_without_losing_matches_or_changing_json() {
	let repo = chain();
	repo.write("src/a.rs", "fn changed() {}\n");
	for i in 1..=12 {
		repo.write(&format!("src/new/{i:02}.rs"), "fn extracted() {}\n");
	}
	let short = repo.run(&["impact", "--changed"]);
	short.expect_code(0);
	assert!(
		short
			.stdout
			.contains("12 other files are cited by no document."),
		"{}",
		short.stdout
	);
	assert!(short.stdout.contains("  src/new/10.rs\n"));
	assert!(!short.stdout.contains("src/new/11.rs"));
	assert!(short.stdout.contains("and 2 more. Add `--uncited`"));
	let full = repo.run(&["impact", "--staged", "--uncited", "src/new/11.rs"]);
	full.expect_code(0);
	assert!(full.stdout.contains("direct  docs/guide.md"));
	assert!(full.stdout.contains("  src/new/12.rs\n"));
	assert_eq!(full.stdout.matches("src/new/11.rs").count(), 1);
	assert!(!full.stdout.contains("and 2 more"));
	let json = repo.run(&["impact", "--changed", "--format", "json"]);
	let expanded =
		repo.run(&["impact", "--changed", "--uncited", "--format", "json"]);
	assert_eq!(json.json(), expanded.json());
	assert_eq!(json.json()["inputs"].as_array().unwrap().len(), 13);
	let quiet = repo.run(&["impact", "--changed", "--uncited", "--quiet"]);
	quiet.expect_code(0);
	assert_eq!(quiet.stdout, "");
}

#[test]
fn inputs_from_an_unsearched_project_are_not_reported_as_uncited() {
	let repo = nested();
	let run = repo.run_with_input(
		&["-C", "app", "impact", "--uncited", "-"],
		b"app/new.rs\nsrc/a.rs\nsrc/b.rs\n",
	);
	run.expect_code(0);
	let text = run.stdout;
	assert!(
		text.contains(
			"No citation found for 1 file in the documents searched.\n  new.rs\n"
		),
		"{text}"
	);
	assert!(
		text.contains("2 files lie in project `..`, which was not searched."),
		"{text}"
	);
	assert_eq!(text.matches("../src/a.rs").count(), 1, "{text}");
	assert!(!text.contains("cited by no document"), "{text}");
}

/// What `impact` refuses as usage errors.
#[test]
fn usage_errors() {
	let repo = chain();
	for args in [
		&["impact"][..],
		&["impact", "src"],
		&["impact", "."],
		&["impact", "src/a.rs", "-z"],
		&["impact", "-", "-"],
		&["impact", "--rev", "HEAD", "--changed"],
		&["impact", "--rev", "HEAD", "--staged"],
	] {
		repo.run(args).expect_code(64);
	}
	let run = repo.run(&["impact", "src"]);
	assert!(
		run.stderr.contains("`src` is a directory"),
		"{}",
		run.stderr
	);
	// A committed snapshot's declarations.
	let json = repo
		.run(&["impact", "--rev", "HEAD~1", "src/a.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(json["revision"]["kind"], "commit");
	assert_eq!(documents(&json).len(), 3);
}

#[test]
fn only_positional_paths_are_checked_for_directories() {
	let repo = TestRepo::init();
	repo.commit_at("2026-10-01T10:00:00Z");

	repo.run(&["impact", "src"]).expect_code(64);
	repo
		.run(&["impact", "--rev", "HEAD", "src"])
		.expect_code(64);
	for (args, input) in [
		(&["impact", "-"][..], b"src\n".as_slice()),
		(&["impact", "-", "-z"], b"src\0".as_slice()),
		(&["impact", "--rev", "HEAD", "-"], b"src\n".as_slice()),
	] {
		let run = repo.run_with_input(args, input);
		run.expect_code(0);
		assert!(
			run.stdout.contains("1 file is cited by no document"),
			"{}",
			run.stdout
		);
	}
}

/// A nested project with a local document, and documents of the enclosing
/// project that cite its file.
fn nested() -> TestRepo {
	let repo = TestRepo::init();
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1\nschedule: {grace: 5}\n",
	);
	repo.write("app/guide.md", "# Nested guide\n");
	repo.write("app/code.rs", "fn nested() {}\n");
	repo
		.run(&["track", "app/guide.md", "--source", "/code.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/app/code.rs",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&[
			"track",
			"abstract:video",
			"--remote",
			"team",
			"--source",
			"/app/code.rs",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
}

/// Each document is written relative to its own project; the projects
/// outside the starting one are not searched, and the output says so.
#[test]
fn nested_projects_are_searched_from_where_the_query_runs() {
	let repo = nested();
	let json = repo
		.run(&["impact", "app/code.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(
		documents(&json),
		[
			entry(".", "docs/guide.md", 1),
			entry(".", "abstract:video", 1),
			entry("app", "guide.md", 1),
		]
	);
	let nested = &json["documents"][2];
	assert_eq!(nested["reached"]["matches"][0]["path"], "code.rs");
	assert_eq!(nested["reached"]["matches"][0]["source"], "/code.rs");
	assert_eq!(nested["settings"]["grace"]["value"], 5);
	assert_eq!(json["documents"][1]["mode"], "remote");
	assert_eq!(json["documents"][1]["owner"], "team");
	assert_eq!(json["project"], ".");
	assert_eq!(json["inputs"][0]["path"], "app/code.rs");

	let inside = repo
		.run(&["-C", "app", "impact", "code.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(documents(&inside), [entry("app", "guide.md", 1)]);
	assert_eq!(inside["project"], "app");
	assert_eq!(inside["inputs"][0]["path"], "code.rs");
	assert_eq!(inside["inputs"][0]["searched"], true);
	assert_eq!(inside["not-searched"], Value::Array(vec![".".into()]));
	let text = repo.run(&["-C", "app", "impact", "code.rs", "../src/a.rs"]);
	assert!(
		text.stdout.contains(
			"note  Project not searched: `..`. A document there may still cite"
		),
		"{}",
		text.stdout
	);
	assert!(
		text.stdout.contains(
			"note  `../src/a.rs` lies in project `..`, which was not searched."
		),
		"{}",
		text.stdout
	);
}

/// An unreadable lockfile hides its documents: the query answers from what
/// it could read, lists the error, and exits 3.
#[test]
fn errors_that_may_hide_documents_exit_3_after_answering() {
	let repo = nested();
	repo.write("app/source-sentry.lock", "{ not json");
	let run = repo.run(&["impact", "app/code.rs"]);
	run.expect_code(3);
	assert!(run.stdout.contains("docs/guide.md"), "{}", run.stdout);
	assert!(run.stdout.contains("invalid-lockfile"), "{}", run.stdout);
	assert!(
		run.stdout.contains("These errors may hide documents"),
		"{}",
		run.stdout
	);
	let json = repo
		.run(&["impact", "app/code.rs", "--format", "json", "--quiet"])
		.expect_code(3)
		.json();
	assert_eq!(json["diagnostics"][0]["code"], "invalid-lockfile");
	assert_eq!(json["diagnostics"][0]["location"]["project"], "app");
	assert_eq!(documents(&json).len(), 2);
}

/// An invalid start date keeps a whole lockfile, or an on-file declaration,
/// from being read. `impact` lists that error and exits 3, and `explain`
/// names it when it finds no citation.
#[test]
fn an_invalid_start_date_that_hides_a_declaration_is_reported() {
	let lockfile = r#"{
  "documents": {
    "docs/guide.md": {
      "schedule": {
        "cadence": { "dtstart": "2026-02-30", "rrule": "FREQ=MONTHLY" }
      },
      "sources": [{ "path": "/src/hidden.rs" }]
    }
  },
  "retired": {},
  "schema": 1
}"#;
	let on_file = "---\nsource-sentry:\n  schedule:\n    cadence:\n      \
		 dtstart: \"2026-02-30\"\n      rrule: FREQ=MONTHLY\n  sources:\n    \
		 - path: /src/hidden.rs\n---\n# Guide\n";
	for (file, content) in
		[("source-sentry.lock", lockfile), ("docs/guide.md", on_file)]
	{
		let repo = TestRepo::init();
		repo.write(file, content);
		repo.commit_at("2026-10-01T10:00:00Z");

		let run = repo.run(&["impact", "src/hidden.rs"]);
		run.expect_code(3);
		assert!(run.stdout.contains("invalid-schedule"), "{}", run.stdout);
		assert!(run.stdout.contains(file), "{}", run.stdout);
		assert!(
			run.stdout.contains("These errors may hide documents"),
			"{}",
			run.stdout
		);

		let explained = repo.run(&["explain", "src/hidden.rs", "--at", AT]);
		explained.expect_code(2);
		assert!(
			explained.stderr.contains("invalid-schedule"),
			"{}",
			explained.stderr
		);
	}
}

/// A schedule that is rejected after its declaration was read hides
/// nothing: `check` reports it, and `impact` answers in full.
#[test]
fn an_invalid_schedule_of_a_readable_declaration_hides_nothing() {
	let lockfile = r#"{
  "documents": {
    "docs/guide.md": {
      "schedule": {
        "cadence": {
          "dtstart": "2026-01-02",
          "rrule": "FREQ=MONTHLY;BYMONTHDAY=1"
        }
      },
      "sources": [{ "path": "/src/a.rs" }]
    }
  },
  "retired": {},
  "schema": 1
}"#;
	let on_file = "---\nsource-sentry:\n  schedule:\n    cadence:\n      \
		 dtstart: \"2026-01-02\"\n      rrule: FREQ=MONTHLY;BYMONTHDAY=1\n  \
		 sources:\n    - path: /src/a.rs\n---\n# Guide\n";
	for (file, content) in
		[("source-sentry.lock", lockfile), ("docs/guide.md", on_file)]
	{
		let repo = TestRepo::init();
		repo.write(file, content);
		repo.commit_at("2026-10-01T10:00:00Z");

		let checked = repo.run(&["check", "--at", AT]);
		checked.expect_code(3);
		assert!(
			checked.stdout.contains("invalid-schedule"),
			"{}",
			checked.stdout
		);

		let json = repo
			.run(&["impact", "src/a.rs", "--format", "json"])
			.expect_code(0)
			.json();
		assert_eq!(documents(&json), [entry(".", "docs/guide.md", 1)]);
		assert_eq!(json["diagnostics"].as_array().map(Vec::len), Some(0));
	}
}

/// `explain` on a source file lists the documents citing it directly,
/// searched from where it runs; on a document, a "Cited by" section.
#[test]
fn explain_lists_the_documents_citing_a_file() {
	let repo = nested();
	let run = repo.run(&["explain", "app/code.rs", "--at", AT]);
	run.expect_code(0);
	let text = &run.stdout;
	assert!(
		text.contains("File  a source, cited directly by 3 documents"),
		"{text}"
	);
	assert!(text.contains("Cited by"), "{text}");
	for name in ["abstract:video", "docs/guide.md", "app/guide.md"] {
		assert!(text.contains(name), "{name}: {text}");
	}
	assert!(
		text.contains("`source-sentry impact app/code.rs` also lists"),
		"{text}"
	);

	// From inside the nested project, the enclosing one is not searched.
	let inside = repo.run(&["-C", "app", "explain", "code.rs", "--at", AT]);
	inside.expect_code(0);
	assert!(
		inside.stdout.contains("cited directly by 1 document"),
		"{}",
		inside.stdout
	);
	assert!(
		inside.stdout.contains("note  Project not searched: `..`"),
		"{}",
		inside.stdout
	);

	repo
		.run(&["explain", "src/a.rs", "--at", AT])
		.expect_code(2);

	let chain = chain();
	let guide = chain.run(&["explain", "docs/guide.md", "--at", AT]);
	guide.expect_code(0);
	let cited = guide.stdout.split("Cited by").nth(1).expect(&guide.stdout);
	assert!(cited.contains("docs/overview.md"), "{}", guide.stdout);
	assert!(
		cited.contains("declared as /docs/guide.md"),
		"{}",
		guide.stdout
	);
	let overview = chain.run(&["explain", "docs/overview.md", "--at", AT]);
	assert!(
		overview
			.stdout
			.contains("no document in the searched projects cites it"),
		"{}",
		overview.stdout
	);
}

/// In a `pre-commit` hook of `git commit -a`, `--staged` reads the commit's
/// temporary index, as every other command does there.
#[test]
fn staged_files_in_a_pre_commit_hook_are_the_commits() {
	let repo = chain();
	let report = repo.outer().join("impact.json");
	let hook = repo.path().join(".git/hooks/pre-commit");
	fs::create_dir_all(hook.parent().unwrap()).unwrap();
	let binary = crate::support::BINARY.replace('\\', "/");
	fs::write(
		&hook,
		format!(
			"#!/bin/sh\n\"{binary}\" impact --staged --format json > \"{}\"\n",
			report.to_str().unwrap().replace('\\', "/")
		),
	)
	.unwrap();
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt as _;
		fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
	}
	repo.write("src/a.rs", "fn a() { changed() }\n");
	repo
		.git_at(
			repo.path(),
			&["commit", "--quiet", "-a", "-m", "change"],
			&[],
		)
		.expect_code(0);
	let json: Value =
		serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
	assert_eq!(json["inputs"][0]["path"], "src/a.rs", "{json}");
	assert_eq!(json["documents"][0]["document"], "docs/guide.md", "{json}");
}

/// A remote document of the nested project is written relative to it, and a
/// document of the enclosing project reached through a nested document names
/// that document relative to its own project.
#[test]
fn citations_cross_projects_in_both_directions() {
	let repo = nested();
	repo
		.run(&[
			"-C",
			"app",
			"track",
			"abstract:clip",
			"--remote",
			"crew",
			"--source",
			"/code.rs",
			"--yes",
		])
		.expect_code(0);
	repo.write("docs/overview.md", "# Overview\n");
	repo
		.run(&[
			"track",
			"docs/overview.md",
			"--source",
			"/app/guide.md",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	let json = repo
		.run(&["impact", "app/code.rs", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(
		documents(&json),
		[
			entry(".", "docs/guide.md", 1),
			entry(".", "abstract:video", 1),
			entry("app", "guide.md", 1),
			entry("app", "abstract:clip", 1),
			entry(".", "docs/overview.md", 2),
		]
	);
	let clip = &json["documents"][3];
	assert_eq!(clip["owner"], "crew");
	assert_eq!(clip["declared-in"], ".source-sentry/remotes/crew.lock");
	assert_eq!(clip["reached"]["matches"][0]["path"], "code.rs");
	let overview = &json["documents"][4];
	assert_eq!(overview["reached"]["kind"], "via");
	assert_eq!(overview["reached"]["document"], "app/guide.md");

	// `explain --rev` reads the commit's declarations.
	let before =
		repo.run(&["explain", "app/guide.md", "--rev", "HEAD~1", "--at", AT]);
	before.expect_code(0);
	let cited = before
		.stdout
		.split("Cited by")
		.nth(1)
		.expect(&before.stdout);
	assert!(
		cited.contains("no document in the searched projects"),
		"{}",
		before.stdout
	);
	let after = repo.run(&["explain", "app/guide.md", "--at", AT]);
	let cited = after.stdout.split("Cited by").nth(1).expect(&after.stdout);
	assert!(cited.contains("docs/overview.md"), "{}", after.stdout);
}

/// A name that nothing tracks or cites exits 2, even when an unreadable
/// lockfile may hide a document citing it, which the message names.
#[test]
fn an_uncited_name_exits_2_and_names_what_may_hide_a_citation() {
	let repo = nested();
	repo.write("app/source-sentry.lock", "{ not json");
	let run = repo.run(&["explain", "src/a.rs", "--at", AT]);
	run.expect_code(2);
	assert!(
		run.stderr.contains("no document cites it"),
		"{}",
		run.stderr
	);
	assert!(run.stderr.contains("invalid-lockfile"), "{}", run.stderr);
}

/// Before the first commit, every file in the index is staged, and
/// untracked files count as changed.
#[test]
fn changed_and_staged_files_before_the_first_commit() {
	let repo = TestRepo::init();
	fs::write(repo.path().join("untracked.txt"), "new\n").unwrap();
	let changed = repo
		.run(&["impact", "--changed", "--format", "json"])
		.expect_code(0)
		.json();
	let paths = |json: &Value| -> Vec<String> {
		json["inputs"]
			.as_array()
			.unwrap()
			.iter()
			.map(|input| input["path"].as_str().unwrap().to_owned())
			.collect()
	};
	assert_eq!(
		paths(&changed),
		["docs/guide.md", "src/a.rs", "untracked.txt"]
	);
	let staged = repo
		.run(&["impact", "--staged", "--format", "json"])
		.expect_code(0)
		.json();
	assert_eq!(paths(&staged), ["docs/guide.md", "src/a.rs"]);
}

/// A config that cannot be loaded, with an unknown setting.
const INVALID_CONFIG: &str = "version: 1\nunknown-key: 1\n";

/// A project inside the search whose configs cannot be loaded was not
/// searched: the notes and the JSON say so, even with no project outside
/// the search, and the query still exits 3.
#[test]
fn a_project_whose_configs_fail_to_load_was_not_searched() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/source-sentry.yaml", INVALID_CONFIG);
	repo.commit_at("2026-10-01T10:00:00Z");
	let json = repo
		.run(&["impact", "src/a.rs", "--format", "json"])
		.expect_code(3)
		.json();
	assert_eq!(json["inputs"][0]["searched"], false, "{json}");
	assert_eq!(json["not-searched"], Value::Array(vec![".".into()]));
	assert_eq!(json["diagnostics"][0]["code"], "invalid-config");
	let run = repo.run(&["impact", "src/a.rs"]);
	run.expect_code(3);
	assert!(!run.stdout.contains("No document cites"), "{}", run.stdout);
	assert!(!run.stdout.contains("No citation found"), "{}", run.stdout);
	assert!(
		run.stdout.contains(
			"note  Project not searched because its configs could not be \
			 loaded: `.`. The errors are listed below."
		),
		"{}",
		run.stdout
	);
	assert!(
		run.stdout.contains(
			"note  `src/a.rs` lies in project `.`, which was not searched."
		),
		"{}",
		run.stdout
	);

	// A nested project that fails is not searched; the others are.
	let repo = nested();
	repo.write("app/.source-sentry/source-sentry.yaml", INVALID_CONFIG);
	repo.commit_at("2026-10-02T10:00:00Z");
	let json = repo
		.run(&["impact", "app/code.rs", "src/a.rs", "--format", "json"])
		.expect_code(3)
		.json();
	assert_eq!(json["not-searched"], Value::Array(vec!["app".into()]));
	assert_eq!(json["inputs"][0]["path"], "app/code.rs");
	assert_eq!(json["inputs"][0]["searched"], false);
	assert_eq!(json["inputs"][1]["searched"], true);
	// `explain`'s "Cited by" note agrees. Its subject lies in the enclosing
	// project, since `explain` refuses a subject whose own configs fail.
	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(3);
	let cited = explain
		.stdout
		.split("Cited by")
		.nth(1)
		.expect(&explain.stdout);
	assert!(
		cited.contains(
			"note  Project not searched because its configs could not be \
			 loaded: `app`. The errors are listed below."
		),
		"{}",
		explain.stdout
	);
}

/// Every project that was not searched is named, however many there are.
#[test]
fn every_unsearched_project_is_named() {
	let repo = nested();
	for number in 1..=10 {
		repo.write(
			&format!("p{number:02}/.source-sentry/source-sentry.yaml"),
			"version: 1\n",
		);
	}
	repo.commit_at("2026-10-02T10:00:00Z");
	let impact = repo.run(&["-C", "app", "impact", "code.rs"]);
	impact.expect_code(0);
	let explain = repo.run(&["-C", "app", "explain", "code.rs", "--at", AT]);
	explain.expect_code(0);
	for run in [&impact, &explain] {
		assert!(run.stdout.contains("`../p09`, `../p10`"), "{}", run.stdout);
		assert!(!run.stdout.contains("more"), "{}", run.stdout);
	}
}

/// A config error names every file relative to where the command runs, as
/// `check` does, in `impact`, quiet or not, and in `explain`; the JSON
/// diagnostic keeps its shape.
#[test]
fn config_errors_name_files_from_where_the_command_runs() {
	let repo = nested();
	repo.write("app/.source-sentry/source-sentry.yaml", INVALID_CONFIG);
	repo.commit_at("2026-10-02T10:00:00Z");
	let check = repo.run(&["-C", "app", "check", "--at", AT]);
	check.expect_code(3);
	let expected = "invalid-config  .source-sentry/source-sentry.yaml:2:1: \
	                `unknown-key`: unknown setting `unknown-key`";
	assert!(
		check
			.stderr
			.contains(".source-sentry/source-sentry.yaml:2:1: `unknown-key`"),
		"{}",
		check.stderr
	);
	let impact = repo.run(&["-C", "app", "impact", "code.rs"]);
	impact.expect_code(3);
	assert!(impact.stdout.contains(expected), "{}", impact.stdout);
	assert!(
		!impact.stdout.contains("app/.source-sentry"),
		"{}",
		impact.stdout
	);
	let quiet = repo.run(&["--quiet", "-C", "app", "impact", "code.rs"]);
	quiet.expect_code(3);
	assert!(quiet.stderr.contains(expected), "{}", quiet.stderr);
	assert!(
		!quiet.stderr.contains("app/.source-sentry"),
		"{}",
		quiet.stderr
	);
	let json = repo
		.run(&["-C", "app", "impact", "code.rs", "--format", "json"])
		.expect_code(3)
		.json();
	let diagnostic = &json["diagnostics"][0];
	assert_eq!(diagnostic["code"], "invalid-config");
	assert_eq!(diagnostic["location"]["project"], "app");
	assert_eq!(
		diagnostic["location"]["file"],
		".source-sentry/source-sentry.yaml"
	);

	// From `docs/`, in the enclosing project, the nested config is `../app/…`.
	let explain = repo.run(&["-C", "docs", "explain", "guide.md", "--at", AT]);
	explain.expect_code(3);
	let cited = explain
		.stdout
		.split("Cited by")
		.nth(1)
		.expect(&explain.stdout);
	assert!(
		cited.contains(
			"invalid-config  ../app/.source-sentry/source-sentry.yaml:2:1: \
			 `unknown-key`"
		),
		"{}",
		explain.stdout
	);
	assert!(!cited.contains(" app/.source-sentry"), "{}", explain.stdout);
}

/// A remote identity tracked in two searched projects, a double claim that
/// `check` reports, is listed once for each, with that project's settings.
#[test]
fn a_remote_identity_of_two_projects_is_listed_for_each() {
	let repo = nested();
	repo
		.run(&[
			"track",
			"abstract:shared",
			"--remote",
			"team",
			"--source",
			":/app/code.rs",
			"--yes",
		])
		.expect_code(0);
	let lockfile = repo.read(".source-sentry/remotes/team.lock");
	repo.write("app/.source-sentry/remotes/team.lock", &lockfile);
	repo.commit_at("2026-10-02T10:00:00Z");
	let json = repo
		.run(&["impact", "app/code.rs", "--format", "json"])
		.expect_code(0)
		.json();
	let shared: Vec<(String, String, u64)> = documents(&json)
		.into_iter()
		.filter(|(_, document, _)| document == "abstract:shared")
		.collect();
	assert_eq!(
		shared,
		[
			entry(".", "abstract:shared", 1),
			entry("app", "abstract:shared", 1)
		]
	);
}

/// `explain --rev` decides whether its argument names a file in the commit
/// it explains: a source that the commit cites, and that is a directory in
/// the working tree today, is explained as a source, and a path that is a
/// directory in the commit is refused, whatever the working tree holds.
#[test]
fn explain_rev_looks_up_a_file_in_the_commit_it_explains() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	let file = repo.path().join("src/a.rs");
	fs::remove_file(&file).unwrap();
	fs::create_dir(&file).unwrap();
	fs::write(file.join("child.txt"), "child\n").unwrap();
	repo.commit_at("2026-10-02T10:00:00Z");

	let before =
		repo.run(&["explain", "src/a.rs", "--rev", "HEAD~1", "--at", AT]);
	before.expect_code(0);
	assert!(
		before
			.stdout
			.contains("File  a source, cited directly by 1 document"),
		"{}",
		before.stdout
	);
	let cited = before
		.stdout
		.split("Cited by")
		.nth(1)
		.expect(&before.stdout);
	assert!(cited.contains("docs/guide.md"), "{}", before.stdout);
	assert!(cited.contains("declared as /src/a.rs"), "{}", before.stdout);

	// Without `--rev`, the working tree holds a directory there.
	let today = repo.run(&["explain", "src/a.rs", "--at", AT]);
	today.expect_code(2);
	assert!(
		today
			.stderr
			.contains("nothing named `src/a.rs` was evaluated"),
		"{}",
		today.stderr
	);

	// A file on disk again, but still a directory in the commit explained.
	fs::remove_dir_all(&file).unwrap();
	fs::write(&file, "fn a() {}\n").unwrap();
	let head = repo.run(&["explain", "src/a.rs", "--rev", "HEAD", "--at", AT]);
	head.expect_code(2);
	assert!(
		head
			.stderr
			.contains("nothing named `src/a.rs` was evaluated"),
		"{}",
		head.stderr
	);
}

/// In the working tree, `explain` and `impact` take the same view of what a
/// directory is, git's: a submodule, which git tracks as one entry, is a
/// file to both, though the disk holds a directory there.
#[test]
fn explain_and_impact_agree_that_a_submodule_is_no_directory() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	repo.write(
		"docs/guide.md",
		"---
source-sentry:
  sources:
    - path: /vendor/lib
---
# Guide
",
	);
	repo.commit_at("2026-10-03T10:00:00Z");

	let impact = repo.run(&["impact", "vendor/lib"]);
	assert!(impact.stdout.contains("docs/guide.md"), "{}", impact.stdout);
	let explain = repo.run(&["explain", "vendor/lib", "--at", AT]);
	assert_eq!(
		explain.code, impact.code,
		"{}{}",
		explain.stdout, explain.stderr
	);
	let cited = explain
		.stdout
		.split("Cited by")
		.nth(1)
		.expect(&explain.stdout);
	assert!(cited.contains("docs/guide.md"), "{}", explain.stdout);
}

/// The `impact` command that `explain --rev` prints reads the same commit,
/// with the revision quoted for the shell, and lists the documents that
/// cite the file there, in a source's explanation and in a document's.
#[test]
fn the_impact_command_that_explain_prints_keeps_the_revision() {
	let repo = TestRepo::init();
	repo.write("docs/overview.md", "# Overview\n");
	for (document, source) in [
		("docs/guide.md", "/src/a.rs"),
		("docs/overview.md", "/docs/guide.md"),
	] {
		repo
			.run(&["track", document, "--source", source, "--yes"])
			.expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["untrack", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");

	let command = "source-sentry impact src/a.rs --rev 'HEAD~1'";
	let source =
		repo.run(&["explain", "src/a.rs", "--rev", "HEAD~1", "--at", AT]);
	source.expect_code(0);
	assert!(
		source.stdout.contains(&format!("`{command}` also lists")),
		"{}",
		source.stdout
	);
	let run = repo.run_shell_in(".", command);
	run.expect_code(0);
	assert!(
		run.stdout.contains("direct  docs/guide.md"),
		"{}",
		run.stdout
	);
	assert!(
		run.stdout.contains("via     docs/overview.md"),
		"{}",
		run.stdout
	);

	let document =
		repo.run(&["explain", "docs/guide.md", "--rev", "HEAD~1", "--at", AT]);
	document.expect_code(0);
	assert!(
		document.stdout.contains(
			"`source-sentry impact docs/guide.md --rev 'HEAD~1'` also lists"
		),
		"{}",
		document.stdout
	);

	// `-C` is carried as well, and the command runs where it was printed.
	let outside = "source-sentry -C repo impact src/a.rs --rev 'HEAD~1'";
	let from_outer = repo.run_at(
		repo.outer(),
		&[
			"-C", "repo", "explain", "src/a.rs", "--rev", "HEAD~1", "--at", AT,
		],
		&[],
	);
	from_outer.expect_code(0);
	assert!(
		from_outer
			.stdout
			.contains(&format!("`{outside}` also lists")),
		"{}",
		from_outer.stdout
	);
	let run = repo.run_shell_at(repo.outer(), outside, &[]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("via     docs/overview.md"),
		"{}",
		run.stdout
	);

	// Without `--rev`, the command reads the working tree, as `explain` did.
	let today = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	today.expect_code(0);
	assert!(
		today
			.stdout
			.contains("`source-sentry impact docs/guide.md` also lists"),
		"{}",
		today.stdout
	);
}
