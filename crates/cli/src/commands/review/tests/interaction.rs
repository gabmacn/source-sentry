//! Queue selection, prompts, expectation refusals, and display regressions.

use serde_json::json;
use source_sentry_core::model::Outcome;
use std::fmt::Write as _;

use super::super::opening::Opening;
use super::super::{Answer, session, state::State};
use super::support::{Repo, Script, Step, local};
use crate::commands::apply::tests::save_before_commit_check;
use crate::exit;

#[test]
fn line_review_reasks_about_an_edited_document_unless_forced() {
	for force in [false, true] {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		let mut args = repo.args(&[]);
		args.plain = true;
		args.force = force;
		let mut script = Script::new(
			&repo,
			[
				Step::Change(
					"docs/a.md",
					"# Revised guide\n".to_owned(),
					Answer::Reread,
				),
				Step::Answer(Some(Answer::Quit)),
			],
		);

		session::run(&repo.workspace(), &args, &mut script).unwrap();

		assert_eq!(script.shown.len(), if force { 1 } else { 2 });
		assert_eq!(!repo.entry("docs/a.md")["reviewed"].is_null(), force);
		let notice = script
			.messages
			.iter()
			.find(|text| text.contains("changed after the question was asked"))
			.unwrap();
		assert!(notice.contains("--force"), "{notice}");
		assert_eq!(notice.contains("Recording anyway"), force, "{notice}");
	}
}

#[test]
fn forced_on_file_reread_restages_after_a_body_edit() {
	let repo = Repo::new(json!({}));
	repo.write("docs/a.md", "---\nsource-sentry: {}\n---\n# Guide\n");
	repo.commit();
	let mut args = repo.args(&["docs/a.md"]);
	args.plain = true;
	args.force = true;
	let mut script = Script::answers(&repo, &[Answer::Reread]);
	let path = repo.directory.path().join("docs/a.md");
	save_before_commit_check(move || {
		std::fs::write(path, "---\nsource-sentry: {}\n---\n# Saved guide\n")
			.unwrap();
	});

	session::run(&repo.workspace(), &args, &mut script).unwrap();

	let document = repo.read("docs/a.md");
	assert!(document.contains("reviewed:"), "{document}");
	assert!(document.ends_with("# Saved guide\n"), "{document}");
	assert_eq!(script.shown, [local("docs/a.md")]);
	assert!(script.messages[0].contains("Recording anyway because of `--force`"));
	assert_eq!(script.messages[1], "Recorded docs/a.md (reread).");
}

/// Every advertised answer works, Enter leaves a document, and `s` is absent.
#[test]
fn one_letter_answers_and_the_empty_default() {
	for (key, answer) in [
		("", Answer::Next),
		("n", Answer::Next),
		("y", Answer::Yes),
		("r", Answer::Reread),
		("a", Answer::All),
		("d", Answer::Diff),
		("e", Answer::Edit),
		("q", Answer::Quit),
	] {
		assert_eq!(Answer::parse(key), Some(answer));
	}
	assert_eq!(Answer::parse("s"), None);
	assert_eq!(Answer::parse("yes"), None);
}

/// A session opens once with the facts of its starting queue, counting named
/// documents when any were named; an empty queue has no opening.
#[test]
fn a_session_opens_with_its_facts_unless_the_queue_is_empty() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}, "docs/fresh.md": {}}),
	);
	repo.attest("docs/fresh.md");
	let mut script = Script::answers(&repo, &[Answer::Next, Answer::Quit]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.openings,
		[Opening {
			reviewer: Some("Test Reviewer".to_owned()),
			context: "default".to_owned(),
			projects: 1,
			queued: 2,
			tracked: 3,
			outcomes: vec![(Outcome::Warn, 2)],
		}]
	);
	let mut script = Script::answers(&repo, &[Answer::Quit]);
	repo
		.run(&["docs/b.md", "docs/fresh.md"], &mut script)
		.unwrap();
	assert_eq!(
		(script.openings[0].queued, script.openings[0].tracked),
		(1, 2)
	);
	repo.attest("docs/a.md");
	repo.attest("docs/b.md");
	let mut script = Script::answers(&repo, &[]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.openings, []);
	assert_eq!(script.shown, []);
}

