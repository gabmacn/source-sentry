//! Scripted keys and drawn grids against real temporary repositories.

mod by_source;
mod layout;
mod states;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::json;

use super::super::tests::support::Repo;
use std::rc::Rc;

use super::app::{
	App, Area, Cursor, Field, Flow, Focus, Kept, Key, Kind, Listed, Overlay,
	Target,
};
use super::draw;

/// A repository with two documents that need review, the first with a
/// source, and one that needs nothing.
fn fixture() -> Repo {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}, "docs/b.md": {}, "docs/fresh.md": {}}),
	);
	repo.attest("docs/fresh.md");
	repo
}

/// Presses keys that must all leave the session running.
fn press(app: &mut App, keys: &[Key]) {
	for key in keys {
		assert_eq!(app.key(*key).unwrap(), Flow::Stay, "{key:?}");
	}
}

/// The screen at a size, as its rows of text.
fn drawn(app: &mut App, columns: u16, rows: u16) -> Vec<String> {
	let mut buffer = Buffer::empty(Rect::new(0, 0, columns, rows));
	let drawing = draw::draw(app, &mut buffer);
	// Only the terminal loop and `show` keep what a click acts on.
	let hits = std::mem::take(&mut app.layout.hits);
	app.drew(drawing);
	app.layout.hits = hits;
	(0..rows)
		.map(|y| {
			(0..columns)
				.map(|x| buffer[(x, y)].symbol())
				.collect::<String>()
				.trim_end()
				.to_owned()
		})
		.collect()
}

/// Whether any row of the screen holds `text`.
fn shows(rows: &[String], text: &str) -> bool {
	rows.iter().any(|row| row.contains(text))
}

#[test]
fn an_edited_document_can_be_inspected_or_recorded_anyway() {
	for approve in [false, true] {
		let repo = fixture();
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, &[Key::Char('v'), Key::Char('y')]);
		repo.write("docs/a.md", "# Revised guide\n");
		press(&mut app, &[Key::Enter]);
		assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
		assert!(shows(
			&drawn(&mut app, 120, 30),
			"Record the answer anyway?"
		));

		press(
			&mut app,
			&[if approve { Key::Char('y') } else { Key::Escape }],
		);
		assert_eq!(
			!repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null(),
			approve
		);
		if !approve {
			assert!(shows(&drawn(&mut app, 120, 30), "# Revised guide"));
			press(&mut app, &[Key::Char('y'), Key::Enter]);
			assert!(!repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
		}
	}
}

#[test]
fn a_batch_pauses_for_an_edited_document_before_recording_it() {
	let repo =
		Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}, "docs/c.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a'), Key::Char('r')]);
	repo.write("docs/b.md", "# Revised guide\n");
	press(&mut app, &[Key::Char('y')]);

	assert!(matches!(app.overlay(), Some(Overlay::DocumentChanged(..))));
	assert!(!repo.entry("docs/a.md")["reviewed"].is_null());
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
	assert!(repo.entry("docs/c.md")["reviewed"].is_null());

	press(&mut app, &[Key::Char('y')]);
	assert!(!repo.entry("docs/b.md")["reviewed"].is_null());
	assert!(!repo.entry("docs/c.md")["reviewed"].is_null());
	assert_eq!(app.session.steps().len(), 1);
}

/// Going back from a batch, when the text of one of its documents changed,
/// names that document and those after it that still need review, and
/// returns them to the queue. It is no failure, and the reviews recorded
/// before it are taken back together.
#[test]
fn going_back_from_a_batch_names_the_documents_not_recorded() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/d.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/index.md": {"sources": [{"path": "a.md"}]},
	}));
	repo.attest("docs/a.md");
	repo.attest("docs/index.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Attest"]);
	repo.write("src/a.rs", "changed\n");
	let original = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open.len(), 5);
	press(&mut app, &[Key::Char('a')]);
	repo.write("docs/b.md", "# Revised guide\n");
	press(&mut app, &[Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::DocumentChanged(..))));

	press(&mut app, &[Key::Escape]);
	assert_eq!(app.session.recorded.len(), 1);
	assert_ne!(repo.read("source-sentry.lock"), original);
	let open: Vec<_> = app
		.sidebar
		.open
		.iter()
		.map(|id| id.document.to_string())
		.collect();
	assert_eq!(open, ["docs/b.md", "docs/c.md", "docs/d.md"]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(0));

	let rows = drawn(&mut app, 120, 30);
	for text in [
		"Recorded 1 review.",
		"docs/b.md was not recorded: Its text changed after it was shown.",
		"docs/c.md was not recorded: The batch ended before this document.",
		"docs/d.md was not recorded: The batch ended before this document.",
	] {
		assert!(shows(&rows, text), "{text}:\n{}", rows.join("\n"));
	}
	// The review of `docs/a.md` left nothing to review in it.
	assert!(!shows(&rows, "docs/index.md was not recorded"));

	press(&mut app, &[Key::Escape]);
	assert!(app.overlay().is_none());
	assert!(super::close(&mut app, Ok(None), |_, _| {}).is_ok());

	press(&mut app, &[Key::Char('u'), Key::Char('u')]);
	assert_eq!(repo.read("source-sentry.lock"), original);
}

/// The documents that a batch did not record are all named, however many
/// they are: their box scrolls to the last one on the smallest screen.
#[test]
fn a_long_list_of_documents_not_recorded_scrolls() {
	let documents: serde_json::Map<_, _> = (10..50)
		.map(|number| (format!("docs/{number}.md"), json!({})))
		.collect();
	let repo = Repo::new(documents.into());
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a'), Key::Char('r')]);
	repo.write("docs/10.md", "# Revised guide\n");
	press(&mut app, &[Key::Char('y'), Key::Escape]);

	let rows = drawn(&mut app, 80, 20);
	assert!(shows(&rows, "Recorded 0 reviews."), "{}", rows.join("\n"));
	assert!(shows(&rows, "docs/10.md was not recorded"));
	assert!(!shows(&rows, "docs/49.md was not recorded"));

	for _ in 0..10 {
		press(&mut app, &[Key::PageDown]);
		drawn(&mut app, 80, 20);
	}
	assert!(shows(
		&drawn(&mut app, 80, 20),
		"docs/49.md was not recorded"
	));
}

#[test]
fn a_batch_keeps_independent_reviews_after_a_missing_source() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/c.rs"}]},
		"docs/d.md": {"sources": [{"path": "/src/a.rs"}]}
	}));
	repo.write("src/c.rs", "source c\n");
	repo.git(&["add", "src/c.rs"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a')]);
	let root = repo.directory.path();
	std::fs::rename(root.join("src/c.rs"), root.join("src/c.moved")).unwrap();

	let Flow::Stop(failure) = app.key(Key::Char('y')).unwrap() else {
		panic!("expected a batch failure");
	};
	assert_eq!(failure.code, crate::exit::CONFIGURATION);
	assert!(
		failure
			.message
			.starts_with("Recorded 3 reviews.\ndocs/c.md was not recorded:"),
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
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/d.md")["sources"][0]["reviewed"].is_object());
	assert_eq!(app.session.steps().len(), 1);
}

#[test]
fn a_batch_reports_changed_sources_and_can_undo_the_other_reviews() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/a.rs"}]},
	}));
	let original = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a')]);
	repo.write("src/b.rs", "Saved source\n");
	press(&mut app, &[Key::Char('y')]);

	let rows = drawn(&mut app, 120, 30);
	assert!(shows(&rows, "Recorded 2 reviews."));
	assert!(shows(&rows, "docs/b.md was not recorded: A source changed"));
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_object());

	press(&mut app, &[Key::Escape, Key::Char('u'), Key::Char('u')]);
	assert_eq!(repo.read("source-sentry.lock"), original);
	assert_eq!(repo.read("src/b.rs"), "Saved source\n");
}

#[test]
fn bulk_confirmation_counts_a_saved_document_as_unseen() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	let original = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('v')]);
	repo.write("docs/a.md", "# Saved since viewing\n");

	press(&mut app, &[Key::Char('a')]);

	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("expected the bulk confirmation");
	};
	assert_eq!(batch.unseen, 2);
	assert!(batch.unseen_documents.contains(&batch.due[0].0));
	let rows = drawn(&mut app, 120, 30);
	assert!(shows(&rows, "including 2 you have not seen?"));
	assert!(
		rows
			.iter()
			.any(|row| row.contains("docs/a.md") && row.contains("not seen"))
	);

	press(&mut app, &[Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::DocumentChanged(..))));
	press(&mut app, &[Key::Escape, Key::Escape]);
	assert_eq!(repo.read("source-sentry.lock"), original);
	assert!(shows(&drawn(&mut app, 120, 30), "Saved since viewing"));
}

