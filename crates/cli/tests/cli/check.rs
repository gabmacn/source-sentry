//! `check`: exit codes under both thresholds, contexts, `--at`, `--rev` and
//! the JSON report.

use serde_json::json;

use crate::support::{AT, TestRepo, document, keys};

#[test]
fn an_unknown_lockfile_field_is_reported_even_when_its_value_is_an_array() {
	let repo = TestRepo::init();
	repo.write(
		"docs/source-sentry.lock",
		r#"{"\u0073chema":1,"retired":{},"documents":{"guide.md":{"owmers":["Doc Team"]}}}"#,
	);

	let run = repo.run(&["check", "--fail-on", "fail", "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	assert_eq!(report["exit-code"], 3);
	assert_eq!(
		report["gates"],
		json!({"continue": "fail", "report": "fail"})
	);
	assert_eq!(report["summary"]["outcomes"]["fail"], 0);
	let diagnostic = &report["diagnostics"][0];
	assert_eq!(diagnostic["code"], "invalid-lockfile");
	assert_eq!(
		diagnostic["location"]["field"],
		r#"documents["guide.md"].owmers"#
	);
	let message = diagnostic["message"].as_str().unwrap();
	assert!(message.contains("unknown field `owmers`"), "{message}");
}

/// A repository config with a `privacy` class and a `production` context
/// that blocks privacy documents.
const PRODUCTION: &str = "\
version: 1
define:
  classes:
    privacy: {}
  contexts:
    production:
      fallback: warn
      rules:
        - facts: ['missed']
          outcome: notice
        - classes: ['privacy']
          facts: ['stale', 'overdue', 'unattested', 'timing-unknown', 'upstream-stale']
          outcome: fail
";

/// The exit codes of the report gate and the continue gate.
fn gates(repo: &TestRepo, extra: &[&str]) -> (i32, i32) {
	let run = |threshold: &str| {
		let mut args = vec!["check", "--at", AT, "--fail-on", threshold];
		args.extend_from_slice(extra);
		repo.run(&args).code
	};
	(run("warn"), run("fail"))
}

#[test]
fn a_fresh_document_passes_both_gates() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	assert_eq!(gates(&repo, &[]), (0, 0));
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(0);
	assert!(run.stdout.contains("1 passing · exit 0"), "{}", run.stdout);
}

#[test]
fn a_missing_source_is_shown_under_its_unjudged_document() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["rm", "--quiet", "src/a.rs"]);
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	let lines: Vec<&str> = run.stdout.lines().collect();
	let page = lines
		.iter()
		.position(|line| {
			line.starts_with("docs/guide.md") && line.ends_with("not judged")
		})
		.unwrap_or_else(|| panic!("the unjudged page is listed:\n{}", run.stdout));
	assert!(
		lines[page + 1].contains("missing-source"),
		"the error follows the page:\n{}",
		run.stdout
	);
	assert_eq!(
		run.stdout.matches("missing-source").count(),
		1,
		"{}",
		run.stdout
	);
}

/// A deleted document that was not sealed is not judged, in human and JSON
/// output, and counts among no outcomes. `explain` agrees.
#[test]
fn a_deleted_document_is_not_judged() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["rm", "--quiet", "docs/guide.md"]);

	let human = repo.run(&["check", "--at", AT]);
	human.expect_code(3);
	assert!(
		human
			.stdout
			.lines()
			.any(|line| line.starts_with("docs/guide.md")
				&& line.ends_with("not judged")),
		"{}",
		human.stdout
	);
	assert!(
		human
			.stdout
			.contains("0 passing · 1 configuration error · exit 3"),
		"{}",
		human.stdout
	);

	let json = repo.run(&["check", "--at", AT, "--format", "json"]);
	json.expect_code(3);
	let report = json.json();
	assert_eq!(report["summary"]["outcomes"]["pass"], 0);
	let guide = document(&report, "docs/guide.md");
	assert_eq!(guide["facts"], json!([]));
	assert_eq!(guide["outcome"], json!(null));
	assert_eq!(guide["judgement"], json!(null));

	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(3);
	assert!(explain.stdout.contains("not judged"), "{}", explain.stdout);
	assert!(
		explain.stdout.contains("missing-document"),
		"{}",
		explain.stdout
	);
}

