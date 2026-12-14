//! Shared comparisons in the line mode, against working trees.

use serde_json::json;

use super::super::{Answer, session};
use super::support::{Repo, Script, Step, local};

fn run(repo: &Repo, script: &mut Script) {
	let mut args = repo.args(&[]);
	args.plain = true;
	args.by_source = true;
	session::run(&repo.workspace(), &args, script).unwrap();
}

#[test]
fn six_recipes_share_three_diffs_and_only_one_has_a_fourth() {
	let mut docs = json!({});
	for n in 1..=6 {
		docs[format!("recipe-{n}.md")] =
			json!({"sources": [{"pattern": "/src/*.rs"}]});
	}
	docs["recipe-4.md"]["sources"] =
		json!([{"pattern":"/src/*.rs"}, {"path":"/z-extra.txt"}]);
	let repo = Repo::new(docs);
	repo.write("src/c.rs", "old c\n");
	repo.write("z-extra.txt", "unique\n");
	repo.commit();
	let mut script = Script::answers(
		&repo,
		&[
			Answer::Yes,
			Answer::Next,
			Answer::Yes,
			Answer::Yes,
			Answer::Next,
			Answer::Yes,
		],
	);
	run(&repo, &mut script);
	assert_eq!(script.shown.len(), 6);
	for line in ["+ old a", "+ old b", "+ old c", "+ unique"] {
		assert_eq!(script.displays.concat().matches(line).count(), 1);
	}
	assert_eq!(script.shown[3], local("recipe-4.md"));
	assert!(script.displays[3].contains("+ unique"));
	assert_eq!(script.comparisons[3].expectations.len(), 4);
	for n in 1..=6 {
		let recipe = repo.entry(&format!("recipe-{n}.md"));
		assert_eq!(
			recipe["sources"]
				.as_array()
				.unwrap()
				.iter()
				.all(|source| source["reviewed"].is_object()),
			!matches!(n, 2 | 5)
		);
	}
	assert!(
		repo.entry("recipe-4.md")["sources"]
			.as_array()
			.unwrap()
			.iter()
			.any(
				|source| source["path"] == "/z-extra.txt" && source["oid"].is_string()
			)
	);
}

#[test]
fn a_shared_file_edited_during_the_second_question_refuses_that_answer() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({"docs/a.md": source, "docs/b.md": source}));
	let mut script = Script::new(
		&repo,
		[
			Step::Answer(Some(Answer::Yes)),
			Step::Change("src/a.rs", "newer\n".to_owned(), Answer::Yes),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	run(&repo, &mut script);
	assert!(script.displays[1].contains("Shown with docs/a.md"));
	assert!(script.displays[2].contains("+ newer"));
	assert_eq!(script.shown[2], local("docs/b.md"));
	assert!(repo.entry("docs/a.md")["sources"][0]["oid"].is_string());
	assert!(repo.entry("docs/b.md")["sources"][0]["oid"].is_null());
}

#[test]
fn complete_previews_are_shared_but_the_pager_always_has_every_change() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"pattern": "/src/*.rs"}]},
		"docs/d.md": {},
	}));
	let mut script = Script::answers(
		&repo,
		&[
			Answer::Next,
			Answer::Diff,
			Answer::Next,
			Answer::Next,
			Answer::Quit,
		],
	);
	run(&repo, &mut script);

	assert_eq!(
		script.shown,
		["docs/a.md", "docs/c.md", "docs/b.md", "docs/d.md"].map(local)
	);
	assert!(script.displays[0].contains("Also compared for docs/c.md"));
	assert!(script.displays[1].contains("Shown with docs/a.md"));
	assert!(script.displays[1].contains("Also compared for docs/b.md"));
	assert!(script.displays[2].contains("Shown with docs/c.md"));
	assert!(script.displays[3].contains("No sources"));
	for line in ["+ old a", "+ old b"] {
		assert_eq!(script.displays.concat().matches(line).count(), 1);
		assert!(script.diffs[0].contains(line));
	}
	assert_eq!(script.comparisons[1].expectations.len(), 2);
	let mut ordinary = Script::answers(&repo, &[Answer::Next; 4]);
	repo.run(&[], &mut ordinary).unwrap();
	assert_eq!(ordinary.displays.concat().matches("+ old a").count(), 2);
	assert!(!ordinary.displays.concat().contains("Also compared for"));
}