/// `y` holds the answer; only Enter writes it. The reviewed document then
/// leaves the queue for the other documents, and the next one is shown.
#[test]
fn an_answer_is_recorded_only_after_enter_and_the_queue_moves_on() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(
		(app.sidebar.open.len(), app.sidebar.cursor),
		(2, Cursor::Open(0))
	);
	assert_eq!(app.progress(), (0, 2));

	press(&mut app, &[Key::Char('y')]);
	assert_eq!(app.held(), Some(false));
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
	press(&mut app, &[Key::Down]);
	assert_eq!((app.held(), app.sidebar.cursor), (None, Cursor::Open(1)));
	press(&mut app, &[Key::Enter]);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());

	press(&mut app, &[Key::Left, Key::Up, Key::Char('y'), Key::Enter]);
	assert_eq!(
		repo.entry("docs/a.md")["sources"][0]["reviewed"]["by"],
		"Test Reviewer"
	);
	assert_eq!(
		(app.sidebar.open.len(), app.sidebar.cursor),
		(1, Cursor::Open(0))
	);
	assert_eq!(app.sidebar.others[0].kind, Kind::Reviewed);
	assert_eq!(app.progress(), (1, 2));
	assert!(app.shown.as_ref().unwrap().name.ends_with("b.md"));
	assert!(app.notice.as_ref().unwrap().starts_with("Recorded "));
}

/// The full screen lists a document that is not due yet with a tag, and `a`
/// records only the due ones unless `i` includes the others.
#[test]
fn documents_not_due_yet_are_tagged_and_included_only_on_request() {
	let repo = Repo::new(json!({
		"docs/a.md": {},
		"docs/later.md": {"schedule": {"grace": 3650}},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open.len(), 2);
	let screen = drawn(&mut app, 120, 30);
	assert!(shows(&screen, "not due"), "{screen:#?}");

	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!((batch.due.len(), batch.later.len()), (1, 1));
	// Both have no sources, so they are recorded only with the rereads.
	assert!(shows(&drawn(&mut app, 120, 30), "rereads too"));
	press(&mut app, &[Key::Char('r')]);
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"include those not due yet"
	));
	press(&mut app, &[Key::Char('y')]);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert!(repo.entry("docs/later.md")["reviewed"].is_null());

	// Only the document not due yet is left: `y` does nothing, `i` records.
	press(&mut app, &[Key::Char('a'), Key::Char('y')]);
	assert!(
		matches!(app.overlay(), Some(Overlay::All(batch)) if batch.due.is_empty())
	);
	press(&mut app, &[Key::Char('r'), Key::Char('i')]);
	assert!(repo.entry("docs/later.md")["reviewed"].is_object());
}

/// Recording everything asks first, names what was not seen, and writes
/// nothing unless the answer is yes.
#[test]
fn everything_is_recorded_at_once_only_after_a_confirmation() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!(
		(batch.due.len(), batch.unseen, batch.later.len()),
		(2, 1, 0)
	);
	// `docs/b.md` has no sources, so it is recorded only with the rereads.
	press(&mut app, &[Key::Char('r')]);
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"Record the 2 documents that are due, including 1 you have not seen?"
	));
	press(&mut app, &[Key::Enter]);
	assert_eq!((app.overlay().is_none(), app.sidebar.open.len()), (true, 2));
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());

	press(&mut app, &[Key::Char('a'), Key::Char('r'), Key::Char('y')]);
	assert_eq!(
		(app.sidebar.open.len(), app.sidebar.cursor),
		(0, Cursor::None)
	);
	assert!(repo.entry("docs/b.md")["reviewed"].is_object());
	assert_eq!(app.notice.as_deref(), Some("Recorded 2 reviews."));
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"Nothing is left to review."
	));
	assert_eq!(app.key(Key::Char('q')).unwrap(), Flow::Quit);
	assert!(
		app
			.closing()
			.plain()
			.contains("0 documents still need review")
	);
}

/// A document that needs nothing is opened from the other documents. It
/// takes a reread and stays under the cursor, but there is no yes to give.
#[test]
fn a_passing_document_takes_a_reread_but_no_yes() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('o'), Key::Down, Key::Down, Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Other(0));
	assert!(app.shown.as_ref().unwrap().name.ends_with("fresh.md"));
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"Nothing changed since the last review."
	));
	press(&mut app, &[Key::Char('y')]);
	assert_eq!(app.held(), None);
	assert!(app.notice.as_ref().unwrap().contains("r records a reread"));
	press(&mut app, &[Key::Char('r'), Key::Enter]);
	assert_eq!(app.session.recorded.len(), 1);
	assert!(app.session.recorded[0].1);
	assert_eq!(app.sidebar.cursor, Cursor::Other(0));
	assert_eq!(app.sidebar.others[0].kind, Kind::Reviewed);
	assert_eq!(app.sidebar.open.len(), 2);
}

/// Above the first document is the header: the reviewer's name is typed
/// there and the context chosen, and later reviews carry the new name.
#[test]
fn the_reviewer_and_the_context_change_in_the_header() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Up, Key::Enter]);
	assert_eq!(
		app.overlay(),
		Some(&Overlay::Reviewer("Test Reviewer".to_owned()))
	);
	press(&mut app, &[Key::Backspace; 13]);
	press(
		&mut app,
		&[Key::Char('A'), Key::Char('n'), Key::Char('n'), Key::Enter],
	);
	assert_eq!(app.session.reviewer.as_deref(), Some("Ann"));
	assert_eq!(
		repo
			.git(&["config", "--get", "source-sentry.reviewer"])
			.trim(),
		"Ann"
	);
	let later = App::new(&workspace, &args).unwrap();
	assert_eq!(later.session.reviewer.as_deref(), Some("Ann"));

	press(&mut app, &[Key::Right, Key::Enter]);
	assert!(matches!(app.overlay(), Some(Overlay::Contexts(_))));
	press(&mut app, &[Key::Enter]);
	assert_eq!(app.sidebar.cursor, Cursor::Header(Field::Context));
	assert_eq!(app.session.context, "default");

	press(&mut app, &[Key::Down, Key::Char('y'), Key::Enter]);
	assert_eq!(
		repo.entry("docs/a.md")["sources"][0]["reviewed"]["by"],
		"Ann"
	);

	// An empty name forgets the remembered one and returns to git's own.
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Up, Key::Enter]);
	press(&mut app, &[Key::Backspace; 3]);
	press(&mut app, &[Key::Enter]);
	assert_eq!(app.session.reviewer.as_deref(), Some("Test Reviewer"));
	assert!(
		!repo
			.git(&["config", "--local", "--list"])
			.contains("source-sentry.reviewer")
	);
}

/// The screen holds the session's facts, the queue, the mark, the changes
/// of the document on display and the question, and swaps the pane on `v`.
#[test]
fn the_screen_shows_the_queue_the_changes_and_the_question() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let rows = drawn(&mut app, 120, 30);
	assert!(rows[0].starts_with(" SOURCE SENTRY "), "{}", rows[0]);
	assert!(rows[0].contains("Reviewer Test Reviewer"), "{}", rows[0]);
	assert!(rows[0].contains("0 of 2 reviewed"), "{}", rows[0]);
	assert!(rows[2].starts_with(" NEEDS REVIEW"), "{}", rows[2]);
	for text in [
		"OTHER DOCUMENTS",
		"▄▄██████▄▄",
		"1 changed of 1",
		"   1 + old a",
		"unattested →",
	] {
		assert!(shows(&rows, text), "{text}:\n{}", rows.join("\n"));
	}
	assert!(rows[28].contains("accurate?"), "{}", rows[28]);
	let narrow = drawn(&mut app, 80, 24);
	assert!(narrow[22].starts_with(" Still accurate?"), "{}", narrow[22]);
	assert!(narrow[22].ends_with(" a  yes to all"), "{}", narrow[22]);
	// The buttons of the last row: as many as fit whole. Where the swap's
	// own name would cost one, a shorter name stands for it.
	assert_eq!(
		narrow[23],
		"  ?  keys   q  quit   u  undo   v  view   s  sources   Space  pick   o  others"
	);
	assert!(rows[28].contains(" y  yes"), "{}", rows[28]);
	assert!(
		rows[29].contains(" v  document   s  sources"),
		"{}",
		rows[29]
	);
	assert!(
		rows[29].ends_with(" Space  pick   Enter  its files   o  others"),
		"{}",
		rows[29]
	);
	// On a narrow screen the progress gives way to the header's fields.
	assert!(narrow[0].contains("Projects 1  "), "{}", narrow[0]);
	assert!(narrow[0].ends_with(" 0/2"), "{}", narrow[0]);

	press(&mut app, &[Key::Char('v')]);
	let rows = drawn(&mut app, 120, 30);
	assert!(shows(&rows, "THE DOCUMENT") && shows(&rows, "1  # Document"));
	assert!(!shows(&rows, "SOURCES"));

	let wide = drawn(&mut app, 210, 44);
	assert!(shows(&wide, "SOURCES") && shows(&wide, "THE DOCUMENT"));
	let small = drawn(&mut app, 60, 12);
	assert!(
		shows(&small, "needs 80 by 20 cells"),
		"{}",
		small.join("\n")
	);

	// The window grows again before the next key, as it must for keys to act.
	drawn(&mut app, 120, 30);
	press(&mut app, &[Key::Char('?')]);
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"On a source: list the commits that changed it"
	));
}

