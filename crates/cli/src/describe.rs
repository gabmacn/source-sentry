//! Phrases for people: subjects, facts, clocks, rules and origins.
//! `check` and `explain` share them.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use jiff::Timestamp;
use source_sentry_core::claims::{Diagnostic, DiagnosticKind, Presence};
use source_sentry_core::config::{Origin, Scope, project_of};
use source_sentry_core::evaluate::schedule::{
	Deadline, DeadlineKind, TimeZone,
};
use source_sentry_core::evaluate::settings::SettingOrigin;
use source_sentry_core::evaluate::{
	DocumentState, Evaluation, RuleOrigin, SourceReport, SourceState, Subject,
	SubjectKind, Timing,
};
use source_sentry_core::model::{
	ClassName, CommitId, DocumentId, Fact, ObjectId, RepoPath, Rule,
};
use source_sentry_core::policy::Basis;
use source_sentry_core::ports::Revision;
use source_sentry_core::report;

use crate::workspace::Workspace;

/// The first seven digits of an oid, as git abbreviates it.
pub(crate) fn short(oid: &ObjectId) -> &str {
	let hex = oid.hex();
	hex.get(..7).unwrap_or(hex)
}

/// A commit, abbreviated.
pub(crate) fn short_commit(commit: &CommitId) -> &str {
	short(&commit.0)
}

/// What was evaluated: `working tree on 4f3c2a1`, or `commit 4f3c2a1`.
pub(crate) fn revision(revision: &Revision) -> String {
	match revision {
		Revision::WorkingTree { head: Some(head) } => {
			format!("working tree on {}", short_commit(head))
		}
		Revision::WorkingTree { head: None } => {
			"working tree, before the first commit".to_owned()
		}
		Revision::Commit(commit) => format!("commit {}", short_commit(commit)),
	}
}

/// The header of a check or an explanation: the context, the instant and
/// the revision. The instant is in the project's time zone, whose IANA name
/// follows once, because an abbreviation can stand for several zones:
/// `2026-11-07 19:00 CET (Europe/Berlin)`.
pub(crate) fn header(evaluation: &Evaluation) -> String {
	let context = evaluation
		.context
		.as_ref()
		.map_or("none", |context| context.selected.name.as_str());
	let zone = evaluation.display_zone();
	let name = zone
		.distinct_name(evaluation.at)
		.map_or_else(String::new, |name| format!(" ({name})"));
	format!(
		"Context {context} · {}{name} · {}",
		zone.display_instant(evaluation.at),
		revision(&evaluation.revision)
	)
}

/// A subject's name: the document, the file, or the series as
/// `<directory>: <name>`.
pub(crate) fn subject_name(workspace: &Workspace, subject: &Subject) -> String {
	match &subject.kind {
		SubjectKind::Document(document) => {
			workspace.display_document(&document.document)
		}
		SubjectKind::Unclaimed(file) => workspace.display_path(&file.path),
		SubjectKind::Series(series) => {
			let scope = match &series.series.scope {
				Scope::Directory(directory) => workspace.display_path(directory),
				other => scope(workspace, other),
			};
			format!("{scope}: {}", series.series.name)
		}
	}
}

/// The command to register an unclaimed successor and its predecessor.
pub(crate) fn inheritance_hint(
	workspace: &Workspace,
	subject: &Subject,
) -> Option<String> {
	let SubjectKind::Unclaimed(file) = &subject.kind else {
		return None;
	};
	let predecessor = file.inherit_from.as_ref()?;
	let path = workspace.document_argument(&file.path);
	let command = format!(
		"{} track {}",
		workspace.command_prefix(),
		crate::quote::shell_word(&path)
	);
	let predecessor = workspace.display_path(predecessor);
	Some(format!(
		"Run `{command}` to inherit the declaration of `{predecessor}`"
	))
}

