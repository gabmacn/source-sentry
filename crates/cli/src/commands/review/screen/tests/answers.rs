//! What an answer records: exactly what the reviewer was shown, for the
//! document on display.

use std::rc::Rc;

use ratatui::crossterm::event::{
	KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use serde_json::json;
use source_sentry_core::evaluate::SourceState;

use super::super::super::session::{CHANGED, Eligibility};
use super::super::super::tests::support::Repo;
use super::super::app::{
	App, Area, Cursor, Field, Focus, Kept, Key, Overlay, Target,
};
use super::{drawn, press, show, shows};

/// A source changed on disk after its changes were shown refuses a review
/// of the picked sources, as it refuses a review of the whole document:
/// nothing is written, and the new changes are shown before another answer
/// records them.
#[test]
fn a_picked_source_changed_after_it_was_shown_refuses_the_answer() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert!(shows(&drawn(&mut app, 120, 30), "+ old a"));
	press(&mut app, &[Key::Right, Key::Char(' ')]);
	assert_eq!(app.picks.sources.len(), 1);
	repo.write("src/a.rs", "changed while shown\n");
	assert!(!shows(&drawn(&mut app, 120, 30), "changed while shown"));

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_null());
	assert_eq!(app.session.recorded, Vec::new());
	assert_eq!(app.notice.as_deref(), Some(CHANGED));
	assert!(shows(&drawn(&mut app, 120, 30), "+ changed while shown"));

	press(&mut app, &[Key::Right, Key::Char(' ')]);
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	let entry = repo.entry("docs/a.md");
	assert_eq!(entry["sources"][0]["reviewed"]["by"], "Test Reviewer");
	assert_eq!(
		entry["sources"][0]["oid"],
		format!("sha1:{}", repo.git(&["hash-object", "src/a.rs"]))
	);
}

#[test]
fn a_claim_removed_while_an_answer_is_held_leaves_the_sidebar() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y')]);
	let external = json!({
		"schema": 1, "retired": {}, "documents": {"docs/b.md": {}}
	})
	.to_string();
	repo.write("source-sentry.lock", &external);
	press(&mut app, &[Key::Enter]);

	assert_eq!(app.sidebar.open.len(), 1);
	assert_eq!(app.shown.as_ref().unwrap().name, "docs/b.md");
	assert!(
		app
			.notice
			.as_deref()
			.unwrap()
			.contains("This review of docs/a.md was not recorded.")
	);
	assert_eq!(repo.read("source-sentry.lock"), external);
}

/// A review of a picked pattern binds every file it was shown, including
/// one that left the pattern, and leaves the other sources as they were.
#[test]
fn a_picked_pattern_is_recorded_as_it_was_shown() {
	let repo = Repo::new(json!({"docs/a.md": {"sources": [
		{"path": "/notes.txt"},
		{"pattern": "/src/*.rs"},
	]}}));
	repo.write("notes.txt", "notes\n");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Notes"]);
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Reviewed"]);
	repo.write("notes.txt", "new notes\n");
	repo.write("src/a.rs", "new a\n");
	repo.git(&["rm", "--quiet", "src/b.rs"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.shown.as_ref().unwrap().owners(), [0, 1, 1]);
	press(&mut app, &[Key::Right, Key::Down, Key::Char(' ')]);
	assert_eq!((app.focus(), app.picks.sources.len()), (Focus::Sources, 1));

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	let entry = repo.entry("docs/a.md");
	assert_eq!(entry["sources"][1]["reviewed"]["by"], "Test Reviewer");
	let members = entry["sources"][1]["members"].as_array().unwrap();
	assert_eq!(members.len(), 1, "{entry}");
	assert_eq!(members[0]["path"], "/src/a.rs");
	assert_eq!(entry["sources"][0]["reviewed"]["by"], "Earlier Reviewer");
	assert!(
		app
			.notice
			.as_ref()
			.unwrap()
			.contains("1 picked source alone")
	);
	assert_eq!(app.sidebar.open.len(), 1, "its other source still waits");
}

/// A held answer belongs to the document it was given for: dragging onto
/// another document's row withdraws it, as moving there with a key does,
/// so Enter then records nothing.
#[test]
fn a_drag_onto_another_document_withdraws_a_held_answer() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	app.click(Target::Row(Cursor::Open(0))).unwrap();
	// Without sources, a yes records a reread, which its question names.
	press(&mut app, &[Key::Char('y')]);
	assert_eq!(app.held(), Some(true));

	app.drag(Target::Row(Cursor::Open(1)));
	assert!(app.shown.as_ref().unwrap().name.ends_with("b.md"));
	assert_eq!((app.held(), app.picks.documents.len()), (None, 2));
	press(&mut app, &[Key::Enter]);
	assert_eq!(app.session.recorded, Vec::new());
	assert!(repo.entry("docs/a.md")["reviewed"].is_null());
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
}

