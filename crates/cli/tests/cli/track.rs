//! `track`, `track --from`, confirmation and paths.

use serde_json::{Value, json};

use crate::support::{AT, TestRepo, document};

#[test]
fn an_invalid_project_time_zone_refuses_write_plans_and_explain() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Invalid/Zone\n",
	);
	repo.commit_at(AT);

	for args in [
		&[
			"track",
			"docs/guide.md",
			"--source",
			"src/a.rs",
			"--dry-run",
		][..],
		&["attest", "docs/guide.md", "--dry-run"],
		&["init", "--dry-run"],
		&["migrate", "--dry-run"],
		&["explain", "docs/guide.md"],
	] {
		let run = repo.run(args);
		run.expect_code(3);
		assert!(
			run.stderr.contains("Invalid/Zone"),
			"{args:?}: {}",
			run.stderr
		);
	}

	let check = repo.run(&["check", "--format", "json"]);
	check.expect_code(3);
	assert_eq!(check.json()["diagnostics"][0]["code"], "invalid-time-zone");
}

/// A document can use a class defined in a directly imported preset and
/// record that class and its own schedule and owners in the lockfile.
#[test]
fn a_lockfile_declaration_records_document_settings() {
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\nimports: [policy]\nschedule: {grace: 4}\n",
	);
	repo.write(
		".source-sentry/presets/policy.yaml",
		"define:\n  classes:\n    privacy: {}\n",
	);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--class",
			"privacy",
			"--owner",
			"Legal",
			"--grace",
			"14",
			"--yes",
		])
		.expect_code(0);

	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	let written = &lockfile["documents"]["guide.md"];
	assert_eq!(written["classes"], json!(["privacy"]));
	assert_eq!(written["owners"], json!(["Legal"]));
	assert_eq!(written["schedule"]["grace"], 14);

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let grace = &document(&report, "docs/guide.md")["settings"]["grace"];
	assert_eq!(grace["value"], 14);
	assert_eq!(grace["origin"]["kind"], "declaration");
}

/// The plans of `track` and `init` name the inherited classes that `--class`
/// drops, only for the documents that lose one, and following the advice
/// keeps them.
#[test]
fn a_plan_names_the_inherited_classes_it_drops() {
	const DROPS: &str = "drops    class alpha, inherited from the configuration; \
	                     repeat it with `--class` to keep it";
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  classes:\n    alpha: {}\n    beta: {}\n",
	);
	repo.write("docs/source-sentry.yaml", "root: true\nclasses: [alpha]\n");
	repo.write("docs/plain/source-sentry.yaml", "classes: [beta]\n");
	repo.write("docs/plain/other.md", "# Other\n");
	let plan = |args: &[&str]| {
		let run = repo.run(args);
		run.expect_code(0);
		run.stdout
	};

	let init = plan(&["init", "--all", "--class", "beta", "--dry-run"]);
	assert_eq!(init.matches("drops").count(), 1, "{init}");
	assert!(init.contains(DROPS), "{init}");

	let new = ["track", "docs/guide.md", "--class", "beta", "--dry-run"];
	assert!(plan(&new).contains(DROPS), "{}", plan(&new));

	plan(&["track", "docs/guide.md", "--yes"]);
	let tracked = plan(&new);
	assert!(tracked.contains("Extend the declaration"), "{tracked}");
	assert!(tracked.contains(DROPS), "{tracked}");

	let kept = plan(&[
		"track",
		"docs/guide.md",
		"--class",
		"beta",
		"--class",
		"alpha",
		"--yes",
	]);
	assert!(!kept.contains("drops"), "{kept}");
	assert!(kept.contains("classes  beta, alpha"), "{kept}");
}

/// The plans of `track` and `init` name the inherited owners that `--owner`
/// drops, beside the classes that `--class` drops, and following the advice
/// keeps them.
#[test]
fn a_plan_names_the_inherited_owners_it_drops() {
	const DROPS: &str = "drops    owners Legal team, platform, inherited from \
	                     the configuration; repeat them with `--owner` to keep \
	                     them";
	let repo = TestRepo::init();
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  classes:\n    alpha: {}\n    beta: {}\n",
	);
	repo.write(
		"docs/source-sentry.yaml",
		"root: true\nclasses: [alpha]\nowners: [Legal team, platform]\n",
	);
	repo.write("docs/plain/source-sentry.yaml", "owners: [security]\n");
	repo.write("docs/plain/other.md", "# Other\n");
	let plan = |args: &[&str]| {
		let run = repo.run(args);
		run.expect_code(0);
		run.stdout
	};

	let init = plan(&["init", "--all", "--owner", "security", "--dry-run"]);
	assert_eq!(init.matches("drops").count(), 1, "{init}");
	assert!(init.contains(DROPS), "{init}");

	let new = ["track", "docs/guide.md", "--owner", "security", "--dry-run"];
	assert!(plan(&new).contains(DROPS), "{}", plan(&new));

	plan(&["track", "docs/guide.md", "--yes"]);
	let both = plan(&[
		"track",
		"docs/guide.md",
		"--owner",
		"security",
		"--class",
		"beta",
		"--dry-run",
	]);
	assert!(both.contains("Extend the declaration"), "{both}");
	assert!(
		both.contains(&format!(
			"  drops    class alpha, inherited from the configuration; repeat it \
			 with `--class` to keep it\n  {DROPS}\n"
		)),
		"{both}"
	);

	let kept = plan(&[
		"track",
		"docs/guide.md",
		"--owner",
		"security",
		"--owner",
		"Legal team",
		"--owner",
		"platform",
		"--yes",
	]);
	assert!(!kept.contains("drops"), "{kept}");
	assert!(
		kept.contains("owners   security, Legal team, platform"),
		"{kept}"
	);
}