/// A subject's facts at `at`, the instant of the check, as one line:
/// `overdue (missed review by 2026-11-03 UTC)`. Its dates are in `zone`, the
/// time zone of the subject's project. `fresh` is left out, so a
/// passing subject reads `fresh`. A fact that a more urgent one implies is
/// left out too: an overdue document is also due and stale, a document
/// overdue for its reread is also due for it, and a document with a due
/// upstream document also has a stale one. The JSON report lists every
/// fact.
///
/// A deadline is called missed only once it has passed at `at`. A document
/// that is overdue only because a source's timing is unknown reads
/// `overdue, timing unknown`, whatever deadline its other sources set.
/// `due` and `overdue` name the deadline of a change, and `reread-due` and
/// `reread-overdue` that of a reread: `reread-due (reread by 2026-12-01
/// UTC)`.
///
/// A series is never `fresh`, so one with nothing to report reads `none`. A
/// series whose newest living entry is missing, or whose cadence could not be
/// computed, reads `not judged`.
pub(crate) fn facts(
	subject: &Subject,
	at: Timestamp,
	zone: &TimeZone,
) -> String {
	let has = |fact: Fact| subject.facts.contains(&fact);
	let change = change_deadline(subject);
	let reread = reread_deadline(subject);
	let mut phrases = Vec::new();
	for &fact in &subject.facts {
		let phrase = match fact {
			Fact::Fresh => continue,
			Fact::Stale if has(Fact::Due) || has(Fact::Overdue) => continue,
			Fact::Due if has(Fact::Overdue) => continue,
			Fact::RereadDue if has(Fact::RereadOverdue) => continue,
			Fact::UpstreamStale if has(Fact::UpstreamDue) => continue,
			Fact::Stale | Fact::Due => match &change {
				Some(deadline) => {
					format!("{fact} ({})", review_by(deadline, task(subject), zone))
				}
				None => fact.name().to_owned(),
			},
			Fact::Overdue => overdue(fact, change.as_ref(), task(subject), at, zone),
			Fact::RereadDue => match &reread {
				Some(deadline) => {
					format!("{fact} ({})", review_by(deadline, "reread", zone))
				}
				None => fact.name().to_owned(),
			},
			Fact::RereadOverdue => overdue(fact, reread.as_ref(), "reread", at, zone),
			Fact::Unattested => match unattested_since(subject, zone) {
				Some(since) => format!("unattested since {since}"),
				None => "unattested".to_owned(),
			},
			Fact::Missed => missed(subject, zone),
			Fact::TimingUnknown => "timing unknown".to_owned(),
			Fact::AwaitingSeal => "awaiting its seal".to_owned(),
			other => other.name().to_owned(),
		};
		phrases.push(phrase);
	}
	if subject.facts.is_empty()
		&& subject
			.series()
			.is_some_and(|series| !series.is_unjudgeable())
	{
		"none".to_owned()
	} else if subject.facts.is_empty() {
		// A document that is missing, or whose source or record could not be
		// checked, or a series whose newest living entry is missing or whose
		// cadence could not be computed. An error says why.
		"not judged".to_owned()
	} else if phrases.is_empty() {
		"fresh".to_owned()
	} else {
		phrases.join(", ")
	}
}

/// The phrase for `fact`, `overdue` or `reread-overdue`, whose deadline is
/// `deadline` and asks for `task`: `overdue (missed review by 2026-11-03
/// UTC)` once the deadline has passed at `at`, or `overdue (since 2026-11-03
/// UTC)` for a deadline that was due at once.
fn overdue(
	fact: Fact,
	deadline: Option<&Deadline>,
	task: &str,
	at: Timestamp,
	zone: &TimeZone,
) -> String {
	match deadline {
		Some(deadline) if is_missed(deadline, at) => match deadline.due {
			Some(due) => {
				format!("{fact} (missed {task} by {})", zone.display_date(due))
			}
			None => format!(
				"{fact} (since {})",
				zone.display_date_at(deadline.overdue_from)
			),
		},
		Some(_) | None => fact.name().to_owned(),
	}
}

/// The deadline that a subject's `stale`, `due` and `overdue` name: the
/// earliest deadline of its changes, whatever its reread deadline. For a
/// subject other than a live document, its deadline.
pub(crate) fn change_deadline(subject: &Subject) -> Option<Deadline> {
	match subject.deadline {
		Some(deadline) if deadline.kind == DeadlineKind::Change => Some(deadline),
		_ => match &subject.document()?.state {
			DocumentState::Live(live) => live.change_deadline(),
			DocumentState::Record(_) => None,
		},
	}
}

