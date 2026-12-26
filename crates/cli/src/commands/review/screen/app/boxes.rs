//! The boxes over the screen: what each holds, how it opens, and what a
//! key does while one is open.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use source_sentry_core::evaluate::Timing;
use source_sentry_core::evaluate::schedule::TimeZone;
use source_sentry_core::model::RepoPath;
use source_sentry_core::mutate::{Baseline, Current};
use source_sentry_core::ports::History as _;
use source_sentry_git::PathCommit;

use super::super::super::Batch;
use super::super::super::session::{Comparison, check_reviewer};
use super::super::super::state::{Key as Id, Named as _};
use super::record::RecordAnyway;
use super::{App, Cursor, Field, Flow, Focus, Key};
use crate::describe;
use crate::exit::Failure;

/// What became of a source file since its review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Kept {
	/// It is as it was reviewed.
	Unchanged,
	/// Its content differs.
	Changed,
	/// It was never reviewed: a new source, or a new match of a pattern.
	New,
	/// It is gone.
	Removed,
}

/// A row of the box that lists every source of the document on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum Listed {
	/// A pattern's own row, above the files it matches.
	Pattern {
		/// The pattern as declared.
		name: String,
		/// How many files it matches, and when it was last reviewed and by
		/// whom.
		detail: String,
	},
	/// A file of a source.
	File {
		/// Its path.
		name: String,
		/// The piece of bracket that hangs it under its pattern, when it
		/// matches one.
		joint: Option<&'static str>,
		/// What became of it.
		kept: Kept,
		/// Its place among the changed files, when it is one of them.
		changed: Option<usize>,
		/// When it came to differ, or when its source was last reviewed and
		/// by whom.
		detail: String,
	},
}

impl Listed {
	/// The place among the changed files of the file on this row, when it
	/// is one of them.
	pub(in super::super) fn changed(&self) -> Option<usize> {
		match self {
			Self::Pattern { .. } => None,
			Self::File { changed, .. } => *changed,
		}
	}

	/// The file's path, or the pattern as declared.
	#[cfg(test)]
	pub(in super::super) fn name(&self) -> &str {
		match self {
			Self::Pattern { name, .. } | Self::File { name, .. } => name,
		}
	}

	/// What the row says after its name.
	#[cfg(test)]
	pub(in super::super) fn detail(&self) -> &str {
		match self {
			Self::Pattern { detail, .. } | Self::File { detail, .. } => detail,
		}
	}

	/// What became of the file; `None` on a pattern's own row.
	#[cfg(test)]
	pub(in super::super) fn kept(&self) -> Option<Kept> {
		match self {
			Self::Pattern { .. } => None,
			Self::File { kept, .. } => Some(*kept),
		}
	}

	/// The piece of bracket that hangs a file under its pattern.
	#[cfg(test)]
	pub(in super::super) fn joint(&self) -> Option<&'static str> {
		match self {
			Self::Pattern { .. } => None,
			Self::File { joint, .. } => *joint,
		}
	}
}

/// What the box of a source's history shows: the commits that changed the
/// source since its review, or its latest ones when it was never reviewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Past {
	/// The source's path.
	pub(in super::super) path: String,
	/// What the list holds, and from when.
	pub(in super::super) head: String,
	/// The time zone of the document's project, in which the commits' dates are
	/// shown.
	pub(in super::super) zone: TimeZone,
	/// Whether the working tree holds the source otherwise than the newest
	/// commit does.
	pub(in super::super) uncommitted: bool,
	/// The commits that changed it, newest first.
	pub(in super::super) commits: Vec<PathCommit>,
	/// Whether more commits changed it than are listed.
	pub(in super::super) more: bool,
}

impl Past {
	/// How many rows the list takes: one for what is not committed, one for
	/// each commit, and one that says the list was cut.
	pub(in super::super) fn rows(&self) -> usize {
		usize::from(self.uncommitted) + self.commits.len() + usize::from(self.more)
	}
}

/// How many commits the history of a source lists at most.
const PAST: usize = 50;

/// Where the cursor of a list in a box goes for a key that moves it, within
/// `0..=last`.
pub(super) fn moved(at: usize, key: Key, last: usize) -> usize {
	match key {
		Key::Up => at.saturating_sub(1),
		Key::Down => (at + 1).min(last),
		Key::PageUp => at.saturating_sub(LISTED_PAGE),
		_ => (at + LISTED_PAGE).min(last),
	}
}

