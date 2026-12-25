//! What each key does to an open box, and where a held answer is withdrawn
//! or kept: the state the screen keeps between keys, pinned down case by
//! case.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::super::app::{
	App, Area, Cursor, Field, Flow, Focus, Key, Overlay, Pane, Target,
};
use super::{Repo, drawn, fixture, json, press};

/// The keys a box is tried with.
const KEYS: [Key; 21] = [
	Key::Up,
	Key::Down,
	Key::Left,
	Key::Right,
	Key::Enter,
	Key::Escape,
	Key::Tab,
	Key::BackTab,
	Key::PageUp,
	Key::PageDown,
	Key::Backspace,
	Key::Char('x'),
	Key::Char('n'),
	Key::Char('r'),
	Key::Char(' '),
	Key::Char('?'),
	Key::Other,
	Key::Extend(true),
	Key::Wheel(true, Area::Pane),
	Key::Wheel(true, Area::Sidebar),
	Key::Interrupt,
];

/// A box of the table: its name, the keys that lead to where it opens, the
/// keys that open it there, and the keys it is not tried with.
type Tried = (&'static str, &'static [Key], &'static [Key], &'static [Key]);

/// Each box of the fixture. The keys it is not tried with would write or
/// evaluate again, which other tests cover.
const BOXES: [Tried; 11] = [
	("keys", &[], &[Key::Char('?')], &[]),
	(
		"all",
		&[],
		&[Key::Char('a')],
		&[Key::Char('y'), Key::Char('i')],
	),
	("reviewer", &[Key::Up], &[Key::Enter], &[Key::Enter]),
	(
		"contexts",
		&[Key::Up, Key::Right],
		&[Key::Enter],
		&[Key::Enter],
	),
	(
		"projects",
		&[Key::Up, Key::Right, Key::Right],
		&[Key::Enter],
		&[],
	),
	("path", &[Key::Right], &[Key::Enter], &[]),
	("name", &[Key::Right, Key::Up], &[Key::Enter], &[]),
	("sources", &[], &[Key::Char('s')], &[]),
	("history", &[Key::Right], &[Key::Char('h')], &[]),
	(
		"picked",
		&[Key::Extend(true)],
		&[Key::Char('y')],
		&[Key::Char('y')],
	),
	(
		"log",
		&[Key::Char('y'), Key::Enter],
		&[Key::Char('u')],
		&[Key::Char('u')],
	),
];

/// The open box in brief, with what it holds that a key can change.
fn summary(overlay: Option<&Overlay>) -> String {
	match overlay {
		None => "closed".to_owned(),
		Some(Overlay::Keys) => "keys".to_owned(),
		Some(Overlay::DocumentChanged(..)) => "document changed".to_owned(),
		Some(Overlay::All(batch)) => format!("all(rereads {})", batch.with_rereads),
		Some(Overlay::BatchProblems(_)) => "batch problems".to_owned(),
		Some(Overlay::NotRecorded(_)) => "not recorded".to_owned(),
		Some(Overlay::Reviewer(name)) => format!("reviewer({name})"),
		Some(Overlay::Contexts(at)) => format!("contexts({at})"),
		Some(Overlay::Projects) => "projects".to_owned(),
		Some(Overlay::Path(_)) => "path".to_owned(),
		Some(Overlay::Name(_)) => "name".to_owned(),
		Some(Overlay::Sources(at)) => format!("sources({at})"),
		Some(Overlay::Log(said)) => format!("log(said {})", said.is_some()),
		Some(Overlay::History(_, at)) => format!("history({at})"),
		Some(Overlay::Picked(comparisons, _, reread)) => {
			format!("picked({}, reread {reread})", comparisons.len())
		}
	}
}

/// Opens the box afresh with `opens`, draws it, presses `key`, and says
/// what became of the box, the flow, the scroll, and the cursor and focus
/// when the key moved them.
fn tried(app: &mut App, opens: &[Key], key: Key) -> String {
	if app.overlay().is_some() {
		press(app, &[Key::Escape]);
	}
	press(app, opens);
	drawn(app, 80, 20);
	let before = (app.sidebar.cursor, app.focus());

	let flow = app.key(key).unwrap();

	let mut said = format!("{key:?}>{}", summary(app.overlay()));
	if flow != Flow::Stay {
		let _ = write!(said, " {flow:?}");
	}
	if app.box_scroll() > 0 {
		let _ = write!(said, " scroll {}", app.box_scroll());
	}
	if (app.sidebar.cursor, app.focus()) != before {
		let _ = write!(said, " at {:?} {:?}", app.sidebar.cursor, app.focus());
	}
	said
}

