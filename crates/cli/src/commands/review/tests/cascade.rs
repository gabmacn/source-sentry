//! Queue rebuilding, skipped and reviewed checkpoints, and bulk review bounds.

use serde_json::json;

use super::super::Answer;
use super::support::{Repo, Script, Step, local};

/// Reviewing an upstream drops dependents whose only pending fact clears.
#[test]
fn clearing_upstream_staleness_drops_the_dependent_without_an_answer() {
	let repo = Repo::new(
		json!({"docs/index.md": {"sources": [{"path": "z.md"}]}, "docs/z.md": {"sources": [{"path": "/src/a.rs"}]}}),
	);
	repo.attest("docs/z.md");
	repo.attest("docs/index.md");
	repo.commit();
	repo.write("src/a.rs", "changed\n");
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/z.md")]);
	assert!(script.summary().contains("0 documents still need review"));
}

/// An approval with no direct changes advances the queue without claiming
/// a review. The document still needs its upstream to be reviewed.
#[test]
fn waiting_on_an_upstream_alone_records_no_review() {
	let repo = Repo::new(json!({
		"docs/index.md": {"sources": [{"path": "z.md"}]},
		"docs/z.md": {"sources": [{"path": "/src/a.rs"}]},
	}));
	repo.attest("docs/z.md");
	repo.attest("docs/index.md");
	repo.commit();
	repo.write("src/a.rs", "changed\n");
	let before = repo.read("source-sentry.lock");
	let mut script = Script::answers(&repo, &[Answer::Yes]);
	repo.run(&["docs/index.md"], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/index.md")]);
	assert!(
		script.messages.iter().any(|message| {
			message.contains("Waiting for review of") && message.contains("z.md")
		}),
		"{:?}",
		script.messages
	);
	assert!(script.summary().contains("Recorded 0 reviews"));
	assert_eq!(repo.read("source-sentry.lock"), before);
}

/// An unchanged skipped document stays skipped through unrelated writes.
#[test]
fn next_does_not_repeat_after_an_unrelated_write() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}}),
	);
	let mut script = Script::answers(&repo, &[Answer::Next, Answer::Yes]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	assert!(script.summary().contains("1 document still needs review"));
}

/// `n` skips the state at its answer, including changes made while the
/// document's prompt was open; only a subsequent change can queue it again.
#[test]
fn next_does_not_retry_a_change_that_precedes_the_answer() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	let mut script = Script::new(
		&repo,
		[Step::Change(
			"src/a.rs",
			"changed before n\n".to_owned(),
			Answer::Next,
		)],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md")]);
	assert!(script.summary().contains("1 document still needs review"));
}

/// A skipped document returns only after one of its sources changes.
#[test]
fn an_edit_requeues_a_skipped_document_with_changed_sources() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}}),
	);
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Next)),
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("src/a.rs", "edited source\n".to_owned())]),
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.shown,
		[
			local("docs/a.md"),
			local("docs/b.md"),
			local("docs/b.md"),
			local("docs/a.md")
		]
	);
	assert!(
		script
			.displays
			.last()
			.unwrap()
			.contains("Sources changed during this session")
	);
	assert!(script.summary().contains("0 documents still need review"));
}

/// A previously recorded review returns after a later edit changes a source.
#[test]
fn a_reviewed_document_returns_after_a_later_change() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}}),
	);
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("src/a.rs", "edited after review\n".to_owned())]),
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Reread)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.shown,
		[
			local("docs/a.md"),
			local("docs/b.md"),
			local("docs/b.md"),
			local("docs/a.md")
		]
	);
	assert!(script.summary().contains("Recorded 3 reviews"));
	assert!(
		script
			.displays
			.last()
			.unwrap()
			.contains("Sources changed during this session")
	);
}

/// Re-evaluation adds documents that were fresh before an editor visit.
#[test]
fn newly_stale_documents_join_the_remaining_queue() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {"sources": [{"path": "/src/b.rs"}]}}),
	);
	repo.attest("docs/b.md");
	repo.commit();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![
				("docs/a.md", "# Revised document\n".to_owned()),
				("src/b.rs", "edited source\n".to_owned()),
			]),
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.shown,
		[local("docs/a.md"), local("docs/a.md"), local("docs/b.md")]
	);
	assert!(script.displays[2].contains("Sources changed during this session"));
	assert!(script.summary().contains("0 documents still need review"));
}