/// A document is read once per evaluation and ahead of the cursor. One that
/// was only read ahead has not been seen.
#[test]
fn documents_are_read_once_and_ahead_without_counting_as_seen() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.cache.len(), 1);
	assert!(app.prefetch());
	assert!(!app.prefetch());
	assert_eq!(app.cache.len(), 2);
	press(&mut app, &[Key::Char('a')]);
	assert!(
		matches!(app.overlay(), Some(Overlay::All(batch)) if batch.unseen == 1)
	);

	press(&mut app, &[Key::Escape]);
	let first = Rc::clone(app.shown.as_ref().unwrap());
	press(&mut app, &[Key::Down, Key::Up]);
	assert!(Rc::ptr_eq(&first, app.shown.as_ref().unwrap()));
	press(&mut app, &[Key::Char('a')]);
	assert!(
		matches!(app.overlay(), Some(Overlay::All(batch)) if batch.unseen == 0)
	);

	// The other documents are many and seldom opened: none is read as
	// their list opens, only the one the cursor reaches.
	press(&mut app, &[Key::Escape, Key::Char('o')]);
	assert!(!app.prefetch());
	assert_eq!(app.cache.len(), 2);
	press(&mut app, &[Key::Down, Key::Down, Key::Down]);
	assert_eq!((app.sidebar.cursor, app.cache.len()), (Cursor::Other(0), 3));
}

/// The wheel scrolls the pane it is over and moves the cursor over the
/// sidebar. Over a pane it keeps a held answer, and it never closes a box.
#[test]
fn the_wheel_scrolls_the_pane_under_it() {
	let repo = fixture();
	repo.write("src/a.rs", &"line\n".repeat(40));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Wheel(true, Area::Pane)]);
	assert_eq!((app.scroll, app.held()), ((3, 0), Some(false)));
	press(&mut app, &[Key::Wheel(true, Area::Document)]);
	assert_eq!(app.scroll, (3, 0), "the document has a single line");
	press(&mut app, &[Key::Wheel(false, Area::Changes); 2]);
	assert_eq!(app.scroll, (0, 0));
	press(&mut app, &[Key::Wheel(true, Area::Sidebar)]);
	assert_eq!((app.sidebar.cursor, app.held()), (Cursor::Open(1), None));
	press(&mut app, &[Key::Char('?'), Key::Wheel(true, Area::Pane)]);
	assert_eq!(app.overlay(), Some(&Overlay::Keys));
	assert_eq!(draw::area_at(120, 10), Area::Sidebar);
	assert_eq!(draw::area_at(120, 60), Area::Pane);
	assert_eq!(draw::area_at(210, 60), Area::Changes);
	assert_eq!(draw::area_at(210, 180), Area::Document);
}

/// A box clears what it covers: the weight of the text behind it does not
/// show through in the box's own text.
#[test]
fn a_box_does_not_inherit_the_styles_it_covers() {
	let repo = fixture();
	repo.write("src/a.rs", &"line\n".repeat(40));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Up, Key::Right, Key::Right, Key::Enter]);
	assert_eq!(app.overlay(), Some(&Overlay::Projects));
	let mut buffer = Buffer::empty(Rect::new(0, 0, 120, 30));
	draw::draw(&app, &mut buffer);
	// The rows of the box between its title and its keys, over the diff's
	// bold signs.
	for y in 12..=15 {
		for x in 30..90 {
			let cell = &buffer[(x, y)];
			assert!(cell.modifier.is_empty(), "({x}, {y}): {cell:?}");
		}
	}
}

/// The arrow keys and Tab move in the list that has the focus. From a
/// document, the right arrow or Enter goes to its changed sources, where
/// Enter shows a whole path; the left arrow or Escape returns.
#[test]
fn the_focus_moves_between_the_documents_and_their_sources() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}, "docs/b.md": {}}),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(
		(app.focus(), app.sidebar.cursor),
		(Focus::Sidebar, Cursor::Open(0))
	);
	press(&mut app, &[Key::Tab]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(1));
	press(&mut app, &[Key::Right]);
	assert_eq!(app.focus(), Focus::Title, "no changed source: its name");
	press(&mut app, &[Key::Left, Key::BackTab, Key::Enter]);
	assert_eq!(
		(app.focus(), app.sidebar.cursor, app.file),
		(Focus::Sources, Cursor::Open(0), 0)
	);

	let rows = drawn(&mut app, 120, 30);
	assert!(
		rows[29].contains(" h  history   Enter  whole path"),
		"{}",
		rows[29]
	);
	let mut buffer = Buffer::empty(Rect::new(0, 0, 120, 30));
	draw::draw(&app, &mut buffer);
	assert_eq!(
		buffer[(1, 3)].bg,
		draw::MUTED_BLUE,
		"the document steps back"
	);

	press(&mut app, &[Key::Down, Key::Down]);
	assert_eq!((app.file, app.sidebar.cursor), (1, Cursor::Open(0)));
	press(&mut app, &[Key::Tab]);
	assert_eq!(app.file, 0);
	press(&mut app, &[Key::Enter]);
	let Some(Overlay::Path(path)) = app.overlay() else {
		panic!("expected the whole path");
	};
	assert!(path.ends_with("a.rs"));
	press(&mut app, &[Key::Escape]);
	assert_eq!(
		(app.overlay().is_none(), app.focus()),
		(true, Focus::Sources)
	);
	press(&mut app, &[Key::Char('y'), Key::Escape]);
	assert_eq!((app.held(), app.focus()), (None, Focus::Sources));
	press(&mut app, &[Key::Left]);
	assert_eq!(app.focus(), Focus::Sidebar);
}

/// The label of the other documents is a row of its own: Enter on it opens
/// and closes them, as `o` does anywhere.
#[test]
fn the_label_of_the_other_documents_opens_and_closes_them() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Down, Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Others);
	assert!(app.shown.as_ref().unwrap().name.ends_with("b.md"));
	press(&mut app, &[Key::Char('y')]);
	assert_eq!(app.held(), None, "the label is not a document");
	press(&mut app, &[Key::Down]);
	assert_eq!(
		app.sidebar.cursor,
		Cursor::Others,
		"nothing is listed below it yet"
	);
	press(&mut app, &[Key::Enter]);
	assert!(app.sidebar.expanded);
	press(&mut app, &[Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Other(0));
	press(&mut app, &[Key::Char('o')]);
	assert_eq!(
		(app.sidebar.expanded, app.sidebar.cursor),
		(false, Cursor::Others)
	);
	press(&mut app, &[Key::Tab]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(0), "Tab goes round");
}

/// Draws the screen and keeps what a click acts on, as the terminal loop
/// does.
fn show(app: &mut App, columns: u16, rows: u16) -> Buffer {
	let mut buffer = Buffer::empty(Rect::new(0, 0, columns, rows));
	let drawing = draw::draw(app, &mut buffer);
	app.drew(drawing);
	buffer
}

/// A click does what the matching key does: it selects a row, opens the
/// other documents or a header field, presses a cap. A second click on a
/// row acts as Enter does there, but never records a held answer.
#[test]
fn a_click_does_what_the_matching_key_does() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}, "docs/b.md": {}}),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	show(&mut app, 120, 30);
	assert_eq!(app.target_at(10, 5), Some(Target::Row(Cursor::Open(1))));
	assert_eq!(app.target_at(60, 15), None, "a diff line takes no click");
	app.click(Target::Row(Cursor::Open(1))).unwrap();
	assert_eq!(app.sidebar.cursor, Cursor::Open(1));
	app.click(Target::Row(Cursor::Open(0))).unwrap();
	assert_eq!(
		(app.sidebar.cursor, app.focus()),
		(Cursor::Open(0), Focus::Sidebar)
	);

	press(&mut app, &[Key::Char('y')]);
	app.click(Target::Row(Cursor::Open(0))).unwrap();
	assert_eq!((app.held(), app.focus()), (None, Focus::Sources));
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
	app.click(Target::Source(1)).unwrap();
	assert_eq!((app.file, app.focus()), (1, Focus::Sources));
	app.click(Target::Source(1)).unwrap();
	assert!(matches!(app.overlay(), Some(Overlay::Path(_))));

	// Under a box, only the box takes clicks. One on the box itself does
	// nothing, and one around it closes it.
	show(&mut app, 120, 30);
	assert_eq!(app.target_at(10, 5), Some(Target::Outside));
	let inside = app
		.layout
		.hits
		.iter()
		.find(|(_, target)| *target == Target::Box)
		.map(|(area, _)| *area)
		.unwrap();
	assert_eq!(app.target_at(inside.x + 1, inside.y + 1), Some(Target::Box));
	app.click(Target::Box).unwrap();
	assert!(app.overlay().is_some());
	app.click(Target::Outside).unwrap();
	assert!(app.overlay().is_none());
	assert_eq!(app.focus(), Focus::Sources, "only the box closed");
	app.click(Target::Source(1)).unwrap();
	assert!(matches!(app.overlay(), Some(Overlay::Path(_))));
	show(&mut app, 120, 30);
	let close = app
		.layout
		.hits
		.iter()
		.find(|(_, target)| *target == Target::Cap(Key::Escape))
		.map(|(area, _)| *area)
		.unwrap();
	let target = app.target_at(close.x, close.y).unwrap();
	app.click(target).unwrap();
	assert!(app.overlay().is_none());

	app.click(Target::Row(Cursor::Others)).unwrap();
	assert_eq!(
		(app.sidebar.expanded, app.sidebar.cursor),
		(true, Cursor::Others)
	);
	app.click(Target::Field(Field::Reviewer)).unwrap();
	assert!(matches!(app.overlay(), Some(Overlay::Reviewer(_))));
	press(&mut app, &[Key::Escape]);

	app.click(Target::Row(Cursor::Open(0))).unwrap();
	app.click(Target::Cap(Key::Char('y'))).unwrap();
	assert_eq!(app.held(), Some(false));
	show(&mut app, 120, 30);
	assert!(
		app
			.layout
			.hits
			.iter()
			.any(|(_, target)| *target == Target::Cap(Key::Enter))
	);
	app.click(Target::Cap(Key::Enter)).unwrap();
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
}

