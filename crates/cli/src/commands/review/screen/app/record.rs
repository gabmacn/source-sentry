//! Answers: holding one, recording it for one document or several, and
//! taking it back.

use std::fmt::Write as _;

use source_sentry_core::model::DocumentId;
use source_sentry_core::mutate::{DocumentDiff, Selection};
use source_sentry_core::review;

use super::super::super::session::{CHANGED, Undone, Written};
use super::super::super::state::{Key as Id, Named as _};
use super::{App, Cursor, Flow, Mode, Overlay};
use crate::describe;
use crate::exit::Failure;

/// How a batch of writes ended.
enum Batched {
	/// Every write it took was made.
	Whole,
	/// A source changed after the confirmation, which stopped it.
	Changed,
	/// A write failed, which stopped it and ends the session.
	Failed(Failure),
}

impl App<'_> {
	/// Takes back the newest answer of the session, from the box that lists
	/// them. The box stays while another answer stands, and says what was
	/// done; a refusal closes it, so that it is read.
	pub(super) fn undo(&mut self) -> Result<(), Failure> {
		let said = match self.session.undo()? {
			Undone::Nothing => return Ok(()),
			Undone::Changed(path) => {
				self.notice = Some(format!(
					"{path} is no longer as that answer left it, so the answer was not taken back."
				));
				return Ok(());
			}
			Undone::Interleaved(path) => {
				self.notice = Some(format!(
					"Another program changed {path} while that answer was being written, so the answer was not taken back."
				));
				return Ok(());
			}
			Undone::Withdrawn(reviews) => {
				for (id, _) in &reviews {
					self.cache.remove(id);
				}
				self.rebuild()?;
				let said = match reviews.as_slice() {
					[(id, _)] => {
						format!("Took back the review of {}.", id.display(self.workspace()))
					}
					_ => format!(
						"Took back {}.",
						describe::count(reviews.len(), "review", "reviews")
					),
				};
				// The cursor goes to what returned, so that it is in sight.
				if let Some((id, _)) = reviews.first() {
					self.return_to(id);
				}
				said
			}
		};
		if self.session.steps().is_empty() {
			self.notice = Some(said);
		} else {
			// The list returns to its top, where the newest answer that still
			// stands is now.
			self.open_box(Overlay::Log(Some(said)));
		}
		Ok(())
	}

	/// Holds an answer until Enter confirms it, when the document can take
	/// that answer. A plain yes to the whole document holds a reread when
	/// its reread is due and none of its sources changed, since nothing else
	/// is left to confirm, and when it has no sources, since it takes no
	/// other review; its question then says so.
	pub(super) fn arm(&mut self, reread: bool) {
		// Several documents are confirmed in a box that lists them.
		if !self.picks.documents.is_empty() {
			self.ask_picked(reread);
			return;
		}
		let Some(shown) = &self.shown else {
			return;
		};
		let Some(compared) = shown.diff() else {
			self.notice = Some(
				if shown.is_sealed() {
					"A sealed record cannot be reviewed again."
				} else {
					"This document could not be compared, so it cannot be recorded."
				}
				.to_owned(),
			);
			return;
		};
		if !reread && !shown.pending() {
			self.notice = Some(
				"Nothing changed since the last review; r records a reread.".to_owned(),
			);
		} else {
			// A document without sources takes no other review, so its
			// question names the reread it records.
			let rereads = self.picks.sources.is_empty()
				&& review::reread_only(
					self
						.session
						.state
						.documents
						.get(&shown.id)
						.map(AsRef::as_ref),
					compared,
				)
				.is_some();
			self.mode = Mode::Held(reread || rereads);
		}
	}

	/// Records the answer for the document on display, then moves on. With
	/// sources picked, the review covers those alone, as `attest --source`
	/// does. Either way it is bound to the comparison on display, so that a
	/// source changed since is refused rather than recorded unseen.
	pub(super) fn record(&mut self, reread: bool) -> Result<(), Failure> {
		let Some((id, whole)) = self.shown.as_ref().and_then(|shown| {
			shown
				.diff()
				.cloned()
				.map(|compared| (shown.id.clone(), compared))
		}) else {
			return Ok(());
		};
		let selection = self.selection();
		let compared = match &selection {
			None => whole,
			Some(_) => review::narrowed(&whole, &self.picks.sources),
		};
		let covered = selection.as_ref().map(|_| self.picks.sources.len());
		let written = self.session.write_selected(
			&id,
			&compared,
			selection.as_ref().unwrap_or(&Selection::All),
			reread,
		)?;
		self.cache.remove(&id);
		match written {
			Written::Changed => {
				self.rebuild()?;
				self.return_to(&id);
				self.notice = Some(CHANGED.to_owned());
			}
			Written::Recorded(reread) => {
				let mut notice = self.session.recorded_notice(&compared, reread);
				if let Some(covered) = covered {
					let _ = write!(
						notice,
						" It covers {} alone.",
						describe::count(covered, "picked source", "picked sources")
					);
				}
				self.session.settle(
					&id,
					&compared,
					selection.as_ref().unwrap_or(&Selection::All),
				)?;
				let was = self.sidebar.cursor;
				self.rebuild()?;
				self.after(&id, was);
				self.notice = Some(notice);
			}
		}
		Ok(())
	}

	/// Moves on after a review of `id`: to the next document that needs
	/// review, or back to `id` when it was read from the other documents.
	fn after(&mut self, id: &Id, was: Cursor) {
		match was {
			Cursor::Open(index) if !self.sidebar.open.contains(id) => {
				let next = if self.sidebar.open.is_empty() {
					Cursor::None
				} else {
					Cursor::Open(index.min(self.sidebar.open.len() - 1))
				};
				self.select(next);
			}
			_ => self.return_to(id),
		}
	}

	/// Opens the confirmation for recording every document that needs
	/// review, with the comparisons of the latest evaluation, which the
	/// screen has mostly read already. It records the due documents, those
	/// not due yet only on request, and those that can only be recorded by
	/// a reread only when the reviewer includes them with `r`, which says
	/// that each is then recorded as reread. Each write checks its comparison
	/// against the working tree again. A document that cannot be compared
	/// cannot be recorded, so it is left out.
	pub(super) fn ask_all(&mut self) {
		if self.sidebar.open.is_empty() {
			self.notice = Some("Nothing needs review.".to_owned());
			return;
		}
		let comparisons: Vec<_> = self
			.sidebar
			.open
			.clone()
			.into_iter()
			.filter_map(|id| {
				let compared = self.cached(&id).diff().cloned()?;
				Some((id, compared))
			})
			.collect();
		let batch = self.session.batch(comparisons);
		self.open_box(Overlay::All(batch));
	}

	/// Opens the confirmation for recording the picked documents, in the
	/// sidebar's order. A plain yes needs something to review and records no
	/// reread, so it leaves out a document that needs nothing and one that it
	/// could only record by a reread; a reread takes every live one.
	fn ask_picked(&mut self, reread: bool) {
		let picked: Vec<Id> = self
			.sidebar
			.open
			.iter()
			.chain(self.sidebar.others.iter().map(|other| &other.id))
			.filter(|id| self.picks.documents.contains(*id))
			.cloned()
			.collect();
		let comparisons: Vec<_> = picked
			.into_iter()
			.filter_map(|id| {
				let compared = self.cached(&id).diff().cloned()?;
				self.takes(&id, &compared, reread).then_some((id, compared))
			})
			.collect();
		if comparisons.is_empty() {
			self.notice = Some(
				"None of the picked documents can take that answer; r records a reread."
					.to_owned(),
			);
			return;
		}
		let unseen = self.session.unseen(&comparisons);
		self.open_box(Overlay::Picked(comparisons, unseen, reread));
	}

	/// Whether a document takes an answer given to several at once, by the
	/// latest evaluation and `compared`, the comparison the answer records: a
	/// reread takes every live document, and a plain yes one that needs
	/// review, whether or not it was named when the session started. A plain
	/// yes leaves out a document that it could only record by a reread, one
	/// whose reread is due and none of whose sources changed, as a single
	/// `y` rereads it, or one without sources, since nothing is reread
	/// without the word before the person who confirms it; `r` takes them.
	/// The confirmation lists what this takes, and the batch records what it
	/// still takes when its turn comes.
	fn takes(&self, id: &Id, compared: &DocumentDiff, reread: bool) -> bool {
		review::takes(
			self.session.state.documents.get(id).map(AsRef::as_ref),
			compared,
			reread,
		)
	}

	/// Records every confirmed comparison, each with whether it records a
	/// reread. One that no longer takes the answer, such as one that no
	/// longer needs review after an earlier write, is passed over. A source
	/// that changed since the confirmation stops the batch. A write that
	/// fails stops it too, and ends the session: the reviews written before
	/// it stand, so the failure says how many there were and which document
	/// was not recorded, and [`Flow::Stop`] carries it until the closing has
	/// listed them.
	pub(super) fn record_all(
		&mut self,
		comparisons: Vec<(Id, DocumentDiff, bool)>,
	) -> Result<Flow, Failure> {
		let mut recorded = 0;
		let mut ended = Batched::Whole;
		// One answer records them all, so they are taken back together.
		let from = self.session.steps().len();
		for (id, compared, reread) in comparisons {
			if !self.takes(&id, &compared, reread) {
				continue;
			}
			self.cache.remove(&id);
			match self.session.write(&id, &compared, reread) {
				Ok(Written::Changed) => {
					ended = Batched::Changed;
					break;
				}
				Ok(Written::Recorded(_)) => {
					recorded += 1;
					if let Err(failure) =
						self.session.settle(&id, &compared, &Selection::All)
					{
						ended = Batched::Failed(failure);
						break;
					}
				}
				Err(failure) => {
					ended = Batched::Failed(Failure::new(
						failure.code,
						format!(
							"{} was not recorded: {}",
							id.display(self.workspace()),
							failure.message
						),
					));
					break;
				}
			}
		}
		self.session.join(from);
		self.picks.documents.clear();

		let count = describe::count(recorded, "review", "reviews");
		let notice = match ended {
			Batched::Failed(failure) => {
				return Ok(Flow::Stop(Failure::new(
					failure.code,
					format!("Recorded {count}, then stopped: {}", failure.message),
				)));
			}
			Batched::Changed => format!(
				"Recorded {count}, then stopped: a source changed after the confirmation."
			),
			Batched::Whole => format!("Recorded {count}."),
		};
		self.rebuild()?;
		self.select(self.sidebar.first());
		self.notice = Some(notice);
		Ok(Flow::Stay)
	}

	/// Asks the caller to open the document on display in an editor.
	pub(super) fn edit(&mut self) -> Flow {
		let Some(shown) = &self.shown else {
			return Flow::Stay;
		};
		let refusal = match (&shown.id.document, shown.is_sealed()) {
			(_, true) => "A sealed record must not change.",
			(DocumentId::Remote(_), _) => {
				"A remote document must be edited in its source application."
			}
			(DocumentId::Local(_), false) => {
				return Flow::Edit(shown.id.document.clone());
			}
		};
		self.notice = Some(refusal.to_owned());
		Flow::Stay
	}

	/// Evaluates again once the editor has closed, and reports its failure.
	///
	/// # Errors
	///
	/// Fails when the evaluation fails; the session then ends.
	pub(in super::super) fn edited(
		&mut self,
		result: Result<(), Failure>,
	) -> Result<(), Failure> {
		self.session.refresh()?;
		// The editor may have changed anything, the document's text included.
		self.cache.clear();
		self.rebuild()?;
		if let Some(id) = self.shown.as_ref().map(|shown| shown.id.clone()) {
			self.return_to(&id);
		}
		if let Err(failure) = result {
			self.notice = Some(failure.message);
		}
		Ok(())
	}
}
