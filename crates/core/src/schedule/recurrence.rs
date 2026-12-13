//! Cadences: date-only RFC 5545 recurrence rules with a required DTSTART.
//!
//! Rules are expanded by the `rrule` crate. Because cadences are date-only,
//! each rule is expanded from DTSTART at midnight UTC, and only the dates of
//! its occurrences are used; the configured time zone applies afterwards,
//! when dates become instants.
//!
//! A recurrence and its clones share one expansion, which grows as searches
//! need it. Each search replays the occurrences already found, in the order
//! the evaluator yielded them, before it asks the evaluator for more, so it
//! sees exactly the dates a new expansion from DTSTART would yield, without
//! computing them again.
//!
//! `rrule` works in `chrono`'s types, so this module is the only one that
//! uses `chrono`: DTSTART is converted on the way in, and each occurrence on
//! the way out. Everything else, including this module's interface, uses
//! `jiff`.

#[cfg(test)]
mod tests;
mod week_numbers;

use std::fmt;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};

use chrono::{Datelike as _, NaiveDate, NaiveTime, TimeZone as _};
use jiff::civil::Date;
use rrule::{
	Frequency, NWeekday, RRule, RRuleSet, RRuleSetIter, Tz, Unvalidated,
};

use self::week_numbers::{WeekNumberDates, WeekNumbers, candidate_rule};
use super::{ScheduleError, add_days};
use crate::model::Cadence;

/// How far ahead, in days, a search for an occurrence looks: 146 097 days,
/// exactly 400 Gregorian years, the period after which the calendar and its
/// weekdays repeat. See the [module documentation](super#the-search-horizon).
pub const HORIZON_DAYS: u32 = 146_097;

/// A validated cadence: a date-only recurrence rule and its DTSTART, which is
/// the first occurrence.
///
/// Occurrences are dates. The first is DTSTART, and none falls before it.
///
/// Clones share the occurrences found so far; two recurrences are equal when
/// their DTSTART and rule are.
#[derive(Clone)]
pub struct Recurrence {
	dtstart: Date,
	rule: String,
	set: RRuleSet,
	week_numbers: Option<WeekNumbers>,
	expansion: Arc<Mutex<Expansion>>,
}

impl PartialEq for Recurrence {
	fn eq(&self, other: &Self) -> bool {
		self.dtstart == other.dtstart
			&& self.rule == other.rule
			&& self.set == other.set
			&& self.week_numbers == other.week_numbers
	}
}

impl Eq for Recurrence {}

#[expect(
	clippy::missing_fields_in_debug,
	reason = "the expansion only saves work; printing it would make equal \
	          recurrences print differently"
)]
impl fmt::Debug for Recurrence {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter
			.debug_struct("Recurrence")
			.field("dtstart", &self.dtstart)
			.field("rule", &self.rule)
			.field("set", &self.set)
			.field("week_numbers", &self.week_numbers)
			.finish()
	}
}

/// The rule's occurrences from DTSTART, expanded as far as searches have
/// needed.
struct Expansion {
	/// Every occurrence the evaluator has yielded, in the order it yielded
	/// them.
	found: Vec<Date>,
	/// The evaluator, positioned after the last occurrence in `found`, or
	/// `None` once it has yielded its last.
	rest: Option<Occurrences>,
}

/// Dates from a new expansion, discarding dates before the written DTSTART.
struct Occurrences {
	rest: Candidates,
	dtstart: Date,
}

/// The recurrence library's expansion, with a separate week selector when
/// negative week numbers cannot be resolved by the library.
enum Candidates {
	Ordinary(RRuleSetIter),
	WeekNumbers(Box<WeekNumberDates>),
}

impl Occurrences {
	fn new(set: &RRuleSet, weeks: Option<&WeekNumbers>, dtstart: Date) -> Self {
		let rest = set.into_iter();
		let rest = match weeks {
			Some(weeks) => Candidates::WeekNumbers(Box::new(weeks.expand(rest))),
			None => Candidates::Ordinary(rest),
		};
		Self { rest, dtstart }
	}
}