/// A deleted document has nothing to review, so neither its deadline nor the
/// changes and dates behind it are shown, whether or not it was ever
/// reviewed.
#[test]
fn a_deleted_document_has_no_deadline() {
	let repo = TestRepo::init();
	repo.write("docs/new.md", "# New\n");
	repo.reviewed_guide();
	repo
		.run(&["track", "docs/new.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.write("src/a.rs", "fn changed() {}\n");
	repo.commit_at("2026-10-03T10:00:00Z");

	let shown = repo.run(&["check", "--at", AT]).stdout;
	assert!(shown.contains("src/a.rs changed in"), "{shown}");
	repo.git(&["rm", "--quiet", "docs/guide.md", "docs/new.md"]);
	repo.commit_at("2026-10-04T10:00:00Z");

	let human = repo.run(&["check", "--at", AT]);
	human.expect_code(3);
	assert_eq!(
		human.stdout.matches("not judged").count(),
		2,
		"{}",
		human.stdout
	);
	assert!(!human.stdout.contains("src/a.rs"), "{}", human.stdout);

	let report = repo
		.run(&["check", "--at", AT, "--format", "json"])
		.expect_code(3)
		.json();
	for file in ["docs/guide.md", "docs/new.md"] {
		let subject = document(&report, file);
		assert_eq!(subject["deadline"], json!(null), "{subject:#}");
		assert_eq!(subject.get("unattested"), None, "{subject:#}");
		assert_eq!(subject["sources"][0]["clock"], json!(null), "{subject:#}");

		let explain = repo.run(&["explain", file, "--at", AT]);
		explain.expect_code(3);
		assert!(
			explain.stdout.contains("none: no clock runs"),
			"{}",
			explain.stdout
		);
		assert!(
			!explain.stdout.contains("counted from"),
			"{}",
			explain.stdout
		);
	}
}

#[test]
fn downstream_details_name_a_due_document_through_an_unjudged_citation() {
	let repo = TestRepo::init();
	repo.write("docs/relay.md", "# Relay\n");
	repo.write("docs/upstream.md", "# Upstream\n");
	repo.write("src/removed.rs", "fn removed() {}\n");
	for (document, sources) in [
		("docs/upstream.md", &["/src/a.rs"][..]),
		(
			"docs/relay.md",
			&["/docs/upstream.md", "/src/removed.rs"][..],
		),
		("docs/guide.md", &["/docs/relay.md"][..]),
	] {
		let mut args = vec!["track", document, "--grace", "5", "--yes"];
		for source in sources {
			args.extend(["--source", source]);
		}
		repo.run(&args).expect_code(0);
		repo.run(&["attest", document, "--yes"]).expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["rm", "--quiet", "src/removed.rs"]);
	repo.write("src/a.rs", "fn changed() {}\n");
	repo.commit_at("2026-10-02T10:00:00Z");

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	assert!(
		run
			.stdout
			.lines()
			.any(|line| line.starts_with("docs/relay.md")
				&& line.ends_with("not judged")),
		"{}",
		run.stdout,
	);
	assert!(
		run.stdout.contains("its source docs/relay.md waits on docs/upstream.md, which is due (review by 2026-10-07 UTC)"),
		"{}",
		run.stdout,
	);
}

#[test]
fn files_outside_the_index_are_named_without_changing_the_exit() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	// Written without `git add`, unlike `TestRepo::write`.
	for (path, contents) in [
		("docs/new.md", "# New\n"),
		(".source-sentry/presets/team.yaml", "classes: []\n"),
		(
			".source-sentry/remotes/team.lock",
			r#"{"schema":1,"documents":{},"retired":{}}"#,
		),
		("project/.source-sentry/source-sentry.yaml", "version: 1\n"),
		(".source-sentry/notes.txt", "reserved but unused\n"),
		(
			"docs/.source-sentry/remotes/nested.lock",
			"wrong placement\n",
		),
		("notes.txt", "not in a root\n"),
	] {
		let full = repo.path().join(path);
		std::fs::create_dir_all(full.parent().unwrap()).unwrap();
		std::fs::write(full, contents).unwrap();
	}

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(0);
	assert!(
		run
			.stdout
			.contains("4 files would count but are outside git's index"),
		"{}",
		run.stdout
	);
	assert!(
		run.stdout.contains("docs/new.md  a document"),
		"{}",
		run.stdout
	);
	assert!(
		run
			.stdout
			.contains(".source-sentry/presets/team.yaml  Source Sentry's own file"),
		"{}",
		run.stdout
	);
	assert!(!run.stdout.contains("notes.txt"), "{}", run.stdout);
	assert!(!run.stdout.contains("nested.lock"), "{}", run.stdout);
	assert!(
		run
			.stdout
			.contains(".source-sentry/remotes/team.lock  Source Sentry's own file"),
		"{}",
		run.stdout
	);
	assert!(
		run.stdout.contains(
			"project/.source-sentry/source-sentry.yaml  Source Sentry's own file"
		),
		"{}",
		run.stdout
	);

	let committed = repo.run(&["check", "--at", AT, "--rev", "HEAD"]);
	committed.expect_code(0);
	assert!(
		!committed.stdout.contains("outside git's index"),
		"{}",
		committed.stdout
	);
}

#[test]
fn the_outside_index_note_includes_on_file_declarations_outside_roots() {
	let repo = TestRepo::init();
	repo.write("docs/source-sentry.yaml", "root: true\n");
	repo.reviewed_guide();
	std::fs::write(
		repo.path().join("guide.md"),
		"---\nsource-sentry: {}\n---\n# Guide\n",
	)
	.unwrap();
	std::fs::write(repo.path().join("plain.md"), "# Plain\n").unwrap();

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(0);
	assert!(
		run.stdout.contains("guide.md  a document"),
		"{}",
		run.stdout
	);
	assert!(!run.stdout.contains("plain.md"), "{}", run.stdout);

	repo.git(&["add", "guide.md"]);
	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(1);
	assert_eq!(document(&run.json(), "guide.md")["mode"], "on-file");
}

/// Checks a hand-written declaration against both the working tree and the
/// committed tree, without relying on `track` to accept the source.
fn assert_populated_submodule_source(source: &str, code: &str, message: &str) {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	repo.write(
		"docs/guide.md",
		&format!(
			"---\nsource-sentry:\n  sources:\n    - path: /{source}\n---\n# Guide\n"
		),
	);
	repo.commit_at("2026-10-03T10:00:00Z");

	for revision in [&[][..], &["--rev", "HEAD"][..]] {
		let mut args = vec!["check", "--at", AT, "--format", "json"];
		args.extend_from_slice(revision);
		let run = repo.run(&args);
		run.expect_code(3);
		let report = run.json();
		assert_eq!(report["exit-code"], 3, "{report:#}");
		let diagnostics = report["diagnostics"].as_array().unwrap();
		assert_eq!(diagnostics.len(), 1, "{report:#}");
		let diagnostic = &diagnostics[0];
		assert_eq!(diagnostic["code"], code, "{report:#}");
		assert_eq!(diagnostic["severity"], "configuration-error");
		assert_eq!(diagnostic["location"]["file"], "docs/guide.md");
		assert_eq!(
			diagnostic["location"]["field"],
			"source-sentry.sources[0].path"
		);
		assert!(
			diagnostic["message"].as_str().unwrap().contains(message),
			"{diagnostic:#}"
		);
		assert!(
			diagnostic["message"].as_str().unwrap().contains(source),
			"{diagnostic:#}"
		);
	}

	let human = repo.run(&["check", "--at", AT]);
	human.expect_code(3);
	assert!(human.stdout.contains(code), "{}", human.stdout);
	assert!(human.stdout.contains(source), "{}", human.stdout);
}

#[test]
fn a_populated_submodule_source_is_a_configuration_error() {
	assert_populated_submodule_source(
		"vendor/lib",
		"submodule",
		"is a submodule, which Source Sentry does not support",
	);
}

#[test]
fn a_file_inside_a_populated_submodule_is_a_missing_source() {
	assert_populated_submodule_source(
		"vendor/lib/README.md",
		"missing-source",
		"is not tracked in this snapshot",
	);
}

#[test]
fn invalid_configs_still_give_a_json_report() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nclasses: [missing]\n",
	);
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	assert_eq!(report["exit-code"], 3, "{report}");
	assert_eq!(report["subjects"], json!([]), "{report}");
	assert!(report["context"].is_null(), "{report}");
	let diagnostics = report["diagnostics"].as_array().unwrap();
	assert_eq!(diagnostics.len(), 1, "{report}");
	assert_eq!(diagnostics[0]["code"], "invalid-config");
	assert_eq!(diagnostics[0]["severity"], "configuration-error");
	assert_eq!(
		diagnostics[0]["location"]["file"],
		".source-sentry/source-sentry.yaml"
	);

	let human = repo.run(&["check", "--at", AT]);
	human.expect_code(3);
	assert!(
		human.stderr.contains("the configs are invalid"),
		"{}",
		human.stderr
	);
}