/// A terminal slash is invalid whether typed or stored, while empty
/// interior components still resolve.
#[test]
fn source_patterns_refuse_a_trailing_slash() {
	let repo = TestRepo::init();
	for (pattern, code) in [
		("src/a.rs/", 64),
		("src/*/", 64),
		("/src/a.rs/", 3),
		(":/src/a.rs/", 3),
	] {
		let run =
			repo.run(&["track", "docs/guide.md", "--pattern", pattern, "--dry-run"]);
		run.expect_code(code);
		assert!(run.stderr.contains(pattern), "{}", run.stderr);
		assert!(run.stderr.contains("Remove the slash"), "{}", run.stderr);
		assert!(run.stderr.contains("`dir/**`"), "{}", run.stderr);
	}
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"src//a.rs",
			"--dry-run",
		])
		.expect_code(0);

	for pattern in ["../src/a.rs/", "../src/{a.rs,sub/}", "../src/{,a.rs}"] {
		let lockfile = json!({
			"schema": 1,
			"documents": {"guide.md": {"sources": [{"pattern": pattern}]}},
			"retired": {},
		});
		repo.write("docs/source-sentry.lock", &lockfile.to_string());
		let report = repo
			.run(&["check", "--format", "json"])
			.expect_code(3)
			.json();
		assert_eq!(report["diagnostics"][0]["code"], "invalid-pattern");
		let message = report["diagnostics"][0]["message"].as_str().unwrap();
		assert!(message.contains(pattern), "{message}");
		assert!(message.contains("Remove the slash"), "{message}");
		assert!(message.contains("`dir/**`"), "{message}");

		let explain = repo.run(&["explain", "docs/guide.md"]);
		explain.expect_code(3);
		assert!(
			explain.stdout.contains("invalid-pattern"),
			"{}",
			explain.stdout
		);
		let impact = repo.run(&["impact", "src/a.rs"]);
		impact.expect_code(3);
		assert!(
			impact.stdout.contains("invalid-pattern"),
			"{}",
			impact.stdout
		);
		assert_no_readable_citation(&impact.stdout);
	}
}

/// An invalid source pattern leaves a partial answer. It must neither
/// match the queried file nor claim that all declarations were searched.
fn assert_no_readable_citation(stdout: &str) {
	assert!(
		stdout
			.contains("No citation found for `src/a.rs` in the documents searched."),
		"{stdout}"
	);
	assert!(stdout.contains("0 direct"), "{stdout}");
}

#[test]
fn track_diagnoses_invalid_brace_arms_for_every_anchor() {
	let repo = TestRepo::init();
	repo.write("draft[1]/notes.txt", "notes");

	for (directory, document, prefix) in [
		(".", "docs/guide.md", ""),
		("draft[1]", "../docs/guide.md", "../"),
	] {
		for (body, relative_prefix, relative_reason) in [
			("src/{,a.rs}", prefix, "Remove the slash"),
			("src/{a.rs,sub/}", prefix, "Remove the slash"),
			("src/{a.rs,sub/}{,a.rs}", prefix, "Remove the slash"),
			("{{,},src/a.rs}", "", "the pattern is empty"),
		] {
			for (pattern, reason) in [
				(format!("{relative_prefix}{body}"), relative_reason),
				(format!("/{body}"), "Remove the slash"),
				(format!(":/{body}"), "Remove the slash"),
			] {
				for mode in ["--dry-run", "--yes"] {
					let run = repo.run_in(
						directory,
						&["track", document, "--pattern", &pattern, mode],
					);
					let stderr = &run.expect_code(3).stderr;
					assert!(
						stderr
							.contains(&format!("`{pattern}` is not a valid source pattern")),
						"{stderr}"
					);
					assert!(stderr.contains(reason), "{stderr}");
					assert!(!repo.exists("docs/source-sentry.lock"));
				}
			}
		}
	}
}

#[test]
fn an_invalid_brace_arm_contributes_no_citations() {
	let repo = TestRepo::init();
	for (pattern, reason) in [
		("{,../src/a.rs}", "the pattern is empty"),
		("/{,src/a.rs}", "Remove the slash"),
		(
			"../{.,src/a.rs}",
			"it names the repository root rather than files",
		),
	] {
		let lockfile = json!({
			"schema": 1,
			"documents": {"guide.md": {"sources": [{"pattern": pattern}]}},
			"retired": {},
		});
		repo.write("docs/source-sentry.lock", &lockfile.to_string());
		for args in [
			["check", "--no-cache"],
			["explain", "docs/guide.md"],
			["impact", "src/a.rs"],
		] {
			let run = repo.run(&args);
			let stdout = &run.expect_code(3).stdout;
			assert!(stdout.contains("invalid-pattern"), "{stdout}");
			assert!(stdout.contains(reason), "{stdout}");
			if args[0] == "impact" {
				assert_no_readable_citation(stdout);
			}
		}
	}
}

