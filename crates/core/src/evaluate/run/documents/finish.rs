//! Finishing a planned claim once its clocks are answered: its facts,
//! deadline and reread schedule.

use std::collections::BTreeSet;

use jiff::Timestamp;

use super::super::clocks::{
	Answer, Answers, ClockContext, Slot, clock_diagnostic,
};
use super::super::model::{
	DocumentState, DocumentSubject, LiveDocument, RecordState, RereadBase,
	RereadClock, SourceReport, StartedClock, Subject, SubjectKind, Timing,
	UnattestedPattern, earliest,
};
use super::super::scopes::{deadline_errors, schedule_diagnostic};
use super::{Body, DeclaredClock, DocumentPlan, Pending, REREAD_FIELD};
use crate::claims::{Claim, Diagnostic, DiagnosticKind};
use crate::evaluate::schedule::{
	Deadline, Recurrence, TimeZone, reread_deadline,
};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::{DocumentId, Fact};

/// What finishing reads and writes.
pub(in crate::evaluate::run) struct Finisher<'a> {
	pub(in crate::evaluate::run) answers: &'a Answers,
	pub(in crate::evaluate::run) zone: Option<&'a TimeZone>,
	pub(in crate::evaluate::run) at: Timestamp,
	pub(in crate::evaluate::run) diagnostics: &'a mut Vec<Diagnostic>,
	/// The series entries awaiting their seal, which `awaiting-seal`
	/// already flags, so that no reread schedule applies to them.
	pub(in crate::evaluate::run) awaiting: &'a BTreeSet<DocumentId>,
}

impl Finisher<'_> {
	/// The subject of a planned claim, with its own facts but neither
	/// `upstream-stale`, `fresh` for a live document, nor a judgement.
	pub(in crate::evaluate::run) fn document(
		&mut self,
		plan: DocumentPlan<'_>,
	) -> Subject {
		let DocumentPlan {
			claim,
			settings,
			scoped,
			schedule,
			reread,
			body,
		} = plan;
		// The diagnostics pushed from here on concern this claim.
		let reported = self.diagnostics.len();
		let (state, facts, deadline) = match body {
			Body::Record(check) => {
				let facts = match check.state {
					RecordState::Intact => BTreeSet::from([Fact::Fresh]),
					RecordState::Broken { .. }
					| RecordState::Missing
					| RecordState::Unhashable => BTreeSet::new(),
				};
				(DocumentState::Record(check), facts, None)
			}
			Body::Live {
				declared,
				sources,
				unattested_patterns,
			} => {
				let context = ClockContext {
					schedule: schedule.as_ref(),
					zone: self.zone,
					settings: &settings,
					claim,
					at: self.at,
				};
				let (unattested, declared) = match declared {
					DeclaredClock::Unattested(slot) => {
						let answer = self.answers.get(slot);
						let timing = context.timing(
							answer,
							&claim.location(),
							&declaration_clock(claim),
							self.diagnostics,
						);
						(Some(timing), Some(answer))
					}
					DeclaredClock::NeverReread(slot) => {
						(None, Some(self.answers.get(slot)))
					}
					DeclaredClock::Unneeded => (None, None),
				};
				let sources: Vec<SourceReport> = sources
					.into_iter()
					.map(|pending| self.source(&context, pending))
					.collect();
				let unattested_patterns = unattested_patterns
					.into_iter()
					.map(|(pattern, slot)| self.pattern(&context, pattern, slot))
					.collect();
				let reread = self
					.reread(claim, &settings, reread.as_ref(), declared)
					.map(Box::new);
				let live = LiveDocument {
					presence: claim.presence,
					unattested,
					reread,
					sources,
					unattested_patterns,
					stale_upstreams: Vec::new(),
					due_upstreams: Vec::new(),
				};
				let (facts, deadline) = live_facts(&live, self.at);
				(DocumentState::Live(live), facts, deadline)
			}
		};
		Subject {
			kind: SubjectKind::Document(DocumentSubject {
				document: claim.document.clone(),
				mode: claim.mode.clone(),
				declared_in: claim.declared_in.clone(),
				field: claim.field.clone(),
				state,
				awaiting_seal: None,
			}),
			settings,
			facts,
			deadline,
			deadline_errors: deadline_errors(self.diagnostics.iter().skip(reported)),
			scoped_rules: scoped,
			judgement: None,
		}
	}
}