#[test]
fn invalid_tagged_nulls_report_their_field_in_each_yaml_file_kind() {
	const CONFIG: &str = ".source-sentry/source-sentry.yaml";
	let bad_schedule = "schedule: {cadence: !!null 'other'}";
	for (file, yaml, code, field, line) in [
		(
			CONFIG,
			format!("version: 1\n{bad_schedule}\n"),
			"invalid-config",
			"schedule.cadence",
			2,
		),
		(
			".source-sentry/presets/shared.yaml",
			format!("{bad_schedule}\n"),
			"invalid-config",
			"schedule.cadence",
			1,
		),
		(
			"docs/guide.md",
			format!(
				"---\nforeign: !!null 'ignored'\nsource-sentry:\n  {bad_schedule}\n---\n# Guide\n"
			),
			"invalid-declaration",
			"source-sentry.schedule.cadence",
			4,
		),
	] {
		let repo = TestRepo::init();
		if file.starts_with(".source-sentry/presets/") {
			repo.write(CONFIG, "version: 1\nimports: [shared]\n");
		}
		repo.write(file, &yaml);
		repo.commit_at("2026-10-01T10:00:00Z");

		let args = [
			"check",
			"--no-cache",
			"--fail-on",
			"fail",
			"--format",
			"json",
		];
		let run = repo.run(&args);
		run.expect_code(3);
		let report = run.json();
		let diagnostic = &report["diagnostics"][0];
		assert_eq!(diagnostic["code"], code, "{report:#}");
		assert_eq!(diagnostic["location"]["file"], file, "{report:#}");
		assert_eq!(diagnostic["location"]["field"], field, "{report:#}");
		assert_eq!(diagnostic["location"]["line"], line, "{report:#}");
		let message = diagnostic["message"].as_str().unwrap();
		assert!(message.contains("invalid value for `!!null`"), "{message}");

		repo.write(file, &yaml.replace("!!null 'other'", "!!null '~'"));
		repo.run(&args).expect_code(0);
	}
}

/// The diagnostic of a nested config that cannot be loaded names the config
/// once, in its location, relative to the project, and its message says
/// what is wrong without repeating the config's repository path.
#[test]
fn an_invalid_nested_config_is_named_once_relative_to_its_project() {
	let repo = TestRepo::init();
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1
unknown-key: 1
",
	);
	repo.write(
		"app/code.rs",
		"fn main() {}
",
	);
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run_in("app", &["check", "--at", AT, "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	let diagnostics = report["diagnostics"].as_array().unwrap();
	assert_eq!(diagnostics.len(), 1, "{report:#}");
	let diagnostic = &diagnostics[0];
	assert_eq!(diagnostic["code"], "invalid-config", "{report:#}");
	assert_eq!(
		diagnostic["location"]["file"],
		".source-sentry/source-sentry.yaml"
	);
	let message = diagnostic["message"].as_str().unwrap();
	assert!(message.starts_with("`unknown-key`: "), "{message}");
	assert!(!message.contains("source-sentry.yaml"), "{message}");
}

/// A config that cannot be loaded in a project that a source leads into is
/// reported by human `check` with its path once, in the location.
#[test]
fn human_check_names_an_invalid_config_once() {
	let repo = TestRepo::init();
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1
unknown-key: 1
",
	);
	repo.write(
		"app/code.rs",
		"fn main() {}
",
	);
	repo.write(
		"docs/guide.md",
		"---
source-sentry:
  sources:
    - path: /app/code.rs
---
# Guide
",
	);
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	let line = run
		.stdout
		.lines()
		.find(|line| line.contains("invalid-config"))
		.unwrap_or_else(|| panic!("{}", run.stdout));
	assert_eq!(
		line
			.matches("app/.source-sentry/source-sentry.yaml")
			.count(),
		1,
		"{line}"
	);
	assert!(line.contains("unknown setting `unknown-key`"), "{line}");
}