/// The reread deadline of a live document, when it has one.
pub(crate) fn reread_deadline(subject: &Subject) -> Option<Deadline> {
	match &subject.document()?.state {
		DocumentState::Live(live) => live.reread_deadline().copied(),
		DocumentState::Record(_) => None,
	}
}

/// Whether `deadline` has passed at `at`. A provisional deadline is never
/// missed, as it never makes a document overdue.
fn is_missed(deadline: &Deadline, at: Timestamp) -> bool {
	!deadline.provisional && deadline.is_overdue(at)
}

/// What a subject's deadline asks for: a review of a document, or the next
/// entry of a series.
fn task(subject: &Subject) -> &'static str {
	if subject.series().is_some() {
		"entry"
	} else {
		"review"
	}
}

/// When a deadline asks for `task`: `review by 2026-11-20 UTC`, `review at
/// once`, or `review by 2026-11-20 UTC if committed today` for a change that
/// exists only in the working tree.
fn review_by(deadline: &Deadline, task: &str, zone: &TimeZone) -> String {
	let when = deadline.due.map_or_else(
		|| format!("{task} at once"),
		|due| format!("{task} by {}", zone.display_date(due)),
	);
	if deadline.provisional && deadline.due.is_some() {
		format!("{when} if committed today")
	} else {
		when
	}
}

/// The date an unattested document's clock started, when it did.
fn unattested_since(subject: &Subject, zone: &TimeZone) -> Option<String> {
	let document = subject.document()?;
	let DocumentState::Live(live) = &document.state else {
		return None;
	};
	match live.unattested.as_ref()? {
		Timing::Started(clock) => Some(zone.display_date_at(clock.start.timestamp)),
		Timing::Idle | Timing::NotStarted(_) | Timing::Unknown | Timing::Failed => {
			None
		}
	}
}

/// A series' missed windows: `missed the window ending 2026-09-15 UTC`.
fn missed(subject: &Subject, zone: &TimeZone) -> String {
	let status = subject
		.series()
		.and_then(|series| series.cadence.as_ref())
		.and_then(|cadence| cadence.status.as_ref());
	let Some(status) = status else {
		return "missed".to_owned();
	};
	let windows: Vec<_> = status
		.missed
		.iter()
		.filter_map(|&position| status.windows.get(position))
		.collect();
	match windows.as_slice() {
		[] => "missed".to_owned(),
		[window] => format!(
			"missed the window ending {}",
			zone.display_date(window.last_day)
		),
		[.., last] => format!(
			"missed {} windows, the last ending {}",
			windows.len(),
			zone.display_date(last.last_day)
		),
	}
}

/// Shared by the human reports, once per report even for a large pattern.
pub(crate) const UNKNOWN_TIMING: &str = "An attested version missing from first-parent history may still exist \
	 on a merged branch. Its change date is unknown.";

/// How a source compares with its attestation, and when it changed:
/// `db/schema.sql changed in 7d2e9b0, counted from 2026-10-20 UTC`.
fn source_change(
	workspace: &Workspace,
	source: &SourceReport,
	zone: &TimeZone,
) -> String {
	let path = workspace.display_path(&source.path);
	// The pattern as declared, whose `/` is the document's project root.
	let pattern = if source.pattern.is_some() {
		source.declared.as_str()
	} else {
		"its pattern"
	};
	let what = match source.state {
		SourceState::Fresh => format!("{path} is unchanged"),
		SourceState::Drifted => format!("{path} changed"),
		SourceState::Unattested => format!("{path} was never attested"),
		SourceState::Added => format!("{path} newly matches {pattern}"),
		SourceState::Removed => {
			format!("{path} no longer matches {pattern}")
		}
		SourceState::Missing => format!("{path} is missing"),
		SourceState::Unhashable => format!("{path} cannot be hashed"),
	};
	format!("{what}{}", timing_suffix(&source.timing, zone))
}

