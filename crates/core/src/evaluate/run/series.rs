//! Series: living heads, `awaiting-seal`, and cadence with its completions.

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use jiff::Timestamp;

use super::clocks::{Answer, Answers, Requests, Slot, clock_diagnostic};
use super::documents::{add_former_sites, local_lockfile_site, sites};
use super::history::{Condition, Query, TombstoneLineage};
use super::model::{
	CompletionState, MemberCompletion, SeriesCadence, SeriesKey, SeriesSubject,
	Subject, SubjectKind, lacks_head,
};
use super::scopes::{
	DeadlineFields, Scopes, config_location, deadline_diagnostic, deadline_errors,
};
use crate::claims::{
	Diagnostic, DiagnosticKind, Inventory, Location, MemberState, SeriesMembers,
};
use crate::config::{Resolved, Series};
use crate::evaluate::cadence::{self, CadenceStatus, Completion};
use crate::evaluate::schedule::{
	Deadline, DeadlineKind, EffectiveSchedule, Recurrence, ScheduleError,
	TimeZone, add_days,
};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::{DocumentId, Fact, Lifecycle, RepoPath, Review, Rule, Seal};

/// One series, ready for its completions to be answered.
pub(super) struct SeriesPlan<'a> {
	members: &'a SeriesMembers,
	settings: EffectiveSettings,
	scoped: Vec<Resolved<Rule>>,
	/// Where the grace period and the cadence are written, for diagnostics.
	fields: DeadlineFields,
	/// The series' cadence, with its pending completions.
	cadence: PlannedCadence,
	head: Option<RepoPath>,
	/// The members that carry `awaiting-seal` when claimed and unsealed.
	awaiting: Vec<RepoPath>,
}

/// A series' cadence, as planned.
enum PlannedCadence {
	/// The effective schedule has no cadence, or its valid cadence is not
	/// evaluated because the series' newest living entry is missing.
	None,
	/// The cadence is invalid, which was reported where it is written.
	Invalid,
	/// A valid cadence.
	Valid {
		/// Whole days a window may lag behind its due date.
		grace: u32,
		/// The validated cadence.
		recurrence: Box<Recurrence>,
		/// Each member that may have completed, with its pending clock and
		/// where its seal or `completed` is written.
		completions: Vec<(RepoPath, Slot, Location)>,
	},
}

/// Plans `members`: its settings, its head and the members awaiting a seal,
/// and the completion clocks its cadence needs. A `living` series whose
/// newest entry is missing is not judged, so its cadence is not evaluated and
/// it gets no deadline.
pub(super) fn plan<'a>(
	members: &'a SeriesMembers,
	inventory: &Inventory,
	scopes: &mut Scopes<'_>,
	requests: &mut Requests,
	diagnostics: &mut Vec<Diagnostic>,
) -> SeriesPlan<'a> {
	let series = &members.series;
	let (settings, rules, fields) = scopes.of_series(series);
	// `None` without a cadence, and `Some(None)` for an invalid one.
	let schedule = settings
		.cadence
		.value
		.is_some()
		.then(|| scopes.schedule(&settings));

	let (head, awaiting) = roles(members, inventory, diagnostics);

	let cadence = match schedule {
		None => PlannedCadence::None,
		Some(Some(_)) if lacks_head(series, &members.members) => {
			PlannedCadence::None
		}
		Some(Some(EffectiveSchedule {
			grace,
			cadence: Some(recurrence),
		})) => {
			let mut completions = Vec::new();
			for member in &members.members {
				for (query, location) in
					completion_queries(series.lifecycle, &member.path, inventory, scopes)
				{
					completions.push((
						member.path.clone(),
						requests.start(query),
						location,
					));
				}
			}
			PlannedCadence::Valid {
				grace,
				recurrence: Box::new(recurrence),
				completions,
			}
		}
		// A schedule resolved from a cadence always has one.
		Some(None | Some(EffectiveSchedule { cadence: None, .. })) => {
			PlannedCadence::Invalid
		}
	};

	SeriesPlan {
		members,
		settings,
		scoped: rules,
		fields,
		cadence,
		head,
		awaiting,
	}
}