/// The rows a page key moves in the list of every source: fewer than the
/// smallest screen shows of it, so that no row is jumped over unseen.
const LISTED_PAGE: usize = 10;

/// A box over the screen that takes the keys until it closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum Overlay {
	/// The list of keys.
	Keys,
	/// The confirmation before every remaining document is recorded: the
	/// due ones by default, those not due yet on request, each with its
	/// frozen comparison and how many the reviewer has not seen.
	All(Batch),
	/// The outcome of a batch whose failures leave the session open.
	BatchProblems(String),
	/// Why a single answer could not be recorded.
	NotRecorded(String),
	/// The reviewer's name, being typed.
	Reviewer(String),
	/// The contexts to choose from, with the one under the cursor.
	Contexts(usize),
	/// The projects the session traverses.
	Projects,
	/// A source's whole path, which a row may have cut.
	Path(String),
	/// The whole name of the document on display, which the pane may have
	/// cut.
	Name(String),
	/// Every source of the document on display, changed or not, with the
	/// row under the cursor.
	Sources(usize),
	/// The answers recorded in this session, where the newest can be taken
	/// back, with what the last attempt to take one back did.
	Log(Option<String>),
	/// The commits that changed a source since its review, and how far their
	/// list is scrolled.
	History(Past, usize),
	/// The confirmation before the picked documents are recorded: each
	/// frozen comparison, which ones the reviewer has not seen, and whether
	/// each review also records a reread.
	Picked(Vec<(Id, Comparison)>, BTreeSet<Id>, bool),
	/// A confirmed answer waiting for approval of a change to a document's text.
	DocumentChanged(Id, Box<RecordAnyway>),
}

impl Overlay {
	/// Whether the box scrolls inside itself when its content does not fit,
	/// and keeps the keys that scroll also when it fits: the confirmations
	/// before several documents are recorded, a whole path or name, the
	/// projects, and the answers of the session.
	pub(in super::super) fn scrolls(&self) -> bool {
		matches!(
			self,
			Self::All(_)
				| Self::BatchProblems(_)
				| Self::NotRecorded(_)
				| Self::Picked(..)
				| Self::Path(_)
				| Self::Name(_)
				| Self::Projects
				| Self::Log(_)
		)
	}
}

/// What takes a key before the screen's own keys do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum Mode {
	/// Nothing: the screen's own keys act.
	Browse,
	/// An answer for the document on display, waiting for Enter, which
	/// records it, or Escape, which withdraws it: `true` for a reread. Any
	/// other key, and any other document on display, withdraws it too.
	Held(bool),
	/// A box over the screen, which takes the keys until it closes.
	Boxed(Open),
}

/// An open box, and how far its content is scrolled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Open {
	/// The box.
	pub(in super::super) overlay: Overlay,
	/// How far its content is scrolled, in rows, when it is one that scrolls
	/// inside itself. A box opens at its top.
	pub(in super::super) scroll: usize,
	/// How far its content scrolls at most, and how many of its rows are in
	/// sight, as last drawn.
	pub(super) extent: (usize, usize),
}

impl Open {
	/// `overlay`, opened at its top.
	fn new(overlay: Overlay) -> Self {
		Self {
			overlay,
			scroll: 0,
			extent: (0, 0),
		}
	}

	/// Whether the keys that scroll act on the box. The list of keys takes
	/// them only while it does not fit, as last drawn, since it closes on any
	/// key where it fits.
	pub(super) fn scrolls(&self) -> bool {
		match self.overlay {
			Overlay::Keys => self.extent.0 > 0,
			_ => self.overlay.scrolls(),
		}
	}

	/// The rows a page key scrolls: one fewer than are in sight.
	fn page(&self) -> usize {
		self.extent.1.saturating_sub(1).max(1)
	}

	/// Scrolls the content by `step` rows, within the rows it scrolls
	/// through as last drawn. At either end it stays.
	pub(super) fn scroll_by(&mut self, down: bool, step: usize) {
		let (last, _) = self.extent;
		let from = self.scroll.min(last);
		self.scroll = if down {
			from.saturating_add(step).min(last)
		} else {
			from.saturating_sub(step)
		};
	}
}