/// The display has one shape: a ruled position, the document with its
/// outcome, then each file with its counts, object names and located lines.
#[test]
fn a_document_is_displayed_with_a_rule_a_header_and_located_lines() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.attest("docs/a.md");
	repo.write(
		"src/a.rs",
		"old a
	fn new() {}
",
	);
	let mut script = Script::answers(&repo, &[Answer::Quit]);
	repo.run(&[], &mut script).unwrap();
	let root = repo
		.workspace()
		.display_path(&source_sentry_core::model::RepoPath::new("src").unwrap());
	let shown = script.displays[0].replace(root.trim_end_matches("src"), "");
	assert_eq!(
		shown,
		[
			"",
			&format!("── 1 of 1 {}", "─".repeat(90)),
			&format!("  docs/a.md{}warn  due (review at once)", " ".repeat(63)),
			"",
			&format!("  src/a.rs{}+1 -0   ffc7496 → 30bb147", " ".repeat(65)),
			"  │ src/a.rs:1",
			"  │    1   old a",
			"  │    2 +     fn new() {}",
			"",
		]
		.join(
			"
"
		)
	);
}

/// Context severity precedes dependency and lexical ordering within a tier.
#[test]
fn queue_orders_outcomes_then_upstreams_then_paths() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "z.md"}]}, "docs/b.md": {}, "docs/z.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/critical.md": {"classes": ["critical"]}}),
	);
	repo.write(".source-sentry/source-sentry.yaml", "version: 1\ndefine:\n  classes:\n    critical: {}\n  contexts:\n    production:\n      fallback: warn\n      rules:\n        - classes: [critical]\n          facts: [unattested]\n          outcome: fail\n");
	let mut args = repo.args(&[]);
	args.context = "production".to_owned();
	let mut script = Script::answers(&repo, &[Answer::Next; 4]);
	session::run(&repo.workspace(), &args, &mut script).unwrap();
	assert_eq!(
		script.shown,
		[
			local("docs/critical.md"),
			local("docs/b.md"),
			local("docs/z.md"),
			local("docs/a.md")
		]
	);
	assert!(script.displays[0].contains("── 1 of 4 ─"));
}

/// Explicit selection excludes other pending documents and ignores fresh ones.
#[test]
fn named_documents_limit_the_queue_and_fresh_documents_drop_out() {
	let repo =
		Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}, "docs/fresh.md": {}}));
	repo.attest("docs/fresh.md");
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	repo
		.run(&["docs/b.md", "docs/fresh.md"], &mut script)
		.unwrap();
	assert_eq!(script.shown, [local("docs/b.md")]);
	assert!(script.summary().contains("1 document still needs review"));
	assert!(repo.entry("docs/fresh.md")["reviewed"].is_object());
	let mut script = Script::answers(&repo, &[]);
	assert_eq!(repo.run(&["missing.md"], &mut script).unwrap_err().code, 2);
}

/// `y` records sources immediately, while `r` also records the document reread.
#[test]
fn yes_and_reread_share_attestation_writes_and_reviewer_defaults() {
	for (answer, reread) in [(Answer::Yes, false), (Answer::Reread, true)] {
		let repo = Repo::new(
			json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}}),
		);
		let mut args = repo.args(&[]);
		if reread {
			args.reviewer = Some("Named Reviewer".to_owned());
		}
		let mut script = Script::answers(&repo, &[answer, Answer::Quit]);
		session::run(&repo.workspace(), &args, &mut script).unwrap();
		let entry = repo.entry("docs/a.md");
		assert_eq!(entry["reviewed"].is_object(), reread);
		assert_eq!(
			entry["sources"][0]["reviewed"]["by"],
			if reread {
				"Named Reviewer"
			} else {
				"Test Reviewer"
			}
		);
		assert!(
			entry["sources"][0]["oid"]
				.as_str()
				.unwrap()
				.ends_with(&repo.git(&["hash-object", "src/a.rs"]))
		);
		assert!(repo.entry("docs/b.md")["reviewed"].is_null());
		assert!(script.summary().contains("Recorded 1 review"));
	}
}