#[test]
fn track_and_impact_include_matches_from_an_empty_brace_arm() {
	let repo = TestRepo::init();
	repo.write("b.txt", "one");
	repo.write("ab.txt", "two");
	repo.git(&["add", "b.txt", "ab.txt"]);
	let run =
		repo.run(&["track", "docs/guide.md", "--pattern", "{,a}b.txt", "--yes"]);
	let stdout = &run.expect_code(0).stdout;
	assert!(stdout.contains("(2 matches)"), "{stdout}");

	for path in ["b.txt", "ab.txt"] {
		let run = repo.run(&["impact", path]);
		let stdout = &run.expect_code(0).stdout;
		assert!(stdout.contains("direct  docs/guide.md"), "{stdout}");
	}
}

#[test]
fn source_patterns_refuse_any_brace_arm_that_names_the_repository_root() {
	const REASON: &str = "it names the repository root rather than files";
	let repo = TestRepo::init();
	let document = "docs/guide.md";
	for pattern in [
		".",
		"{.,.}",
		"/{.,.}",
		"{a/..,b/..}",
		"/{a/..,b/..}",
		"{.,src/a.rs}",
		"/{.,src/a.rs}",
		":/{{src/..,src/a.rs},src/b.rs}",
	] {
		let run = repo.run(&["track", document, "--pattern", pattern, "--dry-run"]);
		let stderr = &run.expect_code(3).stderr;
		assert!(stderr.contains("is not a valid source pattern"), "{stderr}");
		assert!(stderr.contains(REASON), "{stderr}");
	}

	repo.write("draft[1]/notes.txt", "notes");
	let run = repo.run(&[
		"-C",
		"draft[1]",
		"track",
		"../docs/guide.md",
		"--pattern",
		"{..,../src/a.rs}",
		"--dry-run",
	]);
	let stderr = &run.expect_code(3).stderr;
	assert!(stderr.contains("is not a valid source pattern"), "{stderr}");
	assert!(stderr.contains(REASON), "{stderr}");

	let pattern = "../{.,.}";
	let lockfile = json!({
		"schema": 1,
		"documents": {"guide.md": {"sources": [{"pattern": pattern}]}},
		"retired": {},
	});
	repo.write("docs/source-sentry.lock", &lockfile.to_string());
	let report = repo.run(&["check", "--no-cache", "--format", "json"]);
	let report = report.expect_code(3).json();
	let diagnostic = &report["diagnostics"][0];
	assert_eq!(diagnostic["code"], "invalid-pattern");
	assert!(diagnostic["message"].as_str().unwrap().contains(REASON));
}

/// The typed spelling and the stored declaration select the same files.
#[test]
fn track_rebases_parents_inside_braces() {
	let repo = TestRepo::init();
	repo.write("src/b/a.rs", "fn b() {}\n");
	repo.git(&["add", "src/b/a.rs"]);
	let pattern = "src/{sub/../a.rs,b/a.rs}";
	let run =
		repo.run(&["track", "docs/guide.md", "--pattern", pattern, "--yes"]);
	run.expect_code(0);
	assert!(run.stdout.contains("(2 matches)"), "{}", run.stdout);

	for member in ["src/a.rs", "src/b/a.rs"] {
		let run = repo.run(&["impact", member]);
		run.expect_code(0);
		assert!(
			run.stdout.contains("direct  docs/guide.md"),
			"{}",
			run.stdout
		);
	}

	for (pattern, reason) in [
		("src/{sub/..,*/..}/a.rs", "`..` follows a wildcard"),
		(
			"{../src/a.rs,src/b/a.rs}",
			"climbs above the repository root",
		),
	] {
		let run =
			repo.run(&["track", "docs/guide.md", "--pattern", pattern, "--dry-run"]);
		run.expect_code(64);
		assert!(run.stderr.contains(reason), "{}", run.stderr);
	}
}

/// `track` refuses both lockfile families with exit 2 and an actionable
/// explanation, even when the lockfile does not exist yet.
#[test]
fn track_refuses_lockfile_sources() {
	let repo = TestRepo::init();
	for source in [
		"/source-sentry.lock",
		"/docs/source-sentry.lock",
		"/.source-sentry/remotes/legal.lock",
	] {
		let run =
			repo.run(&["track", "docs/guide.md", "--source", source, "--yes"]);
		run.expect_code(2);
		assert!(
			run.stderr.contains("recording a review rewrites it"),
			"{}",
			run.stderr
		);
		assert!(!repo.exists("docs/source-sentry.lock"));
	}
}

/// Pattern reviews never include lockfiles, and lockfile-only patterns
/// are empty. Configuration files still participate in reviews.
#[test]
fn pattern_check_diff_and_attest_exclude_lockfiles() {
	let repo = TestRepo::init();
	repo.write(
		"inputs/source-sentry.lock",
		r#"{"documents": {}, "retired": {}, "schema": 1}"#,
	);
	repo.write("inputs/source-sentry.yaml", "{}\n");
	repo.write(
		".source-sentry/remotes/legal.lock",
		r#"{"documents": {}, "retired": {}, "schema": 1}"#,
	);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"/**/source-sentry.lock",
			"--yes",
		])
		.expect_code(2);
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"/inputs/*",
			"--pattern",
			"/.source-sentry/remotes/*",
			"--yes",
		])
		.expect_code(2);
	repo
		.run(&["track", "docs/guide.md", "--pattern", "/inputs/*", "--yes"])
		.expect_code(0);
	let diff = repo.run(&["diff", "docs/guide.md", "--format", "json"]);
	diff.expect_code(0);
	assert!(
		!diff.stdout.contains("inputs/source-sentry.lock"),
		"{}",
		diff.stdout
	);
	assert!(diff.stdout.contains("inputs/source-sentry.yaml"));
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	let lock: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert_eq!(
		lock["documents"]["guide.md"]["sources"][0]["members"]
			.as_array()
			.unwrap()
			.len(),
		1
	);
	let check = repo.run(&["check", "--at", AT, "--format", "json"]);
	check.expect_code(0);
	assert!(!check.stdout.contains("inputs/source-sentry.lock"));
}