/// Editing a document changes the diff of dependents that use its contents.
#[test]
fn editing_a_source_document_is_seen_by_its_dependents() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/index.md": {"sources": [{"path": "a.md"}]}}),
	);
	repo.attest("docs/index.md");
	repo.commit();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("docs/a.md", "# Edited document\n".to_owned())]),
			Step::Answer(Some(Answer::Yes)),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.shown,
		[
			local("docs/a.md"),
			local("docs/a.md"),
			local("docs/index.md")
		]
	);
	assert!(script.displays[2].contains("+1 -1   "));
	assert!(script.displays[2].contains("+ # Edited document"));
	assert!(script.summary().contains("0 documents still need review"));
}

/// Named sessions report newly stale obligations beyond their selection.
#[test]
fn newly_stale_documents_outside_the_selection_are_reported_at_the_end() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {"sources": [{"path": "/src/b.rs"}]}}),
	);
	repo.attest("docs/b.md");
	repo.commit();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("src/b.rs", "changed outside selection\n".to_owned())]),
			Step::Answer(Some(Answer::Yes)),
		],
	);
	repo.run(&["docs/a.md"], &mut script).unwrap();
	assert!(!script.shown.contains(&local("docs/b.md")));
	assert!(script.summary().contains(
		"started needing review during this session; outside the selected documents"
	));
	assert!(script.summary().contains("1 document still needs review"));
}

/// The closing summary reflects the final working tree after a quit.
#[test]
fn quit_summaries_evaluate_changes_made_while_the_last_prompt_was_open() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {"sources": [{"path": "/src/b.rs"}]}}),
	);
	repo.attest("docs/b.md");
	repo.commit();
	let mut script = Script::new(
		&repo,
		[Step::Change(
			"src/b.rs",
			"changed before quit\n".to_owned(),
			Answer::Quit,
		)],
	);
	repo.run(&[], &mut script).unwrap();
	assert!(script.summary().contains("2 documents still need review"));
	assert!(
		script
			.summary()
			.contains("started needing review during this session")
	);
}

/// A document that is not due yet waits for its review day: the line mode
/// leaves it out unless `--all` asks for it, and then `a` records it only
/// when the reviewer chooses to include it.
#[test]
fn documents_not_due_yet_wait_unless_the_reviewer_asks_for_them() {
	let fixture = || {
		Repo::new(json!({
			"docs/a.md": {},
			"docs/later.md": {"schedule": {"grace": 3650}},
		}))
	};

	let repo = fixture();
	let mut script = Script::new(
		&repo,
		[Step::Answer(Some(Answer::All)), Step::ConfirmRereads],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md")]);
	assert_eq!(
		(script.confirmations.clone(), script.later.clone()),
		(vec![(1, 0)], vec![0])
	);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert!(repo.entry("docs/later.md")["reviewed"].is_null());

	// With `--all` the batch offers it, and the default still leaves it.
	let repo = fixture();
	let mut script = Script::new(
		&repo,
		[Step::Answer(Some(Answer::All)), Step::ConfirmRereads],
	);
	repo.run_all(&mut script).unwrap();
	assert_eq!(script.later, [1]);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert!(repo.entry("docs/later.md")["reviewed"].is_null());

	// Including it records both.
	let repo = fixture();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::ConfirmEverythingAndRereads,
		],
	);
	repo.run_all(&mut script).unwrap();
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert!(repo.entry("docs/later.md")["reviewed"].is_object());
}

/// Bulk confirmation counts unseen documents and records the confirmed batch.
#[test]
fn all_confirms_the_unseen_count_and_records_each_remaining_document() {
	let repo =
		Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}, "docs/c.md": {}}));
	let mut script = Script::new(
		&repo,
		[Step::Answer(Some(Answer::All)), Step::ConfirmRereads],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.confirmations, [(3, 2)]);
	assert_eq!(script.shown, [local("docs/a.md")]);
	assert!(script.summary().contains("Recorded 3 reviews"));
	assert!(script.summary().contains("0 documents still need review"));
}

#[test]
fn bulk_confirmation_leaves_out_a_declaration_removed_at_the_prompt() {
	let a = json!({"sources": [{"path": "/src/a.rs"}]});
	let c = json!({"sources": [{"path": "/src/b.rs"}]});
	let repo = Repo::new(json!({
		"docs/a.md": a,
		"docs/b.md": {},
		"docs/c.md": c,
	}));
	let external = json!({
		"schema": 1, "retired": {}, "documents": {"docs/a.md": a, "docs/c.md": c},
	});
	let mut script = Script::new(
		&repo,
		[
			Step::Change("source-sentry.lock", external.to_string(), Answer::All),
			Step::Confirm(Some(true)),
		],
	);

	repo.run(&[], &mut script).unwrap();

	assert_eq!(script.confirmations, [(2, 1)]);
	assert_eq!(script.shown, [local("docs/a.md")]);
	assert!(repo.entry("docs/b.md").is_null());
	for path in ["docs/a.md", "docs/c.md"] {
		assert_eq!(
			repo.entry(path)["sources"][0]["reviewed"]["by"],
			"Test Reviewer"
		);
	}
}