/// Each answer is written from the lockfile as the answer before left it, so
/// a session never refuses an answer because of its own earlier write, even
/// where the lockfile held line endings that the first write replaces.
#[test]
fn answers_in_one_lockfile_are_each_written_from_a_fresh_read() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.write(".gitattributes", "* text=auto\n");
	let lockfile: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let pretty = serde_json::to_string_pretty(&lockfile).unwrap();
	repo.write("source-sentry.lock", &pretty);
	repo.commit();
	repo.write("source-sentry.lock", &pretty.replace('\n', "\r\n"));

	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Yes]);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	for document in ["docs/a.md", "docs/b.md"] {
		assert!(
			repo.entry(document)["sources"][0]["reviewed"].is_object(),
			"{document}"
		);
	}
	assert!(script.summary().contains("Recorded 2 reviews"));
}

/// Documents without sources always record a reread, for both positive keys.
#[test]
fn sourceless_yes_and_reread_both_record_a_reread() {
	for answer in [Answer::Yes, Answer::Reread] {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		let mut script = Script::answers(&repo, &[answer]);
		repo.run(&[], &mut script).unwrap();
		assert!(repo.entry("docs/a.md")["reviewed"].is_object());
		assert!(script.summary().contains("0 documents still need review"));
	}
}

/// A changed source refuses the old `y`, displays a new comparison, and
/// records only after the next answer approves that comparison.
#[test]
fn changed_sources_refuse_yes_and_are_shown_again() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	let mut script = Script::new(
		&repo,
		[
			Step::Change("src/a.rs", "new a\n".to_owned(), Answer::Yes),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/a.md")]);
	assert_ne!(
		script.comparisons[0].expectations,
		script.comparisons[1].expectations
	);
	assert!(script.messages[0].contains("was not recorded"));
	assert!(script.summary().contains("Recorded 1 review"));
}

#[test]
fn a_reread_added_at_the_prompt_is_preserved() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let external = json!({
		"schema": 1, "retired": {},
		"documents": {"docs/a.md": {
			"reviewed": {"at": "2026-11-01T10:00:00Z", "by": "External Editor"}
		}}
	})
	.to_string();
	let mut script = Script::new(
		&repo,
		[Step::Change(
			"source-sentry.lock",
			external.clone(),
			Answer::Yes,
		)],
	);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown, [local("docs/a.md")]);
	assert!(script.messages[0].contains("was not recorded"));
	assert!(script.summary().contains("Recorded 0 reviews"));
	assert_eq!(repo.read("source-sentry.lock"), external);
}

#[test]
fn a_source_review_edited_at_the_prompt_is_preserved_at_the_same_oid() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.attest("docs/a.md");
	repo.commit();
	repo.write("src/a.rs", "new a\n");
	let mut lock: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	lock["documents"]["docs/a.md"]["sources"][0]["reviewed"] =
		json!({"at": "2026-11-01T10:00:00Z", "by": "External Editor"});
	let external = lock.to_string();
	let mut script = Script::new(
		&repo,
		[
			Step::Change("source-sentry.lock", external.clone(), Answer::Yes),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown, [local("docs/a.md"), local("docs/a.md")]);
	assert_eq!(
		script.comparisons[0].expectations,
		script.comparisons[1].expectations
	);
	assert!(script.messages[0].contains("was not recorded"));
	assert_eq!(repo.read("source-sentry.lock"), external);
}

