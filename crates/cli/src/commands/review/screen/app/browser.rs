//! Following a comparison through its affected documents. The sidebar
//! remains the complete queue, so documents without file changes stay
//! reachable and bulk confirmation always names the same set.

use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use source_sentry_core::mutate::EntryDiff;

use super::super::super::by_source::{self, Change, Groups};
use super::super::super::changes::{self, Entry};
use super::super::super::state::{Key as Id, State};
use super::{App, Cursor, Pane, View};
use crate::workspace::Workspace;

#[derive(Default)]
pub(super) struct Browser {
	groups: Groups,
	/// Share the rendered rows only while a document still holds them.
	entries: BTreeMap<Change, Weak<Entry>>,
	/// Where a complete diff was first displayed. Independent of which
	/// documents have been seen for the purpose of batch confirmation.
	previews: BTreeMap<Change, Id>,
	/// A whole comparison fitted at the last draw. Passing through a
	/// document with the wheel alone never consumes this flag.
	pub(super) complete: bool,
}

impl Browser {
	pub(super) fn rebuild(&mut self, state: &State, queue: &[Id]) {
		self.groups = by_source::groups(state, queue);
		self.entries.retain(|_, entry| entry.strong_count() != 0);
		self.complete = false;
	}

	/// Each document retains its own immutable comparison and expectations.
	/// Only the lines drawn from identical, available versions are shared.
	pub(super) fn entry(
		&mut self,
		workspace: &Workspace,
		change: &Change,
		entry: &EntryDiff,
	) -> Rc<Entry> {
		if !by_source::available(entry) {
			return Rc::new(changes::entry(workspace, entry));
		}
		if let Some(rendered) = self.entries.get(change).and_then(Weak::upgrade) {
			return rendered;
		}
		let rendered = Rc::new(changes::entry(workspace, entry));
		self
			.entries
			.insert(change.clone(), Rc::downgrade(&rendered));
		rendered
	}
}

impl App<'_> {
	/// Prefer a change that was not displayed with another document. When
	/// all were, open the local text. The files remain available with →.
	pub(super) fn focus_change(&mut self) {
		let Some(browser) = &mut self.browser else {
			return;
		};
		browser.complete = false;
		let Some(shown) = &self.shown else { return };
		if !matches!(self.sidebar.cursor, Cursor::Open(_)) {
			return;
		}
		let new = shown.files().iter().position(|file| {
			file
				.change
				.as_ref()
				.and_then(|key| browser.previews.get(key))
				.is_none_or(|id| *id == shown.id)
				|| !file.entry.can_share_preview()
		});
		self.file = new.unwrap_or(0);
		self.view = View::Sidebar(
			if !shown.files().is_empty() && new.is_none() && shown.text.is_ok() {
				Pane::Document
			} else {
				Pane::Changes
			},
		);
	}

	/// A key or click on a displayed document, never a background load.
	pub(super) fn note_preview(&mut self) {
		if let Some(browser) = &mut self.browser
			&& std::mem::take(&mut browser.complete)
			&& matches!(self.sidebar.cursor, Cursor::Open(_))
			&& let Some(shown) = &self.shown
			&& let Some(file) = shown.files().get(self.file)
			&& let Some(change) = &file.change
			&& file.entry.can_share_preview()
		{
			browser
				.previews
				.entry(change.clone())
				.or_insert_with(|| shown.id.clone());
		}
	}

	/// The selected comparison, restricted to documents in the queue.
	fn change(&self) -> Option<&Change> {
		if !matches!(self.sidebar.cursor, Cursor::Open(_)) {
			return None;
		}
		self.shown.as_ref()?.files().get(self.file)?.change.as_ref()
	}

	/// The sidebar rows that compare this exact pair of versions.
	pub(in super::super) fn related(&self) -> &[usize] {
		self
			.change()
			.and_then(|key| self.browser.as_ref()?.groups.get(key))
			.map_or(&[], Vec::as_slice)
	}

	/// Position of the selected file among all distinct comparisons.
	pub(in super::super) fn source_position(&self) -> Option<(usize, usize)> {
		let groups = &self.browser.as_ref()?.groups;
		let change = self.change()?;
		let index = groups.keys().position(|key| key == change)?;
		Some((index + 1, groups.len()))
	}

	/// Brackets walk distinct comparisons, n follows one comparison
	/// through its documents. Neither operation picks or answers a row.
	pub(super) fn browse(&mut self, key: char) {
		let Some(browser) = &self.browser else { return };
		let groups = &browser.groups;
		if groups.is_empty() {
			self.notice = Some("No files have changed in this queue.".to_owned());
			return;
		}
		let current = self.change();
		// While following a recipe with several changes, stay on it if
		// possible. Otherwise go to the first document for the next change.
		let document = |rows: &[usize]| {
			self
				.sidebar
				.at()
				.filter(|row| rows.contains(row))
				.or_else(|| rows.first().copied())
		};
		let next = match key {
			'n' | 'N' => {
				let related = self.related();
				if related.len() < 2 {
					self.notice = Some(
						"No other queued document compares these versions.".to_owned(),
					);
					return;
				}
				let at = self.sidebar.at();
				let row = related
					.iter()
					.find(|&&row| Some(row) > at)
					.or_else(|| related.first());
				current.zip(row.copied())
			}
			'[' => groups
				.iter()
				.rev()
				.find(|(change, _)| current.is_none_or(|now| *change < now))
				.or_else(|| groups.last_key_value())
				.and_then(|(change, rows)| Some((change, document(rows)?))),
			_ => groups
				.iter()
				.find(|(change, _)| current.is_none_or(|now| *change > now))
				.or_else(|| groups.first_key_value())
				.and_then(|(change, rows)| Some((change, document(rows)?))),
		};
		let Some((change, row)) = next else { return };
		let scroll = if current == Some(change) {
			self.scroll.0
		} else {
			0
		};
		let change = change.clone();
		self.picks.documents.clear();
		self.select(Cursor::Open(row));
		if let Some(shown) = &self.shown
			&& let Some(index) = shown
				.files()
				.iter()
				.position(|file| file.change.as_ref() == Some(&change))
		{
			self.file = index;
			self.view = View::Sidebar(Pane::Changes);
			self.scroll.0 = scroll;
		}
	}
}