/// When a change happened, as a suffix: ` in 7d2e9b0, counted from
/// 2026-10-20 UTC`. The date is the clock's, the earliest committer date from
/// that commit on, which is not the commit's own date when a later commit is
/// dated earlier.
pub(crate) fn timing_suffix(timing: &Timing, zone: &TimeZone) -> String {
	match timing {
		Timing::Idle => String::new(),
		Timing::NotStarted(_) => " in the working tree".to_owned(),
		Timing::Started(clock) => format!(
			" in {}, counted from {}",
			short_commit(&clock.start.commit),
			zone.display_date_at(clock.start.timestamp)
		),
		Timing::Unknown => ", timing unknown".to_owned(),
		Timing::Failed => ", at a time that could not be dated".to_owned(),
	}
}

/// The citation edges and reasons documents are due.
pub(crate) struct Upstreams<'a> {
	edges: BTreeMap<&'a RepoPath, Vec<&'a RepoPath>>,
	/// The status that follows each due document's name.
	due: BTreeMap<&'a RepoPath, String>,
}

/// The status that follows the name of an upstream document that is itself
/// due: its change deadline in `zone`, the time zone of its project, when it
/// is due on its own, or unknown timing when that is what makes it due.
fn due_cause(subject: &Subject, at: Timestamp, zone: &TimeZone) -> String {
	let deadline = change_deadline(subject);
	if subject.facts.contains(&Fact::TimingUnknown)
		&& deadline.is_none_or(|deadline| !deadline.is_due(at))
	{
		return "overdue, timing unknown".to_owned();
	}

	deadline.map_or_else(
		|| "due".to_owned(),
		|deadline| format!("due ({})", review_by(&deadline, "review", zone)),
	)
}

impl<'a> Upstreams<'a> {
	/// Indexes current citations, including those of unjudged intermediates,
	/// and the reasons the documents that are themselves due are due.
	pub(crate) fn new(evaluation: &'a Evaluation) -> Self {
		let mut edges: BTreeMap<_, Vec<_>> = BTreeMap::new();
		for dependency in &evaluation.dependencies {
			if let DocumentId::Local(path) = &dependency.dependent {
				edges.entry(path).or_default().push(&dependency.upstream);
			}
		}
		let own = evaluation.display_zone();
		let subjects = evaluation
			.subjects
			.iter()
			.map(|subject| (subject, None))
			.chain(evaluation.cited.iter().map(|subject| {
				let zone = subject
					.document()
					.map(|document| evaluation.cited_display_zone(&document.document));
				(subject, zone)
			}));
		let mut due = BTreeMap::new();
		for (subject, zone) in subjects {
			if subject.facts.contains(&Fact::Due)
				&& let Some(document) = subject.document()
				&& let DocumentId::Local(path) = &document.document
			{
				let zone = zone.as_ref().unwrap_or(&own);
				due
					.entry(path)
					.or_insert_with(|| due_cause(subject, evaluation.at, zone));
			}
		}
		Self { edges, due }
	}