/// Rule diagnostics locate the named field in both report formats.
fn assert_rule_field_locations(config: &str, expected: &[(&str, u64)]) {
	let repo = TestRepo::init();
	let file = ".source-sentry/source-sentry.yaml";
	repo.write(file, config);
	repo.commit_at("2026-10-01T10:00:00Z");
	for revision in [&[][..], &["--rev", "HEAD"][..]] {
		let mut args = vec!["check", "--at", AT, "--format", "json"];
		args.extend_from_slice(revision);
		let run = repo.run(&args);
		run.expect_code(3);
		let report = run.json();
		let diagnostics = report["diagnostics"].as_array().unwrap();
		assert_eq!(diagnostics.len(), expected.len(), "{report:#}");
		for (field, line) in expected {
			let diagnostic = diagnostics
				.iter()
				.find(|diagnostic| diagnostic["location"]["field"] == *field)
				.unwrap_or_else(|| panic!("no diagnostic for {field}: {report:#}"));
			assert_eq!(diagnostic["location"]["file"], file);
			assert_eq!(diagnostic["location"]["line"], *line, "{diagnostic:#}");
		}
	}
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	for (_, line) in expected {
		assert!(
			run.stderr.contains(&format!("{file}:{line}:")),
			"{}",
			run.stderr
		);
	}
}

/// Scoped rules retain each classes field, including later rules and flow YAML.
#[test]
fn scoped_rule_class_errors_point_at_their_classes_fields() {
	assert_rule_field_locations(
		"version: 1\ndefine: {}\nrules:\n  default:\n    - facts: [stale]\n      \
		 outcome: fail\n      classes:\n        - missing\n    - facts: [stale]\n      \
		 outcome: warn\n      classes: [other]\n    - {facts: [stale], classes: [last], outcome: warn}\n",
		&[
			("rules.default[0].classes", 7),
			("rules.default[1].classes", 11),
			("rules.default[2].classes", 12),
		],
	);
}

/// Context definitions retain the classes fields independently of rule starts.
#[test]
fn context_rule_class_errors_point_at_their_classes_fields() {
	assert_rule_field_locations(
		"version: 1\ndefine:\n  contexts:\n    production:\n      fallback: pass\n      \
		 rules:\n        - facts: [stale]\n          outcome: fail\n          classes:\n            \
		 - missing\n        - facts: [stale]\n          outcome: warn\n          classes: [other]\n",
		&[
			("define.contexts.production.rules[0].classes", 9),
			("define.contexts.production.rules[1].classes", 13),
		],
	);
}

/// Reordering a scoped rule does not move a facts error onto its classes.
#[test]
fn scoped_rule_fact_errors_point_at_their_facts_fields() {
	assert_rule_field_locations(
		"version: 1\nrules:\n  default:\n    - classes: []\n      outcome: fail\n      \
		 facts: [fresh]\n    - classes: []\n      outcome: fail\n      facts: []\n",
		&[("rules.default[0].facts", 6), ("rules.default[1].facts", 9)],
	);
}

/// A context rule's fresh-fact error also names its own facts field.
#[test]
fn context_rule_fact_errors_point_at_their_facts_fields() {
	assert_rule_field_locations(
		"version: 1\ndefine:\n  contexts:\n    production:\n      fallback: pass\n      \
		 rules:\n        - classes: []\n          outcome: fail\n          facts: [fresh]\n",
		&[("define.contexts.production.rules[0].facts", 9)],
	);
}

#[test]
fn a_context_rule_points_at_its_own_line() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  contexts:\n    default:\n      fallback: pass\n      \
		 rules:\n        - facts: [unclaimed]\n          outcome: notice\n        \
		 - facts: [unclaimed]\n          outcome: fail\n",
	);
	repo.write("docs/source-sentry.yaml", "root: true\n");
	repo.commit_at("2026-10-01T10:00:00Z");

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let judgement =
		&document_or_unclaimed(&report, "docs/guide.md")["judgement"][0];
	assert_eq!(judgement["rule"]["outcome"], "fail", "{judgement}");
	assert_eq!(judgement["rule"]["origin"]["line"], 9, "{judgement}");
}

/// The subject of `path`, whatever its kind.
fn document_or_unclaimed<'a>(
	report: &'a serde_json::Value,
	path: &str,
) -> &'a serde_json::Value {
	report["subjects"]
		.as_array()
		.unwrap()
		.iter()
		.find(|subject| subject["document"] == path || subject["path"] == path)
		.unwrap_or_else(|| panic!("no subject {path} in {report}"))
}

#[test]
fn a_stale_document_warns_and_passes_the_continue_gate() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	assert_eq!(gates(&repo, &[]), (1, 0));
	let run = repo.run(&["check", "--at", AT]);
	assert!(run.stdout.contains("warn  docs/guide.md"), "{}", run.stdout);
	// Without a schedule it is overdue at once, which says it is stale too.
	assert!(
		run.stdout.contains("overdue (since 2026-10-20 UTC)"),
		"{}",
		run.stdout
	);
	assert!(
		run.stdout.contains("src/a.rs changed in"),
		"the changed source is named: {}",
		run.stdout
	);
}

