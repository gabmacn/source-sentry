//! Independent checks across project boundaries in real Git snapshots.

use std::fs;

use serde_json::{Value, json};

use crate::support::{AT, TestRepo, keys};

const MARKER: &str = ".source-sentry/source-sentry.yaml";
const DEFAULT: &str = "version: 1\n";
const STRICT: &str =
	"version: 1\ndefine:\n  contexts:\n    default:\n      fallback: fail\n";

/// Give each project the same unclaimed path so scope errors are visible.
fn add_project(repo: &TestRepo, name: &str, config: &str) {
	repo.write(&format!("{name}/{MARKER}"), config);
	repo.write(&format!("{name}/docs/source-sentry.yaml"), "root: true\n");
	repo.write(&format!("{name}/docs/guide.md"), "# Guide\n");
}

fn names(report: &Value) -> Vec<&str> {
	report["projects"]
		.as_array()
		.unwrap()
		.iter()
		.map(|entry| entry["project"].as_str().unwrap())
		.collect()
}

/// Every entry must be usable by a consumer of a single check report.
#[test]
fn matches_separate_checks_including_the_empty_implicit_root() {
	let repo = TestRepo::init();
	add_project(&repo, "app/sub", STRICT);
	add_project(&repo, "app", DEFAULT);
	repo.write(&format!("empty/{MARKER}"), DEFAULT);
	let run =
		repo.run(&["check", "--all-projects", "--at", AT, "--format", "json"]);
	let report = run.expect_code(2).json();
	assert_eq!(run.stderr, "");
	assert_eq!(
		keys(&report),
		[
			"at",
			"exit-code",
			"gates",
			"project",
			"projects",
			"revision",
			"schema",
			"summary",
			"threshold",
		]
	);
	assert_eq!(report["project"], ".");
	assert_eq!(report["schema"], 1);
	assert_eq!(report["at"], AT);
	assert_eq!(report["threshold"], "warn");
	assert_eq!(report["exit-code"], 2);
	assert_eq!(report["gates"], json!({"continue":"fail", "report":"fail"}));
	assert_eq!(names(&report), [".", "app", "app/sub", "empty"]);
	assert_eq!(
		report["summary"]["outcomes"],
		json!({"pass":0,"warn":1,"notice":0,"fail":1})
	);
	for entry in report["projects"].as_array().unwrap() {
		let root = entry["project"].as_str().unwrap();
		let single =
			repo.run(&["-C", root, "check", "--at", AT, "--format", "json"]);
		let mut expected = single.json();
		assert_eq!(entry["exit-code"], single.code);
		assert_eq!(entry["revision"], report["revision"]);
		expected["project"] = json!(root);
		assert_eq!(*entry, expected);
	}
}

#[test]
fn human_output_includes_each_project_and_an_actionable_default_hint() {
	let repo = TestRepo::init();
	add_project(&repo, "app", DEFAULT);
	add_project(&repo, "app/sub", STRICT);
	let ordinary = repo.run(&["-C", "app", "check", "--at", AT]);
	ordinary.expect_code(1);
	assert!(ordinary.stdout.contains("Nested projects not checked: sub"));
	assert!(
		ordinary
			.stdout
			.contains("source-sentry -C app check --all-projects")
	);
	let combined =
		repo.run(&["-C", "app", "check", "--all-projects", "--at", AT]);
	combined.expect_code(2);
	let text = combined.stdout;
	assert!(text.starts_with("Project .\nContext default"), "{text}");
	assert!(
		text.contains("1 warning · 0 passing · exit 1\n\nProject sub\n"),
		"{text}"
	);
	assert!(text.contains("sub/docs/guide.md"), "{text}");
	assert!(text.contains("1 failing · 0 passing · exit 2\n"), "{text}");
	assert!(
		text.ends_with("2 projects · 1 failing · 1 warning · 0 passing · exit 2\n"),
		"{text}"
	);
	assert!(!text.contains("Nested projects not checked"));
}