/// Dragging from a blank cell withdraws a held answer when it changes the
/// picked sources. Two rows of the same pattern count as one source.
#[test]
fn a_drag_from_blank_space_withdraws_an_answer_when_its_sources_change() {
	let repo = Repo::new(json!({"docs/a.md": {"sources": [
		{"pattern": "/src/*.rs"},
		{"path": "/z.txt"},
	]}}));
	repo.write("z.txt", "independent source\n");
	repo.git(&["add", "z.txt"]);
	let before = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.shown.as_ref().unwrap().owners(), [0, 0, 1]);
	press(&mut app, &[Key::Right, Key::Char(' '), Key::Char('y')]);
	show(&mut app, 120, 30);
	assert_eq!(app.held(), Some(false));

	let blank = MouseEvent {
		kind: MouseEventKind::Down(MouseButton::Left),
		column: 84,
		row: 20,
		modifiers: KeyModifiers::NONE,
	};
	assert!(super::super::pointed(blank, &app, 120).is_none());
	let drag_to = |app: &mut App<'_>, file| {
		let (area, _) = app
			.layout
			.hits
			.iter()
			.find(|(_, target)| *target == Target::Source(file))
			.unwrap();
		let event = MouseEvent {
			kind: MouseEventKind::Drag(MouseButton::Left),
			column: area.x,
			row: area.y,
			modifiers: KeyModifiers::NONE,
		};
		let Some(super::super::Input::Drag(target)) =
			super::super::pointed(event, app, 120)
		else {
			panic!("expected a drag onto source row {file}");
		};
		app.drag(target);
	};

	drag_to(&mut app, 1);
	assert_eq!(
		(app.file, app.picks.sources.len(), app.held()),
		(1, 1, Some(false))
	);
	drag_to(&mut app, 2);
	assert_eq!((app.picks.sources.len(), app.held()), (2, None));
	press(&mut app, &[Key::Enter]);
	assert_eq!(app.session.recorded, Vec::new());
	assert_eq!(repo.read("source-sentry.lock"), before);
}

/// Leaving the header returns the cursor to the document on display. When
/// that document is in the other documents and their list is closed, the
/// cursor goes to the first in the queue, and the pane and the next answer
/// go with it.
#[test]
fn leaving_the_header_keeps_the_cursor_and_the_pane_on_one_document() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&["docs/a.md"]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(
		&mut app,
		&[Key::Char('o'), Key::Down, Key::Down, Key::Char('o')],
	);
	assert!(!app.sidebar.expanded);
	assert!(app.shown.as_ref().unwrap().name.ends_with("b.md"));
	app.click(Target::Field(Field::Projects)).unwrap();
	press(&mut app, &[Key::Escape, Key::Down]);
	assert_eq!(app.sidebar.cursor, Cursor::Open(0));
	assert!(app.shown.as_ref().unwrap().name.ends_with("a.md"));

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert!(repo.entry("docs/b.md")["reviewed"].is_null());
}

/// A document whose text changed on disk is read again after the next
/// evaluation, so that the pane shows its current text before a reread is
/// recorded for it.
#[test]
fn a_document_edited_outside_the_screen_is_shown_as_it_is_now() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	repo.write("docs/b.md", "Old text\n");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	while app.prefetch() {}
	repo.write("docs/b.md", "Current text\n");
	press(&mut app, &[Key::Char('y'), Key::Enter, Key::Char('v')]);
	assert!(app.shown.as_ref().unwrap().name.ends_with("b.md"));
	let rows = drawn(&mut app, 120, 30);
	assert!(shows(&rows, "Current text"), "{rows:#?}");
	assert!(!shows(&rows, "Old text"));
}

/// A document whose stored review of a source was removed is compared
/// again after the next evaluation, although its sources and facts are
/// unchanged: the pane shows that source as never reviewed, not as
/// changed since the review that is gone.
#[test]
fn a_document_whose_review_changed_outside_the_screen_is_compared_again() {
	let repo = Repo::new(json!({
		"docs/a.md": {},
		"docs/b.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]},
	}));
	repo.attest("docs/b.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Reviewed"]);
	repo.write("src/a.rs", "new a\n");
	repo.write("src/b.rs", "new b\n");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Changed"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	while app.prefetch() {}
	let b = app
		.sidebar
		.open
		.iter()
		.position(|id| id.document.to_string() == "docs/b.md")
		.unwrap();
	let id = app.sidebar.open[b].clone();
	let before = Rc::clone(&app.cache[&id]);
	assert_eq!(before.live().unwrap().reports[0].3, SourceState::Drifted);

	let mut lock: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let source = lock["documents"]["docs/b.md"]["sources"][0]
		.as_object_mut()
		.unwrap();
	source.remove("oid");
	source.remove("reviewed");
	repo.write("source-sentry.lock", &lock.to_string());
	let a = app
		.sidebar
		.open
		.iter()
		.position(|id| id.document.to_string() == "docs/a.md")
		.unwrap();
	app.click(Target::Row(Cursor::Open(a))).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert!(
		app
			.cache
			.get(&id)
			.is_none_or(|now| !Rc::ptr_eq(&before, now))
	);

	let b = app
		.sidebar
		.open
		.iter()
		.position(|open| open == &id)
		.unwrap();
	app.click(Target::Row(Cursor::Open(b))).unwrap();
	let rows = app.every_source();
	assert_eq!(rows[0].kept(), Some(Kept::New));
	assert_eq!(rows[1].kept(), Some(Kept::Changed));
}