/// The living head and the claimed entries required to be records. Whether
/// each of those entries has already been sealed is checked per claim.
pub(super) fn roles(
	members: &SeriesMembers,
	inventory: &Inventory,
	diagnostics: &mut Vec<Diagnostic>,
) -> (Option<RepoPath>, Vec<RepoPath>) {
	let (head, records) = match members.series.lifecycle {
		Lifecycle::Living => match members.members.split_last() {
			Some((newest, older)) => {
				check_head(&members.series, newest, inventory, diagnostics);
				(Some(newest.path.clone()), older)
			}
			None => (None, &[][..]),
		},
		Lifecycle::RecordsOnly => (None, members.members.as_slice()),
	};
	let claimed = records
		.iter()
		.filter(|member| member.claimed)
		.map(|member| member.path.clone())
		.collect();
	(head, claimed)
}

/// Reports a `living` series whose newest entry is missing or sealed.
fn check_head(
	series: &Series,
	newest: &crate::claims::SeriesMember,
	inventory: &Inventory,
	diagnostics: &mut Vec<Diagnostic>,
) {
	let location =
		config_location(&series.origin, &format!("series.{}", series.name));
	let document = DocumentId::Local(newest.path.clone());
	let related = vec![Location::file(newest.path.clone())];
	if newest.state != MemberState::Present {
		let how = match newest.state {
			MemberState::Retired => "only a tombstone names it",
			MemberState::Missing | MemberState::Present => {
				"a lockfile lists it, but the snapshot lacks it"
			}
		};
		diagnostics.push(
			Diagnostic::new(
				DiagnosticKind::MissingHead,
				location.clone(),
				format!(
					"the newest entry of the living series `{}`, `{}`, is missing: {how}. \
					 A sealed predecessor never becomes living again; restore the \
					 entry, add a new successor, or retire the series",
					series.name, newest.path
				),
			)
			.with_related(related.clone())
			.about(document.clone()),
		);
	}
	let sealed = inventory
		.claims_of(&document)
		.any(crate::claims::Claim::is_sealed)
		|| inventory.tombstones.iter().any(|tombstone| {
			tombstone.document == document && tombstone.retired.seal.is_some()
		});
	if sealed {
		diagnostics.push(
			Diagnostic::new(
				DiagnosticKind::SealedHead,
				location,
				format!(
					"the newest entry of the living series `{}`, `{}`, is sealed, but \
					 a living series' newest entry is its living document. Add a new \
					 successor, or make the series `records-only`",
					series.name, newest.path
				),
			)
			.with_related(related)
			.about(document),
		);
	}
}

/// The questions dating every completion of `member`, including those of
/// earlier documents at the same path. Each marker is matched separately in
/// history, so a tombstone credits the window of its own committed marker.
fn completion_queries(
	lifecycle: Lifecycle,
	member: &RepoPath,
	inventory: &Inventory,
	scopes: &mut Scopes<'_>,
) -> Vec<(Query, Location)> {
	let document = DocumentId::Local(member.clone());
	let mut queries = Vec::new();
	for tombstone in inventory
		.tombstones
		.iter()
		.filter(|tombstone| tombstone.document == document)
	{
		if let Some((marker, condition)) = completion_condition(
			lifecycle,
			tombstone.retired.seal.as_ref(),
			tombstone.retired.completed.as_ref(),
			&queries,
		) {
			let project =
				crate::config::project_of(&inventory.projects, &tombstone.lockfile);
			let mut sites = vec![local_lockfile_site(
				project.clone(),
				tombstone.lockfile.clone(),
			)];
			add_former_sites(&document, inventory, &mut sites);
			let renamed = tombstone.retired.renamed.clone().unwrap_or_default();
			let lineage = if renamed.is_empty() {
				TombstoneLineage::None
			} else {
				TombstoneLineage::Retirement(tombstone.retired.retired.clone())
			};
			queries.push((
				Query {
					project,
					projects: inventory.projects.clone(),
					renamed,
					tombstone: lineage,
					document: document.clone(),
					sites,
					condition,
				},
				tombstone.location_of(format!("{}.{marker}", tombstone.field)),
			));
		}
	}
	for claim in inventory.claims_of(&document) {
		if let Some((marker, condition)) = completion_condition(
			lifecycle,
			claim.declaration.seal.as_ref(),
			claim.declaration.completed.as_ref(),
			&queries,
		) {
			queries.push((
				Query {
					project: inventory.project.clone(),
					projects: inventory.projects.clone(),
					renamed: claim.declaration.renamed.clone(),
					tombstone: TombstoneLineage::None,
					document: document.clone(),
					sites: sites(claim, inventory, scopes),
					condition,
				},
				claim.location_of(format!("{}.{marker}", claim.field)),
			));
		}
	}

	queries
}