/// Existing declarations report a located configuration error instead of
/// attempting to review a lockfile.
#[test]
fn check_reports_lockfile_source_at_its_declaration() {
	let repo = TestRepo::init();
	repo.write("docs/guide.md", "---\nsource-sentry:\n  sources:\n    - path: /source-sentry.lock\n---\n# Guide\n");
	let run = repo.run(&["check", "--at", AT, "--format", "json"]);
	run.expect_code(3);
	let report = run.json();
	let diagnostic = report["diagnostics"]
		.as_array()
		.unwrap()
		.iter()
		.find(|diagnostic| diagnostic["code"] == "lockfile-source")
		.unwrap();
	assert_eq!(diagnostic["severity"], "configuration-error");
	assert_eq!(diagnostic["location"]["file"], "docs/guide.md");
	assert_eq!(diagnostic["location"]["line"], 4);
}

/// The repair named by the skill removes the lockfile source and keeps
/// the other declared source.
#[test]
fn untrack_repairs_a_lockfile_source() {
	let repo = TestRepo::init();
	let file = "source-sentry.lock";
	repo.write(
		file,
		r#"{"schema":1,"retired":{},"documents":{"docs/guide.md":{"sources":[{"path":"/source-sentry.lock"},{"path":"/src/a.rs"}]}}}"#,
	);
	repo.run(&["check", "--at", AT]).expect_code(3);
	repo
		.run(&[
			"untrack",
			"docs/guide.md",
			"--source",
			"source-sentry.lock",
			"--yes",
		])
		.expect_code(0);

	let written: Value = serde_json::from_str(&repo.read(file)).unwrap();
	assert_eq!(
		written["documents"]["docs/guide.md"]["sources"],
		json!([{"path": "/src/a.rs"}])
	);
	repo.run(&["check", "--at", AT]).expect_code(1);
}

/// A submodule has no content to review, so `track` refuses to declare it,
/// as a path or as a new pattern's match, rather than leave every later
/// `check` to report it.
#[test]
fn track_refuses_a_populated_submodule_source() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	let before = repo.read("docs/guide.md");
	for args in [["--source", "/vendor/lib"], ["--pattern", "/vendor/*"]] {
		let mut command = vec!["track", "docs/guide.md"];
		command.extend(args);
		command.push("--yes");
		let run = repo.run(&command);
		run.expect_code(2);
		assert!(
			run
				.stderr
				.contains("names `vendor/lib`, which is a submodule"),
			"{}",
			run.stderr
		);
		assert!(run.stderr.contains(args[1]), "{}", run.stderr);
		assert!(!repo.exists("docs/source-sentry.lock"));
		assert_eq!(repo.read("docs/guide.md"), before);
	}
}

#[test]
fn track_refuses_a_file_inside_a_populated_submodule() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	let before = repo.read("docs/guide.md");
	let run = repo.run(&[
		"track",
		"docs/guide.md",
		"--source",
		"/vendor/lib/README.md",
		"--yes",
	]);
	run.expect_code(2);
	assert!(
		run.stderr.contains("vendor/lib/README.md"),
		"{}",
		run.stderr
	);
	assert!(
		run
			.stderr
			.contains("lies inside `vendor/lib`, which is a submodule"),
		"{}",
		run.stderr
	);
	assert!(!repo.exists("docs/source-sentry.lock"));
	assert_eq!(repo.read("docs/guide.md"), before);
}

/// A pattern confined to a submodule cannot match the parent index.
#[test]
fn track_names_the_submodule_containing_a_pattern() {
	let repo = TestRepo::init();
	repo.add_populated_submodule();
	let before = repo.read("docs/guide.md");
	let track = |pattern| {
		repo.run(&["track", "docs/guide.md", "--pattern", pattern, "--yes"])
	};
	let assert_submodule = |pattern| {
		let run = track(pattern);
		run.expect_code(2);
		assert!(
			run
				.stderr
				.contains("lies inside `vendor/lib`, which is a submodule")
				&& run.stderr.contains("Files there belong to the submodule")
				&& run
					.stderr
					.contains("cannot match files in the parent repository"),
			"{}",
			run.stderr
		);
	};
	assert_submodule("/vendor/lib/**");
	assert_submodule("vendor/lib/src/*.rs");
	let broad = track("/vendor/*/README.md");
	broad.expect_code(2);
	assert!(
		broad.stderr.contains("matches no tracked file"),
		"{}",
		broad.stderr
	);

	std::fs::rename(repo.path().join("vendor/lib"), repo.path().join("checkout"))
		.unwrap();
	assert_submodule("/vendor/lib/**");
	assert!(!repo.exists("docs/source-sentry.lock"));
	assert_eq!(repo.read("docs/guide.md"), before);
}

