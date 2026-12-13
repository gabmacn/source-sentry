//! Week-number selection for yearly rules with a negative BYWEEKNO.
//!
//! The recurrence library supplies each active year's candidate dates and
//! applies the independent date filters. The week filter and positions are
//! applied here so a week spanning New Year uses its own year's week count.

use std::iter::Peekable;
use std::vec::IntoIter;

use chrono::{Datelike as _, NaiveDate, Weekday};
use jiff::civil::Date;
use rrule::{RRule, RRuleSetIter, Unvalidated};

/// The rule parts applied after the library supplies date candidates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WeekNumbers {
	numbers: Vec<i8>,
	positions: Vec<i32>,
	week_start: Weekday,
}

impl WeekNumbers {
	/// The local selector when a rule contains a negative week number.
	pub(super) fn for_rule(rule: &RRule<Unvalidated>) -> Option<Self> {
		let numbers = rule.get_by_week_no();
		numbers.iter().any(|&number| number < 0).then(|| Self {
			numbers: numbers.to_vec(),
			positions: rule.get_by_set_pos().to_vec(),
			week_start: rule.get_week_start(),
		})
	}

	/// An iterator that applies these week numbers and positions to candidates.
	pub(super) fn expand(&self, candidates: RRuleSetIter) -> WeekNumberDates {
		WeekNumberDates {
			rule: self.clone(),
			candidates: candidates.peekable(),
			selected: Vec::new().into_iter(),
		}
	}

	/// Applies BYSETPOS to a complete candidate set already filtered by week.
	fn select_positions(&self, dates: Vec<NaiveDate>) -> Vec<NaiveDate> {
		if self.positions.is_empty() {
			return dates;
		}

		let mut selected: Vec<_> = self
			.positions
			.iter()
			.filter_map(|&position| {
				let offset = usize::try_from(position.unsigned_abs()).ok()?;
				let index = if position > 0 {
					offset.checked_sub(1)?
				} else {
					dates.len().checked_sub(offset)?
				};
				dates.get(index).copied()
			})
			.collect();
		selected.sort_unstable();
		selected.dedup();
		selected
	}
}

/// The independently filtered dates before applying BYWEEKNO and BYSETPOS.
/// When no other day selector is present, include every day of the month so
/// the library does not default to DTSTART's month and day.
pub(super) fn candidate_rule(rule: RRule<Unvalidated>) -> RRule<Unvalidated> {
	let rule = rule.by_week_no(Vec::new()).by_set_pos(Vec::new());
	if rule.get_by_month_day().is_empty()
		&& rule.get_by_year_day().is_empty()
		&& rule.get_by_weekday().is_empty()
	{
		rule.by_month_day((1..=31).collect())
	} else {
		rule
	}
}

/// Candidates grouped by active calendar year, with selected dates buffered.
pub(super) struct WeekNumberDates {
	rule: WeekNumbers,
	candidates: Peekable<RRuleSetIter>,
	selected: IntoIter<NaiveDate>,
}

impl Iterator for WeekNumberDates {
	type Item = NaiveDate;

	fn next(&mut self) -> Option<NaiveDate> {
		loop {
			if let Some(date) = self.selected.next() {
				return Some(date);
			}

			let first = self.candidates.next()?.date_naive();
			let year = first.year();
			if year > i32::from(Date::MAX.year()) {
				return None;
			}
			let weeks = YearWeeks::new(year, self.rule.week_start)?;
			let rest = std::iter::from_fn(|| {
				self
					.candidates
					.next_if(|candidate| candidate.year() == year)
					.map(|candidate| candidate.date_naive())
			});
			let dates = std::iter::once(first)
				.chain(rest)
				.filter(|&date| weeks.includes(date, &self.rule.numbers))
				.collect();
			self.selected = self.rule.select_positions(dates).into_iter();
		}
	}
}

/// The first week of the previous, current and next week-numbering years,
/// plus the start after them, which gives the length of the next year.
struct YearWeeks {
	starts: [NaiveDate; 4],
}

impl YearWeeks {
	/// Constructs the boundaries used for dates in one Gregorian year.
	fn new(year: i32, week_start: Weekday) -> Option<Self> {
		// The first week has at least four days in the year and contains Jan 4.
		let start = |year| {
			NaiveDate::from_ymd_opt(year, 1, 4)
				.map(|fourth| fourth.week(week_start).first_day())
		};
		Some(Self {
			starts: [
				start(year - 1)?,
				start(year)?,
				start(year + 1)?,
				start(year + 2)?,
			],
		})
	}

	/// Whether `date` matches a positive or negative number of its own week-year.
	fn includes(&self, date: NaiveDate, numbers: &[i8]) -> bool {
		let [previous, current, next, following] = self.starts;
		let (start, end) = if date < current {
			(previous, current)
		} else if date < next {
			(current, next)
		} else {
			(next, following)
		};
		let forward = date.signed_duration_since(start).num_weeks() + 1;
		let backward = forward - end.signed_duration_since(start).num_weeks() - 1;
		numbers
			.iter()
			.copied()
			.map(i64::from)
			.any(|n| n == forward || n == backward)
	}
}
