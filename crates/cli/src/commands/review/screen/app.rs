//! The full screen's state, and what each key does to it. Nothing here
//! touches the terminal, so scripted keys can drive a whole session.

mod boxes;
mod browser;
mod input;
mod picks;
mod record;
mod shown;
mod sidebar;

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ratatui::layout::{Position, Rect};
use source_sentry_core::model::{DocumentId, Outcome};

pub(super) use self::boxes::{Kept, Listed, Mode, Open, Overlay, Past};
use self::browser::Browser;
pub(super) use self::picks::Picks;
pub(super) use self::shown::Shown;
use self::shown::reports;
pub(super) use self::sidebar::Sidebar;
use super::super::changes::Row;
use super::super::session::Session;
use super::super::state::Key as Id;
use super::geometry::{SIDEBAR, change_rows, pane_width, sides, text_rows};
use crate::cli::ReviewArgs;
use crate::describe;
use crate::exit::Failure;
use crate::workspace::Workspace;

/// A key, reduced to what the screen distinguishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
	/// The up arrow.
	Up,
	/// The down arrow.
	Down,
	/// The left arrow.
	Left,
	/// The right arrow.
	Right,
	/// Enter.
	Enter,
	/// Escape.
	Escape,
	/// Tab.
	Tab,
	/// Shift and Tab.
	BackTab,
	/// Page Up.
	PageUp,
	/// Page Down.
	PageDown,
	/// Backspace.
	Backspace,
	/// A character, as typed.
	Char(char),
	/// Control and C.
	Interrupt,
	/// Shift and an arrow, down when `true`: it picks rows as it moves.
	Extend(bool),
	/// The mouse wheel, turned down when `true`, over a part of the screen.
	Wheel(bool, Area),
	/// A key the screen does not use, such as a function key, Home or
	/// Delete. It withdraws a held answer, and does nothing else.
	Other,
}

/// The part of the screen the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Area {
	/// The sidebar and the header.
	Sidebar,
	/// The single pane, whatever it shows.
	Pane,
	/// The changes, on a wide screen.
	Changes,
	/// The document, on a wide screen.
	Document,
}

/// Something on the screen that a click acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
	/// A row of the sidebar: a document, or the label of the other documents.
	Row(Cursor),
	/// A changed file of the document on display, by its place.
	Source(usize),
	/// The name of the document on display, which the pane may have cut.
	Title,
	/// A field of the header.
	Field(Field),
	/// A key's cap, which a click presses.
	Cap(Key),
	/// A context in the box that lists them.
	Context(usize),
	/// An open box itself, away from anything in it. A click there does
	/// nothing.
	Box,
	/// The screen around an open box. A click there closes the box, as
	/// Escape does.
	Outside,
	/// A row of the box that lists every source, by its place.
	Listed(usize),
}

/// How many of the other documents are read ahead, after the cursor.
const AHEAD: usize = 2;

/// What the caller must do once a key has been handled.
#[derive(Debug)]
pub(super) enum Flow {
	/// Draw again and wait for the next key.
	Stay,
	/// Hand the terminal to an editor for this document, then call
	/// [`App::edited`].
	Edit(DocumentId),
	/// End the session.
	Quit,
	/// End the session after part of an answer was recorded, and fail with
	/// this once the closing has listed what was.
	Stop(Failure),
}

/// Flows compare as tests need them to: a stop by its code and message.
#[cfg(test)]
impl PartialEq for Flow {
	fn eq(&self, other: &Self) -> bool {
		match (self, other) {
			(Self::Stay, Self::Stay) | (Self::Quit, Self::Quit) => true,
			(Self::Edit(one), Self::Edit(another)) => one == another,
			(Self::Stop(one), Self::Stop(another)) => {
				one.code == another.code && one.message == another.message
			}
			_ => false,
		}
	}
}

#[cfg(test)]
impl Eq for Flow {}