/// `track --from` moves an on-file declaration into a
/// lockfile, keeping its attestations.
#[test]
fn track_from_moves_a_declaration_between_placements() {
	let repo = TestRepo::init();
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--on-file",
			"--source",
			"/src/a.rs",
			"--yes",
		])
		.expect_code(0);
	assert!(repo.read("docs/guide.md").contains("source-sentry:"));
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	let before = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	assert_eq!(document(&before, "docs/guide.md")["mode"], "on-file");

	let run = repo.run(&[
		"track",
		"docs/guide.md",
		"--from",
		"on-file",
		"--to",
		"lockfile:docs",
		"--yes",
	]);
	run.expect_code(0);
	assert!(run.stdout.contains("Move docs/guide.md"), "{}", run.stdout);
	assert!(
		run.stdout.contains("git add -- docs/source-sentry.lock"),
		"{}",
		run.stdout
	);
	assert!(!repo.read("docs/guide.md").contains("source-sentry:"));
	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert!(
		lockfile["documents"]["guide.md"]["sources"][0]["oid"].is_string(),
		"the attestation moves with the declaration: {lockfile:#}"
	);

	repo.git(&["add", "docs/source-sentry.lock"]);
	let after = repo.run(&["check", "--at", AT, "--format", "json"]);
	after.expect_code(0);
	let guide = document(&after.json(), "docs/guide.md").clone();
	assert_eq!(guide["mode"], "lockfile");
	assert_eq!(guide["facts"], json!(["fresh"]));
}

/// A lockfile that a move emptied and deleted is still in the index, so
/// creating it again marks nothing, and the command does not say that it
/// does. Its former entry is declared elsewhere, so nothing is lost.
#[test]
fn a_recreated_tracked_lockfile_is_not_said_to_be_marked() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("docs/other.md", "# Other\n");
	repo.commit_at("2026-10-03T10:00:00Z");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--from",
			"lockfile:docs",
			"--to",
			"on-file",
			"--yes",
		])
		.expect_code(0);
	assert!(!repo.exists("docs/source-sentry.lock"));
	let args = [
		"track",
		"docs/other.md",
		"--source",
		"/src/a.rs",
		"--lockfile",
		"docs",
	];

	for flag in ["--dry-run", "--yes"] {
		let run = repo.run(&[&args[..], &[flag]].concat());
		run.expect_code(0);
		assert!(
			run.stdout.contains("create  docs/source-sentry.lock"),
			"{run:?}"
		);
		assert!(!run.stdout.contains("intent-to-add"), "{run:?}");
	}
	assert_eq!(
		repo.git(&["diff", "--name-status"]),
		"M\tdocs/guide.md\nM\tdocs/source-sentry.lock"
	);
}

/// Moving a declaration out of the frontmatter, or removing its last source,
/// keeps the comments that come after a column-0 comment below it, indented
/// ones included: they belong to the next key.
#[test]
fn comments_below_a_declaration_stay_when_it_moves_or_changes() {
	let repo = TestRepo::init();
	let comments = "# heading for next key\n  # more about next key\ntitle: \
	                example\n---\n# Body\n";
	let original = format!(
		"---\nsource-sentry:\n  sources:\n    - path: /src/a.rs\n{comments}"
	);
	repo.write("docs/guide.md", &original);
	repo.commit_at("2026-10-01T10:00:00Z");

	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--from",
			"on-file",
			"--to",
			"lockfile:docs",
			"--yes",
		])
		.expect_code(0);
	assert_eq!(repo.read("docs/guide.md"), format!("---\n{comments}"));

	repo.git(&["rm", "--quiet", "--cached", "docs/source-sentry.lock"]);
	std::fs::remove_file(repo.path().join("docs/source-sentry.lock")).unwrap();
	repo.write("docs/guide.md", &original);
	repo
		.run(&["untrack", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	assert_eq!(
		repo.read("docs/guide.md"),
		format!("---\nsource-sentry: {{}}\n{comments}")
	);
}

/// Without a terminal and without `--yes`, nothing changes.
#[test]
fn without_a_terminal_or_yes_nothing_changes() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	// A change to attest, so that the plan is never empty, even when this
	// attestation falls in the same second as the one above.
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	let lockfile = repo.read("docs/source-sentry.lock");
	let run = repo.run(&["attest", "docs/guide.md"]);
	run.expect_code(1);
	assert!(run.stderr.contains("--yes"), "{}", run.stderr);
	assert!(
		run.stdout.contains("Attest docs/guide.md"),
		"the plan is shown"
	);
	assert_eq!(repo.read("docs/source-sentry.lock"), lockfile);

	let track = repo.run(&["track", "src/a.rs"]);
	track.expect_code(1);
	assert!(!repo.exists("src/source-sentry.lock"));
}

/// `--dry-run` prints the plan and writes nothing, even with
/// `--yes`.
#[test]
fn dry_run_changes_nothing() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");
	let lockfile = repo.read("docs/source-sentry.lock");
	for args in [
		&["attest", "docs/guide.md", "--dry-run"][..],
		&["attest", "docs/guide.md", "--dry-run", "--yes"],
		&["seal", "docs/guide.md", "--dry-run"],
		&["retire", "docs/guide.md", "--dry-run"],
	] {
		let run = repo.run(args);
		run.expect_code(0);
		assert!(
			run.stdout.contains("Dry run: nothing was written."),
			"{args:?}"
		);
		assert_eq!(repo.read("docs/source-sentry.lock"), lockfile, "{args:?}");
	}
	repo.run(&["track", "src/a.rs", "--dry-run"]).expect_code(0);
	assert!(!repo.exists("src/source-sentry.lock"));
}