/// What one box of [`BOXES`] does with each of [`KEYS`].
fn row(index: usize) -> Vec<String> {
	let (_, before, opens, skipped) = BOXES[index];
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, before);
	KEYS
		.iter()
		.filter(|key| !skipped.contains(key))
		.map(|key| tried(&mut app, opens, *key))
		.collect()
}

/// The list of keys, too long for the smallest screen, scrolls there, and
/// closes on any key but those that scroll it or only look.
#[test]
fn the_list_of_keys_scrolls_and_closes_on_every_other_key() {
	assert_eq!(
		row(0),
		[
			"Up>keys",
			"Down>keys scroll 1",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>keys",
			"PageDown>keys scroll 6",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>keys",
			"Extend(true)>closed",
			"Wheel(true, Pane)>keys scroll 3",
			"Wheel(true, Sidebar)>keys scroll 3",
			"Interrupt>closed Quit",
		]
	);
}

/// The confirmation of `a` scrolls on the arrows, the page keys and the
/// wheel, takes `r`, and closes on any other key.
#[test]
fn the_confirmation_of_all_keeps_its_scrolling_keys_and_r() {
	assert_eq!(
		row(1),
		[
			"Up>all(rereads false)",
			"Down>all(rereads false)",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>all(rereads false)",
			"PageDown>all(rereads false)",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>all(rereads true)",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>all(rereads false)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>all(rereads false)",
			"Wheel(true, Sidebar)>all(rereads false)",
			"Interrupt>closed Quit",
		]
	);
}

/// The reviewer's name takes every character typed and Backspace, and
/// closes on the keys that move.
#[test]
fn the_reviewer_s_name_takes_typed_characters() {
	assert_eq!(
		row(2),
		[
			"Up>closed",
			"Down>closed",
			"Left>closed",
			"Right>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>closed",
			"PageDown>closed",
			"Backspace>reviewer(Test Reviewe)",
			"Char('x')>reviewer(Test Reviewerx)",
			"Char('n')>reviewer(Test Reviewern)",
			"Char('r')>reviewer(Test Reviewerr)",
			"Char(' ')>reviewer(Test Reviewer )",
			"Char('?')>reviewer(Test Reviewer?)",
			"Other>reviewer(Test Reviewer)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>reviewer(Test Reviewer)",
			"Wheel(true, Sidebar)>reviewer(Test Reviewer)",
			"Interrupt>closed Quit",
		]
	);
}

/// The contexts move on the arrows alone and close on any other key.
#[test]
fn the_contexts_move_on_the_arrows_alone() {
	assert_eq!(
		row(3),
		[
			"Up>contexts(0)",
			"Down>contexts(0)",
			"Left>closed",
			"Right>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>closed",
			"PageDown>closed",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>contexts(0)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>contexts(0)",
			"Wheel(true, Sidebar)>contexts(0)",
			"Interrupt>closed Quit",
		]
	);
}

/// The projects scroll on the arrows, the page keys and the wheel, and
/// close on any other key.
#[test]
fn the_projects_keep_their_scrolling_keys() {
	assert_eq!(
		row(4),
		[
			"Up>projects",
			"Down>projects",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>projects",
			"PageDown>projects",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>projects",
			"Extend(true)>closed",
			"Wheel(true, Pane)>projects",
			"Wheel(true, Sidebar)>projects",
			"Interrupt>closed Quit",
		]
	);
}

/// A whole path scrolls on the arrows, the page keys and the wheel, and
/// closes on any other key.
#[test]
fn a_whole_path_keeps_its_scrolling_keys() {
	assert_eq!(
		row(5),
		[
			"Up>path",
			"Down>path",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>path",
			"PageDown>path",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>path",
			"Extend(true)>closed",
			"Wheel(true, Pane)>path",
			"Wheel(true, Sidebar)>path",
			"Interrupt>closed Quit",
		]
	);
}