/// A directory below a project selects that entire project and descendants,
/// excluding similarly named siblings and even a broken ancestor.
#[test]
fn nested_scope_obeys_both_thresholds_and_quiet_json() {
	let repo = TestRepo::init();
	repo.write(MARKER, "unknown: true\n");
	add_project(&repo, "app", DEFAULT);
	add_project(&repo, "app/sub", DEFAULT);
	add_project(&repo, "app-other", STRICT);
	for (threshold, code) in [("warn", 1), ("fail", 0)] {
		let args = [
			"check",
			"--all-projects",
			"-C",
			"app/docs",
			"--quiet",
			"--fail-on",
			threshold,
		];
		let quiet = repo.run(&args);
		quiet.expect_code(code);
		assert_eq!(quiet.stdout, "");
		assert_eq!(quiet.stderr, "");
		let mut args = args.to_vec();
		args.extend(["--format", "json"]);
		let report = repo.run(&args).expect_code(code).json();
		assert_eq!(names(&report), ["app", "app/sub"]);
		assert_eq!(report["project"], "app");
		assert_eq!(report["exit-code"], code);
		assert_eq!(report["summary"]["outcomes"]["warn"], 2);
		assert_eq!(report["gates"], json!({"report":"fail","continue":"pass"}));
		for project in report["projects"].as_array().unwrap() {
			assert_eq!(project["at"], report["at"]);
			assert_eq!(project["threshold"], threshold);
			assert_eq!(project["exit-code"], code);
			assert_eq!(project["subjects"][0]["path"], "docs/guide.md");
		}
	}
}

#[test]
fn a_bad_config_does_not_hide_a_child_or_a_sibling() {
	let repo = TestRepo::init();
	add_project(&repo, "bad", "version: 1\nunknown: true\n");
	add_project(&repo, "bad/sub", STRICT);
	add_project(&repo, "other", DEFAULT);
	let run = repo.run(&["check", "--all-projects", "--format", "json"]);
	let report = run.expect_code(3).json();
	assert_eq!(names(&report), [".", "bad", "bad/sub", "other"]);
	let bad = &report["projects"][1];
	assert_eq!(bad["subjects"], json!([]));
	assert_eq!(bad["context"], Value::Null);
	assert_eq!(bad["diagnostics"][0]["code"], "invalid-config");
	let location = &bad["diagnostics"][0]["location"];
	assert_eq!(location["project"], "bad");
	assert_eq!(location["file"], MARKER);
	assert_eq!(report["summary"]["errors"]["configuration"], 1);
	assert_eq!(report["summary"]["outcomes"]["fail"], 1);
	assert_eq!(report["summary"]["outcomes"]["warn"], 1);
	let quiet = repo.run(&["check", "--all-projects", "--quiet"]);
	quiet.expect_code(3);
	assert_eq!(quiet.stdout, "");
	assert!(quiet.stderr.contains("invalid-config"), "{}", quiet.stderr);
	assert!(quiet.stderr.contains(&format!("bad/{MARKER}")));
	let human = repo.run(&["check", "--all-projects"]);
	human.expect_code(3);
	assert!(human.stdout.contains("invalid-config"));
	assert!(human.stdout.contains("other/docs/guide.md"));
}

#[test]
fn the_requested_context_must_exist_in_each_project() {
	let repo = TestRepo::init();
	repo.write(
		MARKER,
		"version: 1\ndefine:\n  contexts:\n    production:\n      fallback: warn\n",
	);
	add_project(&repo, "app", DEFAULT);
	add_project(
		&repo,
		"other",
		"version: 1\ndefine:\n  contexts:\n    production:\n      fallback: fail\n",
	);
	let report = repo
		.run(&[
			"check",
			"--all-projects",
			"--format",
			"json",
			"--context",
			"production",
			"--fail-on",
			"fail",
		])
		.expect_code(3)
		.json();
	let app = &report["projects"][1];
	assert_eq!(app["context"], Value::Null);
	assert_eq!(app["diagnostics"][0]["code"], "unknown-context");
	assert_eq!(app["subjects"][0]["outcome"], Value::Null);
	assert_eq!(report["projects"][2]["context"]["name"], "production");
	assert_eq!(report["projects"][2]["exit-code"], 2);
	assert_eq!(report["summary"]["outcomes"]["warn"], 0);
	assert_eq!(report["summary"]["errors"]["configuration"], 1);
}