#[test]
fn an_explicit_dry_run_prints_to_stdout_under_quiet() {
	let repo = TestRepo::init();
	for (args, expected) in [
		(
			&["track", "docs/guide.md", "--dry-run"][..],
			"Dry run: nothing was written.",
		),
		(&["migrate", "--dry-run"][..], "Nothing to change."),
		(&["init", "--dry-run"][..], "Candidates ("),
	] {
		let preview = repo.run(args);
		preview.expect_code(0);
		assert!(preview.stdout.contains(expected), "{preview:?}");

		let mut arguments = vec!["--quiet"];
		arguments.extend_from_slice(args);
		let quiet = repo.run(&arguments);
		quiet.expect_code(0);
		assert_eq!(quiet.stdout, preview.stdout);
		assert!(quiet.stderr.is_empty(), "{quiet:?}");
	}
	assert!(!repo.exists("docs/source-sentry.lock"));
}

/// Document paths are relative to the current directory, as in
/// git. Native drive-qualified paths work on Windows.
#[test]
fn paths_are_relative_to_the_current_directory() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/a.rs", "fn a() {}\nfn b() {}\n");

	let run = repo.run_in("docs", &["attest", "guide.md", "--dry-run"]);
	run.expect_code(0);
	assert!(run.stdout.contains("Attest guide.md"), "{}", run.stdout);
	let diff = repo.run_in("src", &["diff", "../docs/guide.md"]);
	diff.expect_code(0);
	assert!(
		diff
			.stdout
			.lines()
			.last()
			.unwrap()
			.contains("attest ../docs/guide.md"),
		"the printed command names the document from the same directory: {}",
		diff.stdout
	);

	let absolute = repo.path().join("docs").join("guide.md");
	let absolute = absolute.to_str().unwrap();
	if cfg!(windows) {
		repo.run(&["attest", absolute, "--dry-run"]).expect_code(0);
	}
	repo
		.run_in("src", &["-C", "..", "attest", "docs/guide.md", "--dry-run"])
		.expect_code(0);
	repo
		.run(&["attest", "docs/missing.md", "--yes"])
		.expect_code(2);
}

/// A remote document is tracked by identity in its
/// owner's lockfile, with sources rooted at the repository.
#[test]
fn remote_documents_are_tracked_by_identity() {
	let repo = TestRepo::init();
	let run = repo.run(&[
		"track",
		"abstract:intro-video",
		"--remote",
		"marketing",
		"--source",
		"/src/a.rs",
		"--url",
		"https://example.com/intro",
		"--yes",
	]);
	run.expect_code(0);
	let lockfile: Value =
		serde_json::from_str(&repo.read(".source-sentry/remotes/marketing.lock"))
			.unwrap();
	assert_eq!(
		lockfile["documents"]["abstract:intro-video"]["url"],
		"https://example.com/intro"
	);
	repo.commit_at("2026-10-01T10:00:00Z");
	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let video = document(&report, "abstract:intro-video");
	assert_eq!(video["mode"], "remote");
	assert_eq!(
		video["declared-in"],
		".source-sentry/remotes/marketing.lock"
	);
}

/// `track` writes classes, owners, a grace period
/// and a cadence, or `cadence: null`, and keeps the sources in the order
/// given.
#[test]
fn track_writes_the_declaration_it_is_given() {
	let repo = TestRepo::init();
	repo.write("src/b.rs", "fn b() {}\n");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--on-file",
			"--source",
			"/src/b.rs",
			"--pattern",
			"/src/*.rs",
			"--source",
			"/src/a.rs",
			"--owner",
			"platform",
			"--grace",
			"14",
			"--cadence",
			"2026-12-01",
			"FREQ=MONTHLY;INTERVAL=2",
			"--yes",
		])
		.expect_code(0);
	let guide = repo.read("docs/guide.md");
	let b = guide.find("'/src/b.rs'").expect("first source");
	let pattern = guide.find("'/src/*.rs'").expect("the pattern");
	let a = guide.find("'/src/a.rs'").expect("last source");
	assert!(b < pattern && pattern < a, "{guide}");
	assert!(guide.contains("grace: 14"), "{guide}");
	assert!(guide.contains("FREQ=MONTHLY;INTERVAL=2"), "{guide}");
	assert!(guide.contains("platform"), "{guide}");

	repo.write("docs/other.md", "# Other\n");
	repo
		.run(&[
			"track",
			"docs/other.md",
			"--on-file",
			"--no-cadence",
			"--no-reread",
			"--yes",
		])
		.expect_code(0);
	let other = repo.read("docs/other.md");
	assert!(other.contains("cadence: null"), "{other}");
	assert!(other.contains("reread: null"), "{other}");
}