impl Iterator for Occurrences {
	type Item = Date;

	fn next(&mut self) -> Option<Date> {
		loop {
			let occurrence = match &mut self.rest {
				Candidates::Ordinary(rest) => rest.next()?.date_naive(),
				Candidates::WeekNumbers(rest) => rest.next()?,
			};
			if occurrence.year() < i32::from(self.dtstart.year()) {
				continue;
			}
			// An occurrence beyond the representable dates ends the expansion.
			let date = from_naive(occurrence)?;
			if date >= self.dtstart {
				return Some(date);
			}
		}
	}
}

/// Every occurrence of a rule from DTSTART on, in order.
enum Dates<'e> {
	/// The occurrences of the shared expansion: those already found, then new
	/// ones, which it records as it yields them.
	Replay {
		expansion: &'e mut Expansion,
		/// The position in `found` of the next occurrence to yield.
		next: usize,
	},
	/// The occurrences of a new expansion, which nothing records.
	Fresh(Occurrences),
}

impl Iterator for Dates<'_> {
	type Item = Date;

	fn next(&mut self) -> Option<Date> {
		match self {
			Self::Replay { expansion, next } => {
				if let Some(&date) = expansion.found.get(*next) {
					*next += 1;
					return Some(date);
				}
				let rest = expansion.rest.as_mut()?;
				let Some(date) = rest.next() else {
					expansion.rest = None;
					return None;
				};
				expansion.found.push(date);
				*next += 1;
				Some(date)
			}
			Self::Fresh(rest) => rest.next(),
		}
	}
}

impl Recurrence {
	/// Validates a declared cadence.
	///
	/// # Errors
	///
	/// - [`ScheduleError::InvalidRule`] when the rule is not the value of an
	///   RRULE property, is not valid RFC 5545, or combines parts the RFC
	///   forbids together.
	/// - [`ScheduleError::TimeOfDay`] for `BYHOUR`, `BYMINUTE`, `BYSECOND`, or a
	///   `FREQ` of `HOURLY`, `MINUTELY` or `SECONDLY`.
	/// - [`ScheduleError::Bounded`] for `COUNT` or `UNTIL`.
	/// - [`ScheduleError::UnsupportedRule`] for a `BYDAY` list that mixes
	///   plain and numbered weekdays, which the evaluator reads wrongly, and for
	///   a numbered `BYDAY` value whose ordinal is outside -4 to 5 with
	///   `FREQ=MONTHLY`, or outside -52 to 53 with `FREQ=YEARLY`.
	/// - [`ScheduleError::NoOccurrence`] when the rule has no occurrence within
	///   [`HORIZON_DAYS`] of DTSTART, such as a rule matching only 30 February.
	/// - [`ScheduleError::OutOfRange`] when DTSTART lies so close to 31
	///   December 9999 that the search reaches past it without finding an
	///   occurrence.
	/// - [`ScheduleError::DtstartNotOccurrence`] when DTSTART is not an
	///   occurrence of the rule.
	pub fn new(cadence: &Cadence) -> Result<Self, ScheduleError> {
		let rule = cadence.rrule.as_str();
		let parsed = parse(rule)?;
		check_date_only(rule, &parsed)?;
		check_combinations(rule, &parsed)?;
		check_supported(rule, &parsed)?;
		let date = to_naive(cadence.dtstart)?;
		let week_numbers = WeekNumbers::for_rule(&parsed);
		let candidates = week_numbers
			.as_ref()
			.map(|_| candidate_rule(parsed.clone()));
		let validated = parsed
			.validate(at_midnight(date))
			.map_err(|error| invalid(rule, error.to_string()))?;

		// Positions select from the whole week, including in the first week.
		// Validate above with the actual DTSTART to retain its default BYDAY.
		let first = if validated.get_freq() == Frequency::Weekly
			&& !validated.get_by_set_pos().is_empty()
		{
			date.week(validated.get_week_start()).first_day()
		} else {
			date
		};
		let set = if let Some(candidates) = candidates {
			// A position in the first year can depend on dates before DTSTART.
			let year_start = NaiveDate::from_ymd_opt(date.year(), 1, 1)
				.ok_or(ScheduleError::OutOfRange)?;
			candidates
				.build(at_midnight(year_start))
				.map_err(|error| invalid(rule, error.to_string()))?
		} else {
			RRuleSet::new(at_midnight(first)).rrule(validated)
		};
		// Bounds every internal search, so a rule without occurrences ends
		// instead of looping to the end of the calendar.
		let set = set.limit();
		let expansion = Expansion {
			found: Vec::new(),
			rest: Some(Occurrences::new(
				&set,
				week_numbers.as_ref(),
				cadence.dtstart,
			)),
		};
		let recurrence = Self {
			dtstart: cadence.dtstart,
			rule: rule.to_owned(),
			set,
			week_numbers,
			expansion: Arc::new(Mutex::new(expansion)),
		};
		let first = recurrence.next_on_or_after(cadence.dtstart)?;
		if first != cadence.dtstart {
			return Err(ScheduleError::DtstartNotOccurrence {
				rule: recurrence.rule,
				dtstart: cadence.dtstart,
				first,
			});
		}
		Ok(recurrence)
	}