/// A previously shown document whose sources changed has an unseen comparison
/// until its new version is displayed.
#[test]
fn bulk_confirmation_counts_changed_versions_as_unseen() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}}),
	);
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Next)),
			Step::Answer(Some(Answer::Edit)),
			Step::Edit(vec![("src/a.rs", "new version\n".to_owned())]),
			Step::Answer(Some(Answer::All)),
			Step::ConfirmRereads,
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.confirmations, [(2, 1)]);
	assert!(script.summary().contains("0 documents still need review"));
}

/// Declining a bulk confirmation returns to the document without a write.
#[test]
fn declining_all_or_ending_input_during_confirmation_never_writes() {
	for confirmation in [Some(false), None] {
		let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
		let before = repo.read("source-sentry.lock");
		let mut script = Script::new(
			&repo,
			[
				Step::Answer(Some(Answer::All)),
				Step::Confirm(confirmation),
				Step::Answer(Some(Answer::Quit)),
			],
		);
		repo.run(&[], &mut script).unwrap();
		assert_eq!(repo.read("source-sentry.lock"), before);
	}
}

/// Each bulk write rebuilds the queue, dropping dependents that become fresh.
#[test]
fn bulk_review_drops_documents_that_no_longer_need_review() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/index.md": {"sources": [{"path": "a.md"}]}}),
	);
	repo.attest("docs/a.md");
	repo.attest("docs/index.md");
	repo.commit();
	let index = repo.entry("docs/index.md");
	repo.write("src/a.rs", "changed\n");
	let mut script = Script::new(
		&repo,
		[Step::Answer(Some(Answer::All)), Step::Confirm(Some(true))],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.confirmations, [(2, 1)]);
	assert_eq!(repo.entry("docs/index.md"), index);
	assert!(script.summary().contains("Recorded 1 review"));
}

/// A source edited after the first bulk write refuses the later confirmed
/// review rather than silently approving the newer source version.
#[test]
fn bulk_expectations_remain_frozen_across_the_batch() {
	let repo = Repo::new(json!({
		"docs/a.md": {},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/a.rs"}]},
	}));
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::ConfirmRereads,
			Step::ChangeAfterReview(
				"src/b.rs",
				"edited during bulk review\n".to_owned(),
			),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.confirmations, [(3, 2)]);
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	assert!(script.displays[1].contains("+ edited during bulk review"));
	assert!(
		script
			.messages
			.iter()
			.any(|message| message.contains("was not recorded"))
	);
	assert!(repo.entry("docs/b.md")["sources"][0]["oid"].is_null());
	assert!(script.summary().contains("Recorded 2 reviews"));
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_object());
	assert!(script.summary().contains("1 document still needs review"));
}

/// A document whose text changes during a bulk review is named with the
/// reason, the rest of the batch is recorded, and the document is asked
/// about again. It is no failure of the session.
#[test]
fn a_document_edited_during_a_batch_is_named_and_asked_about_again() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({
		"docs/a.md": source,
		"docs/b.md": source,
		"docs/c.md": source,
	}));
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
			Step::ChangeAfterReview("docs/b.md", "# Revised guide\n".to_owned()),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();

	let notice = script
		.messages
		.iter()
		.find(|text| text.starts_with("Review batch finished with failures."))
		.unwrap();
	for text in [
		"Recorded in this batch:\n    - docs/a.md\n    - docs/c.md\n",
		"Failed while reviewing docs/b.md: docs/b.md changed after the question was asked.",
	] {
		assert!(notice.contains(text), "{notice}");
	}
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_object());
}

/// A source edit during bulk review gives a newly stale document its own
/// prompt, without extending the confirmed batch.
#[test]
fn a_newly_stale_document_outside_the_batch_gets_an_individual_prompt() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {"sources": [{"path": "/src/b.rs"}]}}),
	);
	repo.attest("docs/b.md");
	repo.commit();
	let before = repo.entry("docs/b.md");
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::ConfirmRereads,
			Step::ChangeAfterReview(
				"src/b.rs",
				"edited outside the batch\n".to_owned(),
			),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.confirmations, [(1, 0)]);
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/b.md")]);
	assert!(script.displays[1].contains("Sources changed during this session"));
	assert!(script.displays[1].contains("+ edited outside the batch"));
	assert_eq!(repo.entry("docs/b.md"), before);
	assert!(script.summary().contains("Recorded 1 review"));
	assert!(script.summary().contains("1 document still needs review"));
}