/// A pattern that was never reviewed keeps the document stale after its only
/// file is deleted. `attest` refuses the pattern, and removing it, as the
/// report advises, clears the document.
#[test]
fn deleting_the_only_match_of_a_never_reviewed_pattern_is_not_fresh() {
	let repo = TestRepo::init();
	repo.write("data.dat", "data\n");
	repo.write("extra/pending.dat", "pending\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"data.dat",
			"--pattern",
			"/extra/*.dat",
			"--yes",
		])
		.expect_code(0);
	repo
		.run(&["attest", "docs/guide.md", "--source", "/data.dat", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo.git(&["rm", "extra/pending.dat"]);
	repo.commit_at("2026-10-03T10:00:00Z");

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(1);
	for text in [
		"overdue (since 2026-10-02 UTC)",
		"/extra/*.dat matches no file and was never attested, declared in ",
		"counted from 2026-10-02 UTC",
		"warning  empty-pattern",
		"was never attested, and `attest` refuses it. Correct the pattern, or \
		 remove it with `untrack`",
	] {
		assert!(check.stdout.contains(text), "{text}:\n{}", check.stdout);
	}

	let json = repo.run(&["check", "--format", "json", "--at", AT]);
	json.expect_code(1);
	let report = json.json();
	let guide = document(&report, "docs/guide.md");
	assert_eq!(guide["facts"], json!(["stale", "due", "overdue"]));
	assert_eq!(guide["sources"][0]["state"], "fresh");
	assert_eq!(guide["deadline"]["due-from"], "2026-10-02T10:00:00Z");

	// The warning tells a reader of the JSON report what is stale.
	let diagnostic = &report["diagnostics"][0];
	assert_eq!(diagnostic["code"], "empty-pattern");
	assert_eq!(diagnostic["severity"], "warning");
	assert!(
		diagnostic["message"]
			.as_str()
			.unwrap()
			.contains("was never attested"),
		"{diagnostic}"
	);

	let explain = repo.run(&["explain", "docs/guide.md", "--at", AT]);
	explain.expect_code(0);
	assert!(
		explain.stdout.contains(
			"/extra/*.dat  matches no file, never attested\n      declared in "
		),
		"{}",
		explain.stdout
	);

	let refused = repo.run(&["attest", "docs/guide.md", "--yes"]);
	refused.expect_code(2);
	assert_eq!(
		refused.stderr,
		"error: the pattern `/extra/*.dat` of `docs/guide.md` matches no tracked \
		 file and was never attested, so it has nothing to review. Correct the \
		 pattern, add its files to git, or remove it with `untrack`\n"
	);
	repo
		.run(&[
			"untrack",
			"docs/guide.md",
			"--pattern",
			"/extra/*.dat",
			"--yes",
		])
		.expect_code(0);
	repo.run(&["check", "--at", AT]).expect_code(0);
}

#[test]
fn an_unattested_document_warns() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	assert_eq!(gates(&repo, &[]), (1, 0));
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let guide = document(&report, "docs/guide.md");
	assert!(
		guide["facts"]
			.as_array()
			.unwrap()
			.contains(&json!("unattested"))
	);
	assert_eq!(
		guide["unattested"]["since"], "2026-10-01T10:00:00Z",
		"the declaration's clock starts at the commit that added it"
	);
}

/// A stale document becomes overdue once its grace
/// period has passed at the instant given by `--at`.
#[test]
fn overdue_is_measured_at_the_given_instant() {
	let repo = TestRepo::init();
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--grace",
			"7",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	let facts = |at: &str| {
		let report = repo.run(&["check", "--at", at, "--format", "json"]).json();
		let guide = document(&report, "docs/guide.md").clone();
		assert_eq!(guide["deadline"]["due"], "2026-10-27");
		assert_eq!(guide["deadline"]["overdue-from"], "2026-10-28T00:00:00Z");
		guide["facts"].clone()
	};
	assert_eq!(facts("2026-10-25T12:00:00Z"), json!(["stale"]));
	// Due from the first instant of its due day, and overdue after it.
	assert_eq!(facts("2026-10-27T00:00:00Z"), json!(["stale", "due"]));
	assert_eq!(
		facts("2026-10-28T00:00:00Z"),
		json!(["stale", "due", "overdue"])
	);
	assert_eq!(gates(&repo, &[]), (1, 0));
}

/// A source whose timing is unknown makes its document overdue at once,
/// but the deadline of its other source is called missed only once it has
/// passed. The JSON report keeps that deadline either way.
#[test]
fn unknown_timing_never_calls_a_future_deadline_missed() {
	let repo = TestRepo::init();
	repo.guide_with_unknown_timing();

	let check = |at: &str| {
		let human = repo.run(&["check", "--at", at]);
		human.expect_code(1);
		let report = repo.run(&["check", "--at", at, "--format", "json"]);
		report.expect_code(1);
		let guide = document(&report.json(), "docs/guide.md").clone();
		assert_eq!(
			guide["facts"],
			json!(["stale", "due", "overdue", "timing-unknown"])
		);
		assert_eq!(
			guide["deadline"],
			json!({
				"due": "2026-12-15",
				"due-from": "2026-12-15T00:00:00Z",
				"kind": "change",
				"overdue-from": "2026-12-16T00:00:00Z",
				"provisional": false,
			})
		);
		human.stdout
	};

	let before = check("2026-11-16T12:00:00Z");
	assert!(
		before.contains("docs/guide.md  overdue, timing unknown\n"),
		"{before}"
	);
	assert!(!before.contains("missed"), "{before}");
	let after = check("2026-12-16T00:00:00Z");
	assert!(
		after.contains(
			"docs/guide.md  overdue (missed review by 2026-12-15 UTC), timing unknown\n"
		),
		"{after}"
	);
}

/// Each document keeps its own count and dated change. The shared
/// explanation appears once, and both detailed reports retain all paths.
#[test]
fn repeated_unknown_clocks_share_one_first_parent_explanation() {
	let repo = TestRepo::init();
	repo.guide_with_unknown_timing();
	let mut lock: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let guide = &mut lock["documents"]["docs/guide.md"];
	for path in ["src/c.rs", "src/d.rs"] {
		repo.write(path, "fn example() {}\n");
		let mut source = guide["sources"][1].clone();
		source["path"] = json!(format!("/{path}"));
		guide["sources"].as_array_mut().unwrap().push(source);
	}
	let copy = guide.clone();
	lock["documents"]["docs/other.md"] = copy;
	repo.write("docs/other.md", "# Other\n");
	repo.write("source-sentry.lock", &lock.to_string());
	repo.commit_at("2026-11-16T10:00:00Z");
	let at = "2026-11-16T12:00:00Z";
	let check = repo.run(&["check", "--at", at]);
	check.expect_code(1);
	let text = check.stdout;
	assert_eq!(text.matches("first-parent history").count(), 1, "{text}");
	assert_eq!(text.matches("src/a.rs changed in").count(), 2, "{text}");
	assert_eq!(
		text
			.matches(
				"3 changed sources with unknown timing: src/b.rs, src/c.rs and 1 more"
			)
			.count(),
		2,
		"{text}"
	);
	let detail = repo.run(&["explain", "docs/guide.md", "--at", at]);
	detail.expect_code(0);
	assert_eq!(detail.stdout.matches("first-parent history").count(), 1);
	assert!(detail.stdout.contains("src/d.rs  drifted"));
	let report = repo.run(&["check", "--at", at, "--format", "json"]);
	report.expect_code(1);
	let json = report.json();
	for page in ["docs/guide.md", "docs/other.md"] {
		let sources = &document(&json, page)["sources"];
		assert_eq!(sources[3]["path"], "src/d.rs");
		assert_eq!(sources[3]["clock"], "unknown");
	}
}