	/// Collects each due document reachable through this citation.
	fn causes(&self, upstream: &'a RepoPath) -> BTreeMap<&'a RepoPath, &str> {
		let mut due = BTreeMap::new();
		let mut seen = BTreeSet::new();
		let mut pending = vec![upstream];
		while let Some(path) = pending.pop() {
			if !seen.insert(path) {
				continue;
			}
			if let Some(cause) = self.due.get(path) {
				due.insert(path, cause.as_str());
			}
			pending.extend(self.edges.get(path).into_iter().flatten().copied());
		}
		due
	}
}

/// Group only drift with unknown timing. Removals, new matches and
/// changes with known dates keep their own lines. `explain` and JSON
/// always list every source.
fn source_changes(
	workspace: &Workspace,
	sources: &[SourceReport],
	zone: &TimeZone,
) -> Vec<String> {
	let mut lines = Vec::new();
	let mut unknown = Vec::new();
	for source in sources.iter().filter(|source| source.state.is_stale()) {
		if source.state == SourceState::Drifted && source.timing == Timing::Unknown
		{
			unknown.push(source);
		} else {
			lines.push(source_change(workspace, source, zone));
		}
	}
	match unknown.as_slice() {
		[] => {}
		[only] => lines.push(source_change(workspace, only, zone)),
		[first, second, rest @ ..] => {
			let mut line = format!(
				"{} changed sources with unknown timing: {}, {}",
				unknown.len(),
				workspace.display_path(&first.path),
				workspace.display_path(&second.path),
			);
			if !rest.is_empty() {
				let _ = write!(line, " and {} more", rest.len());
			}
			lines.push(line);
		}
	}
	lines
}

/// The stale sources of a reviewed document, its patterns that match no file
/// and were never attested, and its stale upstreams. An unattested document's
/// sources are all unattested, which its facts already say. An upstream
/// document that is due is named with the reason it is due, from `upstreams`,
/// even through intermediate sources. A missing document has nothing to
/// review, so its sources' changes are not listed. The other dates are in
/// `zone`, the time zone of the document's project.
pub(crate) fn changes<'a>(
	workspace: &Workspace,
	upstreams: &Upstreams<'a>,
	subject: &'a Subject,
	zone: &TimeZone,
) -> Vec<String> {
	let Some(document) = subject.document() else {
		return Vec::new();
	};
	let DocumentState::Live(live) = &document.state else {
		return Vec::new();
	};
	if live.presence == Presence::Missing {
		return Vec::new();
	}

	let mut mentioned = BTreeSet::new();
	let sources = if live.unattested.is_none() {
		let mut lines = source_changes(workspace, &live.sources, zone);
		lines.extend(live.unattested_patterns.iter().map(|source| {
			format!(
				"{} matches no file and was never attested, declared{}",
				source.declared,
				timing_suffix(&source.timing, zone)
			)
		}));
		lines
	} else {
		Vec::new()
	};
	sources
		.into_iter()
		.chain(live.stale_upstreams.iter().map(|upstream| {
			let path = workspace.display_path(upstream);
			if !live.due_upstreams.contains(upstream) {
				return format!("its source {path} is not up to date");
			}

			let mut due = upstreams.causes(upstream);
			let direct = due.remove(upstream);
			let causes: Vec<_> = due
				.into_iter()
				.filter(|(path, _)| {
					// A direct citation gets its own line. Name other due
					// documents on the first route that reaches them.
					!live.due_upstreams.contains(path) && mentioned.insert(*path)
				})
				.map(|(path, cause)| {
					let name = workspace.display_path(path);
					format!("{name}, which is {cause}")
				})
				.collect();

			match (direct, causes.is_empty()) {
				(Some(cause), true) => {
					format!("its source {path} is {cause}")
				}
				(Some(cause), false) => format!(
					"its source {path} is {cause} and waits on {}",
					causes.join(" and ")
				),
				(None, true) => {
					format!("its source {path} waits on a document that is due")
				}
				(None, false) => {
					format!("its source {path} waits on {}", causes.join(" and "))
				}
			}
		}))
		.collect()
}

/// The rules that decided a subject's outcome, one line each, with the
/// facts each decided: `production: privacy + stale, overdue → fail
/// (.source-sentry/source-sentry.yaml:20)`. A fallback decides without a
/// rule, so it has no line.
pub(crate) fn deciding_rules(
	workspace: &Workspace,
	evaluation: &Evaluation,
	subject: &Subject,
) -> Vec<String> {
	let Some(judgement) = &subject.judgement else {
		return Vec::new();
	};
	// Each deciding rule, as its origin and condition, with the facts it
	// decided, in the order the facts come.
	let mut lines: Vec<(String, String, Vec<Fact>)> = Vec::new();
	for fact in &judgement.facts {
		let Basis::Rule(reference) = fact.basis else {
			continue;
		};
		if fact.outcome != judgement.outcome {
			continue;
		}
		let Some(applied) = evaluation.rule(subject, reference) else {
			continue;
		};
		let origin = rule_origin(workspace, &applied.origin);
		let condition = rule_condition(&applied.rule);
		match lines.iter_mut().find(|(known, known_condition, _)| {
			*known == origin && *known_condition == condition
		}) {
			Some((_, _, facts)) => facts.push(fact.fact),
			None => lines.push((origin, condition, vec![fact.fact])),
		}
	}
	let context = evaluation
		.context
		.as_ref()
		.map_or("", |context| context.selected.name.as_str());
	lines
		.into_iter()
		.map(|(origin, condition, facts)| {
			let facts: Vec<&str> = facts.iter().map(|fact| fact.name()).collect();
			format!(
				"{context}: {condition}{} → {} ({origin})",
				facts.join(", "),
				judgement.outcome
			)
		})
		.collect()
}

