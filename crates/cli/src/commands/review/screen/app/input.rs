//! What a key, a click, a drag and the wheel do to the screen.

use super::{
	App, Area, Cursor, Field, Flow, Focus, Key, Mode, Open, Overlay, Pane, Target,
};
use crate::exit::Failure;

/// The rows one notch of the wheel scrolls.
const WHEEL: usize = 3;

impl App<'_> {
	/// Handles a click: it does what the matching key does, and on a row it
	/// lets go of what was picked. A click on the row already under the
	/// cursor acts as Enter does there, except that it never records a held
	/// answer; only the cap of Enter does.
	///
	/// # Errors
	///
	/// Fails when an evaluation or a write fails; the session then ends.
	pub(in super::super) fn click(
		&mut self,
		target: Target,
	) -> Result<Flow, Failure> {
		if !self.layout.fits {
			return Ok(Flow::Stay);
		}
		self.see_shown();
		match target {
			Target::Cap(key) => return self.key(key),
			Target::Context(at) => {
				if let Mode::Boxed(Open {
					overlay: Overlay::Contexts(under),
					..
				}) = &mut self.mode
				{
					*under = at;
					return self.key(Key::Enter);
				}
			}
			Target::Outside => {
				if self.overlay().is_some() {
					return self.key(Key::Escape);
				}
			}
			Target::Box => {}
			Target::Listed(row) => {
				// A click moves the cursor of the list; one on the row already
				// under it acts as Enter does.
				if let Mode::Boxed(Open {
					overlay: Overlay::Sources(at),
					..
				}) = &mut self.mode
				{
					if *at == row {
						return self.key(Key::Enter);
					}
					*at = row;
				}
			}
			_ if self.overlay().is_some() => {}
			Target::Row(row) => {
				let again = self.sidebar.cursor == row
					&& self.focus() == Focus::Sidebar
					&& self.picks.documents.is_empty();
				self.notice = None;
				self.withdraw();
				self.picks.end_range();
				match row {
					Cursor::Others => {
						self.select(row);
						self.toggle_others();
					}
					Cursor::Open(_) | Cursor::Other(_) => {
						self.picks.documents.clear();
						if again {
							self.enter_pane();
						} else {
							self.select(row);
						}
					}
					_ => self.select(row),
				}
			}
			Target::Source(file) => {
				let files = self.shown.as_ref().map_or(0, |shown| shown.files().len());
				self.notice = None;
				self.withdraw();
				self.picks.end_range();
				if file < files {
					let again = self.focus() == Focus::Sources
						&& self.file == file
						&& self.picks.sources.is_empty();
					self.picks.sources.clear();
					if again {
						self.show_path();
					} else {
						self.select_file(file);
					}
				}
			}
			// The name and a field open a box, which takes the place of a held
			// answer.
			Target::Title => {
				self.notice = None;
				self.set_focus(Focus::Title);
				self.show_name();
			}
			Target::Field(field) => {
				self.notice = None;
				self.set_focus(Focus::Sidebar);
				self.sidebar.cursor = Cursor::Header(field);
				self.header_key(field, Key::Enter);
			}
		}
		Ok(Flow::Stay)
	}

	/// Handles the pointer dragged over a row with its button held: every
	/// row from where the button went down to this one is picked.
	pub(in super::super) fn drag(&mut self, target: Target) {
		if self.overlay().is_some() || !self.layout.fits {
			return;
		}
		match target {
			Target::Row(row @ (Cursor::Open(_) | Cursor::Other(_)))
				if self.sidebar.cursor != row =>
			{
				self.pick_to(row);
			}
			Target::Source(file) if self.file != file => {
				self.pick_sources_to(file);
			}
			_ => {}
		}
	}

	/// Moves the focus to a changed file of the document on display.
	pub(super) fn select_file(&mut self, file: usize) {
		self.set_focus(Focus::Sources);
		if self.file != file {
			self.file = file;
			self.scroll.0 = 0;
		}
	}

	/// What a key does before the screen's own keys see it, or `None` to
	/// leave it to them. Behind the warning of a window too small, only
	/// quitting acts: a held answer, a box and everything else wait as they
	/// were, unseen, for the window to grow again. A key the screen does not
	/// use withdraws a held answer, and does nothing else.
	fn screened(&mut self, key: Key) -> Option<Flow> {
		if !self.layout.fits {
			return Some(match key {
				Key::Interrupt | Key::Char('q' | 'Q') => Flow::Quit,
				_ => Flow::Stay,
			});
		}
		if key == Key::Other {
			self.withdraw();
			return Some(Flow::Stay);
		}
		None
	}

	/// Handles one key.
	///
	/// # Errors
	///
	/// Fails when an evaluation or a write fails; the session then ends.
	pub(in super::super) fn key(&mut self, key: Key) -> Result<Flow, Failure> {
		if let Some(flow) = self.screened(key) {
			return Ok(flow);
		}
		// The wheel only looks: it keeps a held answer, a notice and a box.
		// Over the sidebar it passes over documents without seeing them.
		if let Key::Wheel(down, area) = key {
			self.wheel(down, area);
			return Ok(Flow::Stay);
		}
		// Acting while a document is shown means it was looked at, even when
		// the wheel brought it.
		self.see_shown();
		self.notice = None;
		// A box or a held answer takes the key first, and the key leaves
		// neither behind unless it keeps a box open.
		let held = match std::mem::replace(&mut self.mode, Mode::Browse) {
			Mode::Boxed(open) => return self.overlay_key(open, key),
			Mode::Held(reread) => Some(reread),
			Mode::Browse => None,
		};
		// A range of picked rows ends with any key that does not extend it.
		if !matches!(key, Key::Extend(_)) {
			self.picks.end_range();
		}
		// A held answer takes Enter and Escape before anything else does.
		match (held, key) {
			(Some(reread), Key::Enter) => {
				self.record(reread)?;
				return Ok(Flow::Stay);
			}
			(Some(_), Key::Escape) => return Ok(Flow::Stay),
			_ => {}
		}
		if let Cursor::Header(field) = self.sidebar.cursor
			&& self.header_key(field, key)
		{
			return Ok(Flow::Stay);
		}
		let on_document =
			matches!(self.sidebar.cursor, Cursor::Open(_) | Cursor::Other(_));
		let files = self.shown.as_ref().map_or(0, |shown| shown.files().len());
		let picking = !self.picks.documents.is_empty();
		match (self.focus(), key) {
			(_, Key::Interrupt | Key::Char('q' | 'Q')) => return Ok(Flow::Quit),
			(_, Key::Char('?')) => self.open_box(Overlay::Keys),
			(_, Key::Char(key @ ('[' | ']' | 'n' | 'N')))
				if self.browser.is_some() =>
			{
				self.browse(key);
			}
			// Escape first lets go of what was picked.
			(_, Key::Escape) if picking || !self.picks.sources.is_empty() => {
				self.picks.documents.clear();
				self.picks.sources.clear();
			}
			(Focus::Sidebar, Key::Up) => self.step(false, true),
			(Focus::Sidebar, Key::Down) => self.step(true, true),
			(Focus::Sidebar, Key::Tab) => self.cycle(true),
			(Focus::Sidebar, Key::BackTab) => self.cycle(false),
			(Focus::Sidebar, Key::Extend(down)) => self.extend(down),
			(Focus::Sidebar, Key::Char(' ')) if on_document => self.toggle_pick(),
			// The label cannot be picked, so the space bar opens it as Enter
			// does.
			(Focus::Sidebar, Key::Enter | Key::Char(' '))
				if self.sidebar.cursor == Cursor::Others =>
			{
				self.toggle_others();
			}
			(Focus::Sidebar, Key::Right | Key::Enter) if on_document => {
				self.enter_pane();
			}
			(Focus::Sources, Key::Up) if self.file == 0 => {
				self.set_focus(Focus::Title);
			}
			(Focus::Sources, Key::Up) => self.move_file(false, false),
			(Focus::Sources, Key::Down) => self.move_file(true, false),
			(Focus::Sources, Key::Tab) => self.move_file(true, true),
			(Focus::Sources, Key::BackTab) => self.move_file(false, true),
			(Focus::Sources, Key::Extend(down)) if files > 0 => {
				self.pick_sources_to(if down {
					(self.file + 1).min(files - 1)
				} else {
					self.file.saturating_sub(1)
				});
			}
			(Focus::Sources, Key::Char(' ')) => self.toggle_source(),
			(Focus::Sources, Key::Enter) => self.show_path(),
			(Focus::Title, Key::Enter) => self.show_name(),
			(Focus::Title, Key::Down | Key::Tab) if files > 0 => {
				self.select_file(self.file);
			}
			(Focus::Sources | Focus::Title, Key::Left | Key::Escape) => {
				self.set_focus(Focus::Sidebar);
			}
			(_, Key::Char('o' | 'O')) => self.toggle_others(),
			// A key acts on what is selected: the list of sources belongs to a
			// document, and a history to one of its sources.
			(_, Key::Char('s' | 'S')) if on_document => self.list_sources(),
			(_, Key::Char('u' | 'U')) => self.open_log(),
			(_, Key::Char('h' | 'H')) => self.show_history(),
			// The sources are out of sight while the document is shown.
			(_, Key::Char('v' | 'V')) => self.view = self.view.toggled(),
			(_, Key::PageUp) => self.scroll_by(false),
			(_, Key::PageDown) => self.scroll_by(true),
			(_, Key::Char('y' | 'Y')) if on_document || picking => self.arm(false),
			(_, Key::Char('r' | 'R')) if on_document || picking => self.arm(true),
			(_, Key::Char('a' | 'A')) => self.ask_all(),
			(_, Key::Char('e' | 'E')) if on_document => return Ok(self.edit()),
			_ => {}
		}
		Ok(Flow::Stay)
	}

	/// Handles a key in the header; `false` leaves it to the screen's keys.
	fn header_key(&mut self, field: Field, key: Key) -> bool {
		let fields = [Field::Reviewer, Field::Context, Field::Projects];
		let at = fields.iter().position(|other| *other == field).unwrap_or(0);
		match key {
			Key::Left => {
				self.sidebar.cursor = Cursor::Header(fields[at.saturating_sub(1)]);
			}
			Key::Right => {
				self.sidebar.cursor =
					Cursor::Header(fields[(at + 1).min(fields.len() - 1)]);
			}
			Key::Down | Key::Escape => {
				// The cursor returns to the document on display. Where that one
				// is no longer listed, the cursor goes elsewhere, and the pane
				// and the answer follow it there.
				let shown = self.shown.as_ref().map(|shown| shown.id.clone());
				let back = shown
					.as_ref()
					.map_or_else(|| self.sidebar.first(), |id| self.sidebar.place(id));
				self.sidebar.cursor = back;
				if self.sidebar.current() != shown.as_ref() {
					self.select(back);
				}
			}
			Key::Enter => {
				self.open_box(match field {
					Field::Reviewer => {
						Overlay::Reviewer(self.session.reviewer.clone().unwrap_or_default())
					}
					Field::Context => Overlay::Contexts(
						self
							.contexts()
							.iter()
							.position(|context| *context == self.session.context)
							.unwrap_or(0),
					),
					Field::Projects => Overlay::Projects,
				});
			}
			Key::Up => {}
			_ => return false,
		}
		true
	}

	/// Moves the focus into the pane: to the changed sources of the document
	/// on display, or to its name when it has none.
	fn enter_pane(&mut self) {
		let Some(shown) = &self.shown else {
			return;
		};
		if shown.files().is_empty() {
			self.set_focus(Focus::Title);
		} else {
			self.set_focus(Focus::Sources);
		}
	}

	/// Selects the next or the previous changed file. `around` goes from the
	/// last to the first and back, where an arrow key would stop.
	fn move_file(&mut self, forward: bool, around: bool) {
		let files = self.shown.as_ref().map_or(0, |shown| shown.files().len());
		if files == 0 {
			return;
		}
		let next = match (forward, around) {
			(true, true) => (self.file + 1) % files,
			(false, true) => (self.file + files - 1) % files,
			(true, false) => (self.file + 1).min(files - 1),
			(false, false) => self.file.saturating_sub(1),
		};
		if next != self.file {
			self.file = next;
			self.scroll.0 = 0;
		}
	}

	/// Scrolls what the pane shows by one page. A long notice left the pane
	/// fewer rows, and the page is as much shorter, so that no row is jumped
	/// over unseen.
	pub(super) fn scroll_by(&mut self, down: bool) {
		let page = self
			.layout
			.page
			.saturating_sub(usize::from(self.layout.taken))
			.max(1);
		self.scroll_rows(self.pane(), down, page);
	}

	/// Turns the wheel over a part of the screen: the documents move under
	/// the cursor in the sidebar, and a pane scrolls. Under a box nothing
	/// does, except that a list inside the box moves, and a box that scrolls
	/// inside itself scrolls.
	fn wheel(&mut self, down: bool, area: Area) {
		if let Some(mut open) = self.take_box() {
			let scrolls = open.scrolls();
			let turned = |at: usize, last: usize| {
				if down {
					(at + WHEEL).min(last)
				} else {
					at.saturating_sub(WHEEL)
				}
			};
			match &mut open.overlay {
				Overlay::Sources(at) => {
					*at = turned(*at, self.every_source().len().saturating_sub(1));
				}
				Overlay::History(past, at) => {
					*at = turned(*at, past.rows().saturating_sub(1));
				}
				_ if scrolls => open.scroll_by(down, WHEEL),
				_ => {}
			}
			self.mode = Mode::Boxed(open);
			return;
		}

		if area != Area::Sidebar {
			self.see_shown();
		}
		match area {
			Area::Sidebar => {
				self.withdraw();
				// Moving the cursor ends a range of picked rows, as a key does.
				self.picks.end_range();
				self.step(down, false);
			}
			Area::Pane => self.scroll_rows(self.pane(), down, WHEEL),
			Area::Changes => self.scroll_rows(Pane::Changes, down, WHEEL),
			Area::Document => self.scroll_rows(Pane::Document, down, WHEEL),
		}
	}

	/// Scrolls the changes or the document by `step` rows, within the rows
	/// they take as wrapped where they were last drawn. A position that a
	/// resize left past the last row starts from that row.
	fn scroll_rows(&mut self, pane: Pane, down: bool, step: usize) {
		if self.shown.is_none() {
			return;
		}
		let last =
			super::pane_rows(self, pane, self.layout.columns).saturating_sub(1);
		let scroll = match pane {
			Pane::Changes => &mut self.scroll.0,
			Pane::Document => &mut self.scroll.1,
		};
		let from = (*scroll).min(last);
		*scroll = if down {
			from.saturating_add(step).min(last)
		} else {
			from.saturating_sub(step)
		};
	}
}