/// The pointer lightly marks what a click would act on, and nothing else.
#[test]
fn the_pointer_marks_what_a_click_would_act_on() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	show(&mut app, 120, 30);
	app.pointer.at = Some((10, 5));
	assert!(app.hover_changed());
	assert_eq!(app.pointer.hover, Some(Target::Row(Cursor::Open(1))));
	assert!(!app.hover_changed());
	let buffer = show(&mut app, 120, 30);
	assert_eq!(buffer[(10, 5)].bg, draw::HOVER);
	assert_eq!(buffer[(10, 6)].bg, draw::HOVER);

	app.pointer.at = Some((10, 3));
	assert!(app.hover_changed());
	let buffer = show(&mut app, 120, 30);
	assert_ne!(
		buffer[(10, 3)].bg,
		draw::HOVER,
		"the selection keeps its mark"
	);
	assert_ne!(buffer[(10, 5)].bg, draw::HOVER);

	app.pointer.at = Some((60, 15));
	assert!(app.hover_changed());
	assert_eq!(app.pointer.hover, None);
}

/// A character typed with Control or Alt is not taken for the plain
/// letter, so Control and A does not ask to record everything. Control and
/// C still quits, and Control with Alt, which is `AltGr` on Windows, types.
#[test]
fn shortcuts_the_screen_does_not_have_are_ignored() {
	use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
	let typed = |character, modifiers| {
		super::translate(KeyEvent::new(KeyCode::Char(character), modifiers))
	};
	assert_eq!(typed('a', KeyModifiers::CONTROL), None);
	assert_eq!(typed('y', KeyModifiers::ALT), None);
	assert_eq!(typed('c', KeyModifiers::CONTROL), Some(Key::Interrupt));
	assert_eq!(typed('y', KeyModifiers::NONE), Some(Key::Char('y')));
	assert_eq!(typed('Y', KeyModifiers::SHIFT), Some(Key::Char('Y')));
	assert_eq!(
		typed('@', KeyModifiers::CONTROL | KeyModifiers::ALT),
		Some(Key::Char('@'))
	);
}

/// A key the screen does not use, such as F1, Home or Delete, withdraws a
/// held answer, so that a later Enter records nothing, and does nothing
/// else: a notice and an open box stay. A letter typed with Control or Alt
/// still does nothing at all, and a modifier pressed alone is no key.
#[test]
fn a_key_the_screen_does_not_use_withdraws_a_held_answer() {
	use ratatui::crossterm::event::{
		KeyCode, KeyEvent, KeyModifiers, ModifierKeyCode,
	};
	let key = |code, modifiers| super::translate(KeyEvent::new(code, modifiers));
	for code in [
		KeyCode::F(1),
		KeyCode::Home,
		KeyCode::End,
		KeyCode::Insert,
		KeyCode::Delete,
		KeyCode::Null,
	] {
		assert_eq!(key(code, KeyModifiers::NONE), Some(Key::Other), "{code:?}");
	}
	assert_eq!(key(KeyCode::F(5), KeyModifiers::CONTROL), Some(Key::Other));
	assert_eq!(key(KeyCode::Char('1'), KeyModifiers::ALT), Some(Key::Other));
	assert_eq!(key(KeyCode::Char('y'), KeyModifiers::CONTROL), None);
	assert_eq!(
		key(
			KeyCode::Modifier(ModifierKeyCode::LeftShift),
			KeyModifiers::SHIFT
		),
		None
	);
	assert_eq!(key(KeyCode::CapsLock, KeyModifiers::NONE), None);

	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let reviewed =
		|repo: &Repo| !repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null();
	press(&mut app, &[Key::Char('u')]);
	let notice = app.notice.clone();
	assert!(notice.is_some());
	press(&mut app, &[Key::Char('y'), Key::Other]);
	assert_eq!(app.held(), None);
	press(&mut app, &[Key::Enter]);
	assert!(
		!reviewed(&repo),
		"Enter after the withdrawal records nothing"
	);

	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('u'), Key::Other]);
	assert_eq!(app.notice, notice);
	press(&mut app, &[Key::Char('y'), Key::Other]);
	assert_eq!(
		(app.held(), app.sidebar.cursor, app.focus()),
		(None, Cursor::Open(0), Focus::Sidebar)
	);
	for opens in [Key::Char('?'), Key::Char('a')] {
		press(&mut app, &[opens, Key::Other]);
		assert!(app.overlay().is_some(), "{opens:?}");
		press(&mut app, &[Key::Escape]);
	}
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(reviewed(&repo));
}

/// Behind the warning of a window too small for the layout, only quitting
/// acts: Enter records nothing, no key opens or closes a box, and neither
/// the wheel nor a click moves anything. A held answer and an open box wait
/// as they were, and are there again once the window grows.
#[test]
fn behind_the_warning_of_a_small_window_only_quitting_acts() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let reviewed =
		|repo: &Repo| !repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null();
	press(&mut app, &[Key::Char('y')]);
	let small = drawn(&mut app, 60, 15);
	assert!(shows(&small, "needs 80 by 20 cells"), "{small:#?}");
	assert!(shows(&small, "press q to quit"), "{small:#?}");
	assert!(!shows(&small, "a.md"), "{small:#?}");

	let ignored = [
		Key::Enter,
		Key::Char('a'),
		Key::Down,
		Key::Escape,
		Key::Char('u'),
		Key::Char('?'),
		Key::Char('r'),
		Key::Char('e'),
		Key::Wheel(true, Area::Sidebar),
		Key::Wheel(true, Area::Pane),
	];
	for key in ignored {
		assert_eq!(app.busy(key), None, "{key:?}");
		press(&mut app, &[key]);
	}
	assert_eq!(app.click(Target::Cap(Key::Enter)).unwrap(), Flow::Stay);
	app.drag(Target::Row(Cursor::Open(1)));
	assert!(!reviewed(&repo));
	assert_eq!(
		(app.held(), app.sidebar.cursor, app.overlay(), app.scroll),
		(Some(false), Cursor::Open(0), None, (0, 0))
	);
	assert!(app.picks.documents.is_empty());

	// The window grows: the answer is still held, and Enter records it.
	let grown = drawn(&mut app, 120, 30);
	assert!(shows(&grown, "a.md"), "{grown:#?}");
	press(&mut app, &[Key::Enter]);
	assert!(reviewed(&repo));

	// A box open when the window shrinks stays open, and takes no key.
	press(&mut app, &[Key::Char('a')]);
	assert!(matches!(app.overlay(), Some(Overlay::All(_))));
	drawn(&mut app, 79, 30);
	press(
		&mut app,
		&[Key::Char('y'), Key::Char('i'), Key::Escape, Key::Down],
	);
	assert!(matches!(app.overlay(), Some(Overlay::All(_))));
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
	assert!(shows(&drawn(&mut app, 120, 30), "Record all remaining"));

	// Quitting acts, with a box open or not.
	drawn(&mut app, 80, 19);
	assert_eq!(app.key(Key::Char('q')).unwrap(), Flow::Quit);
	assert_eq!(app.key(Key::Char('Q')).unwrap(), Flow::Quit);
	assert_eq!(app.key(Key::Interrupt).unwrap(), Flow::Quit);
	assert!(matches!(app.overlay(), Some(Overlay::All(_))));
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
}

/// A terminal that cannot be fully taken over is handed back at once, so
/// that a failure to read the mouse does not leave it on the alternate
/// screen with every key read as it is pressed.
#[test]
fn a_terminal_taken_over_in_part_is_handed_back() {
	use std::cell::Cell;
	use std::io;

	let broken = || Err(io::Error::other("broken"));
	let restored = Cell::new(0);
	let restore = || restored.set(restored.get() + 1);

	let failure = super::taken(|| Ok(()), broken, restore).unwrap_err();
	assert_eq!(failure.message, "cannot read the mouse: broken");
	assert_eq!(restored.get(), 1);

	let failure = super::taken(broken, || Ok(()), restore).unwrap_err();
	assert_eq!(failure.message, "cannot take over the terminal: broken");
	assert_eq!(restored.get(), 2);

	assert!(super::taken(|| Ok(()), || Ok(()), restore).is_ok());
	assert_eq!(restored.get(), 2);
}