/// A rule's classes, as a prefix: `privacy + `, or nothing for any class.
fn rule_condition(rule: &Rule) -> String {
	if rule.classes.is_empty() {
		String::new()
	} else {
		let classes: Vec<&str> =
			rule.classes.iter().map(ClassName::as_str).collect();
		format!("{} + ", classes.join(", "))
	}
}

/// A rule in full: `privacy + stale, overdue → fail`.
pub(crate) fn rule(rule: &Rule) -> String {
	let facts: Vec<&str> = rule.facts.iter().map(|fact| fact.name()).collect();
	format!(
		"{}{} → {}",
		rule_condition(rule),
		facts.join(", "),
		rule.outcome
	)
}

/// Where a rule comes from, briefly.
pub(crate) fn rule_origin(
	workspace: &Workspace,
	origin: &RuleOrigin,
) -> String {
	match origin {
		RuleOrigin::Context {
			definition: Some(definition),
			..
		}
		| RuleOrigin::Scoped(definition) => config_origin(workspace, definition),
		RuleOrigin::Context {
			definition: None, ..
		} => "built-in".to_owned(),
	}
}

/// Where a config value comes from: `docs/source-sentry.yaml:7`, with the
/// presets it was imported through, or `built-in`.
pub(crate) fn config_origin(workspace: &Workspace, origin: &Origin) -> String {
	let Origin::Config(origin) = origin else {
		return "built-in".to_owned();
	};
	let mut text = workspace.display_path(&origin.file);
	if let Some(position) = origin.position {
		let _ = write!(text, ":{}", position.line);
	}
	if !origin.import_chain.is_empty() {
		let chain: Vec<String> = origin
			.import_chain
			.iter()
			.map(|file| workspace.display_path(file))
			.collect();
		let _ = write!(text, ", imported through {}", chain.join(" → "));
	}
	text
}

/// Where an effective setting comes from, with the scope of a config.
pub(crate) fn setting_origin(
	workspace: &Workspace,
	origin: &SettingOrigin,
) -> String {
	match origin {
		SettingOrigin::BuiltIn | SettingOrigin::Config(Origin::BuiltIn) => {
			"built-in".to_owned()
		}
		SettingOrigin::Config(full @ Origin::Config(origin)) => format!(
			"{} (for {})",
			config_origin(workspace, full),
			scope(workspace, &origin.scope)
		),
		SettingOrigin::Declaration { file, field } => {
			format!("{} `{field}`", workspace.display_path(file))
		}
	}
}

/// A subject's deadline in full; see [`deadline`]. A series asks for its
/// next entry rather than a review.
pub(crate) fn subject_deadline(
	subject: &Subject,
	zone: &TimeZone,
) -> Option<String> {
	let deadline = subject.deadline.as_ref()?;
	let text = self::deadline(deadline, zone);
	Some(match subject.series() {
		Some(_) => text.replacen("review", "entry", 1),
		None => text,
	})
}

/// A deadline in full: `review by 2026-11-03 UTC: due from 2026-11-03 00:00
/// UTC, overdue from 2026-11-04 00:00 UTC`, or `reread by …` for a reread
/// deadline. A provisional deadline says that it holds only if the change
/// is committed now.
pub(crate) fn deadline(deadline: &Deadline, zone: &TimeZone) -> String {
	let task = match deadline.kind {
		DeadlineKind::Change => "review",
		DeadlineKind::Reread => "reread",
	};
	let due = deadline.due.map(|due| zone.display_date(due));
	match (due, deadline.provisional) {
		(Some(due), false) => format!(
			"{task} by {due}: due from {}, overdue from {}",
			zone.display_instant(deadline.due_from),
			zone.display_instant(deadline.overdue_from)
		),
		(None, false) => format!(
			"{task} at once: due and overdue from {}",
			zone.display_instant(deadline.overdue_from)
		),
		(Some(due), true) => format!(
			"{task} by {due} if committed now: due from {}, overdue from {}; \
			 it moves when the change is committed",
			zone.display_instant(deadline.due_from),
			zone.display_instant(deadline.overdue_from)
		),
		(None, true) => format!(
			"{task} at once: due now, and overdue once the change is committed"
		),
	}
}