#[test]
fn a_review_can_record_after_an_unrelated_lockfile_entry_changes() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	let reviewed = json!({"at": "2026-11-01T10:00:00Z", "by": "External Editor"});
	let external = json!({
		"schema": 1, "retired": {},
		"documents": {"docs/a.md": {}, "docs/b.md": {"reviewed": reviewed}}
	})
	.to_string();
	let mut script = Script::new(
		&repo,
		[Step::Change("source-sentry.lock", external, Answer::Yes)],
	);
	repo.run(&["docs/a.md"], &mut script).unwrap();

	assert!(script.summary().contains("Recorded 1 review"));
	assert_eq!(repo.entry("docs/b.md")["reviewed"], reviewed);
}

#[test]
fn a_save_to_the_same_lockfile_after_staging_leaves_the_question_open() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {}
	}));
	let root = repo.directory.path();
	let index = root.join(".git/index");
	let before_index = std::fs::read(&index).unwrap();
	let lock = root.join("source-sentry.lock");
	let mut external: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	external["documents"]["docs/b.md"]["reviewed"] =
		json!({"at": "2026-11-01T10:00:00Z", "by": "External reviewer"});
	let saved = serde_json::to_string_pretty(&external).unwrap();
	let replacement = saved.clone();
	save_before_commit_check(move || std::fs::write(lock, replacement).unwrap());

	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Quit]);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown, [local("docs/a.md"), local("docs/a.md")]);
	assert!(script.messages.iter().any(|message| {
		message.contains("This review of docs/a.md was not recorded.")
	}));
	assert_eq!(repo.read("source-sentry.lock"), saved);
	assert_eq!(std::fs::read(index).unwrap(), before_index);
	assert!(std::fs::read_dir(root).unwrap().all(|entry| {
		!entry
			.unwrap()
			.file_name()
			.to_string_lossy()
			.ends_with(".source-sentry.tmp")
	}));
}

#[test]
fn a_claim_removed_at_the_prompt_leaves_the_queue() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {}
	}));
	let external = json!({
		"schema": 1, "retired": {}, "documents": {"docs/b.md": {}}
	})
	.to_string();
	let mut script = Script::new(
		&repo,
		[
			Step::Change("source-sentry.lock", external, Answer::Yes),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	assert!(
		script.messages[0].contains("This review of docs/a.md was not recorded.")
	);
	assert!(repo.entry("docs/a.md").is_null());
	assert_eq!(repo.entry("docs/b.md")["reviewed"]["by"], "Test Reviewer");
}

#[test]
fn an_answer_after_a_file_disappears_reports_the_refresh_error() {
	for (path, diagnostic) in [
		("src/a.rs", "missing-source"),
		("docs/a.md", "missing-document"),
	] {
		let repo =
			Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
		let original = repo.read("source-sentry.lock");
		let mut script = Script::new(&repo, [Step::Move(path, "saved")]);

		let failure = repo.run(&[], &mut script).unwrap_err();

		assert_eq!(script.shown, [local("docs/a.md")]);
		assert_eq!(failure.code, exit::CONFIGURATION);
		assert!(failure.message.starts_with(
			"This review of docs/a.md was not recorded.\ncannot review this working tree:"
		), "{}", failure.message);
		assert!(failure.message.contains(diagnostic), "{}", failure.message);
		assert_eq!(repo.read("source-sentry.lock"), original);
	}
}

#[test]
fn an_answer_after_the_config_becomes_invalid_reports_the_refusal() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	let original = repo.read("source-sentry.lock");
	let mut script = Script::new(
		&repo,
		[Step::Change(
			".source-sentry/source-sentry.yaml",
			"version: wrong\n".to_owned(),
			Answer::Yes,
		)],
	);

	let failure = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(script.shown, [local("docs/a.md")]);
	assert_eq!(failure.code, exit::CONFIGURATION);
	assert!(
		failure.message.starts_with(
			"This review of docs/a.md was not recorded.\nthe configs are invalid:"
		),
		"{}",
		failure.message
	);
	assert!(failure.message.contains("`wrong` is not a whole number"));
	assert_eq!(repo.read("source-sentry.lock"), original);
}