/// The wheel passes over documents in the sidebar without seeing them; a
/// document it brings counts as seen once the reviewer acts while it is
/// shown.
#[test]
fn the_wheel_does_not_count_a_document_as_seen() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(
		&mut app,
		&[
			Key::Wheel(true, Area::Sidebar),
			Key::Wheel(false, Area::Sidebar),
		],
	);
	assert_eq!(app.sidebar.cursor, Cursor::Open(0));
	press(&mut app, &[Key::Char('a')]);
	assert!(
		matches!(app.overlay(), Some(Overlay::All(batch)) if batch.unseen == 1)
	);

	press(&mut app, &[Key::Escape, Key::Wheel(true, Area::Sidebar)]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(1));
	press(&mut app, &[Key::Char('a')]);
	assert!(
		matches!(app.overlay(), Some(Overlay::All(batch)) if batch.unseen == 0)
	);
}

/// A source changed after the document was shown refuses the held answer:
/// nothing is written, and the document is shown again with its current
/// changes.
#[test]
fn a_source_changed_after_it_was_shown_refuses_the_answer() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let before = app.shown.as_ref().unwrap().comparison().cloned().unwrap();
	repo.write("src/a.rs", "changed while shown\n");
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
	assert_eq!(app.session.recorded, Vec::new());
	assert_eq!(app.notice.as_deref(), Some(super::super::session::CHANGED));
	let shown = app.shown.as_ref().unwrap();
	assert!(shown.name.ends_with("a.md"));
	assert_ne!(
		shown.comparison().unwrap().diff.expectations,
		before.diff.expectations
	);

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(
		repo.entry("docs/a.md")["sources"][0]["reviewed"]["by"],
		"Test Reviewer"
	);
}

/// The closing evaluates once more: a change made outside the screen after
/// the last write is reported, and the part known at once comes first.
#[test]
fn the_closing_reports_changes_made_after_the_last_write() {
	use super::super::closing::Part;
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(!app.closing().plain().contains("docs/a.md: "));
	repo.write("src/a.rs", "changed outside the screen\n");
	let mut parts = Vec::new();
	app
		.session
		.finish(|closing, part| parts.push((part, closing.part(part, true))))
		.unwrap();
	assert_eq!(
		parts[0],
		(Part::Known, "Recorded 1 review.\n  docs/a.md".to_owned())
	);
	assert_eq!(parts[1].0, Part::Evaluated);
	assert!(parts[1].1.contains("docs/a.md: "), "{}", parts[1].1);
	assert!(
		parts[1].1.starts_with("2 documents still need review"),
		"{}",
		parts[1].1
	);
}

/// Several documents are picked with the space bar or with Shift and an
/// arrow, and take one answer after a confirmation that lists them. A plain
/// yes leaves out a document without sources, which it could only record by
/// a reread; `r` takes it.
#[test]
fn picked_documents_take_one_answer_after_a_confirmation() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Extend(true)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(2, Cursor::Open(1))
	);
	press(&mut app, &[Key::Extend(false)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(1, Cursor::Open(0))
	);
	press(&mut app, &[Key::Escape]);
	assert!(app.picks.documents.is_empty());

	press(&mut app, &[Key::Char(' '), Key::Down, Key::Char(' ')]);
	assert_eq!(app.picks.documents.len(), 2);
	let rows = drawn(&mut app, 210, 44);
	assert!(shows(&rows, "Are the 2 picked documents still accurate?"));
	assert!(rows[3].starts_with('▌') && rows[5].starts_with('▌'));

	press(&mut app, &[Key::Char('y')]);
	let Some(Overlay::Picked(comparisons, unseen, reread)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!((comparisons.len(), unseen.len(), *reread), (1, 0, false));
	assert_eq!(comparisons[0].0.document.to_string(), "docs/a.md");
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"Record the 1 picked document, including 0 you have not seen?"
	));
	press(&mut app, &[Key::Char('n')]);
	assert_eq!(app.picks.documents.len(), 2);
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());

	press(&mut app, &[Key::Char('r')]);
	assert!(matches!(
		app.overlay(),
		Some(Overlay::Picked(comparisons, _, true)) if comparisons.len() == 2
	));
	press(&mut app, &[Key::Char('y')]);
	assert!(app.picks.documents.is_empty() && app.sidebar.open.is_empty());
	assert!(repo.entry("docs/b.md")["reviewed"].is_object());
	assert_eq!(app.notice.as_deref(), Some("Recorded 2 reviews."));
}

/// A range picked with Shift and the arrows adds to what was already
/// picked, so that several ranges can follow one another. Going back within
/// a range lets go of its rows alone.
#[test]
fn a_new_range_adds_to_the_rows_already_picked() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {}, "docs/c.md": {}, "docs/d.md": {}, "docs/e.md": {}, "docs/f.md": {}}),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open.len(), 6);
	press(&mut app, &[Key::Extend(true), Key::Extend(true)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(3, Cursor::Open(2))
	);

	press(&mut app, &[Key::Down, Key::Down, Key::Extend(true)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(5, Cursor::Open(5))
	);
	assert!(
		!app.picks.documents.contains(&app.sidebar.open[3]),
		"the fourth was passed over"
	);
	press(&mut app, &[Key::Extend(false)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(4, Cursor::Open(4))
	);
	assert!(
		app.picks.documents.contains(&app.sidebar.open[0]),
		"the first range stays"
	);

	press(
		&mut app,
		&[Key::Escape, Key::Char(' '), Key::Up, Key::Up, Key::Up],
	);
	press(&mut app, &[Key::Extend(false)]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(3, Cursor::Open(0))
	);
	assert!(
		app.picks.documents.contains(&app.sidebar.open[4]),
		"the space bar's row stays"
	);
}

/// With the mouse, a drag picks the range of rows it passes over and an
/// ordinary click lets go of them all. A click made with Control or Shift
/// held is left alone, so that it keeps the meaning a terminal gives it.
#[test]
fn a_drag_picks_a_range_and_modified_clicks_are_left_alone() {
	use ratatui::crossterm::event::{
		KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
	};

	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	show(&mut app, 120, 30);
	let at = |kind, modifiers| MouseEvent {
		kind,
		column: 10,
		row: 5,
		modifiers,
	};
	let down = MouseEventKind::Down(MouseButton::Left);
	let second = Target::Row(Cursor::Open(1));
	assert!(matches!(
		super::pointed(at(down, KeyModifiers::NONE), &app, 120),
		Some(super::Input::Click(target)) if target == second
	));
	assert!(super::pointed(at(down, KeyModifiers::CONTROL), &app, 120).is_none());
	assert!(super::pointed(at(down, KeyModifiers::SHIFT), &app, 120).is_none());
	let drag = MouseEventKind::Drag(MouseButton::Left);
	assert!(matches!(
		super::pointed(at(drag, KeyModifiers::NONE), &app, 120),
		Some(super::Input::Drag(target)) if target == second
	));

	app.drag(second);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(2, Cursor::Open(1))
	);
	app.click(Target::Row(Cursor::Open(0))).unwrap();
	assert!(app.picks.documents.is_empty());
}

/// A plain yes needs something to review, so it leaves out a picked
/// document that needs nothing; a reread takes it.
#[test]
fn a_picked_document_that_needs_nothing_takes_a_reread_alone() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('o'), Key::Down, Key::Down, Key::Down]);
	press(&mut app, &[Key::Char(' ')]);
	assert_eq!(
		(app.picks.documents.len(), app.sidebar.cursor),
		(1, Cursor::Other(0))
	);
	press(&mut app, &[Key::Char('y')]);
	assert!(app.overlay().is_none());
	assert!(app.notice.as_ref().unwrap().contains("r records a reread"));
	press(&mut app, &[Key::Char('r')]);
	assert!(matches!(app.overlay(), Some(Overlay::Picked(_, _, true))));
}

/// Picked sources limit a review to them, as `attest --source` does, and
/// the document stays in the queue for its other sources.
#[test]
fn picked_sources_limit_a_review_to_them() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}}),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Down, Key::Char(' ')]);
	assert_eq!((app.focus(), app.file), (Focus::Sources, 1));
	assert_eq!(app.picks.sources.len(), 1);
	assert!(shows(
		&drawn(&mut app, 210, 44),
		"still accurate for the 1 picked source?"
	));

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	let entry = repo.entry("docs/a.md");
	assert!(entry["sources"][0]["reviewed"].is_null());
	assert_eq!(entry["sources"][1]["reviewed"]["by"], "Test Reviewer");
	assert!(app.picks.sources.is_empty());
	assert_eq!(app.sidebar.open.len(), 1, "its other source still waits");
	assert!(
		app
			.notice
			.as_ref()
			.unwrap()
			.contains("1 picked source alone")
	);
	assert_eq!(app.shown.as_ref().unwrap().files().len(), 1);
}