impl Finisher<'_> {
	/// One source, with its clock answered.
	fn source(
		&mut self,
		context: &ClockContext<'_>,
		pending: Pending,
	) -> SourceReport {
		let claim = context.claim;
		let mut report = pending.report;
		if let Some(slot) = pending.slot {
			report.history = self.answers.source_history(slot).to_vec();
			report.timing = context.timing(
				self.answers.get(slot),
				&claim.location_of(pending.field),
				&format!("the source `{}` of `{}`", report.path, claim.document),
				self.diagnostics,
			);
		}
		report
	}

	/// One pattern that matches no file and was never reviewed, with its clock
	/// answered.
	fn pattern(
		&mut self,
		context: &ClockContext<'_>,
		mut pattern: UnattestedPattern,
		slot: Option<Slot>,
	) -> UnattestedPattern {
		let claim = context.claim;
		if let Some(slot) = slot {
			let field = format!("{}.sources[{}].pattern", claim.field, pattern.index);
			pattern.timing = context.timing(
				self.answers.get(slot),
				&claim.location_of(field),
				&format!(
					"the source pattern `{}` of `{}`",
					pattern.declared, claim.document
				),
				self.diagnostics,
			);
		}
		pattern
	}

	/// The reread schedule of a live document, evaluated, or `None` when no
	/// reread schedule applies to it: it has none, it is a series entry
	/// awaiting its seal, it is only cited by the project evaluated, or its
	/// last reread is dated after the instant of evaluation, which is
	/// reported even when the document is only cited. `recurrence` is the
	/// validated local reread schedule, or `None` for a cited or missing
	/// document or an invalid schedule. `declared` answers its declaration's
	/// clock when it was never reread.
	///
	/// The count starts at the stored instant of its last reread, or, for a
	/// document never reread, at its declaration's clock. A declaration that
	/// exists only in the working tree counts from the instant of evaluation,
	/// provisionally. Its first due date is then after that day, so the
	/// document is not yet `reread-due`.
	fn reread(
		&mut self,
		claim: &Claim,
		settings: &EffectiveSettings,
		recurrence: Option<&Recurrence>,
		declared: Option<Answer<'_>>,
	) -> Option<RereadClock> {
		if settings.reread.value.is_none()
			|| self.awaiting.contains(&claim.document)
		{
			return None;
		}

		if let Some(review) = &claim.declaration.reviewed
			&& review.at > self.at
		{
			self
				.diagnostics
				.push(future_reread(claim, review.at, self.at, self.zone));
			return None;
		}

		let recurrence = recurrence?;
		let (base, start) = match (&claim.declaration.reviewed, declared) {
			(Some(review), _) => {
				(RereadBase::Reread(review.clone()), Some(review.at))
			}
			(None, Some(Answer::Started(start))) => (
				RereadBase::Declared(Timing::Started(StartedClock {
					start: start.clone(),
					deadline: None,
				})),
				// A clock dated in the future, within the tolerance that lets
				// it be used, counts from the instant of evaluation.
				Some(start.timestamp.min(self.at)),
			),
			(None, Some(Answer::NotStarted)) => (
				RereadBase::Declared(Timing::NotStarted(None)),
				Some(self.at),
			),
			(None, Some(Answer::Failed(error))) => {
				self.diagnostics.push(clock_diagnostic(
					error,
					claim.location(),
					&claim.document,
					&declaration_clock(claim),
					self.zone,
				));
				(RereadBase::Declared(Timing::Failed), None)
			}
			// A declaration's clock is never fresh or of unknown timing, and
			// a document never reread always asks for it.
			(None, Some(Answer::Fresh | Answer::Unknown) | None) => {
				(RereadBase::Declared(Timing::Failed), None)
			}
		};

		let provisional =
			matches!(base, RereadBase::Declared(Timing::NotStarted(_)));
		let deadline = start.zip(self.zone).and_then(|(start, zone)| {
			match reread_deadline(recurrence, start, zone) {
				Ok(deadline) => Some(Deadline {
					provisional,
					..deadline
				}),
				Err(error) => {
					self.diagnostics.push(schedule_diagnostic(
						&error,
						&settings.reread.origin,
						REREAD_FIELD,
						Some(claim),
						zone,
					));
					None
				}
			}
		});

		let base = match base {
			RereadBase::Declared(Timing::Started(clock)) => {
				RereadBase::Declared(Timing::Started(StartedClock {
					deadline,
					..clock
				}))
			}
			RereadBase::Declared(Timing::NotStarted(_)) => {
				RereadBase::Declared(Timing::NotStarted(deadline))
			}
			other => other,
		};
		Some(RereadClock { base, deadline })
	}
}

