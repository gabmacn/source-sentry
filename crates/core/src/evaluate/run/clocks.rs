//! Batching clock questions, and turning answers into timings with deadlines.
//!
//! Every drift question, including a deleted pattern member's, goes into one
//! [`drifts`] call, and every new obligation or completion into one
//! [`starts`] call, so the whole evaluation walks the first-parent history
//! at most twice.

use std::collections::BTreeMap;

use jiff::Timestamp;

use super::history::{Query, SourceDrift, drifts, starts};
use super::model::{StartedClock, Timing};
use super::scopes::{DeadlineFields, deadline_diagnostic};
use crate::claims::{Claim, Diagnostic, DiagnosticKind, Location};
use crate::evaluate::clock::{
	ClockError, ClockStart, Drift, ObligationStart, SourceQuery,
};
use crate::evaluate::schedule::{Deadline, EffectiveSchedule, TimeZone};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::DocumentId;
use crate::ports::{
	BackendError, BackendErrorKind, History, ObjectId, RepoPath, Revision,
};

/// Where a question's answer will be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
	/// The answer to a drift question.
	Drift { position: usize, obligation: usize },
	/// The answer to a new obligation or completion question.
	Start(usize),
}

/// The questions gathered so far.
#[derive(Debug, Default)]
pub(super) struct Requests {
	drift: Vec<SourceQuery>,
	/// An obligation slot for each drift question. Its predicate supplies
	/// the lineage and, for narrowed patterns, the membership to date.
	drift_obligations: Vec<usize>,
	/// Each drift question's position, by path and attested oid. The current
	/// state follows from the path, which the snapshot either has or lacks,
	/// and so does the lineage, which the evaluated inventory gives the path.
	drift_positions: BTreeMap<(RepoPath, ObjectId), usize>,
	starts: Vec<(Query, Option<usize>)>,
}

impl Requests {
	/// Asks when the source at `path`, attested at `attested` and now at
	/// `current`, or absent when `current` is `None`, drifted. The
	/// obligation supplies any rename lineage and limits the start of
	/// dated drift to the lifetime of the obligation.
	pub(super) fn drift(
		&mut self,
		path: &RepoPath,
		attested: &ObjectId,
		current: Option<&ObjectId>,
		obligation: Query,
	) -> Slot {
		let slot = self.starts.len();
		let mut new_drift = || {
			let position = self.drift.len();
			self.drift.push(SourceQuery {
				path: path.clone(),
				attested: attested.clone(),
				current: current.cloned(),
			});
			self.drift_obligations.push(slot);
			position
		};
		let position = if obligation.condition.is_excluded_member() {
			// A separate citation can still match this path and must date
			// actual file edits independently of the pattern exclusion.
			new_drift()
		} else {
			let key = (path.clone(), attested.clone());
			*self.drift_positions.entry(key).or_insert_with(new_drift)
		};
		self.starts.push((obligation, Some(position)));
		Slot::Drift {
			position,
			obligation: slot,
		}
	}

	/// Asks when `query`'s condition started to hold.
	pub(super) fn start(&mut self, query: Query) -> Slot {
		self.starts.push((query, None));
		Slot::Start(self.starts.len() - 1)
	}

	/// Answers every question. Every slot these requests handed out has an
	/// answer in the result.
	///
	/// # Errors
	///
	/// Fails when the backend fails or a required object is missing.
	pub(super) fn answer<H: History>(
		&self,
		history: &H,
		revision: &Revision,
		at: Timestamp,
	) -> Result<Answers, BackendError> {
		let drift = drifts(
			history,
			revision,
			at,
			&self.drift,
			self
				.drift_obligations
				.iter()
				.map(|&slot| self.starts.get(slot).map(|(query, _)| query)),
		)?;
		let questions: Vec<_> = self
			.starts
			.iter()
			.enumerate()
			.filter_map(|(slot, (query, position))| {
				let cutoff = match position {
					None => None,
					Some(position) => match drift.get(*position) {
						Some(SourceDrift {
							timing: Ok(Drift::Started(start)),
							..
						}) => Some(&start.commit),
						_ => return None,
					},
				};
				Some((slot, query, cutoff))
			})
			.collect();
		let searched = starts(
			history,
			revision,
			at,
			questions.iter().map(|&(_, query, cutoff)| (query, cutoff)),
		)?;
		// Both functions promise one answer per question; this keeps a broken
		// promise from surfacing later as a missing answer.
		if drift.len() != self.drift.len() || searched.len() != questions.len() {
			return Err(BackendError::new(
				BackendErrorKind::Git,
				"the history walk answered a different number of clock questions \
				 than were asked",
			));
		}
		let mut starts = vec![Ok(ObligationStart::NotStarted); self.starts.len()];
		for ((slot, _, _), outcome) in questions.into_iter().zip(searched) {
			starts[slot] = outcome;
		}
		Ok(Answers { drift, starts })
	}
}

/// Every question's answer.
#[derive(Debug, Default)]
pub(super) struct Answers {
	drift: Vec<SourceDrift>,
	starts: Vec<Result<ObligationStart, ClockError>>,
}