impl App<'_> {
	/// Opens the box that lists every source of the document on display,
	/// with its cursor on the first changed file.
	pub(super) fn list_sources(&mut self) {
		let rows = self.every_source();
		if rows.is_empty() {
			self.notice = Some("This document has no source to list.".to_owned());
			return;
		}
		let first = rows.iter().position(|row| row.changed().is_some());
		self.open_box(Overlay::Sources(first.unwrap_or(0)));
	}

	/// Every source of the document on display, for the box that lists them:
	/// a row for each file, hung under a row for its pattern when it has
	/// one. A changed file says when it came to differ, as `explain` does;
	/// an unchanged one, when its source was last reviewed.
	pub(in super::super) fn every_source(&self) -> Vec<Listed> {
		let Some(shown) = &self.shown else {
			return Vec::new();
		};
		let Some(compared) = shown.comparison() else {
			return Vec::new();
		};
		let workspace = self.workspace();
		let reports = self
			.session
			.state
			.documents
			.get(&shown.id)
			.map(|document| document.reports.as_slice())
			.unwrap_or_default();
		let zone = self.session.state.time_zone(&shown.id.project);
		let mut rows = Vec::new();
		let mut changed = 0;
		for source in &compared.diff.sources {
			let reviewed = source.reviewed.as_ref().map_or_else(
				|| "never reviewed".to_owned(),
				|review| format!("reviewed {}", self.signed(&shown.id, review)),
			);
			if source.pattern {
				rows.push(Listed::Pattern {
					name: source.declared.clone(),
					detail: format!(
						"pattern · {} · {reviewed}",
						describe::count(source.entries.len(), "file", "files")
					),
				});
			}
			for (place, entry) in source.entries.iter().enumerate() {
				let differs = entry.is_changed();
				let kept = match (&entry.baseline, &entry.current) {
					(_, Current::Missing) => Kept::Removed,
					(Baseline::Unattested, _) => Kept::New,
					_ if differs => Kept::Changed,
					_ => Kept::Unchanged,
				};
				let detail = if differs {
					reports
						.iter()
						.find(|report| report.path == entry.path)
						.map(|report| describe::timing_suffix(&report.timing, &zone))
						.unwrap_or_default()
						.trim_start_matches([',', ' '])
						.to_owned()
				} else if source.pattern {
					String::new()
				} else {
					reviewed.clone()
				};
				rows.push(Listed::File {
					name: workspace.display_path(&entry.path),
					joint: source.pattern.then(|| {
						if place + 1 == source.entries.len() {
							"└"
						} else {
							"├"
						}
					}),
					kept,
					changed: differs.then(|| {
						changed += 1;
						changed - 1
					}),
					detail,
				});
			}
		}
		rows
	}

	/// Opens the box that lists what this session recorded, where `u` takes
	/// the newest answer back.
	pub(super) fn open_log(&mut self) {
		if self.session.steps().is_empty() {
			self.notice = Some(
				"Nothing recorded in this session stands, so there is nothing to take back."
					.to_owned(),
			);
		} else {
			self.open_box(Overlay::Log(None));
		}
	}

	/// The answers this session recorded that still stand, newest first: when
	/// each was recorded, in the time zone of its project, and what it covers.
	pub(in super::super) fn log(&self) -> Vec<(String, String)> {
		let workspace = self.workspace();
		self
			.session
			.steps()
			.iter()
			.rev()
			.map(|step| {
				let label = match step.reviews.as_slice() {
					[(id, reread)] => {
						let mut label = id.display(workspace);
						if *reread {
							label.push_str(" (reread)");
						}
						if let Some(sources) = step.sources {
							let _ = write!(
								label,
								" · {} alone",
								describe::count(sources, "source", "sources")
							);
						}
						label
					}
					reviews => format!(
						"{}: {}",
						describe::count(reviews.len(), "document", "documents"),
						reviews
							.iter()
							.map(|(id, _)| id.display(workspace))
							.collect::<Vec<_>>()
							.join(", ")
					),
				};

				// Documents of projects in different zones share no local time.
				let mut zones = step
					.reviews
					.iter()
					.map(|(id, _)| self.session.state.time_zone(&id.project));
				let first = zones.next().unwrap_or_default();
				let zone = if zones.all(|zone| zone == first) {
					first
				} else {
					TimeZone::utc()
				};
				(zone.display_time(step.at), label)
			})
			.collect()
	}

	/// Opens the box with the commits that changed the selected source since
	/// its review, when a source is selected. A failure to read them is
	/// reported, and ends nothing.
	pub(super) fn show_history(&mut self) {
		// A history is that of a source: elsewhere the key only says so.
		if self.focus() != Focus::Sources {
			let files = self.shown.as_ref().map_or(0, |shown| shown.files().len());
			let on_document =
				matches!(self.sidebar.cursor, Cursor::Open(_) | Cursor::Other(_));
			self.notice = Some(
				if on_document && files == 0 {
					"This document has no changed source, so there is no history to list."
				} else {
					"A history is that of a source: select a changed source first, then press h."
				}
				.to_owned(),
			);
			return;
		}
		match self.past() {
			Ok(Some(past)) => self.open_box(Overlay::History(past, 0)),
			Ok(None) => {
				self.notice = Some(
					"This document has no changed source whose history could be listed."
						.to_owned(),
				);
			}
			Err(failure) => self.notice = Some(failure.message),
		}
	}

	/// The history of the selected changed file: the commits from the one
	/// where it came to differ from its review, as the evaluation dated it,
	/// or its latest commits when that commit is not known or the file was
	/// never reviewed.
	fn past(&self) -> Result<Option<Past>, Failure> {
		let Some(shown) = &self.shown else {
			return Ok(None);
		};
		let Some(compared) = shown.comparison() else {
			return Ok(None);
		};
		let Some((source, entry)) = compared
			.diff
			.sources
			.iter()
			.flat_map(|source| {
				source
					.entries
					.iter()
					.filter(|entry| entry.is_changed())
					.map(move |entry| (source, entry))
			})
			.nth(self.file)
		else {
			return Ok(None);
		};
		let report =
			self
				.session
				.state
				.documents
				.get(&shown.id)
				.and_then(|document| {
					document
						.reports
						.iter()
						.find(|report| report.path == entry.path)
				});

		// A pattern's review says nothing of a file that it matches since, and
		// the clock of such a file runs from its declaration, not a review.
		let never_reviewed = matches!(entry.baseline, Baseline::Unattested);
		let timing = report
			.map(|report| &report.timing)
			.filter(|_| !never_reviewed);
		let reviewed = source
			.reviewed
			.as_ref()
			.map(|review| self.review_instant(&shown.id, review));
		let (since, head) = match (timing, reviewed) {
			_ if never_reviewed => (
				None,
				"It was never reviewed: its latest commits.".to_owned(),
			),
			(Some(Timing::Started(clock)), Some(at)) => (
				Some(&clock.start.commit),
				format!("The commits since its review of {at}."),
			),
			(Some(Timing::Started(clock)), None) => (
				Some(&clock.start.commit),
				"The commits that changed it since it came to need review.".to_owned(),
			),
			(Some(Timing::NotStarted(_)), _) => (
				None,
				"No commit has changed it since its review.".to_owned(),
			),
			(Some(Timing::Unknown), _) => (
				None,
				"Its reviewed version is missing from first-parent history. Showing latest commits."
					.to_owned(),
			),
			_ => (None, "Showing latest commits.".to_owned()),
		};
		let listed = if matches!(timing, Some(Timing::NotStarted(_))) {
			source_sentry_git::PathCommits::default()
		} else {
			self
				.workspace()
				.repository
				.source_commits(
					&entry.path,
					report.map_or(&[], |report| report.history.as_slice()),
					since,
					PAST,
				)
				.map_err(|error| Failure::backend_in(self.workspace(), &error))?
		};
		let uncommitted = self.is_uncommitted(&entry.path, &entry.current)?;

		Ok(Some(Past {
			path: self.workspace().display_path(&entry.path),
			head,
			zone: self.session.state.time_zone(&shown.id.project),
			uncommitted,
			commits: listed.commits,
			more: listed.more,
		}))
	}

	/// Whether the working tree changes the source at `path` further than the
	/// newest commit does.
	fn is_uncommitted(
		&self,
		path: &RepoPath,
		current: &Current,
	) -> Result<bool, Failure> {
		let repository = &self.workspace().repository;
		let failed = |error| Failure::backend_in(self.workspace(), &error);
		let Some(tip) = repository.head().map_err(failed)? else {
			return Ok(true);
		};

		let committed = repository
			.blobs_at(&tip, std::slice::from_ref(path))
			.map_err(failed)?
			.pop()
			.flatten();
		let now = match current {
			Current::Present { oid, .. } => Some(oid),
			Current::Missing => None,
		};

		Ok(committed.as_ref() != now)
	}

	/// Opens the box with the whole name of the document on display.
	pub(super) fn show_name(&mut self) {
		let overlay = self
			.shown
			.as_ref()
			.map(|shown| Overlay::Name(shown.name.clone()));
		if let Some(overlay) = overlay {
			self.open_box(overlay);
		}
	}

	/// Opens the box with the selected source's whole path.
	pub(super) fn show_path(&mut self) {
		let overlay = self
			.shown
			.as_ref()
			.and_then(|shown| shown.files().get(self.file))
			.map(|file| Overlay::Path(file.entry.path.clone()));
		if let Some(overlay) = overlay {
			self.open_box(overlay);
		}
	}

	/// Opens `overlay`, with its content scrolled to its top. It takes the
	/// place of a held answer.
	pub(super) fn open_box(&mut self, overlay: Overlay) {
		self.mode = Mode::Boxed(Open::new(overlay));
	}

	/// Handles a key while a box is open. The box arrives closed: the keys
	/// that keep it open put it back with its scroll, and every other key
	/// leaves it closed.
	pub(super) fn overlay_key(
		&mut self,
		mut open: Open,
		key: Key,
	) -> Result<Flow, Failure> {
		if key == Key::Interrupt {
			// A paused batch stays, so that the end of the session can report
			// its failures.
			if matches!(open.overlay, Overlay::DocumentChanged(..)) {
				self.mode = Mode::Boxed(open);
			}
			return Ok(Flow::Quit);
		}
		if let Overlay::DocumentChanged(id, answer) = open.overlay {
			return self.resolve_text_change(
				&id,
				*answer,
				matches!(key, Key::Char('y' | 'Y')),
			);
		}
		let scrolls = open.scrolls();
		let page = open.page();

		match (&mut open.overlay, key) {
			(Overlay::All(batch), Key::Char('y' | 'Y' | 'i' | 'I')) => {
				// `i` includes the documents not due yet. When nothing the key
				// would take is due, the box stays; only `i` or `r` changes that.
				let later = matches!(key, Key::Char('i' | 'I'));
				if batch.counts(later, batch.with_rereads).0 > 0 {
					let chosen = batch.chosen(later, batch.with_rereads);
					return self.record_all(chosen, later);
				}
			}
			// Includes the documents that can only be recorded by a reread,
			// or leaves them out again.
			(Overlay::All(batch), Key::Char('r' | 'R')) => {
				if !batch.rereads.is_empty() {
					batch.with_rereads = !batch.with_rereads;
				}
			}
			(Overlay::Picked(comparisons, _, reread), Key::Char('y' | 'Y')) => {
				let reread = *reread;
				let chosen = std::mem::take(comparisons)
					.into_iter()
					.map(|(id, compared)| (id, compared, reread))
					.collect();
				return self.record_all(chosen, true);
			}
			(Overlay::Reviewer(name), Key::Char(character)) => name.push(character),
			(Overlay::Reviewer(name), Key::Backspace) => {
				name.pop();
			}
			(Overlay::Reviewer(name), Key::Enter) => {
				let name = std::mem::take(name);
				self.set_reviewer(name.trim())?;
				return Ok(Flow::Stay);
			}
			(Overlay::Sources(at), Key::Enter) => {
				// On a changed file, Enter goes to it; elsewhere the list stays.
				if let Some(file) =
					self.every_source().get(*at).and_then(Listed::changed)
				{
					self.select_file(file);
					return Ok(Flow::Stay);
				}
			}
			(
				Overlay::Sources(at),
				Key::Up | Key::Down | Key::PageUp | Key::PageDown,
			) => {
				let last = self.every_source().len().saturating_sub(1);
				*at = moved(*at, key, last);
			}
			(
				Overlay::History(past, at),
				Key::Up | Key::Down | Key::PageUp | Key::PageDown,
			) => {
				*at = moved(*at, key, past.rows().saturating_sub(1));
			}
			// A box that scrolls inside itself keeps these keys to scroll, and
			// never closes on them.
			(_, Key::Up | Key::Down | Key::PageUp | Key::PageDown) if scrolls => {
				match key {
					Key::Up => open.scroll_by(false, 1),
					Key::Down => open.scroll_by(true, 1),
					Key::PageUp => open.scroll_by(false, page),
					_ => open.scroll_by(true, page),
				}
			}
			(Overlay::Log(_), Key::Char('u' | 'U')) => {
				self.undo()?;
				return Ok(Flow::Stay);
			}
			(Overlay::Contexts(at), Key::Up) => *at = at.saturating_sub(1),
			(Overlay::Contexts(at), Key::Down) => {
				let last = self.contexts().len().saturating_sub(1);
				*at = (*at + 1).min(last);
			}
			(Overlay::Contexts(at), Key::Enter) => {
				if let Some(context) =
					self.contexts().get(*at).map(|name| (*name).to_owned())
				{
					self.session.set_context(&context)?;
					self.cache.clear();
					self.rebuild()?;
					self.select(self.sidebar.first());
					self.sidebar.cursor = Cursor::Header(Field::Context);
				}
				return Ok(Flow::Stay);
			}
			// Any other key closes the box.
			_ => return Ok(Flow::Stay),
		}

		self.mode = Mode::Boxed(open);
		Ok(Flow::Stay)
	}

	/// Uses `name` for the reviews recorded from now on, and remembers it
	/// for the repository in git's configuration. An empty name forgets the
	/// remembered one and returns to git's own. A name that a review could
	/// not be recorded under is refused before anything is remembered or
	/// adopted, with the reason a review would give.
	fn set_reviewer(&mut self, name: &str) -> Result<(), Failure> {
		if !name.is_empty()
			&& let Err(failure) = check_reviewer(self.workspace(), Some(name))
		{
			self.notice = Some(failure.message);
			return Ok(());
		}
		let repository = &self.workspace().repository;
		let remembered =
			repository.remember_reviewer((!name.is_empty()).then_some(name));
		self.session.reviewer = if name.is_empty() {
			crate::commands::default_reviewer(repository)
				.map_err(|error| Failure::backend_in(self.workspace(), &error))?
		} else {
			Some(name.to_owned())
		};
		let recorded = self.session.reviewer.as_deref().unwrap_or("nobody");
		self.notice = Some(match remembered {
			Ok(()) if self.reviewer_refusal().is_some() => format!(
				"The remembered name is forgotten. {}",
				self.unusable_reviewer()
			),
			Ok(()) if name.is_empty() => format!(
				"The remembered name is forgotten; reviews are recorded as {recorded}, as git's configuration gives it."
			),
			Ok(()) => format!(
				"Reviews are recorded as {recorded}, in this session and later ones."
			),
			Err(error) => format!(
				"Reviews are recorded as {recorded} in this session; the name could not be remembered: {}",
				Failure::backend_in(self.workspace(), &error).message
			),
		});
		Ok(())
	}

	/// Why no review can be recorded under the session's reviewer, when the
	/// name that git's configuration gives is one that `attest` refuses.
	pub(super) fn reviewer_refusal(&self) -> Option<Failure> {
		check_reviewer(self.workspace(), self.session.reviewer.as_deref()).err()
	}

	/// The notice that the session's reviewer must be changed before a review
	/// can be recorded.
	pub(super) fn unusable_reviewer(&self) -> String {
		format!(
			"Change the reviewer in the header: no review can be recorded as {}.",
			self.session.reviewer.as_deref().unwrap_or("nobody")
		)
	}

	/// Opens a box with the reason when no review can be recorded under the
	/// session's reviewer, and says whether it did.
	pub(super) fn refuses_reviewer(&mut self) -> bool {
		let Some(failure) = self.reviewer_refusal() else {
			return false;
		};
		self.open_box(Overlay::NotRecorded(format!(
			"{}\nChange the reviewer in the header, above the first document, then answer again.",
			failure.message
		)));
		true
	}
}