#[test]
fn a_cached_document_is_compared_again_after_its_declaration_moves() {
	let repo = Repo::new(json!({
		"a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.attest("docs/b.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Reviewed"]);
	repo.write("src/b.rs", "new b\n");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	while app.prefetch() {}
	let a = app
		.sidebar
		.open
		.iter()
		.position(|id| id.document.to_string() == "a.md")
		.unwrap();
	app.click(Target::Row(Cursor::Open(a))).unwrap();

	let mut root: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	let moved = root["documents"]
		.as_object_mut()
		.unwrap()
		.remove("docs/b.md")
		.unwrap();
	let nested =
		json!({"schema": 1, "documents": {"b.md": moved}, "retired": {}});
	repo.write("source-sentry.lock", &root.to_string());
	repo.write("docs/source-sentry.lock", &nested.to_string());
	repo.git(&["add", "docs/source-sentry.lock"]);

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.shown.as_ref().unwrap().name, "docs/b.md");
	press(&mut app, &[Key::Char('y'), Key::Enter]);

	assert_eq!(app.session.recorded.len(), 2);
	assert_eq!(app.notice.as_deref(), Some("Recorded docs/b.md."));
	let nested: serde_json::Value =
		serde_json::from_str(&repo.read("docs/source-sentry.lock")).unwrap();
	assert_eq!(
		nested["documents"]["b.md"]["sources"][0]["reviewed"]["by"],
		"Test Reviewer"
	);
	assert!(repo.entry("docs/b.md").is_null());
}

/// A picked document that needs review is recorded when its confirmation
/// lists it, even when it is among the other documents of a session started
/// for named documents.
#[test]
fn a_confirmed_document_outside_the_named_ones_is_recorded() {
	let repo = Repo::new(
		json!({"docs/a.md": {}, "docs/b.md": {"sources": [{"path": "/src/a.rs"}]}}),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&["docs/a.md"]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(
		&mut app,
		&[
			Key::Char('o'),
			Key::Down,
			Key::Down,
			Key::Char(' '),
			Key::Char('y'),
		],
	);
	let Some(Overlay::Picked(comparisons, _, false)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!(comparisons.len(), 1);
	assert_eq!(comparisons[0].0.document.to_string(), "docs/b.md");

	press(&mut app, &[Key::Char('y')]);
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/a.md")["reviewed"].is_null());
	assert_eq!(app.session.recorded.len(), 1);
	assert_eq!(app.notice.as_deref(), Some("Recorded 1 review."));
}

/// The picked documents, by their paths.
fn picked(app: &App) -> Vec<String> {
	app
		.picks
		.documents
		.iter()
		.map(|id| id.document.to_string())
		.collect()
}

/// Closing the other documents lets go of those picked among them, which
/// would otherwise take the next answer out of sight: `y` and `r` on the
/// label then record nothing, and opening the list again brings no pick
/// back. A document picked in the queue stays picked, and takes the answer
/// alone.
#[test]
fn closing_the_other_documents_lets_go_of_those_picked_among_them() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/c.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&["docs/a.md"]));
	let mut app = App::new(&workspace, &args).unwrap();
	let before = repo.read("source-sentry.lock");

	press(
		&mut app,
		&[
			Key::Char('o'),
			Key::Down,
			Key::Down,
			Key::Char(' '),
			Key::Down,
			Key::Char(' '),
		],
	);
	assert_eq!(picked(&app), ["docs/b.md", "docs/c.md"]);

	press(&mut app, &[Key::Char('o')]);
	assert_eq!(app.sidebar.cursor, Cursor::Others);
	assert_eq!(picked(&app), Vec::<String>::new());
	for key in ['y', 'r'] {
		press(&mut app, &[Key::Char(key)]);
		assert_eq!(app.overlay(), None, "`{key}` opened a confirmation");
	}
	assert_eq!(app.session.recorded, Vec::new());
	assert_eq!(repo.read("source-sentry.lock"), before);

	press(&mut app, &[Key::Char('o')]);
	assert!(app.sidebar.expanded);
	assert_eq!(picked(&app), Vec::<String>::new());

	// A pick in the queue outlasts the closing; one among the others does not.
	press(
		&mut app,
		&[
			Key::Down,
			Key::Char(' '),
			Key::Up,
			Key::Up,
			Key::Char(' '),
			Key::Char('o'),
		],
	);
	assert_eq!(picked(&app), ["docs/a.md"]);

	press(&mut app, &[Key::Char('r')]);
	let Some(Overlay::Picked(comparisons, _, true)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!(comparisons.len(), 1);
	assert_eq!(comparisons[0].0.document.to_string(), "docs/a.md");

	press(&mut app, &[Key::Char('y')]);
	assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
	assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_null());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_null());
}

/// A picked document that leaves the queue on a new evaluation, while the
/// other documents are closed, is let go of as closing them would: out of
/// sight, it would still take the next answer.
#[test]
fn a_picked_document_that_leaves_the_queue_out_of_sight_is_let_go_of() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char(' '), Key::Down, Key::Char(' ')]);
	assert_eq!(picked(&app), ["docs/a.md", "docs/b.md"]);

	// The cursor is on the document that stays in the queue, so the list of
	// the others stays closed.
	repo.attest("docs/a.md");
	app.edited(Ok(())).unwrap();
	assert_eq!((app.sidebar.open.len(), app.sidebar.expanded), (1, false));
	assert_eq!(picked(&app), ["docs/b.md"]);

	press(&mut app, &[Key::Char('r')]);
	let Some(Overlay::Picked(comparisons, _, true)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!(comparisons.len(), 1);
	assert_eq!(comparisons[0].0.document.to_string(), "docs/b.md");
}