/// A review that leaves its document waiting on an upstream one binds the
/// versions it was shown. A source changed right after the write, before
/// the evaluation that follows it, therefore presents the document again
/// rather than being taken as part of the review.
#[test]
fn a_change_right_after_a_review_presents_the_document_again() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "up.md"}]},
		"docs/up.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.attest("docs/up.md");
	repo.attest("docs/a.md");
	repo.commit();
	repo.write("src/b.rs", "changed upstream\n");
	repo.write("src/a.rs", "changed\n");
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Next)),
			Step::Answer(Some(Answer::Yes)),
			Step::ChangeAfterReview(
				"src/a.rs",
				"changed after the review\n".to_owned(),
			),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(
		script.shown,
		[local("docs/up.md"), local("docs/a.md"), local("docs/a.md")]
	);
	assert!(script.displays[2].contains("+ changed after the review"));
}

/// A pattern member returning after the write was never part of the review.
#[test]
fn a_pattern_member_returning_after_the_write_presents_the_document_again() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"pattern": "/src/*.rs"}]},
	}));
	std::fs::rename(
		repo.directory.path().join("src/b.rs"),
		repo.directory.path().join("src/b.saved"),
	)
	.unwrap();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::ChangeAfterReview("src/b.rs", "returned after review\n".to_owned()),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	repo.run_all(&mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md"), local("docs/a.md")]);
	assert!(script.displays[1].contains("+ returned after review"));
}
#[test]
fn a_batch_reports_the_document_with_the_missing_source() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/c.rs"}]},
		"docs/d.md": {"sources": [{"path": "/src/a.rs"}]}
	}));
	repo.write("src/c.rs", "source c\n");
	repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("z/extra.md", "# Outside the selected documents\n");
	repo.write(
		"z/source-sentry.lock",
		r#"{"schema":1,"documents":{"extra.md":{}},"retired":{}}"#,
	);
	repo.commit();
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::MoveAtConfirmation("src/c.rs", "src/c.moved"),
			Step::ChangeAfterReview(
				"z/.source-sentry/source-sentry.yaml",
				"version: 999\n".to_owned(),
			),
		],
	);
	let failure = repo
		.run(
			&["docs/a.md", "docs/b.md", "docs/c.md", "docs/d.md"],
			&mut script,
		)
		.unwrap_err();

	assert_eq!(failure.code, crate::exit::CONFIGURATION);
	assert!(
		failure.message.contains(
			"Recorded in this batch:\n    - docs/a.md\n    - docs/b.md\n    - docs/d.md"
		),
		"{}",
		failure.message
	);
	assert!(
		failure.message.contains("Failed while reviewing docs/c.md"),
		"{}",
		failure.message
	);
	assert!(
		failure
			.message
			.contains("missing-source: the source `src/c.rs`"),
		"{}",
		failure.message
	);
	assert!(
		failure
			.message
			.contains("z/.source-sentry/source-sentry.yaml"),
		"{}",
		failure.message
	);
	assert!(
		failure.message.ends_with("Not attempted: none"),
		"{}",
		failure.message
	);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/d.md")["sources"][0]["reviewed"].is_object());
	assert_eq!(script.messages.len(), 3);
}

/// A duplicate version that appears during a batch stops every entry that
/// has it, not only the first one.
#[test]
fn a_batch_refuses_every_entry_with_a_duplicate_version() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({
		"docs/a.md": source,
		"docs/v02.md": source,
		"docs/v2.md": source,
	}));
	repo.write(".source-sentry/source-sentry.yaml", "version: 1\n");
	repo.commit();
	let series = "version: 1\nseries:\n  versions:\n    pattern: \
	              'docs/v(?P<version>\\d+)\\.md'\n    version-kind: \
	              integer\n    lifecycle: living\n";
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::All)),
			Step::Confirm(Some(true)),
			Step::ChangeAfterReview(
				".source-sentry/source-sentry.yaml",
				series.to_owned(),
			),
		],
	);
	let failure = repo
		.run(&["docs/a.md", "docs/v02.md", "docs/v2.md"], &mut script)
		.unwrap_err();

	assert_eq!(failure.code, crate::exit::CONFIGURATION);
	for document in ["docs/v02.md", "docs/v2.md"] {
		let refusal = format!(
			"Failed while reviewing {document}: cannot review this working tree:"
		);
		assert!(failure.message.contains(&refusal), "{}", failure.message);
		assert!(repo.entry(document)["sources"][0]["reviewed"].is_null());
	}
}