#[test]
fn downstream_details_name_unknown_timing_through_direct_and_transitive_citations()
 {
	let repo = TestRepo::init();
	repo.guide_with_unknown_timing();
	for (page, source) in [
		("docs/relay.md", "/docs/guide.md"),
		("docs/overview.md", "/docs/relay.md"),
	] {
		repo.write(page, "# Summary\n");
		repo
			.run(&["track", page, "--source", source, "--yes"])
			.expect_code(0);
	}

	let early = repo.run(&["check", "--at", "2026-11-16T12:00:00Z"]);
	early.expect_code(1);
	for expected in [
		"its source docs/guide.md is overdue, timing unknown",
		"its source docs/relay.md waits on docs/guide.md, which is overdue, timing unknown",
	] {
		assert!(early.stdout.contains(expected), "{}", early.stdout);
	}
	assert!(
		!early.stdout.contains("review by 2026-12-15 UTC"),
		"{}",
		early.stdout
	);

	let on_due_day = repo.run(&["check", "--at", "2026-12-15T00:00:00Z"]);
	on_due_day.expect_code(1);
	assert!(
		on_due_day
			.stdout
			.contains("its source docs/guide.md is due (review by 2026-12-15 UTC)"),
		"{}",
		on_due_day.stdout
	);
}

/// A stale privacy policy fails production, while the default
/// context only warns.
#[test]
fn a_stale_privacy_policy_fails_production() {
	let repo = TestRepo::init();
	repo.write(".source-sentry/source-sentry.yaml", PRODUCTION);
	repo.write("legal/privacy.md", "# Privacy\n");
	repo.write("db/schema.sql", "create table users (id int);\n");
	repo
		.run(&[
			"track",
			"legal/privacy.md",
			"--source",
			"/db/schema.sql",
			"--class",
			"privacy",
			"--owner",
			"legal",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["attest", "legal/privacy.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	assert_eq!(gates(&repo, &["--context", "production"]), (0, 0));

	repo.write(
		"db/schema.sql",
		"create table users (id int, email text);\n",
	);
	repo.commit_at("2026-10-20T10:00:00Z");
	assert_eq!(gates(&repo, &["--context", "production"]), (2, 2));
	assert_eq!(gates(&repo, &[]), (1, 0));

	let run = repo.run(&["check", "--at", AT, "--context", "production"]);
	assert!(
		run.stdout.contains("fail  legal/privacy.md"),
		"{}",
		run.stdout
	);
	assert!(
		run
			.stdout
			.contains("production: privacy + stale, overdue → fail"),
		"the deciding rule is named: {}",
		run.stdout
	);
}

/// An unknown context is a configuration error, never the
/// default.
#[test]
fn an_unknown_context_is_a_configuration_error() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	let run = repo.run(&["check", "--at", AT, "--context", "prodution"]);
	run.expect_code(3);
	assert!(run.stdout.contains("unknown-context"), "{}", run.stdout);
}

/// The JSON report parses, has the example's keys, and
/// carries both gates and the exit code.
#[test]
fn the_json_report_has_the_documented_keys() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(1);
	let report = run.json();
	assert_eq!(
		keys(&report),
		[
			"at",
			"context",
			"diagnostics",
			"exit-code",
			"gates",
			"revision",
			"schema",
			"subjects",
			"summary",
			"threshold",
		]
	);
	assert_eq!(report["schema"], 1);
	assert_eq!(report["at"], AT);
	assert_eq!(report["exit-code"], 1);
	assert_eq!(report["threshold"], "warn");
	assert_eq!(
		report["gates"],
		json!({"continue": "pass", "report": "fail"})
	);
	assert_eq!(report["context"]["name"], "default");
	assert_eq!(report["context"]["origin"], json!({"kind": "built-in"}));
	assert_eq!(report["revision"]["kind"], "working-tree");

	let guide = document(&report, "docs/guide.md");
	assert_eq!(
		keys(guide),
		[
			"deadline",
			"declared-in",
			"document",
			"facts",
			"field",
			"judgement",
			"kind",
			"mode",
			"outcome",
			"project",
			"settings",
			"sources",
		]
	);
	assert_eq!(guide["kind"], "document");
	assert_eq!(guide["mode"], "lockfile");
	assert_eq!(guide["declared-in"], "docs/source-sentry.lock");
	assert_eq!(guide["sources"][0]["path"], "src/a.rs");
	assert_eq!(guide["sources"][0]["state"], "drifted");
	assert_eq!(
		guide["sources"][0]["clock"]["since"],
		"2026-10-20T10:00:00Z"
	);
	// The built-in rule gives `stale` a notice; `overdue` falls back.
	assert_eq!(guide["judgement"][0]["fact"], "stale");
	assert_eq!(guide["judgement"][0]["rule"]["origin"]["kind"], "built-in");
	let overdue = &guide["judgement"][2];
	assert_eq!(overdue["fact"], "overdue");
	assert_eq!(overdue["rule"], serde_json::Value::Null);

	let fail =
		repo.run(&["check", "--at", AT, "--format", "json", "--fail-on", "fail"]);
	fail.expect_code(0);
	assert_eq!(fail.json()["threshold"], "fail");
}

/// `--rev` evaluates a committed snapshot, not the working tree.
#[test]
fn rev_checks_a_committed_snapshot() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	assert_eq!(repo.run(&["check", "--at", AT]).code, 1);
	let run =
		repo.run(&["check", "--at", AT, "--rev", "HEAD~1", "--format", "json"]);
	run.expect_code(0);
	assert_eq!(run.json()["revision"]["kind"], "commit");
	assert_eq!(
		repo.run(&["check", "--at", AT, "--no-cache"]).code,
		1,
		"--no-cache is accepted and changes nothing"
	);
}

