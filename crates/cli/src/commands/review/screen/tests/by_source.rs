//! Following shared changes without sharing approvals or source picks.

use std::rc::Rc;

use serde_json::json;

use super::super::super::tests::support::Repo;
use super::super::app::{App, Area, Cursor, Key, Overlay, Pane, Target};
use super::{drawn, press, show, shows};

fn shared() -> Repo {
	let source = json!({"sources":[{"path":"/src/a.rs"}]});
	Repo::new(json!({"docs/a.md":source,"docs/b.md":source}))
}

#[test]
fn navigate_distinct_changes_and_their_documents_without_approving_anything() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources":[{"path":"/src/a.rs"}]},
		"docs/b.md": {"sources":[{"pattern":"/src/*.rs"}]},
		"docs/c.md": {"sources":[{"path":"/src/b.rs"}]},
		"docs/d.md": {},
	}));
	let (workspace, mut args) = (repo.workspace(), repo.args(&[]));
	args.by_source = true;
	let mut app = App::new(&workspace, &args).unwrap();
	let first = drawn(&mut app, 80, 20);
	for text in ["BY SOURCE", "Change 1/2", "Document 1/2", "+ old a"] {
		assert!(shows(&first, text), "{text}\n{}", first.join("\n"));
	}
	assert_eq!(first.iter().filter(|line| line.contains('•')).count(), 2);
	let first = Rc::clone(&app.shown.as_ref().unwrap().files()[0].entry);
	show(&mut app, 80, 20);
	for key in ['[', ']', 'n'] {
		assert!(
			app
				.layout
				.hits
				.iter()
				.any(|(_, target)| *target == Target::Cap(Key::Char(key)))
		);
	}
	press(&mut app, &[Key::Char('y'), Key::Char('n')]);
	assert_eq!(app.held(), None);
	assert_eq!((app.sidebar.cursor, app.file), (Cursor::Open(1), 0));
	assert!(Rc::ptr_eq(
		&first,
		&app.shown.as_ref().unwrap().files()[0].entry
	));
	assert!(shows(&drawn(&mut app, 120, 30), "Document 2/2"));
	press(&mut app, &[Key::Char(']')]);
	assert_eq!((app.sidebar.cursor, app.file), (Cursor::Open(1), 1));
	assert!(shows(&drawn(&mut app, 120, 30), "+ old b"));
	press(&mut app, &[Key::Char('[')]);
	assert_eq!((app.sidebar.cursor, app.file), (Cursor::Open(1), 0));
	press(&mut app, &[Key::Char(']')]);
	app.click(Target::Cap(Key::Char('n'))).unwrap();
	assert_eq!((app.sidebar.cursor, app.file), (Cursor::Open(2), 0));
	press(&mut app, &[Key::Char(']')]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(0));
	press(&mut app, &[Key::Char('[')]);
	assert_eq!((app.sidebar.cursor, app.file), (Cursor::Open(1), 1));
	press(&mut app, &[Key::Down, Key::Down]);
	assert!(shows(&drawn(&mut app, 120, 30), "No sources"));
	assert!(app.session.steps().is_empty());
}

#[test]
fn a_shared_preview_opens_the_next_document_and_undo_restores_only_one_answer()
{
	let repo = shared();
	let (workspace, mut args) = (repo.workspace(), repo.args(&[]));
	args.by_source = true;
	let mut app = App::new(&workspace, &args).unwrap();
	assert!(app.prefetch());
	assert!(shows(&drawn(&mut app, 120, 30), "+ old a"));
	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("missing batch")
	};
	assert_eq!(batch.unseen, 1);
	press(&mut app, &[Key::Escape, Key::Char('y'), Key::Enter]);
	assert_eq!(app.pane(), Pane::Document);
	assert!(shows(&drawn(&mut app, 120, 30), "# Document"));
	assert_eq!(app.related(), [0]);
	assert!(repo.entry("docs/b.md")["sources"][0]["oid"].is_null());
	let after_one = repo.read("source-sentry.lock");
	press(&mut app, &[Key::Right]);
	assert!(shows(&drawn(&mut app, 120, 30), "+ old a"));
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.sidebar.open, []);
	assert_eq!(app.session.steps().len(), 2);
	press(&mut app, &[Key::Char('u'), Key::Char('u')]);
	assert_eq!(repo.read("source-sentry.lock"), after_one);
	assert_eq!(app.sidebar.open.len(), 1);
	assert_eq!(app.session.steps().len(), 1);
}

#[test]
fn a_unique_change_gets_focus_and_a_source_edit_invalidates_the_whole_answer() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources":[{"path":"/src/a.rs"}]},
		"docs/b.md": {"sources":[{"pattern":"/src/*.rs"}]},
	}));
	let (workspace, mut args) = (repo.workspace(), repo.args(&[]));
	args.by_source = true;
	let mut app = App::new(&workspace, &args).unwrap();
	drawn(&mut app, 120, 30);
	press(&mut app, &[Key::Down]);
	assert_eq!(app.file, 1);
	assert!(shows(&drawn(&mut app, 120, 30), "+ old b"));
	press(&mut app, &[Key::Char('y')]);
	repo.write("src/a.rs", "saved\n");
	press(&mut app, &[Key::Enter]);
	assert!(app.session.steps().is_empty());
	assert!(shows(&drawn(&mut app, 120, 30), "+ saved"));
	assert_eq!(app.related(), [0, 1]);
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(
		repo.entry("docs/b.md")["sources"][0]["members"]
			.as_array()
			.unwrap()
			.len(),
		2
	);
	assert!(repo.entry("docs/a.md")["sources"][0]["oid"].is_null());
}

#[test]
fn neither_an_incomplete_diff_nor_passing_a_document_with_the_wheel_hides_it() {
	let repo = shared();
	let (workspace, mut args) = (repo.workspace(), repo.args(&[]));
	args.by_source = true;
	repo.write("src/a.rs", &"long line\n".repeat(50));
	let mut app = App::new(&workspace, &args).unwrap();
	drawn(&mut app, 80, 20);
	press(&mut app, &[Key::Down]);
	assert_eq!(app.pane(), Pane::Changes);

	repo.write("src/a.rs", "short\n");
	let mut app = App::new(&workspace, &args).unwrap();
	drawn(&mut app, 80, 20);
	press(&mut app, &[Key::Wheel(true, Area::Sidebar)]);
	assert_eq!(app.pane(), Pane::Changes);
	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("missing batch")
	};
	assert_eq!(batch.unseen, 0);
}