/// Why a document is listed outside the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
	/// Reviewed during this session.
	Reviewed,
	/// A live document with this outcome.
	Live(Outcome),
	/// A sealed record, which can be read but must not change.
	Record,
}

/// A document outside the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Other {
	/// The document.
	pub(super) id: Id,
	/// Why it is listed here.
	pub(super) kind: Kind,
}

/// A field of the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
	/// The name that recorded reviews carry.
	Reviewer,
	/// The context that decides outcomes and order.
	Context,
	/// The projects the session traverses.
	Projects,
}

/// Where the cursor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cursor {
	/// Nowhere: no document is listed.
	None,
	/// On a document that needs review, by its place in the queue.
	Open(usize),
	/// On the label of the other documents, which opens and closes them.
	Others,
	/// On another document, by its place in that list.
	Other(usize),
	/// On a field of the header.
	Header(Field),
}

/// The list that the arrow keys and Tab move in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
	/// The documents, in the sidebar.
	Sidebar,
	/// The changed sources of the document on display.
	Sources,
	/// The name of the document on display, above its sources.
	Title,
}

/// What the pane shows, or on a wide screen, which side scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pane {
	/// What changed in the sources.
	Changes,
	/// The document itself.
	Document,
}

/// Which list has the focus, and what the pane shows. The changed sources
/// have the focus only while the pane shows them, so the pane is held apart
/// only while another list has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
	/// The sidebar has the focus, beside this pane.
	Sidebar(Pane),
	/// The name of the document on display has the focus, beside this pane.
	Title(Pane),
	/// The changed sources have the focus, and the pane shows the changes.
	Sources,
}

impl View {
	/// Which list has the focus.
	fn focus(self) -> Focus {
		match self {
			Self::Sidebar(_) => Focus::Sidebar,
			Self::Title(_) => Focus::Title,
			Self::Sources => Focus::Sources,
		}
	}

	/// What the pane shows.
	fn pane(self) -> Pane {
		match self {
			Self::Sidebar(pane) | Self::Title(pane) => pane,
			Self::Sources => Pane::Changes,
		}
	}

	/// The focus moved to the sidebar or to the name, the pane unchanged, or
	/// to the changed sources, which the pane then shows.
	fn focused(self, focus: Focus) -> Self {
		match focus {
			Focus::Sidebar => Self::Sidebar(self.pane()),
			Focus::Title => Self::Title(self.pane()),
			Focus::Sources => Self::Sources,
		}
	}

	/// The other pane. The changed sources go out of sight with the changes,
	/// so their focus returns to the sidebar.
	fn toggled(self) -> Self {
		let other = |pane| match pane {
			Pane::Changes => Pane::Document,
			Pane::Document => Pane::Changes,
		};
		match self {
			Self::Sidebar(pane) => Self::Sidebar(other(pane)),
			Self::Title(pane) => Self::Title(other(pane)),
			Self::Sources => Self::Sidebar(Pane::Document),
		}
	}
}

/// The screen as last drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Layout {
	/// The screen's width, where the changes and the document wrap their
	/// lines, and so how far they scroll.
	pub(super) columns: u16,
	/// Whether the window held the layout. While it does not, the screen
	/// shows only a warning, and nothing but quitting acts, so that nothing
	/// is done that the reviewer cannot see.
	pub(super) fits: bool,
	/// How many rows a page of the pane holds.
	pub(super) page: usize,
	/// How many of those rows a long notice took.
	pub(super) taken: u16,
	/// What a click acts on, and where. Later entries lie over earlier ones.
	pub(super) hits: Vec<(Rect, Target)>,
}

/// What a drawing tells the controller about the screen as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Drawing {
	/// What a click acts on, and where, in drawing order: later entries lie
	/// over earlier ones.
	pub(super) hits: Vec<(Rect, Target)>,
	/// Whether the window held the layout.
	pub(super) fits: bool,
	/// The width where the changes and the document wrapped their lines,
	/// when the layout was drawn.
	pub(super) columns: Option<u16>,
	/// How far the open box's content scrolls at most, and how many of its
	/// rows are in sight, when a box that scrolls inside itself was drawn.
	pub(super) extent: Option<(usize, usize)>,
	/// How many rows a long notice took from the panes.
	pub(super) taken: u16,
	/// Whether the entire selected comparison fitted in the visible pane.
	pub(super) complete: bool,
}