/// A whole name scrolls on the arrows, the page keys and the wheel, and
/// closes on any other key.
#[test]
fn a_whole_name_keeps_its_scrolling_keys() {
	assert_eq!(
		row(6),
		[
			"Up>name",
			"Down>name",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>name",
			"PageDown>name",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>name",
			"Extend(true)>closed",
			"Wheel(true, Pane)>name",
			"Wheel(true, Sidebar)>name",
			"Interrupt>closed Quit",
		]
	);
}

/// The list of every source moves on the arrows, the page keys and the
/// wheel, goes to a changed file on Enter, and closes on any other key.
#[test]
fn the_list_of_sources_moves_and_goes_to_a_file() {
	assert_eq!(
		row(7),
		[
			"Up>sources(0)",
			"Down>sources(0)",
			"Left>closed",
			"Right>closed",
			"Enter>closed at Open(0) Sources",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>sources(0)",
			"PageDown>sources(0)",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>sources(0)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>sources(0)",
			"Wheel(true, Sidebar)>sources(0)",
			"Interrupt>closed Quit",
		]
	);
}

/// A history moves on the arrows, the page keys and the wheel, and closes
/// on any other key.
#[test]
fn a_history_moves_on_its_list_keys() {
	assert_eq!(
		row(8),
		[
			"Up>history(0)",
			"Down>history(0)",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>history(0)",
			"PageDown>history(0)",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>history(0)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>history(0)",
			"Wheel(true, Sidebar)>history(0)",
			"Interrupt>closed Quit",
		]
	);
}

/// The confirmation of picked documents scrolls on the arrows, the page
/// keys and the wheel, and closes on any other key.
#[test]
fn the_confirmation_of_picked_documents_keeps_its_scrolling_keys() {
	assert_eq!(
		row(9),
		[
			"Up>picked(1, reread false)",
			"Down>picked(1, reread false)",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>picked(1, reread false)",
			"PageDown>picked(1, reread false)",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>picked(1, reread false)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>picked(1, reread false)",
			"Wheel(true, Sidebar)>picked(1, reread false)",
			"Interrupt>closed Quit",
		]
	);
}

/// The answers of the session scroll on the arrows, the page keys and the
/// wheel, and close on any other key.
#[test]
fn the_log_keeps_its_scrolling_keys() {
	assert_eq!(
		row(10),
		[
			"Up>log(said false)",
			"Down>log(said false)",
			"Left>closed",
			"Right>closed",
			"Enter>closed",
			"Escape>closed",
			"Tab>closed",
			"BackTab>closed",
			"PageUp>log(said false)",
			"PageDown>log(said false)",
			"Backspace>closed",
			"Char('x')>closed",
			"Char('n')>closed",
			"Char('r')>closed",
			"Char(' ')>closed",
			"Char('?')>closed",
			"Other>log(said false)",
			"Extend(true)>closed",
			"Wheel(true, Pane)>log(said false)",
			"Wheel(true, Sidebar)>log(said false)",
			"Interrupt>closed Quit",
		]
	);
}

/// A held answer belongs to what is on display: a click on a row, a source,
/// the name or a field of the header withdraws it, even where the click
/// leaves the document on display.
#[test]
fn a_click_on_the_screen_withdraws_a_held_answer() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	for target in [
		Target::Row(Cursor::Open(0)),
		Target::Row(Cursor::Open(1)),
		Target::Row(Cursor::Others),
		Target::Source(0),
		Target::Title,
		Target::Field(Field::Reviewer),
	] {
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, &[Key::Char('y')]);
		assert_eq!(app.held(), Some(false));
		assert_eq!(app.click(target).unwrap(), Flow::Stay);
		assert_eq!(app.held(), None, "{target:?}");
	}

	// A click on what only a box shows does nothing without one.
	for target in [
		Target::Box,
		Target::Outside,
		Target::Listed(0),
		Target::Context(0),
	] {
		let mut app = App::new(&workspace, &args).unwrap();
		press(&mut app, &[Key::Char('y')]);
		assert_eq!(app.click(target).unwrap(), Flow::Stay);
		assert_eq!(
			(app.held(), app.overlay()),
			(Some(false), None),
			"{target:?}"
		);
	}
}