#[test]
fn quiet_prints_errors_only() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.commit_at("2026-10-20T10:00:00Z");

	let run = repo.run(&["--quiet", "check", "--at", AT]);
	run.expect_code(1);
	assert_eq!(run.stdout, "");
	let run = repo.run(&["--quiet", "check", "--at", AT, "--context", "nope"]);
	run.expect_code(3);
	assert!(run.stderr.contains("unknown-context"), "{}", run.stderr);
}

#[test]
fn an_invalid_context_rule_points_at_its_own_line() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  contexts:\n    default:\n      fallback: warn\n      \
		 rules:\n        - facts: [unclaimed]\n          outcome: warn\n        \
		 - facts: []\n          outcome: fail\n",
	);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let diagnostic = &report["diagnostics"][0];
	assert_eq!(diagnostic["code"], "invalid-context", "{report}");
	assert_eq!(diagnostic["location"]["line"], 9, "{report}");
	assert_eq!(
		diagnostic["location"]["field"], "define.contexts.default.rules[1]",
		"{report}"
	);
}

/// A preset that defines a context whose only rule has an empty `facts`
/// list, and that nothing imports.
const BROKEN_CONTEXT_PRESET: &str = "define:\n  contexts:\n    broken:\n      \
                                     fallback: warn\n      rules:\n        - \
                                     facts: []\n          outcome: fail\n";

/// The line `check` prints for [`BROKEN_CONTEXT_PRESET`].
const BROKEN_CONTEXT_LINE: &str = "configuration-error  invalid-context  \
                                   .source-sentry/presets/unused.yaml:6:11  \
                                   context `broken` is invalid: rule 1 has an \
                                   empty `facts` list; name at least one fact";

/// What a command could have changed: the status, the staged and the
/// unstaged changes.
fn working_tree(repo: &TestRepo) -> String {
	[
		repo.git(&["status", "--porcelain", "--untracked-files=all"]),
		repo.git(&["diff"]),
		repo.git(&["diff", "--cached"]),
	]
	.join("\n")
}

/// An invalid context stops every command that works in its project, as an
/// unknown setting does: exit 3, the line `check` prints for it, and
/// nothing written, with or without `--dry-run`.
#[test]
fn an_invalid_context_stops_every_command_as_check_reports_it() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nseries:\n  audits:\n    pattern: \
		 'audits/audit-(?P<version>\\d+)\\.md'\n    version-kind: integer\n    \
		 lifecycle: records-only\n",
	);
	repo.write("audits/audit-1.md", "# Audit\n");
	repo.write("docs/notes.md", "# Notes\n");
	repo.reviewed_guide();
	for track in [
		&[
			"track",
			"audits/audit-1.md",
			"--source",
			"/src/a.rs",
			"--yes",
		][..],
		&[
			"track",
			"docs/notes.md",
			"--on-file",
			"--source",
			"/src/a.rs",
			"--yes",
		],
	] {
		repo.run(track).expect_code(0);
		repo.run(&["attest", track[1], "--yes"]).expect_code(0);
	}
	repo.write("docs/new.md", "# New\n");
	repo.write("docs/other.md", "# Other\n");
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	repo.write(".source-sentry/presets/unused.yaml", BROKEN_CONTEXT_PRESET);
	repo.commit_at("2026-10-03T10:00:00Z");

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check.stdout.contains(BROKEN_CONTEXT_LINE),
		"{}",
		check.stdout
	);

	let commands: &[&[&str]] = &[
		&["explain", "docs/guide.md"],
		&["diff", "docs/guide.md"],
		&["attest", "docs/guide.md"],
		&["seal", "audits/audit-1.md"],
		&["retire", "audits/audit-1.md"],
		&["track", "docs/new.md", "--on-file"],
		&[
			"track",
			"docs/notes.md",
			"--from",
			"on-file",
			"--to",
			"lockfile:docs",
		],
		&["untrack", "docs/guide.md", "--source", "/src/a.rs"],
		&["init", "docs/other.md"],
		&["migrate"],
		&["rename", "docs/guide.md", "docs/moved.md"],
	];
	for command in commands {
		let writes = !matches!(command[0], "explain" | "diff");
		let modes: &[&[&str]] = if writes {
			&[&["--dry-run"], &["--yes"]]
		} else {
			&[&[]]
		};
		if command[0] == "rename" {
			repo.git(&["mv", "docs/guide.md", "docs/moved.md"]);
		}
		for mode in modes {
			let args = [*command, *mode].concat();
			let before = working_tree(&repo);
			let run = repo.run(&args);
			run.expect_code(3);
			assert!(
				run.stderr.contains(&format!("  - {BROKEN_CONTEXT_LINE}")),
				"{args:?}: {}",
				run.stderr
			);
			assert_eq!(working_tree(&repo), before, "{args:?}");
		}
	}
}