/// The document's name takes the focus above its sources, or in their
/// place when it has none, and Enter or a click shows it whole.
#[test]
fn the_name_of_the_document_is_shown_whole_on_request() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Up]);
	assert_eq!(app.focus(), Focus::Title);
	press(&mut app, &[Key::Enter]);
	let Some(Overlay::Name(name)) = app.overlay() else {
		panic!("expected the whole name");
	};
	assert!(name.ends_with("a.md"));
	press(&mut app, &[Key::Escape, Key::Down]);
	assert_eq!(app.focus(), Focus::Sources);

	press(&mut app, &[Key::Left, Key::Down, Key::Right]);
	assert_eq!(
		(app.sidebar.cursor, app.focus()),
		(Cursor::Open(1), Focus::Title)
	);
	press(&mut app, &[Key::Escape]);
	assert_eq!(app.focus(), Focus::Sidebar);

	show(&mut app, 120, 30);
	let title = app
		.layout
		.hits
		.iter()
		.find(|(_, target)| *target == Target::Title)
		.map(|(area, _)| *area)
		.unwrap();
	let target = app.target_at(title.x, title.y).unwrap();
	app.click(target).unwrap();
	assert!(matches!(app.overlay(), Some(Overlay::Name(_))));
}

/// A recorded review keeps what the screen read of the documents it did
/// not touch, so that they are not read again.
#[test]
fn what_was_read_survives_a_review_of_another_document() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	while app.prefetch() {}
	let other = app.sidebar.open[1].clone();
	let before = Rc::clone(&app.cache[&other]);
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.sidebar.open, std::slice::from_ref(&other));
	assert!(Rc::ptr_eq(&before, &app.cache[&other]));
	assert!(Rc::ptr_eq(&before, app.shown.as_ref().unwrap()));
}

/// Where the mark has no room, the smaller one takes its place with the
/// same glow, and where that has none either, nothing is drawn.
#[test]
fn the_mark_gives_way_to_the_smaller_one_and_then_to_nothing() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let (large, small) = ("▄▄██████▄▄", "▄▄▀▀▀▀▄▄");
	let tall = drawn(&mut app, 120, 30);
	assert!(shows(&tall, large) && !shows(&tall, small));
	let short = drawn(&mut app, 120, 24);
	assert!(shows(&short, small) && !shows(&short, large));
	assert!(shows(&short, "▒"), "the smaller mark glows too");
	let shorter = drawn(&mut app, 120, 20);
	assert!(!shows(&shorter, small) && !shows(&shorter, large));
}