/// The marker used by `lifecycle` and its occurrence among earlier queries.
/// Counting identical markers distinguishes repeated completions even when
/// the recorded instant, author and record content all match.
fn completion_condition(
	lifecycle: Lifecycle,
	seal: Option<&Seal>,
	completed: Option<&Review>,
	previous: &[(Query, Location)],
) -> Option<(&'static str, Condition)> {
	match lifecycle {
		Lifecycle::RecordsOnly => seal.map(|seal| {
			let occurrence = previous
				.iter()
				.filter(|(query, _)| {
					matches!(
						&query.condition,
						Condition::Sealed { seal: earlier, .. } if earlier == seal
					)
				})
				.count()
				+ 1;
			(
				"seal",
				Condition::Sealed {
					seal: seal.clone(),
					occurrence,
				},
			)
		}),
		Lifecycle::Living => completed.map(|completed| {
			let occurrence = previous
				.iter()
				.filter(|(query, _)| {
					matches!(
						&query.condition,
						Condition::Completed { completed: earlier, .. }
							if earlier == completed
					)
				})
				.count()
				+ 1;
			(
				"completed",
				Condition::Completed {
					completed: completed.clone(),
					occurrence,
				},
			)
		}),
	}
}

/// The members of `plan` that carry `awaiting-seal`, with the series that
/// makes them.
pub(super) fn awaiting<'p>(
	plan: &'p SeriesPlan<'_>,
) -> (SeriesKey, &'p [RepoPath]) {
	let series = &plan.members.series;
	(
		SeriesKey {
			scope: series.scope.clone(),
			name: series.name.clone(),
			lifecycle: series.lifecycle,
		},
		&plan.awaiting,
	)
}

/// Finishes a planned series: dates its completions and evaluates its
/// cadence, giving `overdue` and `missed`.
pub(super) fn finish(
	plan: SeriesPlan<'_>,
	answers: &Answers,
	zone: Option<&TimeZone>,
	at: Timestamp,
	diagnostics: &mut Vec<Diagnostic>,
) -> Subject {
	let SeriesPlan {
		members,
		settings,
		scoped: rules,
		fields,
		cadence,
		head,
		..
	} = plan;
	// The diagnostics pushed from here on concern this series.
	let reported = diagnostics.len();
	let mut facts = BTreeSet::new();
	let mut deadline = None;
	let cadence = match cadence {
		PlannedCadence::None => None,
		PlannedCadence::Invalid => Some(SeriesCadence {
			completions: Vec::new(),
			status: None,
		}),
		PlannedCadence::Valid {
			grace,
			recurrence,
			completions,
		} => {
			let completions = dated(completions, answers, zone, diagnostics);
			let status = zone.and_then(|zone| {
				match windows(&recurrence, grace, zone, &completions, at) {
					Ok((status, next)) => {
						deadline = next;
						Some(status)
					}
					Err(error) => {
						diagnostics.push(deadline_diagnostic(
							&error,
							&settings,
							&fields,
							None,
							zone,
							|| windows(&recurrence, 0, zone, &completions, at),
						));
						None
					}
				}
			});
			if let Some(status) = &status {
				if status.overdue {
					facts.extend([Fact::Due, Fact::Overdue]);
				}
				// The open window's last day: the series is due before it is
				// overdue.
				if deadline.is_some_and(|deadline: Deadline| deadline.is_due(at)) {
					facts.insert(Fact::Due);
				}
				if !status.missed.is_empty() {
					facts.insert(Fact::Missed);
				}
			}
			Some(SeriesCadence {
				completions,
				status,
			})
		}
	};
	Subject {
		kind: SubjectKind::Series(SeriesSubject {
			series: members.series.clone(),
			members: members.members.clone(),
			head,
			cadence,
		}),
		settings,
		facts,
		deadline,
		deadline_errors: deadline_errors(diagnostics.iter().skip(reported)),
		scoped_rules: rules,
		judgement: None,
	}
}

