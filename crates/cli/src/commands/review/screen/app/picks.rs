//! What is picked to take one answer together: documents, or the sources
//! of the document on display, one at a time or a range at once.

use std::collections::{BTreeMap, BTreeSet};

use source_sentry_core::mutate::{
	Current, DocumentDiff, Expectation, Selection, SourceSpec,
};

use super::super::super::state::Key as Id;
use super::{App, Cursor};
use crate::describe;

/// A range of picked rows being made, with Shift and an arrow or with a
/// drag. It adds to what was picked before it started, so that several
/// ranges can follow one another, and belongs to the list it started in: a
/// range in the other list starts afresh.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Range {
	/// Over the documents of the sidebar.
	Documents {
		/// The row of the sidebar it started from.
		from: usize,
		/// The documents picked before it started.
		before: BTreeSet<Id>,
	},
	/// Over the changed files of the document on display.
	Sources {
		/// The changed file it started from.
		from: usize,
		/// The sources picked before it started.
		before: BTreeSet<usize>,
	},
}

/// The comparison on display narrowed to the picked sources, by their
/// places among those the document declares, for a review of them alone.
/// Its expectations are those a write of that selection checks, taken from
/// what was displayed: each current file of a picked source, and each
/// former member of a picked pattern that no picked source still includes.
pub(super) fn narrowed(
	whole: &DocumentDiff,
	picked: &BTreeSet<usize>,
) -> DocumentDiff {
	let sources: Vec<_> = picked
		.iter()
		.filter_map(|place| whole.sources.get(*place))
		.cloned()
		.collect();
	let mut present = BTreeMap::new();
	let mut removed = BTreeSet::new();
	for entry in sources.iter().flat_map(|source| &source.entries) {
		match &entry.current {
			Current::Present { oid, .. } => {
				present.insert(entry.path.clone(), oid.clone());
			}
			Current::Missing => {
				removed.insert(entry.path.clone());
			}
		}
	}
	removed.retain(|path| !present.contains_key(path));
	let mut expectations: Vec<Expectation> = removed
		.into_iter()
		.map(|path| Expectation::Absent { path })
		.chain(
			present
				.into_iter()
				.map(|(path, oid)| Expectation::Present { path, oid }),
		)
		.collect();
	expectations.sort_by(|left, right| left.path().cmp(right.path()));
	DocumentDiff {
		document: whole.document.clone(),
		sources,
		expectations,
	}
}

/// What is picked to take one answer together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Picks {
	/// The documents picked to take one answer together.
	pub(in super::super) documents: BTreeSet<Id>,
	/// The sources of the document on display picked for a review of them
	/// alone, by their place among those it declares.
	pub(in super::super) sources: BTreeSet<usize>,
	/// The range of picked rows being made, if one is.
	range: Option<Range>,
}

impl Picks {
	/// Ends the range of picked rows being made, if one is: what it picked
	/// stays picked, and the next range starts afresh.
	pub(super) fn end_range(&mut self) {
		self.range = None;
	}
}