/// A write that fails partway through a batch ends the session without
/// hiding the reviews already written: the failure says how many were
/// recorded and which document was not, and the closing lists them. A
/// lockfile made read-only refuses its replacement on Windows.
#[test]
#[cfg(windows)]
fn a_batch_that_fails_partway_accounts_for_what_it_recorded() {
	use source_sentry_core::model::RepoPath;

	use super::super::app::Flow;

	let repo = Repo::new(json!({"docs/a.md": {}}));
	repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("z/b.md", "# Nested\n");
	repo.write(
		"z/source-sentry.lock",
		r#"{"schema":1,"documents":{"b.md":{}},"retired":{}}"#,
	);
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Nested project"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	let due: Vec<_> = batch
		.due
		.iter()
		.map(|(id, _)| id.document.to_string())
		.collect();
	assert_eq!(due, ["docs/a.md", "z/b.md"]);

	let lock = workspace.file(&RepoPath::new("z/source-sentry.lock").unwrap());
	let writable = std::fs::metadata(&lock).unwrap().permissions();
	let mut read_only = writable.clone();
	read_only.set_readonly(true);
	std::fs::set_permissions(&lock, read_only).unwrap();
	press(&mut app, &[Key::Char('r')]);
	let flow = app.key(Key::Char('y'));
	std::fs::set_permissions(&lock, writable).unwrap();

	let Flow::Stop(failure) = flow.unwrap() else {
		panic!("expected the session to stop");
	};
	assert!(
		failure
			.message
			.starts_with("Recorded 1 review.\nz/b.md was not recorded: "),
		"{}",
		failure.message
	);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert_eq!(app.session.steps().len(), 1);
	let closing = app.closing().plain();
	assert!(
		closing.starts_with("Recorded 1 review.\n  docs/a.md (reread)\n"),
		"{closing}"
	);
}

/// The wheel over the sidebar ends a range of picked rows, as moving the
/// cursor with a key does: the next range starts where the wheel left the
/// cursor, and the rows it passed over stay unpicked.
#[test]
fn the_wheel_ends_a_range_of_picked_rows() {
	let repo = Repo::new(json!({
		"docs/a.md": {},
		"docs/b.md": {},
		"docs/c.md": {},
		"docs/d.md": {},
		"docs/e.md": {},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Extend(true)]);
	assert_eq!(app.picks.documents.len(), 2);
	press(
		&mut app,
		&[
			Key::Wheel(true, Area::Sidebar),
			Key::Wheel(true, Area::Sidebar),
		],
	);
	assert_eq!(app.sidebar.cursor, Cursor::Open(3));

	press(&mut app, &[Key::Extend(true)]);
	let picked: Vec<_> = app
		.picks
		.documents
		.iter()
		.map(|id| id.document.to_string())
		.collect();
	assert_eq!(picked, ["docs/a.md", "docs/b.md", "docs/d.md", "docs/e.md"]);
}

/// A drag made with Control or Shift held is left to the terminal, as a
/// click made so is, so that selecting text with Shift picks no row.
#[test]
fn a_modified_drag_is_left_to_the_terminal() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	show(&mut app, 120, 30);
	let at = |modifiers| MouseEvent {
		kind: MouseEventKind::Drag(MouseButton::Left),
		column: 10,
		row: 5,
		modifiers,
	};
	for held in [KeyModifiers::SHIFT, KeyModifiers::CONTROL] {
		assert!(super::super::pointed(at(held), &app, 120).is_none());
	}
	assert!(matches!(
		super::super::pointed(at(KeyModifiers::NONE), &app, 120),
		Some(super::super::Input::Drag(Target::Row(Cursor::Open(1))))
	));
}

/// A session that finds nothing to review still ends as every session
/// does: its closing follows a final evaluation, so a change made after the
/// first one is reported.
#[test]
fn a_session_with_nothing_to_review_closes_after_a_final_evaluation() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.attest("docs/a.md");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open, Vec::new());
	repo.write("src/a.rs", "changed after the first evaluation\n");

	super::super::review(&mut app, true).unwrap();
	let closing = app.closing().plain();
	assert!(
		closing.contains("1 document still needs review:\n  docs/a.md: "),
		"{closing}"
	);
}

/// A terminal that fails during the session, such as a keyboard that can
/// no longer be read, still ends it with the closing: the reviews recorded
/// before it are listed, since the screen that reported them is gone, and
/// the failure is returned with its operational exit code.
#[test]
fn a_terminal_failure_still_lists_what_was_recorded() {
	use super::super::super::closing::Part;
	use crate::exit::{self, Failure};

	let repo = super::fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);

	let failed =
		Failure::new(exit::OPERATIONAL, "cannot read the keyboard: gone");
	let mut parts = Vec::new();
	let closed = super::super::close(&mut app, Err(failed), |closing, part| {
		parts.push((part, closing.part(part, true)));
	});

	let Err(failure) = closed else {
		panic!("the terminal's failure is returned");
	};
	assert_eq!(failure.code, exit::OPERATIONAL);
	assert_eq!(failure.message, "cannot read the keyboard: gone");
	assert_eq!(
		parts[0],
		(Part::Known, "Recorded 1 review.\n  docs/a.md".to_owned())
	);
	assert_eq!(parts[1].0, Part::Evaluated);
}

/// An answer that cannot be recorded opens a box with the reason and leaves
/// the screen open for the other documents. Closing the session then
/// reports it, unless a later answer recorded that document.
#[test]
fn an_answer_that_cannot_be_recorded_leaves_the_screen_open() {
	use crate::exit;

	for corrected in [false, true] {
		let repo = Repo::new(json!({
			"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]},
			"docs/b.md": {},
		}));
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, &[Key::Char('y'), Key::Enter]);

		let rows = drawn(&mut app, 120, 30);
		assert!(shows(&rows, "Review not recorded"));
		assert!(shows(&rows, "docs/a.md was not recorded: the pattern"));
		assert_eq!(app.sidebar.cursor, Cursor::Open(0));

		press(
			&mut app,
			&[Key::Escape, Key::Down, Key::Char('y'), Key::Enter],
		);
		assert!(repo.entry("docs/b.md")["reviewed"].is_object());

		if corrected {
			let lockfile = repo.read("source-sentry.lock");
			repo.write("source-sentry.lock", &lockfile.replace("*.zig", "a*.rs"));
			app.edited(Ok(())).unwrap();
			press(&mut app, &[Key::Char('y'), Key::Enter]);
			assert!(repo.entry("docs/a.md")["sources"][0]["reviewed"].is_object());
		}

		let closed = super::super::close(&mut app, Ok(None), |_, _| {});
		assert_eq!(
			closed.err().map(|failure| failure.code),
			(!corrected).then_some(exit::REFUSED)
		);
	}
}