#[test]
fn an_undeclared_class_on_file_points_at_its_line() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  classes:\n    alpha: {}\n",
	);
	repo.write(
		"docs/guide.md",
		"---\nsource-sentry:\n  classes:\n    - alpha\n    - missing\n---\n# Guide\n",
	);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let diagnostic = report["diagnostics"]
		.as_array()
		.unwrap()
		.iter()
		.find(|diagnostic| diagnostic["code"] == "undeclared-class")
		.unwrap_or_else(|| panic!("an undeclared class: {report}"));
	assert_eq!(diagnostic["location"]["line"], 5, "{diagnostic}");
	assert_eq!(
		diagnostic["location"]["field"], "source-sentry.classes[1]",
		"{diagnostic}"
	);
}

/// Both report formats locate class and source diagnostics in a lockfile.
fn lockfile_diagnostics_point_at_their_lines(remote: bool) {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  classes:\n    alpha: {}\n",
	);
	let (file, guide, other) = if remote {
		(
			".source-sentry/remotes/team.lock",
			"abstract:guide.v1",
			"abstract:other.doc",
		)
	} else {
		("docs/source-sentry.lock", "guide.md", "other.md")
	};
	repo.write("docs/other.md", "# Other\n");
	repo.write(
		file,
		&format!(
			r#"{{
  "documents": {{
    "{guide}": {{
      "classes": [
        "alpha",
        "missing"
      ]
    }},
    "{other}": {{
      "sources": [
        {{
          "path": "/missing.rs"
        }},
        {{
          "pattern": "/../outside/*.rs"
        }}
      ]
    }}
  }},
  "retired": {{}},
  "schema": 1
}}"#
		),
	);
	repo.commit_at("2026-10-01T10:00:00Z");
	let text = repo.run(&["check", "--at", AT]);
	text.expect_code(3);
	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	for (code, key, suffix, line) in [
		("undeclared-class", guide, "classes[1]", 6),
		("missing-source", other, "sources[0].path", 12),
		("invalid-pattern", other, "sources[1].pattern", 15),
	] {
		let diagnostic = report["diagnostics"]
			.as_array()
			.unwrap()
			.iter()
			.find(|diagnostic| diagnostic["code"] == code)
			.unwrap_or_else(|| panic!("{code}: {report}"));
		assert_eq!(diagnostic["location"]["file"], file, "{diagnostic}");
		assert_eq!(diagnostic["location"]["line"], line, "{diagnostic}");
		assert_eq!(
			diagnostic["location"]["field"],
			format!("documents[{key:?}].{suffix}"),
			"{diagnostic}"
		);
		let diagnostic = text
			.stdout
			.lines()
			.find(|diagnostic| diagnostic.contains(code))
			.unwrap_or_else(|| panic!("{code}: {}", text.stdout));
		assert!(
			diagnostic.contains(&format!("{file}:{line}")),
			"{diagnostic}"
		);
	}
}

#[test]
fn local_lockfile_diagnostics_point_at_their_lines() {
	lockfile_diagnostics_point_at_their_lines(false);
}

#[test]
fn remote_lockfile_diagnostics_point_at_their_lines() {
	lockfile_diagnostics_point_at_their_lines(true);
}

#[test]
fn a_document_with_a_missing_source_and_drift_is_unjudged() {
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
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo.git(&["update-index", "--force-remove", "src/a.rs"]);
	repo.write("src/b.rs", "fn changed() {}\n");

	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	let guide = document(&report, "docs/guide.md");
	assert_eq!(guide["facts"], json!([]));
	assert_eq!(guide["sources"][1]["state"], "drifted");
	assert_eq!(guide["judgement"], json!(null));
	assert_eq!(guide["outcome"], json!(null));
	assert_eq!(report["summary"]["outcomes"]["pass"], 0);
	assert!(
		report["diagnostics"]
			.as_array()
			.unwrap()
			.iter()
			.any(|diagnostic| diagnostic["code"] == "missing-source"),
		"{report:#}"
	);
}

#[test]
fn an_unhashable_source_leaves_the_document_unjudged() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write(".gitattributes", "src/a.rs filter=custom\n");
	repo.write("src/a.rs", "fn changed() {}\n");

	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(4);
	let report = run.json();
	let guide = document(&report, "docs/guide.md");
	assert_eq!(guide["facts"], json!([]));
	assert_eq!(guide["sources"][0]["state"], "unhashable");
	assert_eq!(guide["judgement"], json!(null));
	assert_eq!(guide["outcome"], json!(null));

	let human = repo.run(&["check", "--at", AT]);
	human.expect_code(4);
	assert!(
		human
			.stdout
			.lines()
			.any(|line| line.starts_with("docs/guide.md")
				&& line.ends_with("not judged")),
		"{}",
		human.stdout
	);
}

/// A name in a wide script, whose characters each take two terminal
/// columns, keeps the facts column in line with the other names.
#[test]
fn the_facts_line_up_after_names_in_wide_scripts() {
	let repo = TestRepo::init();
	repo.write("docs/使用指南.md", "# 使用指南\n");
	let names = ["docs/guide.md", "docs/使用指南.md"];
	for name in names {
		repo
			.run(&["track", name, "--source", "/src/a.rs", "--yes"])
			.expect_code(0);
	}
	repo.commit_at("2026-10-01T10:00:00Z");

	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(1);
	let starts: Vec<usize> = names
		.iter()
		.map(|name| {
			let line = run
				.stdout
				.lines()
				.find(|line| line.contains(name))
				.unwrap_or_else(|| panic!("{name} is listed:\n{}", run.stdout));

			let after = line.find(name).unwrap() + name.len();
			let facts =
				after + (line[after..].len() - line[after..].trim_start().len());
			columns(&line[..facts])
		})
		.collect();
	assert_eq!(starts[0], starts[1], "{}", run.stdout);
}

/// The terminal columns `text` takes, where the CJK ideographs these tests
/// use take two each.
fn columns(text: &str) -> usize {
	text
		.chars()
		.map(|character| {
			if ('\u{4E00}'..='\u{9FFF}').contains(&character) {
				2
			} else {
				1
			}
		})
		.sum()
}
