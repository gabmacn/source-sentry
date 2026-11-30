//! Schedules: grace periods, RRULE cadences, time zones and deadlines.
//!
//! Cadences and reread schedules are validated in [`crate::schedule`], which
//! describes the rules they follow and the search horizon.
//!
//! # Deadlines
//!
//! [`EffectiveSchedule::deadline`] computes when a document becomes due and
//! when it becomes overdue, given the instant its drift started. Every date is a local date
//! in the configured [`TimeZone`]. Let `start_date` be the local date of the
//! start instant, and `g` the grace period in days:
//!
//! - **No cadence, `g = 0`.** The document is due at once: it is due and
//!   overdue from the start instant itself.
//! - **No cadence, `g > 0`.** It is due by the end of the local day
//!   `start_date + g`: due from the first instant of that day, and overdue
//!   from the first instant of the local day after it.
//! - **With a cadence.** The due date `d` is the first occurrence with
//!   `d >= start_date + g`. The document is due from the first instant of `d`
//!   and overdue from the first instant of the local day after `d`. With
//!   `g = 0`, `d` may be `start_date` itself.
//!
//! # Reread deadlines
//!
//! [`reread_deadline`] computes when a document is due to be reread whole,
//! given the instant its count starts: its last reread, or its declaration
//! when it was never reread. Let `base` be the local date of that instant.
//! The due date `d` is the first occurrence of the reread schedule with
//! `d > base`, so a reread on one of the schedule's dates is due again at
//! the next one, and a `dtstart` after `base` is itself the first due date.
//! The document is due from the first instant of `d` and overdue from the
//! first instant of the local day after `d`. Grace does not apply.
//!
//! The first instant of a local day is its midnight. When daylight saving
//! time skips that midnight, it is the first instant after the skipped hour,
//! the moment the clocks jump; when midnight occurs twice, it is the earlier
//! of the two.

mod recurrence;
mod zone;

#[cfg(test)]
mod tests;

use jiff::{Timestamp, civil::Date};

pub use self::{
	recurrence::{HORIZON_DAYS, Recurrence},
	zone::TimeZone,
};
use crate::model::Schedule;
pub(crate) use crate::schedule::add_days;
pub use crate::schedule::{ScheduleError, invalid_rules, written_rules};

/// The schedule that applies to a document once inheritance is resolved.
///
/// The default is a grace period of zero days and no cadence: a document is
/// due as soon as a source changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectiveSchedule {
	/// Whole days a document may lag behind a changed source.
	pub grace: u32,
	/// The validated cadence that due dates fall on, if any.
	pub cadence: Option<Recurrence>,
}

impl EffectiveSchedule {
	/// The effective form of a resolved schedule. A grace period that nothing
	/// set is zero days.
	///
	/// # Errors
	///
	/// Fails when the cadence is invalid; see [`Recurrence::new`].
	pub fn new(schedule: &Schedule) -> Result<Self, ScheduleError> {
		Ok(Self {
			grace: schedule.grace.unwrap_or(0),
			cadence: schedule.cadence.as_set().map(Recurrence::new).transpose()?,
		})
	}

	/// When a document whose drift started at `start` becomes overdue, with
	/// dates read in `zone`. The rules are described in the
	/// [module documentation](self#deadlines).
	///
	/// # Errors
	///
	/// - [`ScheduleError::NoOccurrence`] when the cadence has no occurrence
	///   within [`HORIZON_DAYS`] of the earliest possible due date.
	/// - [`ScheduleError::OutOfRange`] when a date leaves the supported
	///   calendar, for example because of an enormous grace period.
	pub fn deadline(
		&self,
		start: Timestamp,
		zone: &TimeZone,
	) -> Result<Deadline, ScheduleError> {
		if self.grace == 0 && self.cadence.is_none() {
			return Ok(Deadline {
				due: None,
				due_from: start,
				overdue_from: start,
				provisional: false,
				kind: DeadlineKind::Change,
			});
		}
		let earliest = add_days(zone.local_date(start), self.grace)?;
		let due = match &self.cadence {
			Some(cadence) => cadence.next_on_or_after(earliest)?,
			None => earliest,
		};
		day_deadline(due, zone, DeadlineKind::Change)
	}
}

/// When a document whose count started at `base` is due to be reread whole
/// on the reread schedule `reread`, with dates read in `zone`. The rules are
/// described in the [module documentation](self#reread-deadlines).
///
/// # Errors
///
/// - [`ScheduleError::NoOccurrence`] when the reread schedule has no
///   occurrence within [`HORIZON_DAYS`] of the day after `base`.
/// - [`ScheduleError::OutOfRange`] when a date leaves the supported
///   calendar.
pub fn reread_deadline(
	reread: &Recurrence,
	base: Timestamp,
	zone: &TimeZone,
) -> Result<Deadline, ScheduleError> {
	let after = add_days(zone.local_date(base), 1)?;
	let due = reread.next_on_or_after(after)?;
	day_deadline(due, zone, DeadlineKind::Reread)
}

/// The deadline of `kind` that is due on the local day `due`: due from its
/// first instant, and overdue from the first instant of the day after it.
///
/// # Errors
///
/// Fails with [`ScheduleError::OutOfRange`] when the day after `due`, or the
/// first instant of either day, cannot be represented.
fn day_deadline(
	due: Date,
	zone: &TimeZone,
	kind: DeadlineKind,
) -> Result<Deadline, ScheduleError> {
	Ok(Deadline {
		due: Some(due),
		due_from: zone.start_of_day(due)?,
		overdue_from: zone.start_of_day(add_days(due, 1)?)?,
		provisional: false,
		kind,
	})
}

/// What a deadline asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeadlineKind {
	/// A review of a change: a changed source, or a declaration that has
	/// never been reviewed. A series' deadline for its next entry is of this
	/// kind too.
	Change,
	/// A reread of the whole document, on its reread schedule.
	Reread,
}

/// When a document becomes due, and when it becomes overdue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadline {
	/// The last local day on which the document is on time, or `None` when it
	/// is due at once.
	pub due: Option<Date>,
	/// The first instant at which the document is due: the first instant of
	/// `due`, or the drift start when it is due at once.
	pub due_from: Timestamp,
	/// The first instant at which the document is overdue: the first instant of
	/// the local day after `due`, or the drift start when it is due at once.
	pub overdue_from: Timestamp,
	/// Whether the deadline comes from a provisional clock: a change that
	/// exists only in the working tree, dated as if committed at the instant
	/// of evaluation. A provisional deadline decides `due`, never `overdue`.
	/// [`EffectiveSchedule::deadline`] always sets it to `false`.
	pub provisional: bool,
	/// Whether it asks for the review of a change or for a reread.
	pub kind: DeadlineKind,
}

impl Deadline {
	/// Whether the document is due at `at`.
	#[must_use]
	pub fn is_due(&self, at: Timestamp) -> bool {
		at >= self.due_from
	}

	/// Whether the document is overdue at `at`.
	#[must_use]
	pub fn is_overdue(&self, at: Timestamp) -> bool {
		at >= self.overdue_from
	}
}