/// `track` on a tracked document adds to its declaration where it is,
/// keeping the review it had.
#[test]
fn track_extends_a_tracked_document() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.write("src/b.rs", "fn b() {}\n");
	repo.commit_at("2026-10-03T10:00:00Z");

	let run = repo.run(&[
		"track",
		"docs/guide.md",
		"--source",
		"/src/b.rs",
		"--owner",
		"docs",
		"--yes",
	]);
	run.expect_code(0);
	assert!(
		run
			.stdout
			.contains("Extend the declaration of docs/guide.md"),
		"{}",
		run.stdout
	);
	// The plan lists the whole declaration as it will read, existing sources
	// included, not only what is added.
	assert!(run.stdout.contains("it will read:"), "{}", run.stdout);
	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	let entry = &lockfile["documents"]["guide.md"];
	assert_eq!(entry["owners"], json!(["docs"]));
	let sources = entry["sources"].as_array().unwrap();
	assert_eq!(sources.len(), 2, "{entry}");
	assert!(
		sources[0]["oid"].is_string(),
		"the old review stays: {entry}"
	);
	assert!(
		sources[1].get("oid").is_none(),
		"the new source is unattested: {entry}"
	);

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	let facts = &document(&report, "docs/guide.md")["facts"];
	assert!(
		facts.as_array().unwrap().contains(&json!("stale")),
		"{facts}"
	);
}

/// Extending refuses a source already declared, another placement, and a
/// bare `track` of a tracked document.
#[test]
fn track_refuses_what_cannot_extend() {
	let repo = TestRepo::init();
	repo.reviewed_guide();

	let duplicate =
		repo.run(&["track", "docs/guide.md", "--source", "src/a.rs", "--yes"]);
	assert_ne!(duplicate.code, 0);
	assert!(
		duplicate.stderr.contains("src/a.rs"),
		"{}",
		duplicate.stderr
	);

	let elsewhere = repo.run(&[
		"track",
		"docs/guide.md",
		"--on-file",
		"--owner",
		"docs",
		"--yes",
	]);
	assert_ne!(elsewhere.code, 0);
	assert!(
		elsewhere.stderr.contains("track --from"),
		"{}",
		elsewhere.stderr
	);

	let bare = repo.run(&["track", "docs/guide.md", "--yes"]);
	assert_ne!(bare.code, 0);
	assert!(bare.stderr.contains("already tracked"), "{}", bare.stderr);
	assert!(!repo.read("docs/guide.md").contains("source-sentry"));
}

/// `track` refuses a second spelling of a pattern as it refuses a second
/// spelling of a path: in one command line, and against the declaration it
/// extends. Nothing is written.
#[test]
fn track_refuses_a_second_spelling_of_a_pattern() {
	let repo = TestRepo::init();
	repo.write("docs/src/a.rs", "fn a() {}\n");
	repo.git(&["add", "."]);
	let refusal = "error: the sources `src/*.rs` and `/docs/src/*.rs` of \
	               `docs/guide.md` name the same pattern; declare it once\n";

	let both = repo.run(&[
		"track",
		"docs/guide.md",
		"--pattern",
		"docs/src/*.rs",
		"--pattern",
		"/docs/src/*.rs",
		"--yes",
	]);
	both.expect_code(2);
	assert_eq!(both.stderr, refusal);
	assert_eq!(repo.read("docs/guide.md"), "# Guide\n");

	let declared = "---\nsource-sentry:\n  sources:\n    - pattern: 'src/*.rs'\n---\n# Guide\n";
	repo.write("docs/guide.md", declared);
	let second = repo.run(&[
		"track",
		"docs/guide.md",
		"--pattern",
		"/docs/src/*.rs",
		"--yes",
	]);
	second.expect_code(2);
	assert_eq!(second.stderr, refusal);
	assert_eq!(repo.read("docs/guide.md"), declared);
}

/// `untrack` removes a declared source, and the others keep their review.
#[test]
fn untrack_removes_a_source() {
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

	let run =
		repo.run(&["untrack", "docs/guide.md", "--source", "src/b.rs", "--yes"]);
	run.expect_code(0);
	assert!(run.stdout.contains("1 source remains"), "{}", run.stdout);
	let lockfile: Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	let sources = lockfile["documents"]["guide.md"]["sources"]
		.as_array()
		.unwrap();
	assert_eq!(sources.len(), 1);
	assert_eq!(sources[0]["path"], "/src/a.rs");
	assert!(sources[0]["oid"].is_string());

	let report = repo.run(&["check", "--at", AT, "--format", "json"]).json();
	assert_eq!(
		document(&report, "docs/guide.md")["facts"],
		json!(["fresh"])
	);
}

#[test]
fn a_registration_only_announces_a_root_when_the_lockfile_creates_one() {
	let repo = TestRepo::init();
	let run = repo.run(&[
		"track",
		"abstract:example",
		"--remote",
		"legal",
		"--dry-run",
	]);
	run.expect_code(0);
	assert!(run.stdout.contains(", a new lockfile)"), "{}", run.stdout);
	assert!(!run.stdout.contains("becomes a root"), "{}", run.stdout);

	let local = ["track", "docs/guide.md", "--dry-run"];
	let run = repo.run(&local);
	run.expect_code(0);
	assert!(run.stdout.contains("becomes a root"), "{}", run.stdout);

	repo.write("docs/source-sentry.yaml", "root: false\n");
	let run = repo.run(&local);
	run.expect_code(0);
	assert!(run.stdout.contains(", a new lockfile)"), "{}", run.stdout);
	assert!(!run.stdout.contains("becomes a root"), "{}", run.stdout);
}