impl App<'_> {
	/// Picks the document under the cursor to share an answer, or lets go of
	/// it. A sealed record takes no answer, so it cannot be picked.
	pub(super) fn toggle_pick(&mut self) {
		let Some(id) = self.sidebar.current().cloned() else {
			return;
		};
		if !self.session.state.documents.contains_key(&id) {
			self.notice = Some(
				"A sealed record takes no answer, so it cannot be picked.".to_owned(),
			);
			return;
		}
		if !self.picks.documents.remove(&id) {
			self.picks.documents.insert(id);
		}
	}

	/// Picks every document from where the range started to `row`, besides
	/// what was picked before that range, and moves the cursor there. Going
	/// back within a range lets go of its rows alone.
	pub(super) fn pick_to(&mut self, row: Cursor) {
		let Some(to) = self.sidebar.index_of(row) else {
			return;
		};
		let (from, before) = match self.picks.range.take() {
			Some(Range::Documents { from, before }) => (from, before),
			// A new range keeps what earlier ranges and the space bar picked.
			Some(Range::Sources { .. }) | None => (
				self.sidebar.at().unwrap_or(to),
				self.picks.documents.clone(),
			),
		};
		self.select(row);

		let range: Vec<Id> = (from.min(to)..=from.max(to))
			.filter_map(|index| match self.sidebar.row(index) {
				Cursor::Open(open) => self.sidebar.open.get(open),
				Cursor::Other(other) => {
					self.sidebar.others.get(other).map(|other| &other.id)
				}
				_ => None,
			})
			.filter(|id| self.session.state.documents.contains_key(*id))
			.cloned()
			.collect();
		self.picks.documents.clone_from(&before);
		self.picks.documents.extend(range);
		self.picks.range = Some(Range::Documents { from, before });
	}

	/// Moves the cursor one document down or up and picks the range to it,
	/// passing over the label of the other documents.
	pub(super) fn extend(&mut self, down: bool) {
		let Some(at) = self.sidebar.at() else {
			return;
		};
		let step = |index: usize| {
			if down {
				Some(index + 1).filter(|next| *next < self.sidebar.listed())
			} else {
				index.checked_sub(1)
			}
		};
		let next = step(at).and_then(|next| {
			if self.sidebar.row(next) == Cursor::Others {
				step(next)
			} else {
				Some(next)
			}
		});
		if let Some(next) = next {
			self.pick_to(self.sidebar.row(next));
		}
	}

	/// Picks the source of the selected file for a review of the picked
	/// sources alone, or lets go of it. The files of a pattern go together,
	/// because a pattern is reviewed as a whole.
	pub(super) fn toggle_source(&mut self) {
		let Some(owner) = self
			.shown
			.as_ref()
			.and_then(|shown| shown.files().get(self.file).map(|file| file.owner))
		else {
			return;
		};
		if !self.picks.sources.remove(&owner) {
			self.picks.sources.insert(owner);
			self.notice = self.pattern_notice(self.file, self.file);
		}
	}

	/// What to tell the reviewer when picking the files from `low` to `high`
	/// brought another file along: one of a pattern, which is reviewed as a
	/// whole. Without it, the extra row would look like a fault.
	fn pattern_notice(&self, low: usize, high: usize) -> Option<String> {
		let shown = self.shown.as_ref()?;
		let owners = shown.owners();
		let acted = owners.get(low..=high)?;
		let owner = owners
			.iter()
			.enumerate()
			.find(|(index, owner)| {
				!(low..=high).contains(index)
					&& acted.contains(owner)
					&& self.picks.sources.contains(owner)
			})
			.map(|(_, owner)| *owner)?;
		let files = owners.iter().filter(|other| **other == owner).count();
		Some(format!(
			"`{}` is a pattern, reviewed as a whole: its {} go together.",
			shown.diff()?.sources.get(owner)?.declared,
			describe::count(files, "changed file", "changed files")
		))
	}

	/// Picks the sources of every file from where the range started to
	/// `file`, besides what was picked before that range, and selects that
	/// file.
	pub(super) fn pick_sources_to(&mut self, file: usize) {
		let Some(shown) = &self.shown else {
			return;
		};
		if file >= shown.files().len() {
			return;
		}
		let (from, before) = match self.picks.range.take() {
			Some(Range::Sources { from, before }) => (from, before),
			// A new range keeps what earlier ranges and the space bar picked.
			Some(Range::Documents { .. }) | None => {
				(self.file, self.picks.sources.clone())
			}
		};

		let range: Vec<usize> = (from.min(file)..=from.max(file))
			.filter_map(|index| shown.files().get(index).map(|file| file.owner))
			.collect();
		self.picks.sources.clone_from(&before);
		self.picks.sources.extend(range);
		self.select_file(file);
		self.picks.range = Some(Range::Sources { from, before });
		self.notice = self.pattern_notice(from.min(file), from.max(file));
	}

	/// The picked sources as a review's selection, and how many they are;
	/// `None` when the review covers every source.
	pub(super) fn selection(&self) -> Option<Selection> {
		let compared = self.shown.as_ref()?.diff()?;
		if self.picks.sources.is_empty() {
			return None;
		}
		Some(Selection::Declared(
			self
				.picks
				.sources
				.iter()
				.filter_map(|index| compared.sources.get(*index))
				.map(|source| {
					if source.pattern {
						SourceSpec::Pattern(source.declared.clone())
					} else {
						SourceSpec::Path(source.declared.clone())
					}
				})
				.collect(),
		))
	}
}