	/// The first occurrence.
	#[must_use]
	pub fn dtstart(&self) -> Date {
		self.dtstart
	}

	/// The rule as written.
	#[must_use]
	pub fn rule(&self) -> &str {
		&self.rule
	}

	/// The first occurrence on or after `date`. A date before DTSTART yields
	/// DTSTART.
	///
	/// # Errors
	///
	/// - [`ScheduleError::NoOccurrence`] when no occurrence falls within
	///   [`HORIZON_DAYS`] days on or after `date`.
	/// - [`ScheduleError::OutOfRange`] when those days reach past 31 December
	///   9999, the last date that can be represented, and no occurrence falls
	///   before it. The next occurrence may then exist but cannot be written.
	pub fn next_on_or_after(&self, date: Date) -> Result<Date, ScheduleError> {
		let limit = add_days(date, HORIZON_DAYS);
		let found =
			self.with_dates(|mut dates| dates.find(|&occurrence| occurrence >= date));
		match (found, limit) {
			(Some(occurrence), Ok(limit)) if occurrence <= limit => Ok(occurrence),
			(Some(occurrence), Err(_)) => Ok(occurrence),
			(None, Err(_)) => Err(ScheduleError::OutOfRange),
			_ => Err(ScheduleError::NoOccurrence {
				rule: self.rule.clone(),
				from: date,
			}),
		}
	}

	/// Every occurrence from `first` to `last`, both included, in order. The
	/// list is empty when `last` precedes `first`.
	#[must_use]
	pub fn occurrences(&self, first: Date, last: Date) -> Vec<Date> {
		self.with_dates(|dates| {
			dates
				.skip_while(|&occurrence| occurrence < first)
				.take_while(|&occurrence| occurrence <= last)
				.collect()
		})
	}