#[test]
fn a_different_baseline_keeps_its_own_comparison() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({"docs/a.md": source, "docs/b.md": source}));
	repo.attest("docs/a.md");
	repo.write("src/a.rs", "intermediate\n");
	repo.commit();
	repo.attest("docs/b.md");
	repo.write("src/a.rs", "latest\n");
	let mut script = Script::answers(&repo, &[Answer::Next; 2]);
	run(&repo, &mut script);
	let all = script.displays.concat();
	assert!(
		all.contains("- old a") && all.contains("- intermediate"),
		"{all}"
	);
	assert_eq!(all.matches("+ latest").count(), 2);
	assert!(!all.contains("Also compared for"));
	assert!(!all.contains("Shown with"));
}

#[test]
fn long_changes_share_the_preview_budget_and_keep_their_omission_counts() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"pattern": "/src/*.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.write("src/a.rs", &"long file\n".repeat(42));
	repo.write("src/b.rs", &"another file\n".repeat(30));
	let mut script = Script::answers(
		&repo,
		&[Answer::Next, Answer::Diff, Answer::Next, Answer::Next],
	);
	run(&repo, &mut script);
	assert_eq!(script.displays[0].matches("+ long file").count(), 20);
	assert_eq!(script.displays[0].matches("+ another file").count(), 20);
	assert_eq!(script.displays[0].matches("Also compared for").count(), 2);
	assert!(script.displays[0].contains("32 more diff lines"));
	for (index, missed) in [(1, 22), (2, 10)] {
		let display = &script.displays[index];
		assert!(display.contains("Previewed with docs/a.md"), "{display}");
		assert!(
			display
				.contains(&format!("{missed} more diff lines · d opens the full diff"))
		);
		assert!(!display.contains("│"));
	}
	assert_eq!(script.diffs[0].matches("+ long file").count(), 42);
}

#[test]
fn a_file_whose_heading_alone_fit_still_gets_its_first_preview() {
	let repo = Repo::new(json!({
		"a.md": {"sources": [{"pattern": "/src/*.rs"}]},
		"b.md": {"sources": [{"path": "/src/z.rs"}]},
	}));
	for index in 0..40 {
		repo.write(&format!("src/p{index}.rs"), "file\n");
	}
	repo.write("src/z.rs", "last file\n");
	repo.commit();
	let mut script = Script::answers(&repo, &[Answer::Next; 2]);
	run(&repo, &mut script);
	assert!(!script.displays[0].contains("+ last file"));
	assert!(script.displays[0].contains("src/z.rs"));
	assert!(script.displays[1].contains("+ last file"));
}

#[test]
fn a_source_edited_between_questions_gets_a_new_preview() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({"docs/a.md": source, "docs/b.md": source}));
	let mut script = Script::new(
		&repo,
		[
			Step::Change("src/a.rs", "saved\n".to_owned(), Answer::Next),
			Step::Answer(Some(Answer::Quit)),
		],
	);
	run(&repo, &mut script);
	assert!(script.displays[0].contains("+ old a"));
	assert!(script.displays[1].contains("+ saved"));
	assert!(!script.displays[1].contains("Shown with"));
}

#[test]
fn shared_previews_only_name_queued_documents_and_never_mark_them_seen() {
	let source = json!({"sources": [{"path": "/src/a.rs"}]});
	let repo = Repo::new(json!({"a.md": source, "b.md": source, "c.md": source}));
	let mut args = repo.args(&["a.md", "c.md"]);
	args.by_source = true;
	let mut script = Script::new(
		&repo,
		[Step::Answer(Some(Answer::All)), Step::Confirm(None)],
	);
	session::run(&repo.workspace(), &args, &mut script).unwrap();
	assert!(script.displays[0].contains("Also compared for c.md"));
	assert!(!script.displays[0].contains("b.md"));
	assert_eq!(script.confirmations, [(2, 1)]);
}
