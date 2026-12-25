//! Checking that the schedule a request gives leads to deadlines that can be
//! computed.

use super::super::MutateError;
use super::ScheduleRequest;
use crate::config::ConfigSet;
use crate::evaluate::schedule::{
	EffectiveSchedule, Recurrence, ScheduleError, TimeZone, reread_deadline,
};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::{Declaration, Schedule};

/// Checks that the values `request` gives, together with the `settings`
/// that `declaration` then has, lead to deadlines that evaluation can
/// compute. Only a value that the request gives is refused: one that was
/// inherited or declared before is for `check` to report.
///
/// # Errors
///
/// Fails with [`MutateError::GraceOutOfRange`] for a grace period that leads
/// past the calendar, and with [`MutateError::NoDueDate`] for a cadence or a
/// reread schedule without a due date that can be computed.
pub(super) fn deadlines_computable(
	configs: &ConfigSet,
	settings: &EffectiveSettings,
	declaration: &Declaration,
	request: &ScheduleRequest,
) -> Result<(), MutateError> {
	let zone = TimeZone::new(&configs.time_zone().value)?;
	change_deadline(settings, request, &zone)?;

	// The rules that a request gives are validated before anything is planned,
	// so the reread schedule that applies is the valid one given.
	if let Some(reread) = request.schedule.reread.as_set() {
		let base = declaration
			.reviewed
			.as_ref()
			.map_or(request.at, |review| review.at);
		reread_deadline(&Recurrence::new(reread)?, base, &zone).map_err(
			|error| MutateError::NoDueDate {
				rule: "reread schedule",
				error,
			},
		)?;
	}

	Ok(())
}

/// Checks the deadline of a change at the instant of `request`, from the
/// grace period and the cadence of `settings`.
fn change_deadline(
	settings: &EffectiveSettings,
	request: &ScheduleRequest,
	zone: &TimeZone,
) -> Result<(), MutateError> {
	let Schedule {
		cadence,
		grace,
		reread: _,
	} = &request.schedule;
	let Ok(schedule) = EffectiveSchedule::new(&settings.schedule()) else {
		// The given cadence is valid, so an earlier one is not.
		return Ok(());
	};
	let Err(error) = schedule.deadline(request.at, zone) else {
		return Ok(());
	};

	let at_once = EffectiveSchedule {
		grace: 0,
		..schedule.clone()
	};
	let from_grace = matches!(error, ScheduleError::OutOfRange)
		&& !matches!(
			at_once.deadline(request.at, zone),
			Err(ScheduleError::OutOfRange)
		);

	if from_grace {
		if grace.is_some() {
			return Err(MutateError::GraceOutOfRange {
				days: schedule.grace,
			});
		}
	} else if cadence.as_set().is_some() {
		return Err(MutateError::NoDueDate {
			rule: "cadence",
			error,
		});
	}

	Ok(())
}