	/// Runs `search` over every occurrence from DTSTART on, in order. The
	/// occurrences come from the shared expansion, which grows as `search`
	/// reads past what earlier searches found.
	fn with_dates<R>(&self, search: impl FnOnce(Dates<'_>) -> R) -> R {
		if let Ok(mut expansion) = self.expansion.lock() {
			search(Dates::Replay {
				expansion: &mut expansion,
				next: 0,
			})
		} else {
			// A search panicked while it held the expansion, which may have
			// stopped between taking an occurrence and recording it. Expand
			// afresh instead.
			search(Dates::Fresh(self.expand()))
		}
	}

	/// Expands the same rule without using the shared results.
	fn expand(&self) -> Occurrences {
		Occurrences::new(&self.set, self.week_numbers.as_ref(), self.dtstart)
	}
}

/// The UTC instant used to pass a date-only start to the recurrence library.
fn at_midnight(date: NaiveDate) -> chrono::DateTime<Tz> {
	Tz::UTC.from_utc_datetime(&date.and_time(NaiveTime::MIN))
}

/// Parses the value of an RRULE property.
fn parse(rule: &str) -> Result<RRule<Unvalidated>, ScheduleError> {
	// The parser also accepts whole content lines, including `EXRULE:` ones,
	// which it reads as RRULEs. The field holds a value only.
	if rule.contains([':', '\n', '\r']) {
		return Err(invalid(
			rule,
			"write only the rule's value, such as `FREQ=MONTHLY;INTERVAL=2`, \
			 without `RRULE:` or other properties",
		));
	}
	check_parts(rule)?;
	rule
		.parse()
		.map_err(|error: rrule::RRuleError| invalid(rule, error.to_string()))
}

/// Checks written parts before the dependency discards or normalises them.
fn check_parts(rule: &str) -> Result<(), ScheduleError> {
	for component in rule.split(';') {
		let Some((name, value)) = component.split_once('=') else {
			return Err(invalid(rule, "each rule part must be `NAME=value`"));
		};
		if !name.is_ascii() {
			return Err(invalid(rule, "rule part names must use ASCII letters"));
		}
		let name = name.to_ascii_uppercase();
		let time_of_day = match name.as_str() {
			"BYHOUR" => Some("BYHOUR"),
			"BYMINUTE" => Some("BYMINUTE"),
			"BYSECOND" => Some("BYSECOND"),
			_ => None,
		};
		if let Some(part) = time_of_day {
			return Err(ScheduleError::TimeOfDay {
				rule: rule.to_owned(),
				part,
			});
		}
		let bound = match name.as_str() {
			"COUNT" => Some("COUNT"),
			"UNTIL" => Some("UNTIL"),
			_ => None,
		};
		if let Some(part) = bound {
			return Err(ScheduleError::Bounded {
				rule: rule.to_owned(),
				part,
			});
		}
		if name.is_empty() || value.split(',').any(str::is_empty) {
			return Err(invalid(
				rule,
				"rule part names and values must not be empty",
			));
		}
		if name == "BYWEEKDAY" {
			return Err(invalid(
				rule,
				"`BYWEEKDAY` is not a rule part of RFC 5545; write `BYDAY`",
			));
		}
		match name.as_str() {
			"BYDAY" => check_weekdays(rule, value)?,
			"INTERVAL" if !value.bytes().all(|byte| byte.is_ascii_digit()) => {
				return Err(invalid(rule, "INTERVAL must be written with digits only"));
			}
			"BYMONTH" => check_numeric_list(rule, &name, value, 2, false)?,
			"BYWEEKNO" => check_numeric_list(rule, &name, value, 2, true)?,
			"BYYEARDAY" | "BYSETPOS" => {
				check_numeric_list(rule, &name, value, 3, true)?;
			}
			"BYMONTHDAY" => {
				check_numeric_list(rule, &name, value, 2, true)?;
				if value.split(',').any(|day| day.parse::<i16>() == Ok(0)) {
					return Err(invalid(rule, "BYMONTHDAY values must not be zero"));
				}
			}
			_ => {}
		}
	}
	Ok(())
}

/// Checks the written width and sign of a numeric list. The recurrence
/// parser validates the values' ranges.
fn check_numeric_list(
	rule: &str,
	part: &str,
	value: &str,
	max_digits: usize,
	signed: bool,
) -> Result<(), ScheduleError> {
	for token in value.split(',') {
		let digits = if signed {
			token.strip_prefix(['+', '-']).unwrap_or(token)
		} else {
			token
		};
		if !(1..=max_digits).contains(&digits.len())
			|| !digits.bytes().all(|byte| byte.is_ascii_digit())
		{
			let sign = if signed {
				" after an optional sign"
			} else {
				" with no sign"
			};
			return Err(invalid(
				rule,
				format!(
					"`{token}` is not a valid {part} value. Use 1 to {max_digits} digits{sign}"
				),
			));
		}
	}
	Ok(())
}

/// Checks ASCII weekday names and optional signed, nonzero ordinals from
/// 1 to 53 before the dependency slices or normalises the tokens.
fn check_weekdays(rule: &str, value: &str) -> Result<(), ScheduleError> {
	for token in value.split(',') {
		let bad_token = || {
			invalid(
				rule,
				format!(
					"`{token}` is not a valid BYDAY value; use a weekday such as \
					 `MO`, optionally preceded by a nonzero ordinal from -53 to 53"
				),
			)
		};
		let (ordinal, weekday) = token
			.split_at_checked(token.len().saturating_sub(2))
			.ok_or_else(bad_token)?;
		if !matches!(
			weekday.to_ascii_uppercase().as_str(),
			"MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU"
		) {
			return Err(bad_token());
		}
		if !ordinal.is_empty() {
			let digits = ordinal.strip_prefix(['+', '-']).unwrap_or(ordinal);
			if !(1..=2).contains(&digits.len())
				|| !digits.bytes().all(|byte| byte.is_ascii_digit())
				|| !digits
					.parse::<u8>()
					.is_ok_and(|number| (1..=53).contains(&number))
			{
				return Err(bad_token());
			}
		}
	}
	Ok(())
}

/// Rejects time-of-day frequencies after the written properties are checked.
fn check_date_only(
	rule: &str,
	parsed: &RRule<Unvalidated>,
) -> Result<(), ScheduleError> {
	let time_of_day = match parsed.get_freq() {
		Frequency::Hourly => Some("FREQ=HOURLY"),
		Frequency::Minutely => Some("FREQ=MINUTELY"),
		Frequency::Secondly => Some("FREQ=SECONDLY"),
		Frequency::Yearly
		| Frequency::Monthly
		| Frequency::Weekly
		| Frequency::Daily => None,
	};
	if let Some(part) = time_of_day {
		return Err(ScheduleError::TimeOfDay {
			rule: rule.to_owned(),
			part,
		});
	}
	Ok(())
}

/// Enforces RFC 5545's restrictions that the evaluator does not, because it
/// would expand the rule into dates the RFC does not define.
fn check_combinations(
	rule: &str,
	parsed: &RRule<Unvalidated>,
) -> Result<(), ScheduleError> {
	let freq = parsed.get_freq();
	let numbered = parsed
		.get_by_weekday()
		.iter()
		.any(|weekday| matches!(weekday, NWeekday::Nth(..)));
	let reason = if parsed.get_interval() == 0 {
		// The evaluator would yield no dates at all.
		Some("INTERVAL must be a positive integer")
	} else if numbered && !matches!(freq, Frequency::Monthly | Frequency::Yearly)
	{
		// The evaluator would yield every day.
		Some("numbered BYDAY values, such as `1MO`, need FREQ=MONTHLY or YEARLY")
	} else if numbered && !parsed.get_by_week_no().is_empty() {
		Some("numbered BYDAY values, such as `1MO`, cannot be used with BYWEEKNO")
	} else if freq == Frequency::Weekly && !parsed.get_by_month_day().is_empty() {
		// The evaluator rejects positive values, but accepts negative ones.
		Some("BYMONTHDAY cannot be used with FREQ=WEEKLY")
	} else if !parsed.get_by_set_pos().is_empty() && !has_other_by_part(parsed) {
		// The evaluator would read the position against DTSTART's own day.
		Some("BYSETPOS needs another BY rule part to select from")
	} else {
		None
	};
	match reason {
		Some(reason) => Err(invalid(rule, reason)),
		None => Ok(()),
	}
}

/// Whether a rule part other than `BYSETPOS` selects dates. Time-of-day parts
/// are already rejected.
fn has_other_by_part(parsed: &RRule<Unvalidated>) -> bool {
	!(parsed.get_by_month().is_empty()
		&& parsed.get_by_month_day().is_empty()
		&& parsed.get_by_year_day().is_empty()
		&& parsed.get_by_week_no().is_empty()
		&& parsed.get_by_weekday().is_empty())
}

/// Rejects valid rules that the evaluator would expand wrongly.
fn check_supported(
	rule: &str,
	parsed: &RRule<Unvalidated>,
) -> Result<(), ScheduleError> {
	let weekdays = parsed.get_by_weekday();
	let plain = weekdays
		.iter()
		.any(|weekday| matches!(weekday, NWeekday::Every(_)));
	let numbered = weekdays
		.iter()
		.any(|weekday| matches!(weekday, NWeekday::Nth(..)));
	// RFC 5545 reads a BYDAY list as a union, but the evaluator intersects
	// plain and numbered weekdays: `BYDAY=FR,1FR` would yield first Fridays
	// only, instead of every Friday.
	if plain && numbered {
		return Err(ScheduleError::UnsupportedRule {
			rule: rule.to_owned(),
			reason: "a BYDAY list cannot mix plain weekdays, such as `MO`, with \
			         numbered ones, such as `1FR`"
				.to_owned(),
		});
	}
	check_ordinals(rule, parsed)
}

/// The ordinals a numbered `BYDAY` value may have with `FREQ=MONTHLY`.
const MONTHLY_ORDINALS: RangeInclusive<i16> = -4..=5;

/// The ordinals a numbered `BYDAY` value may have with `FREQ=YEARLY`.
const YEARLY_ORDINALS: RangeInclusive<i16> = -52..=53;

/// Rejects numbered `BYDAY` values outside [`MONTHLY_ORDINALS`] or
/// [`YEARLY_ORDINALS`].
///
/// RFC 5545 allows ordinals from -53 to 53 with either frequency. These
/// narrower ranges are Source Sentry's own, checked here so that which rules
/// a cadence accepts, and what the refusal says, do not depend on the
/// evaluator; they are the ranges it can expand. Numbered values with other
/// frequencies are refused before this check.
fn check_ordinals(
	rule: &str,
	parsed: &RRule<Unvalidated>,
) -> Result<(), ScheduleError> {
	let (frequency, range) = match parsed.get_freq() {
		Frequency::Monthly => ("MONTHLY", MONTHLY_ORDINALS),
		Frequency::Yearly => ("YEARLY", YEARLY_ORDINALS),
		_ => return Ok(()),
	};
	let outside =
		parsed
			.get_by_weekday()
			.iter()
			.find_map(|weekday| match weekday {
				NWeekday::Nth(ordinal, _) if !range.contains(ordinal) => Some(*ordinal),
				_ => None,
			});
	match outside {
		Some(ordinal) => Err(ScheduleError::UnsupportedRule {
			rule: rule.to_owned(),
			reason: format!(
				"with FREQ={frequency}, a numbered BYDAY value's ordinal must be \
				 from {} to {}, not {ordinal}",
				range.start(),
				range.end(),
			),
		}),
		None => Ok(()),
	}
}

/// An [`ScheduleError::InvalidRule`] for `rule`.
fn invalid(rule: &str, reason: impl Into<String>) -> ScheduleError {
	ScheduleError::InvalidRule {
		rule: rule.to_owned(),
		reason: reason.into(),
	}
}

/// `date` as the `chrono` date that `rrule` expects. `chrono`'s range is
/// wider than `jiff`'s, so the error is not expected in practice.
fn to_naive(date: Date) -> Result<NaiveDate, ScheduleError> {
	NaiveDate::from_ymd_opt(
		i32::from(date.year()),
		u32::from(date.month().unsigned_abs()),
		u32::from(date.day().unsigned_abs()),
	)
	.ok_or(ScheduleError::OutOfRange)
}

/// An occurrence from `rrule` as a `jiff` date, or `None` when it lies
/// outside the years -9999 to 9999.
fn from_naive(date: NaiveDate) -> Option<Date> {
	Date::new(
		i16::try_from(date.year()).ok()?,
		i8::try_from(date.month()).ok()?,
		i8::try_from(date.day()).ok()?,
	)
	.ok()
}
