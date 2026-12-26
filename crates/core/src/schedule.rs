//! The recurrence rules of schedules: validating a cadence or a reread
//! schedule, the time zones that give an instant its local date, and the error
//! that every schedule computation shares.
//!
//! # Cadences
//!
//! A cadence is an RFC 5545 recurrence rule with a required, date-only
//! DTSTART. [`Recurrence::new`] validates it:
//!
//! - The rule is the value of an RRULE property alone, such as
//!   `FREQ=MONTHLY;INTERVAL=2`, without `RRULE:` or any other property.
//! - It has no time-of-day part: no `BYHOUR`, `BYMINUTE` or `BYSECOND`, and no
//!   `FREQ` of `HOURLY`, `MINUTELY` or `SECONDLY`.
//! - It never ends: no `COUNT` and no `UNTIL`.
//! - It follows the RFC's restrictions on combining rule parts, including
//!   those the recurrence evaluator would otherwise accept.
//! - DTSTART is its first occurrence, because DTSTART is defined as
//!   the first due date.
//! - It has an occurrence within [`HORIZON_DAYS`] of DTSTART.
//!
//! # The search horizon
//!
//! Every search for a next occurrence looks [`HORIZON_DAYS`] days ahead:
//! 146 097 days, exactly 400 Gregorian years. The Gregorian calendar repeats
//! itself, weekdays included, every 400 years, so a rule with `INTERVAL=1`
//! that has no occurrence within that span has none at all. This covers every
//! leap-day rule, such as `FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29`, which skips
//! 2100, 2200 and 2300. A rule with a larger interval can, in theory, leave a
//! gap of more than 400 years between occurrences; a search that crosses such
//! a gap fails with [`ScheduleError::NoOccurrence`].
//!
//! Dates end on 31 December 9999. A search whose horizon reaches past that
//! day and finds no occurrence before it fails with
//! [`ScheduleError::OutOfRange`] rather than
//! [`ScheduleError::NoOccurrence`], because the next occurrence may exist
//! but cannot be represented.

mod recurrence;
mod zone;

use jiff::{Span, civil::Date};

pub use self::{
	recurrence::{HORIZON_DAYS, Recurrence},
	zone::TimeZone,
};

/// Whether a deserialization error's field names a schedule's start date.
pub(crate) fn is_dtstart_field(field: &str) -> bool {
	["schedule.cadence.dtstart", "schedule.reread.dtstart"]
		.iter()
		.any(|suffix| {
			field
				.strip_suffix(suffix)
				.is_some_and(|parent| parent.is_empty() || parent.ends_with('.'))
		})
}
use crate::model::{Cadence, Schedule};

/// Why a schedule, a cadence or a time zone was rejected, or why a date could
/// not be computed.
///
/// Every variant except [`ScheduleError::OutOfRange`] describes a problem in
/// the configured schedule itself. [`ScheduleError::OutOfRange`] means that a
/// computation left the calendar the evaluator supports.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
	/// The name is not an IANA time zone name in the bundled database. Names
	/// are matched exactly, including case, and fixed offsets such as `+01:00`
	/// are not names.
	#[error(
		"`{0}` is not an IANA time zone name, such as `Europe/Madrid`; names are \
		 case-sensitive, and fixed offsets such as `+01:00` are not accepted"
	)]
	UnknownTimeZone(String),
	/// The rule is not a valid RFC 5545 recurrence rule value.
	#[error("`{rule}` is not a valid recurrence rule: {reason}")]
	InvalidRule {
		/// The rule as written.
		rule: String,
		/// What is wrong with it.
		reason: String,
	},
	/// The rule has a time-of-day part, but cadences and reread schedules are
	/// date-only.
	#[error(
		"`{rule}` uses {part}, but cadences and reread schedules are date-only"
	)]
	TimeOfDay {
		/// The rule as written.
		rule: String,
		/// The offending part, such as `BYHOUR` or `FREQ=HOURLY`.
		part: &'static str,
	},
	/// The rule ends, but cadences and reread schedules never do.
	#[error("`{rule}` uses {part}, but cadences and reread schedules never end")]
	Bounded {
		/// The rule as written.
		rule: String,
		/// `COUNT` or `UNTIL`.
		part: &'static str,
	},
	/// The rule is valid RFC 5545, but the recurrence evaluator would compute
	/// different dates from those the RFC defines, so it is rejected rather
	/// than evaluated wrongly.
	#[error("`{rule}` is not supported: {reason}")]
	UnsupportedRule {
		/// The rule as written.
		rule: String,
		/// What is not supported, and how to express it instead.
		reason: String,
	},
	/// The rule has no occurrence within [`HORIZON_DAYS`] of `from`.
	#[error("{}", no_occurrence(rule, from))]
	NoOccurrence {
		/// The rule as written.
		rule: String,
		/// The date the search started from.
		from: Date,
	},
	/// DTSTART is not an occurrence of the rule, so the first due date would be
	/// ambiguous.
	#[error(
		"dtstart {dtstart} is not an occurrence of `{rule}`; set dtstart to the \
		 first due date, such as {first}"
	)]
	DtstartNotOccurrence {
		/// The rule as written.
		rule: String,
		/// The declared DTSTART.
		dtstart: Date,
		/// The rule's first occurrence after DTSTART.
		first: Date,
	},
	/// A date or instant fell outside the supported calendar, the years -9999
	/// to 9999.
	#[error("a date or instant falls outside the supported calendar")]
	OutOfRange,
}

/// The message of [`ScheduleError::NoOccurrence`], with its date as shown.
fn no_occurrence(rule: &str, from: impl std::fmt::Display) -> String {
	format!(
		"`{rule}` has no occurrence within 400 years (146 097 days) from {from}"
	)
}

impl ScheduleError {
	/// The message of an error met while a deadline or a window was computed.
	/// `date` shows a date that the computation reached; one that the
	/// configuration declares is quoted as written.
	pub(crate) fn computed(&self, date: impl FnOnce(Date) -> String) -> String {
		match self {
			Self::NoOccurrence { rule, from } => no_occurrence(rule, date(*from)),
			other => other.to_string(),
		}
	}
}

/// Each recurrence rule that `schedule` writes, by the name of the field
/// that writes it within the schedule: `cadence`, then `reread`.
#[must_use]
pub fn written_rules(schedule: &Schedule) -> Vec<(&'static str, &Cadence)> {
	[("cadence", &schedule.cadence), ("reread", &schedule.reread)]
		.into_iter()
		.filter_map(|(field, setting)| setting.as_set().map(|rule| (field, rule)))
		.collect()
}

/// Validates each recurrence rule that `schedule` writes on its own, so that
/// every invalid one can be reported at its own field. Returns the invalid
/// rules, each with the name of its field, as [`written_rules`] gives it,
/// and why it was rejected; see [`Recurrence::new`].
#[must_use]
pub fn invalid_rules(
	schedule: &Schedule,
) -> Vec<(&'static str, ScheduleError)> {
	written_rules(schedule)
		.into_iter()
		.filter_map(|(field, rule)| {
			Recurrence::new(rule).err().map(|error| (field, error))
		})
		.collect()
}

/// `date` plus `days` whole days.
///
/// # Errors
///
/// Fails with [`ScheduleError::OutOfRange`] when the result is not a
/// representable date.
pub(crate) fn add_days(date: Date, days: u32) -> Result<Date, ScheduleError> {
	Span::new()
		.try_days(i64::from(days))
		.and_then(|span| date.checked_add(span))
		.map_err(|_| ScheduleError::OutOfRange)
}