/// Each pending completion, dated. Uncommitted markers do not count yet,
/// and a completion that cannot be dated is reported.
fn dated(
	pending: Vec<(RepoPath, Slot, Location)>,
	answers: &Answers,
	zone: Option<&TimeZone>,
	diagnostics: &mut Vec<Diagnostic>,
) -> Vec<MemberCompletion> {
	pending
		.into_iter()
		.map(|(member, slot, location)| {
			let state = match answers.get(slot) {
				Answer::Started(start) => CompletionState::Completed(start.clone()),
				Answer::Fresh | Answer::NotStarted | Answer::Unknown => {
					CompletionState::Uncommitted
				}
				Answer::Failed(error) => {
					let document = DocumentId::Local(member.clone());
					let what = format!("the completion of `{member}`");
					diagnostics
						.push(clock_diagnostic(error, location, &document, &what, zone));
					CompletionState::Failed
				}
			};
			MemberCompletion { member, state }
		})
		.collect()
}

/// The cadence's windows and credits at `at`, and the next deadline.
///
/// # Errors
///
/// Fails when the cadence has no occurrence where one is needed, or a date
/// leaves the calendar.
fn windows(
	recurrence: &Recurrence,
	grace: u32,
	zone: &TimeZone,
	completions: &[MemberCompletion],
	at: Timestamp,
) -> Result<(CadenceStatus<RepoPath>, Option<Deadline>), ScheduleError> {
	let completed: Vec<Completion<(RepoPath, usize)>> = completions
		.iter()
		.enumerate()
		.filter_map(|(index, completion)| match &completion.state {
			CompletionState::Completed(start) => Some(Completion {
				entry: (completion.member.clone(), index),
				at: start.timestamp,
			}),
			CompletionState::Uncommitted | CompletionState::Failed => None,
		})
		.collect();
	// Cadence deduplicates entry identities. Each completed incarnation of a
	// reused path is a separate entry; keep its index until credits are assigned.
	let status = cadence::evaluate(recurrence, grace, zone, &completed, at)?;
	let status = CadenceStatus {
		windows: status
			.windows
			.into_iter()
			.map(|window| cadence::Window {
				after: window.after,
				due: window.due,
				last_day: window.last_day,
				closed: window.closed,
				credit: window.credit.map(|credit| Completion {
					entry: credit.entry.0,
					at: credit.at,
				}),
			})
			.collect(),
		missed: status.missed,
		overdue: status.overdue,
	};
	let next = next_deadline(&status, recurrence, grace, zone)?;
	Ok((status, next))
}

/// The deadline of the first window that has no credit and is not missed:
/// the window that makes the series overdue, or the next one due. When every
/// window opened so far is credited or missed, it is the deadline of the
/// window after the last one, which the cadence has not opened yet.
fn next_deadline(
	status: &CadenceStatus<RepoPath>,
	recurrence: &Recurrence,
	grace: u32,
	zone: &TimeZone,
) -> Result<Option<Deadline>, ScheduleError> {
	// `missed` is in ascending order, so one cursor walks it alongside the
	// windows and each membership test is constant time.
	let mut missed = status.missed.iter().copied().peekable();
	let open = status
		.windows
		.iter()
		.enumerate()
		.find(|&(index, window)| {
			while missed.next_if(|&missed| missed < index).is_some() {}
			let is_missed = missed.next_if_eq(&index).is_some();
			window.credit.is_none() && !is_missed
		})
		.map(|(_, window)| window.last_day);
	let last_day = match (open, status.windows.last()) {
		(Some(last_day), _) => last_day,
		(None, Some(last)) => {
			let after_due = add_days(last.due, 1)?;
			add_days(recurrence.next_on_or_after(after_due)?, grace)?
		}
		(None, None) => return Ok(None),
	};
	let after = add_days(last_day, 1)?;
	Ok(Some(Deadline {
		due: Some(last_day),
		due_from: zone.start_of_day(last_day)?,
		overdue_from: zone.start_of_day(after)?,
		provisional: false,
		kind: DeadlineKind::Change,
	}))
}