/// The mouse's pointer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Pointer {
	/// Where it was last reported: its column and row.
	pub(super) at: Option<(u16, u16)>,
	/// What it is over, which is drawn lightly marked.
	pub(super) hover: Option<Target>,
}

/// A session on the full screen.
pub(super) struct App<'a> {
	/// The session that evaluates and records.
	pub(super) session: Session<'a>,
	/// The documents listed in the sidebar, and where the cursor is.
	pub(super) sidebar: Sidebar,
	/// Navigation and shared comparisons for `--by-source` only.
	browser: Option<Browser>,
	/// Which list the arrow keys and Tab move in, and what the pane shows.
	view: View,
	/// The document under the cursor, loaded.
	pub(super) shown: Option<Rc<Shown>>,
	/// Every document loaded since the latest evaluation, so that returning
	/// to one costs nothing.
	pub(super) cache: BTreeMap<Id, Rc<Shown>>,
	/// Which changed file is selected.
	pub(super) file: usize,
	/// How far the changes and the document are scrolled, in rows as drawn,
	/// once their lines are wrapped.
	pub(super) scroll: (usize, usize),
	/// What takes a key before the screen's own keys: a held answer, or an
	/// open box.
	pub(super) mode: Mode,
	/// A message that lasts until the next key.
	pub(super) notice: Option<String>,
	/// What is picked to take one answer together.
	pub(super) picks: Picks,
	/// The screen as last drawn.
	pub(super) layout: Layout,
	/// The mouse's pointer.
	pub(super) pointer: Pointer,
}

impl<'a> App<'a> {
	/// Evaluates the working tree and puts the cursor on the first document
	/// that needs review.
	pub(super) fn new(
		workspace: &'a Workspace,
		args: &'a ReviewArgs,
	) -> Result<Self, Failure> {
		let session = Session::new(workspace, args)?;
		let fallbacks = session.state.fallbacks.len();
		let mut app = Self {
			notice: (fallbacks > 0).then(|| {
				format!(
					"{} without context `{}`: ordered by their own `default`.",
					describe::count(fallbacks, "project", "projects"),
					args.context
				)
			}),
			session,
			browser: args.by_source.then(Browser::default),
			sidebar: Sidebar {
				open: Vec::new(),
				others: Vec::new(),
				expanded: false,
				cursor: Cursor::None,
			},
			view: View::Sidebar(Pane::Changes),
			shown: None,
			cache: BTreeMap::new(),
			file: 0,
			scroll: (0, 0),
			mode: Mode::Browse,
			picks: Picks::default(),
			layout: Layout {
				columns: super::geometry::MINIMUM.0,
				fits: true,
				page: 10,
				taken: 0,
				hits: Vec::new(),
			},
			pointer: Pointer::default(),
		};
		app.rebuild()?;
		app.select(app.sidebar.first());
		// Nothing can be recorded until the name is changed, so that comes
		// first in the notice.
		if app.reviewer_refusal().is_some() {
			let mut notice = app.unusable_reviewer();
			if let Some(other) = app.notice.take() {
				notice.push(' ');
				notice.push_str(&other);
			}
			app.notice = Some(notice);
		}
		Ok(app)
	}

	/// Which list the arrow keys and Tab move in.
	pub(super) fn focus(&self) -> Focus {
		self.view.focus()
	}

	/// What the pane shows, or on a wide screen, which side scrolls.
	pub(super) fn pane(&self) -> Pane {
		self.view.pane()
	}

	/// Moves the focus to `focus`, as [`View::focused`] does.
	fn set_focus(&mut self, focus: Focus) {
		self.view = self.view.focused(focus);
	}