/// A document that is refused in an answer to several, all or picked, is
/// treated as one answered on its own: the others are recorded and can be
/// taken back, the screen stays open, and closing the session reports it
/// unless a later answer recorded it.
#[test]
fn a_document_refused_in_a_batch_leaves_the_screen_open() {
	use crate::exit;

	let all = [Key::Char('a'), Key::Char('y')];
	let picked = [
		Key::Extend(true),
		Key::Extend(true),
		Key::Char('y'),
		Key::Char('y'),
	];
	for (answer, corrected) in
		[(&all[..], false), (&all[..], true), (&picked[..], true)]
	{
		let repo = Repo::new(json!({
			"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
			"docs/b.md": {"sources": [{"pattern": "/src/*.zig"}]},
			"docs/c.md": {"sources": [{"path": "/src/b.rs"}]},
		}));
		let original = repo.read("source-sentry.lock");
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, answer);

		let rows = drawn(&mut app, 120, 30);
		assert!(shows(&rows, "Recorded 2 reviews."), "{}", rows.join("\n"));
		assert!(shows(&rows, "docs/b.md was not recorded: the pattern"));
		assert_eq!(app.sidebar.open.len(), 1);
		assert_eq!(app.sidebar.open[0].document.to_string(), "docs/b.md");

		press(&mut app, &[Key::Escape, Key::Char('u'), Key::Char('u')]);
		assert_eq!(repo.read("source-sentry.lock"), original);

		if corrected {
			repo.write("src/new.zig", "new\n");
			repo.git(&["add", "src/new.zig"]);
			app.edited(Ok(())).unwrap();
			press(&mut app, &[Key::Char('a'), Key::Char('y')]);
			assert!(repo.entry("docs/b.md")["sources"][0]["reviewed"].is_object());
		}

		let closed = super::super::close(&mut app, Ok(None), |_, _| {});
		assert_eq!(
			closed.err().map(|failure| failure.code),
			(!corrected).then_some(exit::REFUSED)
		);
	}
}

/// An error that ends the session keeps its own exit code and names the
/// answers that could not be recorded before it. A document that was refused
/// alone, then in a batch, is named once.
#[test]
fn an_error_that_ends_the_session_names_the_answers_not_recorded() {
	use crate::exit::{self, Failure};

	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]},
		"docs/b.md": {},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter, Key::Escape]);
	press(&mut app, &[Key::Char('a'), Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::BatchProblems(_))));

	let failed = Failure::new(exit::OPERATIONAL, "cannot write the lockfile");
	let failure =
		super::super::close(&mut app, Ok(Some(failed)), |_, _| {}).unwrap_err();
	assert_eq!(failure.code, exit::OPERATIONAL);
	assert!(
		failure.message.starts_with(
			"cannot write the lockfile\n1 answer was not recorded:\n  - docs/a.md: the pattern `/src/*.zig`"
		),
		"{}",
		failure.message
	);
	assert_eq!(
		failure.message.matches("- docs/a.md:").count(),
		1,
		"{}",
		failure.message
	);
}

/// Quitting while a batch waits for an answer about a changed document
/// still reports what the batch had found. A failed write ends the session
/// with its own exit code, and names the documents that the batch did not
/// record. A refused document is reported as one answered on its own, once.
/// This also holds behind the warning of a window too small, and when the
/// terminal fails. A batch without a failure leaves the exit code alone.
#[test]
fn quitting_a_paused_batch_reports_its_failures() {
	use super::super::app::Flow;
	use crate::exit::{self, Failure};

	const PATTERN: &str = "/src/*.zig";

	for (source, failed_write, key, code) in [
		(PATTERN, false, Some(Key::Interrupt), Some(exit::REFUSED)),
		(PATTERN, false, Some(Key::Char('q')), Some(exit::REFUSED)),
		(PATTERN, false, None, Some(exit::OPERATIONAL)),
		(PATTERN, true, Some(Key::Interrupt), Some(exit::OPERATIONAL)),
		(
			"/src/*.rs",
			true,
			Some(Key::Char('q')),
			Some(exit::OPERATIONAL),
		),
		("/src/*.rs", true, None, Some(exit::OPERATIONAL)),
		("/src/*.rs", false, Some(Key::Interrupt), None),
	] {
		let repo = Repo::new(json!({
			"docs/a.md": {"sources": [{"pattern": source}]},
			"docs/b.md": {"sources": [{"path": "/src/b.rs"}]},
			"docs/c.md": {"sources": [{"path": "/src/b.rs"}]},
		}));
		if failed_write {
			repo.write("a/.source-sentry/source-sentry.yaml", "version: 1\n");
			repo.write("a/code.rs", "code\n");
			repo.write("a/z.md", "# Nested\n");
			repo.write(
				"a/source-sentry.lock",
				r#"{"schema":1,"documents":{"z.md":{"sources":[{"path":"/code.rs"}]}},"retired":{}}"#,
			);
			repo.git(&["add", "--all"]);
			repo.git(&["commit", "--quiet", "-m", "Nested project"]);
			repo.git(&["update-index", "--skip-worktree", "a/source-sentry.lock"]);
		}
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, &[Key::Char('a')]);
		repo.write("docs/b.md", "# Revised guide\n");
		press(&mut app, &[Key::Char('y')]);
		assert!(matches!(app.overlay(), Some(Overlay::DocumentChanged(..))));

		let ran = if let Some(key) = key {
			// `q` quits a paused batch only where the box cannot be seen.
			if key == Key::Char('q') {
				drawn(&mut app, 40, 10);
			}
			assert_eq!(app.key(key).unwrap(), Flow::Quit);
			Ok(None)
		} else {
			Err(Failure::new(exit::OPERATIONAL, "cannot read the keyboard"))
		};
		let failure = super::super::close(&mut app, ran, |_, _| {}).err();

		assert_eq!(
			failure.as_ref().map(|failure| failure.code),
			code,
			"{source} {failed_write} {key:?}"
		);
		let Some(failure) = failure else {
			continue;
		};
		let message = &failure.message;
		assert_eq!(
			message.starts_with("cannot read the keyboard\n"),
			key.is_none()
		);
		for text in [
			"a/z.md was not recorded: cannot change a/source-sentry.lock",
			"\ndocs/b.md was not recorded: Its text changed after it was shown.",
			"\ndocs/c.md was not recorded: The batch ended before this document.",
		] {
			assert_eq!(message.contains(text), failed_write, "{message}");
		}
		let refused = usize::from(source == PATTERN);
		for text in [
			"1 answer was not recorded:\n  - docs/a.md: the pattern `/src/*.zig`",
			"the pattern `/src/*.zig`",
		] {
			assert_eq!(message.matches(text).count(), refused, "{message}");
		}
	}
}

