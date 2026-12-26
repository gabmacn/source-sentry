//! Answers: holding one, recording it for one document or several, and
//! taking it back.

use std::collections::VecDeque;
use std::fmt::Write as _;

use source_sentry_core::model::DocumentId;
use source_sentry_core::mutate::Selection;
use source_sentry_core::review;

use super::super::super::session::{
	BatchProblems, Comparison, Eligibility, Undone, Written,
};
use super::super::super::state::{Key as Id, Named as _};
use super::{App, Cursor, Flow, Mode, Overlay};
use crate::describe;
use crate::exit::{self, Failure};

/// A confirmed batch, which may pause while the reviewer decides about an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct ConfirmedBatch {
	remaining: VecDeque<(Id, Comparison, bool)>,
	include_later: bool,
	from_step: usize,
	from_review: usize,
	problems: BatchProblems,
}

/// The answer waiting for permission to record despite a change to the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum RecordAnyway {
	/// One answer, including its selected sources when it covers only some.
	Single {
		compared: Comparison,
		selection: Selection,
		reread: bool,
	},
	/// A batch whose next item, the first of those that remain, needs
	/// permission before it can continue.
	Batch(ConfirmedBatch),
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
	/// other review; its question then says so. No answer is held while the
	/// reviewer's name cannot be recorded.
	pub(super) fn arm(&mut self, reread: bool) {
		if self.refuses_reviewer() {
			return;
		}
		// Several documents are confirmed in a box that lists them.
		if !self.picks.documents.is_empty() {
			self.ask_picked(reread);
			return;
		}
		let Some(shown) = &self.shown else {
			return;
		};
		let Some(compared) = shown.comparison() else {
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
					&compared.diff,
				)
				.is_some();
			self.mode = Mode::Held(reread || rereads);
		}
	}

	/// Records the answer for the document on display, then moves on. With
	/// sources picked, the review covers those alone, as `attest --source`
	/// does. Either way it is bound to the comparison on display.
	pub(super) fn record(&mut self, reread: bool) -> Result<(), Failure> {
		let Some((id, mut compared)) = self.shown.as_ref().and_then(|shown| {
			shown
				.comparison()
				.cloned()
				.map(|compared| (shown.id.clone(), compared))
		}) else {
			return Ok(());
		};
		let selection = self.selection();
		if selection.is_some() {
			compared.diff = review::narrowed(&compared.diff, &self.picks.sources);
		}
		self.record_one(id, compared, selection.unwrap_or(Selection::All), reread)
	}

	/// Records the held single answer, or opens the confirmation for edited text.
	fn record_one(
		&mut self,
		id: Id,
		mut compared: Comparison,
		selection: Selection,
		reread: bool,
	) -> Result<(), Failure> {
		let written = self.session.write_selected(
			&id,
			&compared,
			&selection,
			reread,
			Eligibility::Single,
		)?;
		self.cache.remove(&id);
		match written {
			Written::DocumentChanged(current) => {
				compared.text = current;
				self.open_box(Overlay::DocumentChanged(
					id,
					Box::new(RecordAnyway::Single {
						compared,
						selection,
						reread,
					}),
				));
			}
			Written::Changed(message) => {
				self.session.refresh_refused_answer(&id)?;
				self.rebuild()?;
				self.return_to(&id);
				self.notice = Some(message);
			}
			Written::Recorded { .. } | Written::Unchanged => {
				self.session.settle(
					&id,
					&compared.diff,
					&selection,
					Eligibility::Single,
				)?;
				let was = self.sidebar.cursor;
				self.rebuild()?;
				self.after(&id, was);
				self.notice = Some(if let Written::Recorded { reread, .. } = written {
					let mut notice = self.session.recorded_notice(&compared.diff, reread);
					let covered = match &selection {
						Selection::All => None,
						Selection::Sources(names) => Some(names.len()),
						Selection::Declared(specs) => Some(specs.len()),
					};
					if let Some(covered) = covered {
						let _ = write!(
							notice,
							" It covers {} alone.",
							describe::count(covered, "picked source", "picked sources")
						);
					}
					notice
				} else {
					self.session.unchanged_notice(&id)
				});
			}
			Written::Refused(failure) => {
				self.session.refresh_refused_answer(&id)?;
				self.rebuild()?;
				self.return_to(&id);
				let notice = self.session.unrecorded_notice(&id, &failure);
				self.open_box(Overlay::NotRecorded(notice));
			}
			Written::ItemFailed(failure) => return Err(failure),
		}
		Ok(())
	}

	/// Records the frozen answer with the newly approved text, or returns to
	/// the changed document so it can be inspected before answering again.
	pub(super) fn resolve_text_change(
		&mut self,
		id: &Id,
		answer: RecordAnyway,
		record: bool,
	) -> Result<Flow, Failure> {
		if record {
			return match answer {
				RecordAnyway::Batch(batch) => self.continue_batch(batch),
				RecordAnyway::Single {
					compared,
					selection,
					reread,
				} => {
					self.record_one(id.clone(), compared, selection, reread)?;
					Ok(Flow::Stay)
				}
			};
		}
		if let RecordAnyway::Batch(batch) = answer {
			return Ok(self.leave_batch(id, batch));
		}

		self.session.refresh_refused_answer(id)?;
		self.rebuild()?;
		self.return_to(id);
		Ok(Flow::Stay)
	}

	/// Ends the batch that paused at `id`, whose changed text the reviewer
	/// went back to, and names the documents that it did not record.
	fn leave_batch(&mut self, id: &Id, mut batch: ConfirmedBatch) -> Flow {
		self.session.join(batch.from_step);
		self.picks.documents.clear();

		let refreshed = self.session.refresh().and_then(|()| self.rebuild());
		self.add_unrecorded(&mut batch);
		match refreshed {
			Ok(()) => self.return_to(id),
			Err(failure) => batch
				.problems
				.add("Failed to refresh after going back", &failure),
		}

		self.show_batch_result(&batch)
	}

	/// Ends the batch that still waits for an answer about a changed text
	/// when the session ends. Returns the failures that end the session, with
	/// the documents that the batch did not record, or `None` when there are
	/// none: the closing then lists what still needs review, and the session
	/// itself names the documents that the planner refused.
	pub(in super::super) fn abandon_batch(&mut self) -> Option<Failure> {
		let Mode::Boxed(open) = std::mem::replace(&mut self.mode, Mode::Browse)
		else {
			return None;
		};
		let Overlay::DocumentChanged(_, answer) = open.overlay else {
			return None;
		};
		let RecordAnyway::Batch(mut batch) = *answer else {
			return None;
		};
		if !batch.problems.ends_session() {
			return None;
		}

		self.add_unrecorded(&mut batch);
		Some(batch.problems.failure(self.batch_result(&batch)))
	}

	/// Adds to the problems of a paused batch the documents that it did not
	/// record: the one whose text changed, and those after it, except those
	/// that no longer take the answer, which the batch would have passed
	/// over. None of them is a failure, so the exit code stays as it is.
	fn add_unrecorded(&self, batch: &mut ConfirmedBatch) {
		for (place, (id, compared, reread)) in batch.remaining.iter().enumerate() {
			let why = if place == 0 {
				"Its text changed after it was shown."
			} else if self.session.state.tracked.contains(id)
				&& !self.takes(id, compared, *reread)
			{
				continue;
			} else {
				"The batch ended before this document."
			};

			let stage = format!("{} was not recorded", id.display(self.workspace()));
			batch
				.problems
				.add(&stage, &Failure::new(exit::SUCCESS, why));
		}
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
	/// cannot be recorded, so it is left out. Nothing is asked while the
	/// reviewer's name cannot be recorded.
	pub(super) fn ask_all(&mut self) {
		if self.sidebar.open.is_empty() {
			self.notice = Some("Nothing needs review.".to_owned());
			return;
		}
		if self.refuses_reviewer() {
			return;
		}
		let comparisons: Vec<_> = self
			.sidebar
			.open
			.clone()
			.into_iter()
			.filter_map(|id| {
				let compared = self.cached(&id).comparison().cloned()?;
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
				let compared = self.cached(&id).comparison().cloned()?;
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
		let unseen = self.session.unseen_documents(&comparisons);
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
	fn takes(&self, id: &Id, compared: &Comparison, reread: bool) -> bool {
		review::takes(
			self.session.state.documents.get(id).map(AsRef::as_ref),
			&compared.diff,
			reread,
		)
	}

	/// Records the confirmed comparisons that remain eligible, reporting the
	/// affected documents when an item fails. The batch can pause for approval
	/// of a text edit, and its writes still form one answer for undo.
	pub(super) fn record_all(
		&mut self,
		comparisons: Vec<(Id, Comparison, bool)>,
		include_later: bool,
	) -> Result<Flow, Failure> {
		self.continue_batch(ConfirmedBatch {
			remaining: comparisons.into(),
			include_later,
			from_step: self.session.steps().len(),
			from_review: self.session.recorded.len(),
			problems: BatchProblems::default(),
		})
	}

	/// Continues the confirmed batch, pausing if the next item's text changed.
	fn continue_batch(
		&mut self,
		mut batch: ConfirmedBatch,
	) -> Result<Flow, Failure> {
		let eligibility = Eligibility::ScreenBatch {
			include_later: batch.include_later,
		};
		let mut stopped = false;
		while let Some((id, mut compared, reread)) = batch.remaining.pop_front() {
			let name = id.display(self.workspace());
			let stage = format!("{name} was not recorded");
			if let Err(failure) = self.session.check_batch_item(&id, &compared) {
				batch.problems.add(&stage, &failure);
				continue;
			}
			if self.session.state.tracked.contains(&id)
				&& !self.takes(&id, &compared, reread)
			{
				continue;
			}
			self.cache.remove(&id);

			let result = match self.session.write(&id, &compared, reread, eligibility)
			{
				Ok(Written::DocumentChanged(current)) => {
					compared.text = current;
					batch.remaining.push_front((id.clone(), compared, reread));
					self.open_box(Overlay::DocumentChanged(
						id,
						Box::new(RecordAnyway::Batch(batch)),
					));
					return Ok(Flow::Stay);
				}
				Ok(Written::Changed(detail)) => self
					.session
					.refresh_batch_refusal(&id, &compared, detail)
					.map(Some),
				Ok(Written::Refused(failure)) => {
					batch.problems.add_refused(&stage, &failure);
					self.session.refresh_batch().map(|()| None)
				}
				Ok(Written::ItemFailed(failure)) => Ok(Some(failure)),
				Ok(Written::Recorded { .. } | Written::Unchanged) => self
					.session
					.settle(&id, &compared.diff, &Selection::All, eligibility)
					.map(|()| None)
					.map_err(|mut failure| {
						failure.message = format!(
							"Failed to refresh after recording {name}: {}",
							failure.message
						);
						failure
					}),
				Err(mut failure) => {
					failure.message = format!("{stage}: {}", failure.message);
					Err(failure)
				}
			};
			match result {
				Ok(Some(failure)) => batch.problems.add(&stage, &failure),
				Ok(None) => {}
				Err(failure) => {
					batch.problems.add("Batch stopped", &failure);
					stopped = true;
					break;
				}
			}
		}
		self.session.join(batch.from_step);
		self.picks.documents.clear();
		if !stopped {
			batch
				.problems
				.add_deferred(self.session.deferred_batch_errors());
		}
		if !batch.problems.ends_session() {
			self.rebuild()?;
			self.select(self.sidebar.first());
		}
		Ok(self.show_batch_result(&batch))
	}

	/// Reports the batch's successful writes and the reasons for its failures,
	/// and stops the session when one of them calls for it.
	fn show_batch_result(&mut self, batch: &ConfirmedBatch) -> Flow {
		let summary = self.batch_result(batch);
		if batch.problems.is_empty() {
			self.notice = Some(summary);
		} else {
			if batch.problems.ends_session() {
				return Flow::Stop(batch.problems.failure(summary));
			}
			self.open_box(Overlay::BatchProblems(summary));
		}
		Flow::Stay
	}

	/// How many reviews the batch recorded, then each of its problems on a
	/// line of its own.
	fn batch_result(&self, batch: &ConfirmedBatch) -> String {
		let recorded = self.session.recorded.len() - batch.from_review;
		let count = describe::count(recorded, "review", "reviews");
		let mut summary = format!("Recorded {count}.");
		if !batch.problems.is_empty() {
			let _ = write!(summary, "\n{}", batch.problems.details("\n"));
		}
		summary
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