#[test]
fn a_refused_stale_answer_is_reported_when_refresh_fails() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	let original = repo.read("source-sentry.lock");
	let config = repo
		.directory
		.path()
		.join(".source-sentry/source-sentry.yaml");
	save_before_commit_check(move || {
		std::fs::write(config, "version: wrong\n").unwrap();
	});
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	let failure = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(failure.code, exit::CONFIGURATION);
	assert!(
		failure
			.message
			.starts_with("This review of docs/a.md was not recorded.\n"),
		"{}",
		failure.message
	);
	assert!(failure.message.contains("`wrong` is not a whole number"));
	assert_eq!(repo.read("source-sentry.lock"), original);
}

/// Changes to pattern membership receive the same exact-expectation check.
#[test]
fn a_new_pattern_member_refuses_the_displayed_comparison() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/*.rs"}]}}));
	let mut script = Script::new(
		&repo,
		[
			Step::Change("src/c.rs", "new member\n".to_owned(), Answer::Yes),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown.len(), 2);
	assert!(repo.entry("docs/a.md")["sources"][0]["members"].is_null());
}

/// EOF and `q` preserve both skipped documents and unvisited documents.
#[test]
fn quitting_and_end_of_input_leave_the_rest_unchanged() {
	for answer in [None, Some(Answer::Quit)] {
		let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
		let before = repo.read("source-sentry.lock");
		let mut script = Script::new(&repo, [Step::Answer(answer)]);
		repo.run(&[], &mut script).unwrap();
		assert_eq!(repo.read("source-sentry.lock"), before);
		assert!(script.summary().contains("2 documents still need review"));
		assert!(
			script
				.summary()
				.contains(&format!("{} check", repo.workspace().command_prefix()))
		);
	}
}

/// Full diff viewing preserves the approved comparison and resumes its prompt.
#[test]
fn full_diff_is_not_capped_and_returns_to_the_same_prompt() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.write(
		"src/a.rs",
		&(0..90).fold(String::new(), |mut text, index| {
			writeln!(text, "line {index}").unwrap();
			text
		}),
	);
	let mut script = Script::answers(&repo, &[Answer::Diff, Answer::Next]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown.len(), 1);
	assert!(script.displays[0].contains("+90 -0   unattested → "));
	assert!(script.displays[0].contains("50 more diff lines · d opens"));
	assert!(script.diffs[0].contains("  90 + line 89"));
	assert!(!script.displays[0].contains("+ line 89"));
	let source = repo.workspace().display_path(
		&source_sentry_core::model::RepoPath::new("src/a.rs").unwrap(),
	);
	assert!(script.displays[0].contains(&format!("{source}:1")));
}

/// Configuration errors and dependency cycles refuse before a prompt or write.
#[test]
fn configuration_errors_refuse_before_the_first_prompt() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "b.md"}]}, "docs/b.md": {"sources": [{"path": "a.md"}]}}),
	);
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	assert_eq!(repo.run(&[], &mut script).unwrap_err().code, 3);
	assert_eq!(script.shown, []);
	let other = Repo::new(json!({"docs/a.md": {}}));
	assert_eq!(
		State::load(&other.workspace(), "missing")
			.unwrap()
			.fallbacks
			.len(),
		1
	);
}

/// A sealed record is never queued even when explicitly selected.
#[test]
fn sealed_records_are_never_queued() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let oid = repo.git(&["hash-object", "docs/a.md"]);
	repo.write("source-sentry.lock", &json!({"schema": 1, "retired": {}, "documents": {"docs/a.md": {"seal": {"oid": format!("sha1:{oid}"), "at": "2026-10-02T10:00:00Z", "by": "Earlier Reviewer"}}}}).to_string());
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	repo.run(&["docs/a.md"], &mut script).unwrap();
	assert_eq!(script.shown, []);
}

/// Committed drift whose deadline has passed is queued and can be reviewed
/// with either positive answer.
#[test]
fn overdue_documents_are_queued_and_reviewed() {
	for answer in [Answer::Yes, Answer::Reread] {
		let repo =
			Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
		repo.attest("docs/a.md");
		repo.commit();
		repo.write("src/a.rs", "committed change\n");
		repo.commit();
		let mut script = Script::answers(&repo, &[answer]);
		repo.run(&[], &mut script).unwrap();
		assert!(script.displays[0].contains("overdue"));
		assert_eq!(script.shown, [local("docs/a.md")]);
		assert!(script.summary().contains("0 documents still need review"));
	}
}

/// Losing the last member invalidates the displayed expectation before an
/// empty new pattern can be refused on its own terms.
#[test]
fn losing_the_last_member_of_a_new_pattern_redisplays_it() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/a*.rs"}]}}));
	let mut script = Script::new(
		&repo,
		[
			Step::Move("src/a.rs", "src/a.saved"),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/a.md")]);
	assert_eq!(script.comparisons[1].expectations, []);
	assert!(script.messages[0].contains("was not recorded"));
	assert!(repo.entry("docs/a.md")["sources"][0]["members"].is_null());
}

/// A document whose review cannot be recorded is asked about again, and the
/// session goes on to the others. The closing is shown, then the exit code
/// says that the answer was not recorded.
#[test]
fn an_answer_that_cannot_be_recorded_leaves_the_session_running() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]},
		"docs/b.md": {},
	}));
	let mut script =
		Script::answers(&repo, &[Answer::Yes, Answer::Next, Answer::Yes]);
	let failure = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(
		script.shown,
		[local("docs/a.md"), local("docs/a.md"), local("docs/b.md")]
	);
	assert!(
		script.messages[0]
			.starts_with("docs/a.md was not recorded: the pattern `/src/*.zig`"),
		"{}",
		script.messages[0]
	);
	assert!(repo.entry("docs/b.md")["reviewed"].is_object());
	assert!(
		script
			.summary()
			.starts_with("Recorded 1 review.\n  docs/b.md (reread)\n1 document"),
		"{}",
		script.summary()
	);
	assert_eq!(failure.code, exit::REFUSED);
	assert!(
		failure.message.starts_with(
			"1 answer was not recorded:\n  - docs/a.md: the pattern `/src/*.zig`"
		),
		"{}",
		failure.message
	);
}

/// A document that is refused within a batch is treated as one answered on
/// its own: the others are recorded and the session asks about it again,
/// however often the batch is repeated. The exit code reports it once, unless
/// a later answer recorded it.
#[test]
fn a_document_refused_in_a_batch_leaves_the_session_running() {
	for corrected in [false, true] {
		let repo = Repo::new(json!({
			"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
			"docs/b.md": {"sources": [{"pattern": "/src/*.zig"}]},
			"docs/c.md": {"sources": [{"path": "/src/b.rs"}]},
		}));
		let mut steps = vec![
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
		];
		if corrected {
			steps.extend([
				Step::Change("src/new.zig", "new\n".to_owned(), Answer::Yes),
				Step::Answer(Some(Answer::Yes)),
			]);
		} else {
			steps.push(Step::Answer(Some(Answer::Next)));
		}
		let mut script = Script::new(&repo, steps);
		let result = repo.run(&[], &mut script);

		assert_eq!(script.confirmations, [(3, 2), (1, 0)]);
		assert_eq!(script.shown[0], local("docs/a.md"));
		assert!(
			script.shown[1..]
				.iter()
				.all(|shown| *shown == local("docs/b.md")),
			"{:?}",
			script.shown
		);
		assert_eq!(
			script.messages[..2],
			["Recorded docs/a.md.", "Recorded docs/c.md."]
		);
		for (summary, recorded) in [
			(&script.messages[2], "\n    - docs/a.md\n    - docs/c.md"),
			(&script.messages[3], " none"),
		] {
			assert!(
				summary.starts_with(&format!(
					"Review batch finished with failures.\n  Recorded in this batch:{recorded}\n  Failed while reviewing docs/b.md: the pattern `/src/*.zig`"
				)),
				"{summary}"
			);
		}

		assert_eq!(
			repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object(),
			corrected
		);
		if corrected {
			result.unwrap();
			continue;
		}
		let failure = result.unwrap_err();
		assert_eq!(failure.code, exit::REFUSED);
		assert!(
			failure.message.starts_with(
				"1 answer was not recorded:\n  - docs/b.md: the pattern `/src/*.zig`"
			),
			"{}",
			failure.message
		);
	}
}

/// Once the declaration is corrected and the review recorded, nothing is
/// left to report.
#[test]
fn a_corrected_document_is_recorded_after_its_refusal() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]}}));
	let corrected = repo.read("source-sentry.lock").replace("*.zig", "a*.rs");
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("source-sentry.lock", corrected)]),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.shown.len(), 4);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
}

/// A write that fails concerns more than one document, so it ends the
/// session.
#[test]
fn a_failed_write_ends_the_session() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	repo.git(&["update-index", "--skip-worktree", "source-sentry.lock"]);
	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Quit]);
	let failure = repo.run(&[], &mut script).unwrap_err();
	assert_eq!(failure.code, exit::OPERATIONAL);
	assert_eq!(script.shown, [local("docs/a.md")]);
}

/// An error that ends the session keeps its own exit code and names the
/// answers that could not be recorded before it, whether it stops a single
/// answer or a batch. An answer refused in that batch is named once.
#[test]
fn an_error_that_ends_the_session_names_the_answers_not_recorded() {
	for (alone, batch) in [(true, false), (true, true), (false, true)] {
		let repo = Repo::new(json!({
			"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]},
		}));
		repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
		repo.write("z/b.md", "# B\n");
		repo.write(
			"z/source-sentry.lock",
			r#"{"schema":1,"documents":{"b.md":{}},"retired":{}}"#,
		);
		repo.commit();
		repo.git(&["update-index", "--skip-worktree", "z/source-sentry.lock"]);

		let mut steps = Vec::new();
		if alone {
			steps.extend([
				Step::Answer(Some(Answer::Yes)),
				Step::Answer(Some(Answer::Next)),
			]);
		}
		if batch {
			steps.extend([Step::Answer(Some(Answer::All)), Step::ConfirmRereads]);
		} else {
			steps.push(Step::Answer(Some(Answer::Yes)));
		}
		let mut script = Script::new(&repo, steps);
		let failure = repo.run(&[], &mut script).unwrap_err();

		assert_eq!(failure.code, exit::OPERATIONAL);
		assert!(
			failure
				.message
				.contains("cannot change z/source-sentry.lock"),
			"{}",
			failure.message
		);
		assert!(
			failure.message.contains(
				"\n1 answer was not recorded:\n  - docs/a.md: the pattern `/src/*.zig`"
			),
			"{}",
			failure.message
		);
		assert_eq!(
			failure.message.matches("the pattern `/src/*.zig`").count(),
			1,
			"{}",
			failure.message
		);
	}
}

/// A reviewer under whose name nothing can be recorded, named or taken from
/// git's configuration, is refused before the first question, with the
/// reason `attest` gives.
#[test]
fn an_invalid_reviewer_is_refused_before_the_first_question() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let refused = |given: Option<&str>, reason: &str| {
		let mut args = repo.args(&[]);
		args.reviewer = given.map(str::to_owned);
		let mut script = Script::answers(&repo, &[Answer::Yes]);
		let failure =
			session::run(&repo.workspace(), &args, &mut script).unwrap_err();

		assert_eq!(failure.code, exit::REFUSED);
		assert_eq!(failure.message, reason);
		assert_eq!(script.shown, []);
	};

	refused(
		Some("person@example.com"),
		"the reviewer `person@example.com` cannot be written: only names are recorded, never email addresses",
	);
	refused(
		Some(" "),
		"the reviewer ` ` cannot be written: it is blank; omit it to use the default name, if one is configured",
	);

	for key in ["user.name", "source-sentry.reviewer"] {
		repo.git(&["config", key, "person@host"]);
		refused(
			None,
			"the reviewer `person@host` cannot be written: only names are recorded, never email addresses",
		);
		repo.git(&["config", key, "Test Reviewer"]);
	}
}

/// A failed batch names its own successful writes, the failure, and the
/// documents left alone. Earlier answers belong to the session alone.
#[test]
fn a_failed_bulk_write_accounts_for_every_item_in_the_batch() {
	let repo = Repo::new(json!({
		"docs/0.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"zz/c.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("z/b.md", "# B\n");
	repo.write("z/code.rs", "code\n");
	repo.write("z/source-sentry.lock", r#"{"schema":1,"documents":{"b.md":{"sources":[{"path":"/code.rs"}]}},"retired":{}}"#);
	repo.commit();
	let before = repo.read("z/source-sentry.lock");
	repo.git(&["update-index", "--skip-worktree", "z/source-sentry.lock"]);

	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
		],
	);
	let failure = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(failure.code, crate::exit::OPERATIONAL);
	assert!(
		failure
			.message
			.contains("Recorded in this batch:\n    - docs/a.md\n"),
		"{}",
		failure.message
	);
	assert!(
		failure.message.contains(
			"Failed while reviewing z/b.md: cannot change z/source-sentry.lock"
		),
		"{}",
		failure.message
	);
	assert!(failure.message.ends_with("Not attempted: none"));
	assert!(!failure.message.contains("docs/0.md"));
	assert_eq!(
		script.messages,
		[
			"Recorded docs/0.md.",
			"Recorded docs/a.md.",
			"Recorded zz/c.md."
		]
	);
	assert!(repo.entry("docs/a.md")["sources"][0]["oid"].is_string());
	assert_eq!(repo.read("z/source-sentry.lock"), before);
	assert!(repo.entry("zz/c.md")["sources"][0]["oid"].is_string());
}

/// A failure to reevaluate after a write leaves that review recorded.
#[test]
fn a_failed_refresh_after_a_bulk_write_reports_the_review_as_recorded() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
			Step::ChangeAfterReview(
				".source-sentry/source-sentry.yaml",
				"version: 999\n".to_owned(),
			),
		],
	);
	let failure = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(failure.code, crate::exit::CONFIGURATION);
	assert!(
		failure
			.message
			.contains("Recorded in this batch:\n    - docs/a.md\n")
	);
	assert!(
		failure
			.message
			.contains("Failed while reviewing docs/b.md:")
	);
	assert!(failure.message.ends_with("Not attempted: none"));
	assert_eq!(script.messages, ["Recorded docs/a.md."]);
	assert!(repo.entry("docs/a.md")["sources"][0]["oid"].is_string());
}

/// A source that git lists as unmerged is announced with the document, and an
/// answer for it is refused without ending the session.
#[test]
fn an_unmerged_source_is_announced_and_not_recorded() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]}
	}));
	repo.conflict("src/a.rs");
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Next)),
			Step::Answer(Some(Answer::Yes)),
		],
	);

	repo.run(&[], &mut script).unwrap_err();

	assert!(
		script.displays[0].contains("Git lists a file of `/src/a.rs` as unmerged"),
		"{}",
		script.displays[0]
	);
	assert!(
		script.messages[0].starts_with(
			"docs/a.md was not recorded: `docs/a.md` cannot be attested while git lists `src/a.rs` as unmerged."
		),
		"{}",
		script.messages[0]
	);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object());
}