/// The diagnostic for a whole-document reread dated `reviewed`, after the
/// instant of evaluation `at`, on a document with a reread schedule. Both are
/// shown in `zone`, or in UTC when it is invalid. The value for `--at` is in
/// RFC 3339, the form that the option takes.
fn future_reread(
	claim: &Claim,
	reviewed: Timestamp,
	at: Timestamp,
	zone: Option<&TimeZone>,
) -> Diagnostic {
	let utc = TimeZone::utc();
	let zone = zone.unwrap_or(&utc);
	Diagnostic::new(
		DiagnosticKind::FutureReread,
		claim.location_of(format!("{}.reviewed", claim.field)),
		format!(
			"the last reread of `{}` is dated {}, after the instant of \
			 evaluation, {}. If `reviewed.at` is wrong, correct it to when the \
			 document was reread. For a historical check, use `--rev` to select \
			 a snapshot from before this reread, or use `--at {reviewed}` or a \
			 later instant",
			claim.document,
			zone.display_instant(reviewed),
			zone.display_instant(at)
		),
	)
	.about(claim.document.clone())
}

/// A live document's own facts and its next deadline. A missing document, or
/// one with a source that is missing or cannot be hashed, has no facts.
///
/// - An unattested document carries `unattested`, and its declaration's
///   clock is its only change clock.
/// - Otherwise a drifted, unattested, added or removed source, or a pattern
///   that matches no file and was never reviewed, makes it `stale`, and a
///   source whose timing is unknown makes it `timing-unknown`, `stale`,
///   `due` and `overdue` at once.
/// - The document is `due` once `at` reaches the earliest instant any
///   change deadline is due, provisional deadlines included, and `overdue`
///   once `at` reaches a change deadline that is not provisional. An
///   overdue document is always due.
/// - Its reread deadline gives `reread-due` and `reread-overdue` by the
///   same rules, and never `due` or `overdue`. A `reread-overdue` document
///   is always `reread-due`.
/// - The deadline reported is the one due first, of either kind; between a
///   provisional deadline and a started one due at the same instant, the
///   started one.
fn live_facts(
	live: &LiveDocument,
	at: Timestamp,
) -> (BTreeSet<Fact>, Option<Deadline>) {
	let changes: Vec<Deadline> = live.change_deadlines().collect();
	let reread = live.reread_deadline().copied();
	let mut facts = BTreeSet::new();
	if live.is_unjudgeable() {
		return (facts, earliest(changes.into_iter().chain(reread)));
	}

	if live.unattested.is_some() {
		facts.insert(Fact::Unattested);
	} else {
		if !live.unattested_patterns.is_empty()
			|| live.sources.iter().any(|source| source.state.is_stale())
		{
			facts.insert(Fact::Stale);
		}
		if live
			.sources
			.iter()
			.any(|source| source.timing == Timing::Unknown)
		{
			facts.extend([
				Fact::TimingUnknown,
				Fact::Stale,
				Fact::Due,
				Fact::Overdue,
			]);
		}
	}

	deadline_facts(&changes, at, [Fact::Due, Fact::Overdue], &mut facts);

	deadline_facts(
		reread.as_slice(),
		at,
		[Fact::RereadDue, Fact::RereadOverdue],
		&mut facts,
	);

	(facts, earliest(changes.into_iter().chain(reread)))
}

/// Adds `due`, the first of a pair such as `due` and `overdue`, once `at`
/// reaches the instant any of `deadlines` is due, and `overdue`, the second,
/// once it reaches the instant one that is not provisional is overdue. An
/// overdue document is always due.
fn deadline_facts(
	deadlines: &[Deadline],
	at: Timestamp,
	[due, overdue]: [Fact; 2],
	facts: &mut BTreeSet<Fact>,
) {
	if deadlines
		.iter()
		.any(|deadline| !deadline.provisional && deadline.is_overdue(at))
	{
		facts.insert(overdue);
	}

	if facts.contains(&overdue)
		|| deadlines.iter().any(|deadline| deadline.is_due(at))
	{
		facts.insert(due);
	}
}

/// How a declaration's clock is named in a diagnostic.
fn declaration_clock(claim: &Claim) -> String {
	format!("the declaration of `{}`", claim.document)
}