/// The final evaluation can fail too: its error then names the answers that
/// could not be recorded.
#[test]
fn a_failed_final_evaluation_names_the_answers_not_recorded() {
	use crate::exit;

	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"pattern": "/src/*.zig"}]}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	repo.write(".source-sentry/source-sentry.yaml", "version: 999\n");

	let failure = super::super::close(&mut app, Ok(None), |_, _| {}).unwrap_err();
	assert_eq!(failure.code, exit::CONFIGURATION);
	assert!(
		failure
			.message
			.contains("\n1 answer was not recorded:\n  - docs/a.md: "),
		"{}",
		failure.message
	);
}

/// A pattern that matches no file is a declared source: the pane says that
/// it must be corrected, beside an unchanged source or alone and whole on
/// the smallest screen, and the sources can be listed.
#[test]
fn a_pattern_that_matches_no_file_is_not_shown_as_no_source() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/b.md": {"sources": [{"pattern": "/src/*.zig"}]},
	}));
	repo.attest("docs/a.md");
	let mut lockfile: serde_json::Value =
		serde_json::from_str(&repo.read("source-sentry.lock")).unwrap();
	lockfile["documents"]["docs/a.md"]["sources"]
		.as_array_mut()
		.unwrap()
		.push(json!({"pattern": "/src/*.zig"}));
	repo.write("source-sentry.lock", &lockfile.to_string());
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();

	// Both need review: the reviewed source leaves the pattern to correct.
	let next = [Key::Escape, Key::Down];
	for (keys, name, total) in
		[(&[][..], "docs/a.md", 1), (&next[..], "docs/b.md", 0)]
	{
		press(&mut app, keys);
		let shown = app.shown.as_ref().unwrap();
		assert_eq!((shown.name.as_str(), shown.total()), (name, total));

		let rows = drawn(&mut app, 80, 20);
		for text in [
			"A source pattern matches no file",
			"and was never attested; correct it",
			"before recording a review.",
			" s  sources",
		] {
			assert!(shows(&rows, text), "{text}:\n{}", rows.join("\n"));
		}
		assert!(!shows(&rows, "No sources"), "{}", rows.join("\n"));

		press(&mut app, &[Key::Char('s')]);
		assert!(matches!(app.overlay(), Some(Overlay::Sources(_))));
		assert!(shows(&drawn(&mut app, 80, 20), "/src/*.zig"));
	}
}

/// A name that no review could be recorded under, such as an email
/// address, is refused in the header: git's configuration and the session
/// keep the name they had, and the notice gives the reason.
#[test]
fn a_reviewer_name_is_checked_before_it_is_remembered() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let before = app.session.reviewer.clone();
	press(&mut app, &[Key::Up, Key::Enter]);
	press(&mut app, &[Key::Backspace; 64]);
	for character in "person@example.com".chars() {
		press(&mut app, &[Key::Char(character)]);
	}
	press(&mut app, &[Key::Enter]);

	let configuration = repo.git(&["config", "--local", "--list"]);
	assert!(
		!configuration.contains("person@example.com"),
		"{configuration}"
	);
	assert_eq!(app.session.reviewer, before);
	let notice = app.notice.clone().unwrap_or_default();
	assert!(notice.contains("never email addresses"), "{notice}");
}

/// A name that `--reviewer` gives and no review could be recorded under
/// refuses the full screen before it opens.
#[test]
fn an_invalid_reviewer_argument_refuses_the_screen() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	let (workspace, mut args) = (repo.workspace(), repo.args(&[]));
	args.reviewer = Some("person@example.com".to_owned());

	let Err(failure) = App::new(&workspace, &args) else {
		panic!("the screen opened");
	};
	assert_eq!(failure.code, crate::exit::REFUSED);
	assert!(
		failure.message.contains("never email addresses"),
		"{}",
		failure.message
	);
}

/// When git's configuration gives a name that no review could be recorded
/// under, the screen opens and says so, since the header can change the
/// name. Until then every answer is refused with the reason and the screen
/// stays open; forgetting the new name brings the refusal back.
#[test]
fn an_unusable_configured_reviewer_is_changed_in_the_header() {
	let repo = Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}}));
	repo.git(&["config", "user.name", "person@host"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert!(shows(
		&drawn(&mut app, 80, 30),
		"Change the reviewer in the header"
	));

	for answer in ['y', 'r', 'a'] {
		press(&mut app, &[Key::Char(answer)]);
		let rows = drawn(&mut app, 120, 30);
		assert!(shows(&rows, "Review not recorded"), "{answer}");
		assert!(shows(&rows, "`person@host` cannot be written"), "{answer}");
		press(&mut app, &[Key::Escape]);
		assert_eq!((app.held(), app.overlay()), (None, None));
	}
	press(&mut app, &[Key::Char(' '), Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::NotRecorded(_))));
	press(&mut app, &[Key::Escape, Key::Escape]);
	assert_eq!(app.session.recorded, []);

	press(&mut app, &[Key::Up, Key::Enter]);
	press(&mut app, &[Key::Backspace; 11]);
	press(
		&mut app,
		&[Key::Char('A'), Key::Char('n'), Key::Char('n'), Key::Enter],
	);
	press(&mut app, &[Key::Down, Key::Char('y'), Key::Enter]);
	assert_eq!(repo.entry("docs/a.md")["reviewed"]["by"], "Ann");

	press(&mut app, &[Key::Up, Key::Enter]);
	press(&mut app, &[Key::Backspace; 3]);
	press(&mut app, &[Key::Enter]);
	let notice = app.notice.clone().unwrap_or_default();
	assert!(notice.contains("is forgotten"), "{notice}");
	assert!(notice.contains("no review can be recorded"), "{notice}");
	press(&mut app, &[Key::Down, Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::NotRecorded(_))));
}

/// An answer given to several documents writes their lockfile once for
/// each. Another program that changes the lockfile between two of those
/// writes leaves the batch unable to restore it: taking the batch back would
/// erase that change too, so the answer is kept and the refusal says so,
/// naming the file.
#[test]
fn a_change_between_the_writes_of_a_batch_refuses_taking_it_back() {
	use super::super::super::session::Undone;

	let repo =
		Repo::new(json!({"docs/a.md": {}, "docs/b.md": {}, "docs/c.md": {}}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let [a, b] = [0, 1].map(|index| app.sidebar.open[index].clone());
	assert!(a.document.to_string().ends_with("a.md"));
	assert!(b.document.to_string().ends_with("b.md"));
	let first = app.session.compare(&a).unwrap();
	let second = app.session.compare(&b).unwrap();

	assert!(
		app
			.session
			.write(&a, &first, false, Eligibility::Single)
			.is_ok()
	);
	repo.attest("docs/c.md");
	let between = repo.entry("docs/c.md");
	assert!(between["reviewed"].is_object());
	assert!(
		app
			.session
			.write(&b, &second, false, Eligibility::Single)
			.is_ok()
	);
	app.session.join(0);
	assert_eq!(app.session.steps().len(), 1);
	let after = repo.read("source-sentry.lock");

	let Undone::Interleaved(path) = app.session.undo().unwrap() else {
		panic!("the batch was taken back, or refused as changed since");
	};
	assert_eq!(path, "source-sentry.lock");
	assert_eq!(repo.read("source-sentry.lock"), after);
	assert_eq!(repo.entry("docs/c.md"), between);
	assert_eq!(app.session.steps().len(), 1);
}

/// A comparison is seen as it was shown: from the reviewed version to the
/// current one. When the reviewed version changes outside the screen, the
/// comparison is a new one, and counts as unseen until it is shown, even
/// though the current version is the same.
#[test]
fn a_comparison_from_another_reviewed_version_is_unseen() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.attest("docs/a.md");
	repo.write("src/a.rs", "second a\n");
	repo.git(&["commit", "--quiet", "--all", "-m", "Second"]);
	repo.write("src/a.rs", "third a\n");
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let a = app.sidebar.open[0].clone();
	let shown = app.session.compare(&a).unwrap();
	app.session.see(&a, &shown);
	assert!(app.session.has_seen(&a, &shown));

	// Another program records a review of the second version.
	repo.write("src/a.rs", "second a\n");
	repo.attest("docs/a.md");
	repo.write("src/a.rs", "third a\n");
	app.session.refresh().unwrap();
	let now = app.session.compare(&a).unwrap();
	assert_eq!(now.diff.expectations, shown.diff.expectations);
	assert_ne!(now, shown);
	assert!(!app.session.has_seen(&a, &now));
	assert_eq!(
		app
			.session
			.unseen_documents(&[(a.clone(), now.clone())])
			.len(),
		1
	);
	app.session.see(&a, &now);
	assert!(app.session.has_seen(&a, &now));
}

/// A pending document with unchanged sources has no write to count or undo.
#[test]
fn an_upstream_only_answer_has_no_undo_step() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "up.md"}]},
		"docs/up.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.attest("docs/up.md");
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Attest"]);
	repo.write("src/b.rs", "changed upstream\n");
	let before = repo.read("source-sentry.lock");
	let (workspace, args) = (repo.workspace(), repo.args(&["docs/a.md"]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.session.recorded, Vec::new());
	assert_eq!(app.session.steps().len(), 0);
	assert_eq!(app.sidebar.open, Vec::new());
	assert!(app.notice.as_deref().unwrap().contains("up.md"));
	assert_eq!(repo.read("source-sentry.lock"), before);
}

/// A document reviewed whole that still waits on an upstream document
/// moves to the other documents, as the line mode stops asking about it:
/// another review would add nothing until its evidence changes.
#[test]
fn a_reviewed_document_waiting_on_an_upstream_one_leaves_the_queue() {
	let repo = Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "up.md"}]},
		"docs/up.md": {"sources": [{"path": "/src/b.rs"}]},
	}));
	repo.attest("docs/up.md");
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Attest"]);
	repo.write("src/b.rs", "changed upstream\n");
	repo.write("src/a.rs", "changed\n");
	let unchanged = repo.entry("docs/a.md")["sources"][1].clone();
	let (workspace, args) = (repo.workspace(), repo.args(&["docs/a.md"]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open.len(), 1);

	press(&mut app, &[Key::Char('y'), Key::Enter]);
	assert_eq!(app.session.recorded.len(), 1);
	assert_eq!(repo.entry("docs/a.md")["sources"][1], unchanged);
	assert_eq!(app.sidebar.open, Vec::new());
	assert!(
		app
			.sidebar
			.others
			.iter()
			.any(|other| other.id.document.to_string() == "docs/a.md")
	);
}

/// A document whose reread is all it needs holds a reread on a plain `y`,
/// since nothing else is left to confirm. `a` names it as a reread and
/// records it only once `r` includes the rereads.
#[test]
fn a_plain_yes_rereads_a_document_that_needs_only_its_reread() {
	let schedule =
		json!({"reread": {"dtstart": "2026-01-01", "rrule": "FREQ=MONTHLY"}});
	let repo = Repo::new(json!({
		"docs/a.md": {"schedule": schedule, "sources": [{"path": "/src/a.rs"}]},
	}));
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Reread in October"]);
	let earlier = repo.entry("docs/a.md")["reviewed"]["at"].clone();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	assert_eq!(app.sidebar.open.len(), 1);

	press(&mut app, &[Key::Char('a')]);
	let Some(Overlay::All(batch)) = app.overlay() else {
		panic!("expected the confirmation");
	};
	assert_eq!((batch.due.len(), batch.rereads.len()), (1, 1));
	let screen = drawn(&mut app, 120, 30);
	assert!(
		shows(
			&screen,
			"Every document left can only be recorded as reread."
		),
		"{screen:#?}"
	);
	assert!(shows(&screen, "left out"), "{screen:#?}");
	// Nothing it would take is due until the rereads are included.
	press(&mut app, &[Key::Char('y')]);
	assert!(matches!(app.overlay(), Some(Overlay::All(_))));
	press(&mut app, &[Key::Char('r')]);
	assert!(shows(
		&drawn(&mut app, 120, 30),
		"Recorded as reread, each read whole"
	));
	press(&mut app, &[Key::Char('n')]);
	assert_eq!(repo.entry("docs/a.md")["reviewed"]["at"], earlier);

	press(&mut app, &[Key::Char('y')]);
	assert_eq!(app.held(), Some(true));
	assert!(shows(&drawn(&mut app, 120, 30), "reread in full"));
	press(&mut app, &[Key::Enter]);
	assert_ne!(repo.entry("docs/a.md")["reviewed"]["at"], earlier);
	assert_eq!(app.sidebar.open, Vec::new());
}

/// `a` records the documents without sources, which can only take a
/// reread, only once `r` includes them, and records each as reread.
#[test]
fn all_records_documents_without_sources_only_when_included() {
	let repo = Repo::new(json!({
		"docs/a.md": {},
		"docs/c.md": {"sources": [{"path": "/src/a.rs"}]},
	}));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('a'), Key::Char('y')]);
	assert!(repo.entry("docs/a.md")["reviewed"].is_null());
	assert!(repo.entry("docs/c.md")["sources"][0]["reviewed"].is_object());
	assert_eq!(app.notice.as_deref(), Some("Recorded 1 review."));

	press(&mut app, &[Key::Char('a'), Key::Char('r'), Key::Char('y')]);
	assert!(repo.entry("docs/a.md")["reviewed"].is_object());
	assert_eq!(
		app.session.recorded.last().map(|(_, reread)| *reread),
		Some(true)
	);
}

/// A plain `y` given to picked documents leaves out a document that a
/// single `y` would reread: its reread is due and none of its sources
/// changed, even when it also waits on an upstream document; `r` takes it.
#[test]
fn a_picked_yes_leaves_out_a_reread_beside_an_upstream_change() {
	let schedule =
		json!({"reread": {"dtstart": "2026-01-01", "rrule": "FREQ=MONTHLY"}});
	let repo = Repo::new(json!({
		"docs/up.md": {"sources": [{"path": "/src/a.rs"}]},
		"docs/a.md": {"schedule": schedule, "sources": [{"path": "/docs/up.md"}]},
	}));
	repo.attest("docs/up.md");
	repo.attest("docs/a.md");
	repo.write("src/a.rs", "new a\n");
	repo.git(&["add", "--all"]);
	repo.git(&[
		"commit",
		"--quiet",
		"-m",
		"Reread in October, then a change",
	]);
	let earlier = repo.entry("docs/a.md")["reviewed"]["at"].clone();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let a = app
		.sidebar
		.open
		.iter()
		.position(|id| id.document.to_string() == "docs/a.md")
		.unwrap();
	app.click(Target::Row(Cursor::Open(a))).unwrap();
	press(&mut app, &[Key::Char(' ')]);
	assert_eq!(app.picks.documents.len(), 1);

	press(&mut app, &[Key::Char('y')]);
	assert!(app.overlay().is_none());
	assert!(app.notice.as_ref().unwrap().contains("r records a reread"));
	assert_eq!(repo.entry("docs/a.md")["reviewed"]["at"], earlier);

	press(&mut app, &[Key::Char('r')]);
	assert!(matches!(app.overlay(), Some(Overlay::Picked(_, _, true))));
}