#[test]
fn untrack_without_sources_explains_how_to_remove_an_on_file_declaration() {
	let repo = TestRepo::init();
	repo.write("docs/guide.md", "---\nsource-sentry: {}\n---\n# Guide\n");
	let run = repo.run(&["untrack", "docs/guide.md"]);
	run.expect_code(64);
	assert!(
		run
			.stderr
			.contains("For an on-file document, delete its `source-sentry` key"),
		"{}",
		run.stderr
	);
}

/// `untrack` is how a missing source is fixed, and it refuses a source the
/// declaration does not have, or no source at all.
#[test]
fn untrack_fixes_a_missing_source_and_refuses_unknown_ones() {
	let repo = TestRepo::init();
	repo.reviewed_guide();
	repo.git(&["rm", "--quiet", "src/a.rs"]);
	repo.commit_at("2026-10-03T10:00:00Z");
	repo.run(&["check", "--at", AT]).expect_code(3);

	let unknown =
		repo.run(&["untrack", "docs/guide.md", "--source", "/src/z.rs", "--yes"]);
	assert_ne!(unknown.code, 0);
	assert!(
		unknown
			.stderr
			.contains("; `explain` lists the sources it declares\n"),
		"{}",
		unknown.stderr
	);
	assert!(!unknown.stderr.contains('\t'), "{:?}", unknown.stderr);
	repo
		.run(&["untrack", "docs/guide.md", "--yes"])
		.expect_code(64);

	repo
		.run(&["untrack", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-04T10:00:00Z");
	// No configuration error remains. With no source and no review left,
	// the document is unattested.
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(1);
	assert!(run.stdout.contains("unattested"), "{}", run.stdout);
	assert!(!run.stdout.contains("missing-source"), "{}", run.stdout);
}

/// A declaration holding one pattern under two spellings is refused as one
/// holding one path under two spellings is, so no selector can act on the
/// wrong one of them.
#[test]
fn two_spellings_of_one_pattern_are_refused() {
	let repo = TestRepo::init();
	repo.write("docs/src/a.rs", "fn a() {}\n");
	let declared = "---\nsource-sentry:\n  sources:\n    - pattern: \"src/*.rs\"\n    \
	                - pattern: \"/docs/src/*.rs\"\n---\n# Guide\n";
	repo.write("docs/guide.md", declared);
	repo.commit_at("2026-10-01T10:00:00Z");
	let problem = "docs/guide.md `source-sentry.sources[1].pattern`  \
	               `source-sentry.sources[1].pattern` repeats \
	               `source-sentry.sources[0].pattern`: both name `docs/src/*.rs`. \
	               Until the declaration is corrected, this document is not \
	               tracked";

	let check = repo.run(&["check", "--at", AT]);
	check.expect_code(3);
	assert!(
		check
			.stdout
			.contains(&format!("invalid-declaration  {problem}")),
		"{}",
		check.stdout
	);

	for command in [
		&[
			"attest",
			"docs/guide.md",
			"--source",
			"/docs/src/*.rs",
			"--yes",
		][..],
		&[
			"untrack",
			"docs/guide.md",
			"--pattern",
			"/docs/src/*.rs",
			"--yes",
		],
	] {
		let run = repo.run(command);
		run.expect_code(3);
		assert_eq!(
			run.stderr,
			format!(
				"error: `docs/guide.md` has errors to fix first:\n  - {}\n",
				problem.replacen("  ", ": ", 1)
			),
			"{command:?}"
		);
		assert_eq!(repo.read("docs/guide.md"), declared, "{command:?}");
	}
}

/// A pattern that lost its matches since it was declared does not block an
/// unrelated extension; only a new pattern must match.
#[test]
fn an_old_empty_pattern_does_not_block_an_extension() {
	let repo = TestRepo::init();
	repo.write("src/a.txt", "a\n");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--pattern",
			"/src/a*.txt",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.git(&["rm", "--quiet", "src/a.txt"]);
	repo.commit_at("2026-10-02T10:00:00Z");

	repo
		.run(&["track", "docs/guide.md", "--owner", "legal", "--yes"])
		.expect_code(0);
	let empty = repo.run(&[
		"track",
		"docs/guide.md",
		"--pattern",
		"/src/b*.txt",
		"--yes",
	]);
	assert_ne!(empty.code, 0);
	assert!(
		empty.stderr.contains("matches no tracked file"),
		"{}",
		empty.stderr
	);
}

/// A blank owner is refused on file as it is in a directory config.
#[test]
fn a_blank_owner_is_refused_on_file() {
	let repo = TestRepo::init();
	repo.write(
		"docs/guide.md",
		"---\nsource-sentry:\n  owners: ['  ']\n---\n# Guide\n",
	);
	repo.commit_at("2026-10-01T10:00:00Z");
	let run = repo.run(&["check", "--at", AT]);
	run.expect_code(3);
	assert!(run.stdout.contains("owners[0]"), "{}", run.stdout);
	assert!(run.stdout.contains("blank"), "{}", run.stdout);
}

/// With `-C`, the suggested `git add` names the repository, so that it
/// works from where the command was run.
#[test]
fn the_git_add_hint_follows_repo() {
	let repo = TestRepo::init();
	let run = repo.run_in(
		"src",
		&[
			"-C",
			"..",
			"track",
			"docs/guide.md",
			"--source",
			"/src/a.rs",
			"--yes",
		],
	);
	run.expect_code(0);
	assert!(
		run
			.stdout
			.contains("git -C .. add -- docs/source-sentry.lock"),
		"{}",
		run.stdout
	);
}
