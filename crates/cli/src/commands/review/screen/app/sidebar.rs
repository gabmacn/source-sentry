//! The documents listed in the sidebar, and how the cursor moves among them.

use super::super::super::state::Key as Id;
use super::{App, Cursor, Field, Focus, Other};

/// The documents listed in the sidebar, and where the cursor is among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Sidebar {
	/// The documents that need review, in queue order.
	pub(in super::super) open: Vec<Id>,
	/// Every other document: those reviewed in this session first.
	pub(in super::super) others: Vec<Other>,
	/// Whether the other documents are listed.
	pub(in super::super) expanded: bool,
	/// Where the cursor is.
	pub(in super::super) cursor: Cursor,
}

impl Sidebar {
	/// How many rows the sidebar lists: the queue, the label of the other
	/// documents, and those documents while they are open.
	pub(in super::super) fn listed(&self) -> usize {
		self.open.len() + 1 + if self.expanded { self.others.len() } else { 0 }
	}

	/// The cursor's row in the sidebar, counted from its first.
	pub(in super::super) fn at(&self) -> Option<usize> {
		self.index_of(self.cursor)
	}

	/// The row of the sidebar that a cursor is on, counted from its first.
	pub(in super::super) fn index_of(&self, cursor: Cursor) -> Option<usize> {
		match cursor {
			Cursor::Open(index) => Some(index),
			Cursor::Others => Some(self.open.len()),
			Cursor::Other(index) => Some(self.open.len() + 1 + index),
			Cursor::None | Cursor::Header(_) => None,
		}
	}

	/// The cursor for a row of the sidebar.
	pub(in super::super) fn row(&self, index: usize) -> Cursor {
		match index.checked_sub(self.open.len()) {
			None => Cursor::Open(index),
			Some(0) => Cursor::Others,
			Some(other) => Cursor::Other(other - 1),
		}
	}

	/// The first document that needs review, or nowhere.
	pub(in super::super) fn first(&self) -> Cursor {
		if self.open.is_empty() {
			Cursor::None
		} else {
			Cursor::Open(0)
		}
	}

	/// The document under the cursor.
	pub(in super::super) fn current(&self) -> Option<&Id> {
		match self.cursor {
			Cursor::Open(index) => self.open.get(index),
			Cursor::Other(index) => self.others.get(index).map(|other| &other.id),
			Cursor::None | Cursor::Others | Cursor::Header(_) => None,
		}
	}

	/// Where `id` is listed, without loading it again.
	pub(in super::super) fn place(&self, id: &Id) -> Cursor {
		self
			.open
			.iter()
			.position(|open| open == id)
			.map(Cursor::Open)
			.or_else(|| {
				self
					.others
					.iter()
					.position(|other| &other.id == id)
					.filter(|_| self.expanded)
					.map(Cursor::Other)
			})
			.unwrap_or_else(|| self.first())
	}
}

impl App<'_> {
	/// Moves the cursor one row down or up. Above the first row is the header.
	/// `see` counts the document reached as seen; the wheel does not.
	pub(super) fn step(&mut self, down: bool, see: bool) {
		let next = match (self.sidebar.at(), down) {
			(None, true) => 0,
			(Some(at), true) if at + 1 < self.sidebar.listed() => at + 1,
			(Some(at), false) if at > 0 => at - 1,
			(_, false) => {
				self.sidebar.cursor = Cursor::Header(Field::Reviewer);
				self.set_focus(Focus::Sidebar);
				return;
			}
			_ => return,
		};
		if see {
			self.select(self.sidebar.row(next));
		} else {
			self.load(self.sidebar.row(next));
		}
	}

	/// Moves the cursor as an arrow key does, but round: from the last row to
	/// the first, and back.
	pub(super) fn cycle(&mut self, down: bool) {
		let rows = self.sidebar.listed();
		let next = match (self.sidebar.at(), down) {
			(None, _) => 0,
			(Some(at), true) => (at + 1) % rows,
			(Some(at), false) => (at + rows - 1) % rows,
		};
		self.select(self.sidebar.row(next));
	}

	/// Opens or closes the other documents. Closing them lets go of those
	/// picked among them, which would otherwise take an answer out of sight,
	/// and leaves the cursor on their label when it was among them.
	pub(super) fn toggle_others(&mut self) {
		self.sidebar.expanded = !self.sidebar.expanded;
		self.let_go_of_hidden();

		if !self.sidebar.expanded && matches!(self.sidebar.cursor, Cursor::Other(_))
		{
			self.select(Cursor::Others);
		}
	}
}