	/// The repository and its path display.
	pub(super) fn workspace(&self) -> &'a Workspace {
		self.session.workspace
	}

	/// The box over the screen, if one is open.
	pub(super) fn overlay(&self) -> Option<&Overlay> {
		match &self.mode {
			Mode::Boxed(open) => Some(&open.overlay),
			Mode::Browse | Mode::Held(_) => None,
		}
	}

	/// The answer waiting for Enter, if one is held: `true` for a reread.
	pub(super) fn held(&self) -> Option<bool> {
		match self.mode {
			Mode::Held(reread) => Some(reread),
			Mode::Browse | Mode::Boxed(_) => None,
		}
	}

	/// How far the open box's content is scrolled, in rows; nothing when no
	/// box is open.
	pub(super) fn box_scroll(&self) -> usize {
		match &self.mode {
			Mode::Boxed(open) => open.scroll,
			Mode::Browse | Mode::Held(_) => 0,
		}
	}

	/// Withdraws a held answer, and leaves an open box as it is.
	fn withdraw(&mut self) {
		if let Mode::Held(_) = self.mode {
			self.mode = Mode::Browse;
		}
	}

	/// Closes the open box and returns it; with no box open, it returns
	/// nothing and leaves a held answer as it is.
	fn take_box(&mut self) -> Option<Open> {
		match std::mem::replace(&mut self.mode, Mode::Browse) {
			Mode::Boxed(open) => Some(open),
			other => {
				self.mode = other;
				None
			}
		}
	}

	/// How many documents were reviewed and no longer need review, and how
	/// many that makes with those still waiting.
	pub(super) fn progress(&self) -> (usize, usize) {
		let done = self
			.sidebar
			.others
			.iter()
			.filter(|other| other.kind == Kind::Reviewed)
			.count();
		(done, done + self.sidebar.open.len())
	}

	/// The contexts the reviewer can choose from.
	pub(super) fn contexts(&self) -> Vec<&str> {
		self
			.session
			.state
			.contexts
			.iter()
			.map(String::as_str)
			.collect()
	}

	/// The closing, from the latest evaluation. When the screen closes, the
	/// session evaluates once more for it; see [`Session::finish`].
	#[cfg(test)]
	pub(super) fn closing(&self) -> super::super::closing::Closing {
		self.session.closing()
	}

	/// What to tell the reviewer before a key whose work takes a moment.
	pub(super) fn busy(&self, key: Key) -> Option<&'static str> {
		if !self.layout.fits {
			return None;
		}
		match (self.overlay(), key) {
			(None, Key::Enter) if self.held().is_some() => Some("Recording…"),
			(None, Key::Char('a' | 'A'))
				if self
					.sidebar
					.open
					.iter()
					.any(|id| !self.cache.contains_key(id)) =>
			{
				Some("Comparing…")
			}
			(None, Key::Char('y' | 'Y' | 'r' | 'R'))
				if self
					.picks
					.documents
					.iter()
					.any(|id| !self.cache.contains_key(id)) =>
			{
				Some("Comparing…")
			}
			(
				Some(
					Overlay::All(..) | Overlay::Picked(..) | Overlay::DocumentChanged(..),
				),
				Key::Char('y' | 'Y'),
			)
			| (Some(Overlay::All(..)), Key::Char('i' | 'I')) => Some("Recording…"),
			(Some(Overlay::Contexts(_)), Key::Enter) => Some("Evaluating…"),
			(Some(Overlay::Log(_)), Key::Char('u' | 'U')) => Some("Taking back…"),
			(None, Key::Char('h' | 'H')) if self.focus() == Focus::Sources => {
				Some("Reading its history…")
			}
			_ => None,
		}
	}

	/// Reads ahead one document that the reviewer may open next: from the
	/// cursor onwards in the queue, then the two after the cursor while it
	/// is among the other documents. Those are many and seldom opened, so
	/// they are not all read when their list opens. Returns `false` once
	/// nothing is left to read.
	pub(super) fn prefetch(&mut self) -> bool {
		let at = match self.sidebar.cursor {
			Cursor::Open(index) => index,
			_ => 0,
		};
		let near = match self.sidebar.cursor {
			Cursor::Other(index) if self.sidebar.expanded => {
				self.sidebar.others.get(index + 1..).unwrap_or_default()
			}
			_ => &[],
		};
		let next = self
			.sidebar
			.open
			.iter()
			.skip(at)
			.chain(self.sidebar.open.iter().take(at))
			.chain(near.iter().take(AHEAD).map(|other| &other.id))
			.find(|id| !self.cache.contains_key(*id))
			.cloned();
		let Some(id) = next else {
			return false;
		};
		self.cached(&id);
		true
	}

	/// Rebuilds both lists from the latest evaluation. A document read under
	/// an earlier one stays loaded while this one finds the same evidence
	/// for it, so that everything its pane shows and an answer would record
	/// is unchanged: its sources and what they were attested at, its facts,
	/// its declaration and placement, and its own text, which no evaluation
	/// reads, so it is read again. A caller drops what was written or edited
	/// beforehand. A picked document that this evaluation moves among the
	/// other documents while they are closed is let go of, as closing them
	/// does.
	fn rebuild(&mut self) -> Result<(), Failure> {
		self.sidebar.open = self.session.pending()?;
		if let Some(browser) = &mut self.browser {
			browser.rebuild(&self.session.state, &self.sidebar.open);
		}
		let workspace = self.session.workspace;
		let state = &self.session.state;
		self.cache.retain(|id, shown| {
			let evaluated = match (state.documents.get(id), shown.live()) {
				(Some(document), Some(live)) => {
					live.stamp == document.stamp
						&& live.outcome == document.outcome()
						&& live.pending == document.pending
						&& live.facts == document.facts
						&& live.reports == reports(document)
				}
				(None, None) => state.tracked.contains(id),
				// A document that became live or sealed is read again.
				(Some(_), None) | (None, Some(_)) => false,
			};
			evaluated
				&& shown.declaration_is_current(state)
				&& shown.text_is_current(workspace)
		});
		let mut listed: BTreeSet<&Id> = self.sidebar.open.iter().collect();
		let mut others = Vec::new();
		for (id, _) in &self.session.recorded {
			if listed.insert(id) {
				others.push(Other {
					id: id.clone(),
					kind: Kind::Reviewed,
				});
			}
		}
		for (id, document) in &state.documents {
			if listed.insert(id) {
				others.push(Other {
					id: id.clone(),
					kind: Kind::Live(document.outcome()),
				});
			}
		}
		for id in &state.tracked {
			if listed.insert(id) {
				others.push(Other {
					id: id.clone(),
					kind: Kind::Record,
				});
			}
		}
		self.picks.documents.retain(|id| listed.contains(id));
		self.sidebar.others = others;
		self.let_go_of_hidden();
		Ok(())
	}

	/// Moves the cursor, loads the document under it and counts it as seen.
	fn select(&mut self, cursor: Cursor) {
		self.load(cursor);
		self.see_shown();
	}

	/// Moves the cursor and loads the document under it, without counting
	/// it as seen: the wheel passes over documents. The header and the label
	/// of the other documents keep the last document on display. The focus
	/// returns to the sidebar. Every way of changing the document on display
	/// comes here, and a held answer belongs to the document it was given
	/// for, so it is withdrawn when another document, or another reading of
	/// it, takes its place, or when its picked sources are cleared.
	fn load(&mut self, cursor: Cursor) {
		self.sidebar.cursor = cursor;
		self.set_focus(Focus::Sidebar);
		if matches!(cursor, Cursor::Header(_) | Cursor::Others) {
			return;
		}
		self.file = 0;
		self.scroll = (0, 0);
		let had_picked_sources = !self.picks.sources.is_empty();
		self.picks.sources.clear();
		let shown = self.sidebar.current().cloned().map(|id| self.cached(&id));
		let same = match (&self.shown, &shown) {
			(Some(before), Some(now)) => Rc::ptr_eq(before, now),
			(before, now) => before.is_none() && now.is_none(),
		};
		if !same || had_picked_sources {
			self.withdraw();
		}
		self.shown = shown;
		self.focus_change();
		if let Some(failure) = self
			.shown
			.as_ref()
			.and_then(|shown| shown.failure().map(str::to_owned))
		{
			self.notice = Some(failure);
		}
	}

	/// Counts the document on display as seen. Only a document on display
	/// has been seen, and only once the reviewer stopped on it: one read
	/// ahead has not, and neither has one the wheel passed over in the
	/// sidebar, until the reviewer acts while it is shown.
	fn see_shown(&mut self) {
		self.note_preview();
		if let Some(shown) = &self.shown
			&& let Some(compared) = shown.comparison()
		{
			self.session.see(&shown.id, compared);
		}
	}

	/// Puts the cursor back on `id` after the lists changed, wherever it is
	/// listed now.
	fn return_to(&mut self, id: &Id) {
		let cursor = if let Some(index) =
			self.sidebar.open.iter().position(|open| open == id)
		{
			Cursor::Open(index)
		} else if let Some(index) =
			self.sidebar.others.iter().position(|other| &other.id == id)
		{
			self.sidebar.expanded = true;
			Cursor::Other(index)
		} else {
			self.sidebar.first()
		};
		self.select(cursor);
	}

	/// Keeps what a drawing tells of the screen: what a click acts on,
	/// whether the layout fitted, where the panes wrap and how far the open
	/// box scrolls. What was not drawn stays as it was last drawn.
	pub(super) fn drew(&mut self, drawing: Drawing) {
		if let Some(browser) = &mut self.browser {
			browser.complete = drawing.complete;
		}
		self.layout.hits = drawing.hits;
		self.layout.fits = drawing.fits;
		self.layout.taken = drawing.taken;
		if let Some(columns) = drawing.columns {
			self.layout.columns = columns;
		}
		if let (Some(extent), Mode::Boxed(open)) = (drawing.extent, &mut self.mode)
		{
			open.extent = extent;
		}
	}

	/// What a click at a cell acts on, as the screen was last drawn.
	pub(super) fn target_at(&self, column: u16, row: u16) -> Option<Target> {
		let cell = Position::new(column, row);
		self
			.layout
			.hits
			.iter()
			.rev()
			.find(|(area, _)| area.contains(cell))
			.map(|(_, target)| *target)
	}

	/// Works out what the pointer is over, and returns whether that changed,
	/// which calls for drawing again.
	pub(super) fn hover_changed(&mut self) -> bool {
		let hover = self
			.pointer
			.at
			.and_then(|(column, row)| self.target_at(column, row));
		let changed = hover != self.pointer.hover;
		self.pointer.hover = hover;
		changed
	}

	/// The rows of the selected file, for the pane.
	pub(super) fn rows(&self) -> &[Row] {
		self
			.shown
			.as_ref()
			.and_then(|shown| shown.files().get(self.file))
			.map(|file| file.entry.rows.as_slice())
			.unwrap_or_default()
	}
}

/// How many rows the changes or the document take on a screen `columns`
/// wide, once their lines are wrapped: the rows that scrolling reaches. The
/// drawing wraps them in the same sides of the pane.
pub(super) fn pane_rows(app: &App, pane: Pane, columns: u16) -> usize {
	let Some(shown) = &app.shown else {
		return 0;
	};
	let (changes, document, _) =
		sides(Rect::new(SIDEBAR + 2, 0, pane_width(columns), 0));
	match pane {
		Pane::Changes => change_rows(app.rows(), changes.width).len(),
		Pane::Document => shown
			.text
			.as_ref()
			.map_or(0, |lines| text_rows(lines, document.width).len()),
	}
}