/// The command that clears a document whose only pending work is a reread
/// of the whole document, `reread-due` or `reread-overdue` and no other
/// fact, as a sentence: ``Reread it whole, then run `source-sentry attest
/// docs/host.md --reread` ``. `None` for any other subject.
pub(crate) fn reread_hint(
	workspace: &Workspace,
	subject: &Subject,
) -> Option<String> {
	let document = subject.document()?;
	let only_reread = subject
		.facts
		.iter()
		.all(|fact| matches!(fact, Fact::RereadDue | Fact::RereadOverdue));
	if !only_reread || !subject.facts.contains(&Fact::RereadDue) {
		return None;
	}

	let argument = match &document.document {
		DocumentId::Local(path) => workspace.document_argument(path),
		DocumentId::Remote(_) => workspace.display_document(&document.document),
	};
	let command = format!(
		"{} attest {} --reread",
		workspace.command_prefix(),
		crate::quote::shell_word(&argument)
	);
	Some(format!("Reread it whole, then run `{command}`"))
}

/// "1 failing", "2 warnings": a count and its noun.
pub(crate) fn count(count: usize, singular: &str, plural: &str) -> String {
	if count == 1 {
		format!("1 {singular}")
	} else {
		format!("{count} {plural}")
	}
}

/// A free-form name, such as an owner's, as written, or quoted with escapes
/// when it holds a control character: a line break would end the line it is
/// shown on, and an escape sequence would reach the terminal.
pub(crate) fn name(name: &str) -> Cow<'_, str> {
	if name.chars().any(char::is_control) {
		Cow::Owned(format!("{name:?}"))
	} else {
		Cow::Borrowed(name)
	}
}

/// Names separated by commas, or `none`; see [`name`].
pub(crate) fn names<T: AsRef<str>>(names: &[T]) -> String {
	if names.is_empty() {
		"none".to_owned()
	} else {
		names
			.iter()
			.map(|each| name(each.as_ref()))
			.collect::<Vec<_>>()
			.join(", ")
	}
}

/// A scope with directory paths relative to the current directory.
pub(crate) fn scope(workspace: &Workspace, value: &Scope) -> String {
	match value {
		Scope::Directory(directory) => {
			format!("directory:{}", workspace.display_path(directory))
		}
		other => report::scope(other),
	}
}

/// What `diagnostic` says when it reports an entry declared outside its
/// project, with the `track` command that moves it written to run where the
/// user started. `None` for every other diagnostic, whose own message
/// stands.
pub(crate) fn stranded_declaration(
	workspace: &Workspace,
	projects: &BTreeSet<RepoPath>,
	diagnostic: &Diagnostic,
) -> Option<String> {
	let Some(DocumentId::Local(path)) = &diagnostic.document else {
		return None;
	};
	let is_entry = diagnostic
		.location
		.field
		.as_deref()
		.is_some_and(|field| field.starts_with("documents["));
	if diagnostic.kind != DiagnosticKind::OutsideAuthority || !is_entry {
		return None;
	}

	let project = project_of(projects, path);
	if project_of(projects, &diagnostic.location.file) == project {
		return None;
	}

	let from = diagnostic.location.file.parent().unwrap_or(RepoPath::ROOT);
	// Both authority checks record the nearest lockfile when they find
	// one. A move across projects can only use one in the destination.
	let to = diagnostic
		.related
		.iter()
		.filter_map(|location| location.file.parent())
		.find(|directory| directory.starts_with(&project))
		.unwrap_or(project);
	let placement = |directory: &RepoPath| {
		crate::quote::shell_word(&format!(
			"lockfile:{}",
			workspace.display_path(directory)
		))
	};

	Some(format!(
		"`{}` is declared outside its project. Run `{} track {} --from {} --to {}` \
		 to move the declaration into its project",
		workspace.display_path(path),
		workspace.command_prefix(),
		crate::quote::shell_word(&workspace.document_argument(path)),
		placement(&from),
		placement(&to)
	))
}