#[test]
fn imported_contexts_use_the_nearest_preset_even_outside_the_starting_scope() {
	let repo = TestRepo::init();
	let preset = ".source-sentry/presets/teams/shared.yaml";
	let imports = "version: 1\nimports: [teams/shared]\n";
	repo.write(
		preset,
		"define: {contexts: {production: {fallback: warn}}}\n",
	);
	add_project(&repo, "app", imports);
	add_project(&repo, "app/sub", imports);
	repo.write(
		&format!("app/sub/{preset}"),
		"define: {contexts: {production: {fallback: fail}}}\n",
	);
	repo.commit_at("2026-11-01T12:00:00Z");
	let report = repo
		.run(&[
			"-C",
			"app",
			"check",
			"--all-projects",
			"--rev",
			"HEAD",
			"--context",
			"production",
			"--format",
			"json",
		])
		.expect_code(2)
		.json();
	assert_eq!(names(&report), ["app", "app/sub"]);
	let parent = &report["projects"][0];
	let child = &report["projects"][1];
	assert_eq!(parent["context"]["origin"]["file"], format!("../{preset}"));
	assert_eq!(child["context"]["origin"]["file"], preset);
	assert_eq!(parent["exit-code"], 1);
	assert_eq!(child["exit-code"], 2);
}

#[test]
fn revision_owns_discovery_and_untracked_files_are_advisory_only() {
	let repo = TestRepo::init();
	add_project(&repo, "past", STRICT);
	repo.commit_at("2026-11-01T12:00:00Z");
	repo.git(&["rm", "-rq", "past"]);
	add_project(&repo, "present", DEFAULT);
	fs::write(repo.path().join("present/docs/draft.md"), "# Untracked\n")
		.unwrap();
	fs::create_dir_all(repo.path().join("new/.source-sentry")).unwrap();
	fs::write(repo.path().join(format!("new/{MARKER}")), STRICT).unwrap();
	let run = repo.run(&[
		"check",
		"--all-projects",
		"--rev",
		"HEAD",
		"--format",
		"json",
	]);
	let past = run.expect_code(2).json();
	assert_eq!(past["revision"]["kind"], "commit");
	assert_eq!(names(&past), [".", "past"]);
	let run = repo.run(&["check", "--all-projects", "--format", "json"]);
	let present = run.expect_code(1).json();
	assert_eq!(names(&present), [".", "present"]);
	assert_eq!(present["summary"]["outcomes"]["warn"], 1);
	let human = repo.run(&["check", "--all-projects"]);
	assert_eq!(human.stdout.matches("present/docs/draft.md").count(), 1);
	assert_eq!(human.stdout.matches(&format!("new/{MARKER}")).count(), 1);
	let past = repo.run(&["check", "--all-projects", "--rev", "HEAD"]);
	assert!(!past.stdout.contains("outside git's index"));
	assert!(!past.stdout.contains("present"));
	let missing = repo.run(&[
		"check",
		"--all-projects",
		"--rev",
		"no-such-commit",
		"--format",
		"json",
	]);
	missing.expect_code(4);
	assert_eq!(missing.stdout, "");
	assert!(missing.stderr.contains("no-such-commit"));
}

/// A missing blob stops only that project. Its operational error outranks
/// the next project's config error and the last project's failed subject.
#[test]
fn a_project_read_failure_preserves_the_other_reports() {
	let repo = TestRepo::init();
	add_project(&repo, "a", "version: 1\nschedule: {grace: 7}\n");
	add_project(&repo, "b", "version: 1\nunknown: true\n");
	add_project(&repo, "c", STRICT);
	repo.commit_at("2026-11-01T12:00:00Z");
	let id = repo.git(&["rev-parse", &format!("HEAD:a/{MARKER}")]);
	fs::remove_file(
		repo
			.path()
			.join(".git/objects")
			.join(&id[..2])
			.join(&id[2..]),
	)
	.unwrap();
	let run = repo.run(&[
		"check",
		"--all-projects",
		"--rev",
		"HEAD",
		"--format",
		"json",
	]);
	let report = run.expect_code(4).json();
	assert_eq!(names(&report), [".", "a", "b", "c"]);
	let diagnostic = &report["projects"][1]["diagnostics"][0];
	assert_eq!(diagnostic["code"], "project-read-failed", "{report:#}");
	assert_eq!(diagnostic["location"]["project"], "a");
	assert_eq!(diagnostic["location"]["file"], ".");
	assert_eq!(report["summary"]["errors"]["operational"], 1);
	assert_eq!(report["summary"]["errors"]["configuration"], 1);
	assert_eq!(report["summary"]["outcomes"]["fail"], 1);
	assert_eq!(report["exit-code"], 4);
}