/// The files of a pattern are picked together, because a pattern is
/// reviewed as a whole, and a notice says so when picking one file brings
/// another along.
#[test]
fn the_files_of_a_pattern_are_picked_together_and_a_notice_says_so() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/*.rs"}]}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.shown.as_ref().unwrap().files().len(), 2);
	// Before any is picked, a bracket in the margin joins the two files.
	let margin = |app: &mut App| -> String {
		drawn(app, 120, 30)
			.iter()
			.filter_map(|row| row.chars().nth(32))
			.filter(|symbol| matches!(symbol, '┌' | '│' | '└' | '▌'))
			.collect()
	};
	assert_eq!(margin(&mut app), "┌└");
	press(&mut app, &[Key::Right, Key::Char(' ')]);
	assert_eq!(app.picks.sources.len(), 1);
	assert_eq!(margin(&mut app), "▌▌", "the bar takes the bracket's place");
	let notice = app.notice.clone().unwrap();
	assert!(notice.contains("`/src/*.rs` is a pattern"), "{notice}");
	assert!(
		notice.contains("its 2 changed files go together"),
		"{notice}"
	);
	// Both of its rows carry the bar, at the pane's left edge.
	let rows = drawn(&mut app, 120, 30);
	let bars = rows
		.iter()
		.filter(|row| row.chars().nth(32) == Some('▌'))
		.count();
	assert_eq!(bars, 2);

	// A range that already covers every file of the pattern needs no notice.
	press(&mut app, &[Key::Escape, Key::Extend(true)]);
	assert_eq!((app.picks.sources.len(), app.notice.as_ref()), (1, None));
}

/// On the label of the other documents nothing can be picked, so the space
/// bar opens and closes them as Enter does.
#[test]
fn the_space_bar_opens_the_other_documents_on_their_label() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Down, Key::Down, Key::Char(' ')]);
	assert_eq!(
		(app.sidebar.cursor, app.sidebar.expanded),
		(Cursor::Others, true)
	);
	press(&mut app, &[Key::Char(' ')]);
	assert_eq!(
		(app.sidebar.expanded, app.picks.documents.is_empty()),
		(false, true)
	);
}

/// The bracket joins only neighbours of one source: its first file opens
/// it, its last closes it, and a file alone in its source has none.
#[test]
fn the_bracket_joins_the_files_of_one_source() {
	let owners = [0, 1, 1, 1, 2, 3, 3];
	let drawn: Vec<_> = (0..owners.len())
		.map(|index| draw::joint(&owners, index).unwrap_or(" "))
		.collect();
	assert_eq!(drawn.concat(), " ┌│└ ┌└");
}

/// Every action has a button in the last row, so that the mouse reaches it:
/// a click on one does what its key does. A notice sits in the rule above
/// the question and leaves the buttons in reach.
#[test]
fn the_buttons_of_the_last_row_take_clicks() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	show(&mut app, 120, 30);
	let button = |app: &App, key: Key| {
		app
			.layout
			.hits
			.iter()
			.find(|(area, target)| area.y == 29 && *target == Target::Cap(key))
			.map(|(area, _)| *area)
	};
	for key in [
		Key::Char('?'),
		Key::Char('q'),
		Key::Char('v'),
		Key::Char('o'),
		Key::Char('s'),
		Key::Char('u'),
		Key::Char(' '),
		Key::Enter,
	] {
		assert!(button(&app, key).is_some(), "{key:?}");
	}
	let swap = button(&app, Key::Char('v')).unwrap();
	let target = app.target_at(swap.x + 1, swap.y).unwrap();
	app.click(target).unwrap();
	assert!(shows(&drawn(&mut app, 120, 30), "THE DOCUMENT"));
	app.click(Target::Cap(Key::Char('o'))).unwrap();
	assert!(app.sidebar.expanded);
	app.click(Target::Cap(Key::Char(' '))).unwrap();
	assert_eq!(app.picks.documents.len(), 1);
	app.click(Target::Cap(Key::Char('s'))).unwrap();
	assert!(matches!(app.overlay(), Some(Overlay::Sources(_))));
	press(&mut app, &[Key::Escape]);

	app.notice = Some("A notice.".to_owned());
	let rows = drawn(&mut app, 120, 30);
	assert!(rows[27].contains(" A notice. "), "{}", rows[27]);
	assert!(rows[29].starts_with("  ?  keys"), "{}", rows[29]);
	assert_eq!(app.click(Target::Cap(Key::Char('q'))).unwrap(), Flow::Quit);
}

/// `s` lists every source of the document, changed or not: the files of a
/// pattern hang under it, each row says what became of its file, and Enter
/// on a changed one goes to it.
#[test]
fn every_source_is_listed_changed_or_not() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}, {"pattern": "/lib/*.rs"}]}}),
	);
	repo.write("lib/one.rs", "one\n");
	repo.write("lib/two.rs", "two\n");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Library"]);
	repo.attest("docs/a.md");
	repo.write("src/b.rs", "new b\n");
	repo.write("lib/two.rs", "two, changed\n");
	repo.write("lib/three.rs", "three\n");
	// A pattern matches the files git knows: the new one is staged.
	repo.git(&["add", "lib/three.rs"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert!(shows(&drawn(&mut app, 120, 30), "3 changed of 5"));

	// Five files, and a row for the pattern that three of them match.
	press(&mut app, &[Key::Char('s')]);
	let listed = app.every_source();
	let row = |name: &str| {
		listed
			.iter()
			.find(|row| row.name() == name)
			.unwrap_or_else(|| panic!("{name} in {listed:?}"))
	};
	assert_eq!(listed.len(), 6);
	assert_eq!(
		(row("src/a.rs").kept(), row("src/a.rs").changed()),
		(Some(Kept::Unchanged), None)
	);
	assert!(
		row("src/a.rs")
			.detail()
			.starts_with("reviewed 2026-10-02 10:00 UTC by Earlier Reviewer"),
		"{:?}",
		row("src/a.rs")
	);
	assert_eq!(row("src/b.rs").kept(), Some(Kept::Changed));
	assert_eq!(row("src/b.rs").detail(), "in the working tree");
	assert_eq!(
		(row("/lib/*.rs").kept(), row("/lib/*.rs").joint()),
		(None, None)
	);
	assert!(
		row("/lib/*.rs")
			.detail()
			.starts_with("pattern · 3 files · reviewed"),
		"{:?}",
		row("/lib/*.rs")
	);
	assert_eq!(row("lib/one.rs").kept(), Some(Kept::Unchanged));
	assert_eq!(row("lib/three.rs").kept(), Some(Kept::New));
	assert_eq!(row("lib/two.rs").kept(), Some(Kept::Changed));
	let joints: String = listed.iter().filter_map(Listed::joint).collect();
	assert_eq!(joints, "├├└");

	// The box opens on the first changed file, and says what each row is.
	let Some(&Overlay::Sources(at)) = app.overlay() else {
		panic!("expected the list of sources");
	};
	assert_eq!(listed[at].changed(), Some(0));
	let rows = drawn(&mut app, 120, 30);
	for text in [
		"5 files of docs/a.md: 3 changed",
		"unchanged",
		"changed +1 -1",
		"new +1 -0",
		"in the working tree",
	] {
		assert!(shows(&rows, text), "{text}:\n{}", rows.join("\n"));
	}

	// The cursor moves over every row; a click on a row moves it there, and
	// a second one acts as Enter does.
	press(&mut app, &[Key::Up; 6]);
	assert_eq!(app.overlay(), Some(&Overlay::Sources(0)));
	press(&mut app, &[Key::Enter]);
	assert_eq!(
		app.overlay(),
		Some(&Overlay::Sources(0)),
		"nothing to go to"
	);
	press(&mut app, &[Key::Wheel(true, Area::Pane), Key::PageDown]);
	assert_eq!(app.overlay(), Some(&Overlay::Sources(5)));
	press(&mut app, &[Key::PageUp]);
	let last = listed
		.iter()
		.rposition(|row| row.changed().is_some())
		.unwrap();
	show(&mut app, 120, 30);
	assert!(
		app
			.layout
			.hits
			.iter()
			.any(|(_, target)| *target == Target::Listed(last))
	);
	app.click(Target::Listed(last)).unwrap();
	assert_eq!(app.overlay(), Some(&Overlay::Sources(last)));
	app.click(Target::Listed(last)).unwrap();
	assert_eq!(
		(app.overlay().is_none(), app.focus(), app.file),
		(true, Focus::Sources, 2)
	);

	// A document without a source has nothing to list.
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Down, Key::Char('s')]);
	assert_eq!(
		(app.overlay().is_none(), app.notice.as_deref()),
		(true, Some("This document has no source to list."))
	);
}

/// `u` lists the answers of the session, and `u` there takes the newest
/// back: the lockfile holds again what it held, byte for byte, and the
/// document returns to the queue without an invented reason.
#[test]
fn the_newest_answer_is_taken_back() {
	let repo = fixture();
	let lockfile = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('u')]);
	assert!(app.overlay().is_none());
	assert!(app.notice.as_ref().unwrap().starts_with("Nothing recorded"));

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!((app.sidebar.open.len(), app.session.recorded.len()), (0, 2));
	assert_ne!(repo.read("source-sentry.lock"), lockfile);
	press(&mut app, &[Key::Char('u')]);
	assert_eq!(app.overlay(), Some(&Overlay::Log(None)));
	let rows = drawn(&mut app, 120, 30);
	assert!(shows(&rows, "2 answers recorded in this session."));
	assert!(shows(&rows, "docs/a.md") && shows(&rows, "docs/b.md"));

	// While another answer stands the box stays, and says what was done.
	press(&mut app, &[Key::Char('u')]);
	assert_eq!(
		app.overlay(),
		Some(&Overlay::Log(Some(
			"Took back the review of docs/b.md.".to_owned()
		)))
	);
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
	press(&mut app, &[Key::Char('u')]);
	assert_eq!(repo.read("source-sentry.lock"), lockfile);
	assert_eq!(
		(
			app.sidebar.open.len(),
			app.session.recorded.len(),
			app.progress()
		),
		(2, 0, (0, 2))
	);
	assert!(app.overlay().is_none());
	assert_eq!(
		app.notice.as_deref(),
		Some("Took back the review of docs/a.md.")
	);
	let shown = app.shown.as_ref().unwrap();
	assert_eq!(
		(app.sidebar.cursor, shown.reason.as_ref()),
		(Cursor::Open(0), None)
	);
	assert!(shown.name.ends_with("a.md"));
	assert!(
		app
			.closing()
			.plain()
			.contains("2 documents still need review")
	);
}

/// One answer given to several documents is taken back whole. An answer is
/// not taken back once a file it wrote has changed again.
#[test]
fn a_shared_answer_is_taken_back_whole_and_a_changed_file_refuses() {
	let repo = fixture();
	let lockfile = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(
		&mut app,
		&[
			Key::Char('a'),
			Key::Char('r'),
			Key::Char('y'),
			Key::Char('u'),
		],
	);
	assert_eq!(app.log().len(), 1);
	assert!(
		app.log()[0]
			.1
			.starts_with("2 documents: docs/a.md, docs/b.md"),
		"{:?}",
		app.log()
	);
	press(&mut app, &[Key::Char('u')]);
	assert_eq!(app.notice.as_deref(), Some("Took back 2 reviews."));
	assert_eq!(repo.read("source-sentry.lock"), lockfile);
	assert_eq!((app.sidebar.open.len(), app.session.recorded.len()), (2, 0));

	// Another review of the same lockfile, made outside the session, stands
	// in the way: the answer is kept, and the refusal names the file.
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	repo.attest("docs/b.md");
	press(&mut app, &[Key::Char('u'), Key::Char('u')]);
	let notice = app.notice.clone().unwrap();
	assert!(
		notice.starts_with("source-sentry.lock is no longer as that answer left"),
		"{notice}"
	);
	assert_eq!(
		(app.overlay().is_none(), app.session.recorded.len()),
		(true, 1)
	);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
}

/// Every review time is shown in the time zone of the document's project and
/// names that zone, so its date can differ from the one in UTC. An answer
/// that covers projects in different zones is timed in UTC.
#[test]
fn review_times_are_shown_in_the_time_zone_of_their_project() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}}),
	);
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Pacific/Kiritimati\n",
	);
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Record the review"]);
	repo.write("src/a.rs", "second a\n");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Change a"]);
	repo.write(
		"service/.source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Asia/Kathmandu\n",
	);
	repo.write("service/docs/s.md", "# Service\n");
	repo.write(
		"service/source-sentry.lock",
		&json!({"schema": 1, "retired": {}, "documents": {"docs/s.md": {}}})
			.to_string(),
	);
	repo.git(&["add", "--all"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let first = &app.shown.as_ref().unwrap().id;
	if !first.project.is_root() {
		press(&mut app, &[Key::Down]);
	}

	let rows = drawn(&mut app, 160, 30);
	assert!(
		shows(
			&rows,
			"Reviewed 2026-10-03 00:00 UTC+14 by Earlier Reviewer"
		),
		"{}",
		rows.join("\n")
	);
	press(&mut app, &[Key::Char('s')]);
	assert_eq!(
		app
			.every_source()
			.iter()
			.find(|row| row.name() == "src/b.rs")
			.unwrap()
			.detail(),
		"reviewed 2026-10-03 00:00 UTC+14 by Earlier Reviewer"
	);
	press(&mut app, &[Key::Escape, Key::Right, Key::Char('h')]);
	let Some(Overlay::History(past, _)) = app.overlay() else {
		panic!("expected the history, not {:?}", app.overlay());
	};
	assert_eq!(
		past.head,
		"The commits since its review of 2026-10-03 00:00 UTC+14."
	);

	// The commit of 10:00 UTC belongs to the next day there.
	let rows = drawn(&mut app, 120, 30);
	assert!(
		shows(&rows, "2026-10-02 UTC+14  Test Reviewer"),
		"{}",
		rows.join("\n")
	);

	// An answer for one document has the zone of its project.
	press(&mut app, &[Key::Escape, Key::Char('y'), Key::Enter]);
	let (at, label) = app.log().remove(0);
	assert!(at.ends_with(" UTC+14"), "{at}");
	press(&mut app, &[Key::Char('u')]);
	let rows = drawn(&mut app, 160, 30);
	assert!(
		shows(&rows, &format!(" {at}  {label}")),
		"{}",
		rows.join("\n")
	);

	// One answer for both documents has no zone in common.
	press(
		&mut app,
		&[
			Key::Char('u'),
			Key::Char('a'),
			Key::Char('r'),
			Key::Char('y'),
		],
	);
	let log = app.log();
	assert_eq!(log.len(), 1);
	assert!(log[0].1.starts_with("2 documents"), "{log:?}");
	assert!(log[0].0.ends_with(" UTC"), "{log:?}");
}

/// `h` lists the commits that changed the selected source since its review,
/// newest first, and says when the working tree changes it further.
#[test]
fn the_commits_that_changed_a_source_are_listed() {
	let repo = Repo::new(
		json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]}}),
	);
	repo.attest("docs/a.md");
	let commit = |subject: &str| {
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", subject]);
	};
	commit("Record the review");
	repo.write("src/a.rs", "second a\n");
	commit("Change a once");
	repo.write("src/a.rs", "third a\n");
	commit("Change a twice");
	repo.write("src/a.rs", "fourth a\n");
	repo.write("src/b.rs", "new b\n");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();

	// A history is that of a source: on the document the key only says so.
	press(&mut app, &[Key::Char('h')]);
	assert!(app.overlay().is_none());
	assert!(
		app
			.notice
			.as_ref()
			.unwrap()
			.starts_with("A history is that of a source")
	);
	press(&mut app, &[Key::Right, Key::Char('h')]);
	let Some(Overlay::History(past, 0)) = app.overlay() else {
		panic!("expected the history, not {:?}", app.overlay());
	};
	assert_eq!(past.path, "src/a.rs");
	let subjects: Vec<_> = past
		.commits
		.iter()
		.map(|commit| commit.subject.as_str())
		.collect();
	assert_eq!(subjects, ["Change a twice", "Change a once"]);
	assert_eq!((past.uncommitted, past.more, past.rows()), (true, false, 3));
	assert_eq!(
		past.head,
		"The commits since its review of 2026-10-02 10:00 UTC."
	);
	let rows = drawn(&mut app, 120, 30);
	for text in [
		"Not committed: changes in the working tree",
		"2026-10-01 UTC  Test Reviewer",
		"Change a twice",
	] {
		assert!(shows(&rows, text), "{text}:\n{}", rows.join("\n"));
	}
	// The wheel moves the list and keeps the box.
	press(&mut app, &[Key::Wheel(true, Area::Pane)]);
	assert!(matches!(app.overlay(), Some(Overlay::History(_, 2))));

	// A source changed in the working tree alone has no commit to list.
	press(
		&mut app,
		&[Key::Escape, Key::Right, Key::Down, Key::Char('h')],
	);
	let Some(Overlay::History(past, 0)) = app.overlay() else {
		panic!("expected the history, not {:?}", app.overlay());
	};
	assert_eq!((past.path.as_str(), past.commits.len()), ("src/b.rs", 0));
	assert_eq!(past.head, "No commit has changed it since its review.");
	assert!(past.uncommitted);

	// An answer for one source alone says so in the session's list.
	press(
		&mut app,
		&[Key::Escape, Key::Char(' '), Key::Char('y'), Key::Enter],
	);
	assert!(app.log()[0].1.ends_with("docs/a.md · 1 source alone"));
}

/// A file that was never reviewed has no review to list commits from, not
/// even that of its pattern: `h` lists its latest commits, those from before
/// it became a source included.
#[test]
fn a_file_never_reviewed_lists_its_latest_commits() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/*.rs"}]}}));
	repo.attest("docs/a.md");
	let commit = |subject: &str| {
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", subject]);
	};
	commit("Record the review");
	repo.write("src/c.rs", "first c\n");
	commit("Add c");
	repo.write("lib/old.rs", "first old\n");
	commit("Add old");
	repo.write("lib/old.rs", "second old\n");
	commit("Change old");
	let mut lockfile: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	lockfile["documents"]["docs/a.md"]["sources"]
		.as_array_mut()
		.unwrap()
		.push(json!({"path": "/lib/old.rs"}));
	repo.write("source-sentry.lock", &lockfile.to_string());
	commit("Declare old");
	repo.write("src/d.rs", "first d\n");
	repo.git(&["add", "--all"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();

	press(&mut app, &[Key::Right]);
	let mut histories = Vec::new();
	for _ in 0..3 {
		press(&mut app, &[Key::Char('h')]);
		let Some(Overlay::History(past, 0)) = app.overlay() else {
			panic!("expected the history, not {:?}", app.overlay());
		};
		let subjects: Vec<_> = past
			.commits
			.iter()
			.map(|commit| commit.subject.clone())
			.collect();
		histories.push((
			past.path.clone(),
			past.head.clone(),
			subjects.join(", "),
			past.uncommitted,
		));
		press(&mut app, &[Key::Escape, Key::Down]);
	}
	histories.sort();

	let head = "It was never reviewed: its latest commits.";
	let expected = [
		("lib/old.rs", "Change old, Add old", false),
		("src/c.rs", "Add c", false),
		("src/d.rs", "", true),
	]
	.map(|(path, subjects, uncommitted)| {
		(
			path.to_owned(),
			head.to_owned(),
			subjects.to_owned(),
			uncommitted,
		)
	});
	assert_eq!(histories, expected);
}

/// A key acts on what is selected, and the last row offers only what
/// applies to it: a history on a source, the list of sources and picking on
/// a document, neither on the document's name, the header or the label of
/// the other documents.
#[test]
fn keys_and_buttons_keep_to_what_is_selected() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let last = |app: &mut App| drawn(app, 120, 30)[29].clone();

	// On a document: its sources, picking and its files, but no history.
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   s  sources   Space  pick   Enter  its files   o  others"
	);
	// On one of its sources: its history, and Enter shows its path.
	press(&mut app, &[Key::Right]);
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   s  sources   Space  pick   h  history   Enter  whole path   o  others"
	);
	// On its name: nothing to pick, and no history.
	press(&mut app, &[Key::Up]);
	assert_eq!(app.focus(), Focus::Title);
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   s  sources   Enter  whole name   o  others"
	);
	press(&mut app, &[Key::Char('h')]);
	assert!(app.overlay().is_none() && app.notice.is_some());

	// A document without a source has no list of them, and Enter leads to
	// its name. A held answer leaves Enter to the question.
	press(&mut app, &[Key::Left, Key::Down]);
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   Space  pick   Enter  its name   o  others"
	);
	press(&mut app, &[Key::Char('h')]);
	assert_eq!(
		app.notice.as_deref(),
		Some(
			"This document has no changed source, so there is no history to list."
		)
	);
	press(&mut app, &[Key::Char('y')]);
	assert!(!last(&mut app).contains("Enter"), "{}", last(&mut app));
	press(&mut app, &[Key::Escape]);

	// On the label of the other documents and in the header, no document is
	// selected: the keys of a document do nothing there.
	press(&mut app, &[Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Others);
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   o  others"
	);
	press(&mut app, &[Key::Char('s')]);
	assert!(app.overlay().is_none());
	press(&mut app, &[Key::Up, Key::Up, Key::Up]);
	assert!(matches!(app.sidebar.cursor, Cursor::Header(_)));
	press(&mut app, &[Key::Char('s'), Key::Char('y')]);
	assert_eq!((app.overlay().is_none(), app.held()), (true, None));
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   o  others"
	);

	// A sealed record takes no answer and declares no source to list, so
	// it has no button for picking nor for its sources.
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let oid = repo.git(&["hash-object", "docs/a.md"]);
	repo.write("source-sentry.lock", &json!({"schema": 1, "retired": {}, "documents": {"docs/a.md": {"seal": {"oid": format!("sha1:{oid}"), "at": "2026-10-02T10:00:00Z", "by": "Earlier Reviewer"}}}}).to_string());
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('o'), Key::Down, Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Other(0));
	assert_eq!(
		last(&mut app),
		"  ?  keys   q  quit   u  undo   v  document   Enter  its name   o  others"
	);
}

mod answers;
mod boxes;

/// The screen can run out of prompts while a source-only review leaves a
/// scheduled reread due.
#[test]
fn an_exhausted_queue_does_not_claim_a_pending_reread_is_done() {
	let repo = Repo::new(json!({
		"docs/a.md": {
			"sources": [{"path": "/src/a.rs"}],
			"schedule": {"reread":{"dtstart":"2026-01-01","rrule":"FREQ=MONTHLY"}}
		},
	}));
	repo.attest("docs/a.md");
	repo.write("src/a.rs", "changed\n");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.sidebar.open, []);
	assert!(app.closing().plain().contains("reread-overdue"));
	let rows = drawn(&mut app, 120, 30);
	assert_eq!(
		rows
			.iter()
			.filter(|row| row.contains("No more review prompts."))
			.count(),
		2
	);
}

/// The history follows an explicit Source Sentry rename even when the
/// content changes too much for Git to infer it. A later file at the old
/// path is independent.
#[test]
fn review_history_follows_renamed_sources_without_listing_a_reused_path() {
	use source_sentry_core::model::{DocumentId, RepoPath};
	use source_sentry_core::mutate::{RenameRequest, rename};

	let repo = Repo::new(json!({
		"docs/guide.md": {"sources": [{"path": "source.md"}]},
		"docs/source.md": {},
	}));
	repo.attest("docs/source.md");
	repo.attest("docs/guide.md");
	let commit = |subject| {
		repo.git(&["add", "--all"]);
		repo.git(&["commit", "--quiet", "-m", subject]);
	};
	commit("Record the reviews");
	repo.write("docs/source.md", "Change under the former name.\n");
	commit("Edit the former path");

	repo.git(&["mv", "docs/source.md", "docs/renamed.md"]);
	repo.write("docs/renamed.md", "Completely different text.\n");
	let workspace = repo.workspace();
	let snapshot = workspace.repository.working_tree_snapshot().unwrap();
	let (configs, inventory) =
		crate::commands::load(&workspace, &snapshot).unwrap();
	let document = |path| DocumentId::Local(RepoPath::new(path).unwrap());
	let renamed = rename(
		&snapshot,
		&workspace.repository,
		&configs,
		&inventory,
		&RenameRequest {
			old: document("docs/source.md"),
			new: document("docs/renamed.md"),
			by: Some("Test Reviewer".to_owned()),
			at: "2026-10-03T00:00:00Z".parse().unwrap(),
		},
	)
	.unwrap();
	workspace.repository.apply(&renamed.plan).unwrap();
	commit("Record explicit rename");
	repo.write("docs/source.md", "An unrelated document at the old path.\n");
	commit("Reuse the former path");

	let args = repo.args(&["docs/guide.md"]);
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Char('h')]);
	let Some(Overlay::History(past, 0)) = app.overlay() else {
		panic!("expected the source history, not {:?}", app.overlay());
	};
	let subjects: Vec<_> = past
		.commits
		.iter()
		.map(|commit| commit.subject.as_str())
		.collect();
	assert_eq!(subjects, ["Record explicit rename", "Edit the former path"]);
	assert!(!past.uncommitted);
}