/// The wheel over the sidebar withdraws a held answer even where it only
/// takes the cursor up into the header, which loads no document; over a
/// pane it keeps the answer.
#[test]
fn the_wheel_over_the_sidebar_withdraws_a_held_answer_into_the_header() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Wheel(true, Area::Changes)]);
	assert_eq!(app.held(), Some(false));
	press(&mut app, &[Key::Wheel(false, Area::Sidebar)]);
	assert_eq!(
		(app.held(), app.sidebar.cursor),
		(None, Cursor::Header(Field::Reviewer))
	);
}

/// Escape withdraws a held answer and nothing else: the picked sources stay
/// picked, and the next Escape lets go of them.
#[test]
fn escape_on_a_held_answer_keeps_the_picked_sources() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Char(' '), Key::Char('y')]);
	assert_eq!((app.held(), app.picks.sources.len()), (Some(false), 1));
	press(&mut app, &[Key::Escape]);
	assert_eq!(
		(app.held(), app.picks.sources.len(), app.focus()),
		(None, 1, Focus::Sources)
	);
	press(&mut app, &[Key::Escape]);
	assert_eq!((app.picks.sources.len(), app.focus()), (0, Focus::Sources));
}

/// A held answer survives a window too small for the layout, where only
/// quitting acts, and a redraw at full size.
#[test]
fn a_held_answer_waits_behind_the_warning_of_a_small_window() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y')]);
	drawn(&mut app, 60, 10);
	press(&mut app, &[Key::Escape, Key::Other, Key::Down]);
	assert_eq!(app.click(Target::Row(Cursor::Open(1))).unwrap(), Flow::Stay);
	assert_eq!(
		(app.held(), app.sidebar.cursor),
		(Some(false), Cursor::Open(0))
	);
	drawn(&mut app, 120, 30);
	press(&mut app, &[Key::Enter]);
	assert!(!Repo::entry(&repo, "docs/a.md")["sources"][0]["reviewed"].is_null());
}

/// A document with two changed sources, and one without sources.
fn two_sources() -> Repo {
	Repo::new(json!({
		"docs/a.md": {"sources": [{"path": "/src/a.rs"}, {"path": "/src/b.rs"}]},
		"docs/b.md": {},
	}))
}

/// A range belongs to the list it was started in. A drag over the changed
/// files, begun where no click acts, starts a range of its own from the
/// selected file, even while a range of documents is being made, and a drag
/// over the documents starts one from the cursor after a range of files.
#[test]
fn a_drag_starts_its_own_range_in_another_list() {
	let repo = two_sources();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Down, Key::Extend(false)]);
	assert_eq!(
		(app.sidebar.cursor, app.picks.documents.len()),
		(Cursor::Open(0), 2)
	);
	app.drag(Target::Source(1));
	assert_eq!((app.focus(), app.file), (Focus::Sources, 1));
	assert_eq!(app.picks.sources, BTreeSet::from([0, 1]));

	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Down, Key::Extend(false)]);
	assert_eq!((app.file, app.picks.sources.len()), (0, 2));
	app.drag(Target::Row(Cursor::Open(1)));
	assert_eq!(app.sidebar.cursor, Cursor::Open(1));
	assert_eq!(app.picks.documents.len(), 2, "{:?}", app.picks.documents);
}

/// The changed sources have the focus only while the pane shows them: the
/// document taking the pane's place returns the focus to the sidebar, and a
/// changed file chosen while the document is shown brings the changes back.
#[test]
fn the_sources_lose_the_focus_while_the_document_is_shown() {
	let repo = two_sources();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();

	press(&mut app, &[Key::Right]);
	assert_eq!((app.focus(), app.pane()), (Focus::Sources, Pane::Changes));
	press(&mut app, &[Key::Char('v')]);
	assert_eq!((app.focus(), app.pane()), (Focus::Sidebar, Pane::Document));

	press(&mut app, &[Key::Right]);
	assert_eq!((app.focus(), app.pane()), (Focus::Sources, Pane::Changes));
	press(&mut app, &[Key::Up, Key::Up, Key::Char('v')]);
	assert_eq!((app.focus(), app.pane()), (Focus::Title, Pane::Document));
	press(&mut app, &[Key::Char('v')]);
	assert_eq!((app.focus(), app.pane()), (Focus::Title, Pane::Changes));
}