#[cfg(test)]
mod tests {
	use std::collections::BTreeSet;

	use jiff::{Timestamp, civil::Date};
	use source_sentry_core::claims::{Mode, Presence};
	use source_sentry_core::config::DocumentDefaults;
	use source_sentry_core::evaluate::schedule::{Deadline, DeadlineKind};
	use source_sentry_core::evaluate::settings::EffectiveSettings;
	use source_sentry_core::evaluate::{
		DocumentState, DocumentSubject, LiveDocument, Subject, SubjectKind,
	};
	use source_sentry_core::model::{DocumentId, Fact, RepoPath};

	use super::{TimeZone, facts};

	/// An instant written in RFC 3339.
	fn instant(text: &str) -> Timestamp {
		text.parse().expect("a valid instant")
	}

	/// A path in the repository.
	fn path(text: &str) -> RepoPath {
		RepoPath::new(text).expect("a valid path")
	}

	/// The deadline of a source whose timing is known: review by 2026-12-15.
	fn known_deadline(provisional: bool) -> Deadline {
		Deadline {
			due: Some(Date::new(2026, 12, 15).expect("a valid date")),
			due_from: instant("2026-12-15T00:00:00Z"),
			overdue_from: instant("2026-12-16T00:00:00Z"),
			provisional,
			kind: DeadlineKind::Change,
		}
	}

	/// A document with a source whose timing is unknown, which makes it
	/// stale, due, overdue and timing-unknown at once, and the deadline its
	/// other sources set.
	fn timing_unknown(deadline: Option<Deadline>) -> Subject {
		Subject {
			kind: SubjectKind::Document(DocumentSubject {
				document: DocumentId::Local(path("doc.md")),
				mode: Mode::LocalLockfile,
				declared_in: path("source-sentry.lock"),
				field: "documents[\"doc.md\"]".to_owned(),
				state: DocumentState::Live(LiveDocument {
					presence: Presence::Present,
					unattested: None,
					reread: None,
					sources: Vec::new(),
					unattested_patterns: Vec::new(),
					stale_upstreams: Vec::new(),
					due_upstreams: Vec::new(),
				}),
				awaiting_seal: None,
			}),
			settings: EffectiveSettings::new(&DocumentDefaults::default(), None),
			facts: BTreeSet::from([
				Fact::Stale,
				Fact::Due,
				Fact::Overdue,
				Fact::TimingUnknown,
			]),
			deadline,
			deadline_errors: BTreeSet::new(),
			scoped_rules: Vec::new(),
			judgement: None,
		}
	}

	/// A deadline a month ahead is not missed, even though the unknown
	/// timing makes the document overdue now.
	#[test]
	fn unknown_timing_does_not_call_a_future_deadline_missed() {
		let subject = timing_unknown(Some(known_deadline(false)));
		assert_eq!(
			facts(&subject, instant("2026-11-16T12:00:00Z"), &TimeZone::utc()),
			"overdue, timing unknown"
		);
	}

	/// Once the deadline of a source whose timing is known has passed, the
	/// line says it was missed, as for any overdue document.
	#[test]
	fn unknown_timing_with_a_passed_deadline_names_the_missed_date() {
		let subject = timing_unknown(Some(known_deadline(false)));
		assert_eq!(
			facts(&subject, instant("2026-12-16T00:00:00Z"), &TimeZone::utc()),
			"overdue (missed review by 2026-12-15 UTC), timing unknown"
		);
	}

	/// With no other clock, the line names no deadline.
	#[test]
	fn unknown_timing_alone_names_no_deadline() {
		let subject = timing_unknown(None);
		assert_eq!(
			facts(&subject, instant("2026-11-16T12:00:00Z"), &TimeZone::utc()),
			"overdue, timing unknown"
		);
	}

	/// A provisional deadline never makes a document overdue, so it is
	/// never called missed, even once its date has passed.
	#[test]
	fn a_provisional_deadline_is_never_called_missed() {
		let subject = timing_unknown(Some(known_deadline(true)));
		assert_eq!(
			facts(&subject, instant("2026-12-20T00:00:00Z"), &TimeZone::utc()),
			"overdue, timing unknown"
		);
	}
}