/// One answer, whichever question asked it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Answer<'a> {
	/// The source matches its attestation; no clock runs.
	Fresh,
	/// The clock started here.
	Started(&'a ClockStart),
	/// The obligation or drift exists only in the working tree.
	NotStarted,
	/// The attested oid never appears in the history.
	Unknown,
	/// The clock could not be dated.
	Failed(&'a ClockError),
}

impl Answers {
	/// Paths the drift clock followed for a renamed source.
	pub(super) fn source_history(
		&self,
		slot: Slot,
	) -> &[super::HistoricalSourcePath] {
		match slot {
			Slot::Drift { position, .. } => {
				self.drift.get(position).map_or(&[], |source| &source.paths)
			}
			Slot::Start(_) => &[],
		}
	}

	/// The answer in `slot`, which must come from the [`Requests`] that
	/// produced these answers.
	pub(super) fn get(&self, slot: Slot) -> Answer<'_> {
		#[expect(
			clippy::expect_used,
			reason = "every slot comes from the requests that `Requests::answer` \
			          answered, and it checks that each question has its answer"
		)]
		match slot {
			Slot::Drift {
				position,
				obligation,
			} => {
				match self
					.drift
					.get(position)
					.map(|source| &source.timing)
					.expect("a drift answer per question")
				{
					Ok(Drift::Fresh) => Answer::Fresh,
					Ok(Drift::Started(_)) => self.get(Slot::Start(obligation)),
					Ok(Drift::NotStarted) => Answer::NotStarted,
					Ok(Drift::TimingUnknown) => Answer::Unknown,
					Err(error) => Answer::Failed(error),
				}
			}
			Slot::Start(position) => {
				match self
					.starts
					.get(position)
					.expect("a start answer per question")
				{
					Ok(ObligationStart::Started(start)) => Answer::Started(start),
					Ok(ObligationStart::NotStarted) => Answer::NotStarted,
					Err(error) => Answer::Failed(error),
				}
			}
		}
	}
}

/// What a clock's diagnostics need to know about the subject it belongs to.
pub(super) struct ClockContext<'a> {
	/// The subject's schedule, or `None` when it is invalid.
	pub(super) schedule: Option<&'a EffectiveSchedule>,
	/// The time zone, or `None` when it is invalid.
	pub(super) zone: Option<&'a TimeZone>,
	/// The subject's settings, whose grace or cadence origin a deadline error
	/// names.
	pub(super) settings: &'a EffectiveSettings,
	/// The declaration the clocks belong to, with its written field lines.
	pub(super) claim: &'a Claim,
	/// The instant of evaluation.
	pub(super) at: Timestamp,
}

impl ClockContext<'_> {
	/// The timing of an answer, with its deadline. A clock that could not be
	/// dated is reported at `location`, as the clock of `what`.
	pub(super) fn timing(
		&self,
		answer: Answer<'_>,
		location: &Location,
		what: &str,
		diagnostics: &mut Vec<Diagnostic>,
	) -> Timing {
		match answer {
			Answer::Fresh => Timing::Idle,
			Answer::NotStarted => {
				Timing::NotStarted(self.deadline(self.at, diagnostics).map(
					|deadline| Deadline {
						provisional: true,
						..deadline
					},
				))
			}
			Answer::Unknown => Timing::Unknown,
			Answer::Started(start) => Timing::Started(StartedClock {
				start: start.clone(),
				deadline: self
					.deadline(start.timestamp, diagnostics)
					.map(|deadline| self.clamped(start.timestamp, deadline)),
			}),
			Answer::Failed(error) => {
				diagnostics.push(clock_diagnostic(
					error,
					location.clone(),
					&self.claim.document,
					what,
					self.zone,
				));
				Timing::Failed
			}
		}
	}

	/// `deadline`, whose clock started at `start`, with the instant it is due
	/// computed as if the clock had started no later than the instant of
	/// evaluation. A clock dated in the future, within the tolerance that
	/// lets it be used, would otherwise make a change due later than it
	/// landed. When it is overdue does not change.
	fn clamped(&self, start: Timestamp, deadline: Deadline) -> Deadline {
		if start <= self.at {
			return deadline;
		}
		// The deadline from `start` was computable, so an error here can only
		// come from the calendar's edge; it keeps the deadline as it is
		// rather than reporting the schedule twice.
		match self.deadline(self.at, &mut Vec::new()) {
			Some(now) => Deadline {
				due_from: now.due_from.min(deadline.due_from),
				..deadline
			},
			None => deadline,
		}
	}

	/// The deadline of a clock that started at `start`, or
	/// `None` when the schedule or the time zone is invalid, or the deadline
	/// cannot be computed, which is reported.
	fn deadline(
		&self,
		start: Timestamp,
		diagnostics: &mut Vec<Diagnostic>,
	) -> Option<Deadline> {
		let (schedule, zone) = (self.schedule?, self.zone?);
		match schedule.deadline(start, zone) {
			Ok(deadline) => Some(deadline),
			Err(error) => {
				let without_grace = || {
					let cadence = schedule.cadence.clone();
					EffectiveSchedule { grace: 0, cadence }.deadline(start, zone)
				};
				diagnostics.push(deadline_diagnostic(
					&error,
					self.settings,
					&DeadlineFields::default(),
					Some(self.claim),
					zone,
					without_grace,
				));
				None
			}
		}
	}
}

/// The diagnostic for a clock that could not be dated: an operational error.
/// How to fetch a missing history is left to the caller, which knows from
/// where its commands run. Instants are shown in `zone`, or in UTC when it is
/// invalid.
pub(super) fn clock_diagnostic(
	error: &ClockError,
	location: Location,
	document: &DocumentId,
	what: &str,
	zone: Option<&TimeZone>,
) -> Diagnostic {
	let (kind, message) = match error {
		ClockError::Shallow(shallow) => (
			DiagnosticKind::ShallowHistory,
			format!("the clock of {what} cannot be dated: {shallow}"),
		),
		ClockError::FutureDated(future) => (
			DiagnosticKind::FutureDated,
			format!(
				"the clock of {what} cannot be dated: {}",
				future.display_in(zone.unwrap_or(&TimeZone::utc()))
			),
		),
	};
	Diagnostic::new(kind, location, message).about(document.clone())
}
