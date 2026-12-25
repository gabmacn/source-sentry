//! Schedules resolved for an evaluation: what documents on one cadence share,
//! what each keeps for itself, and where a date outside the calendar is
//! reported.

use jiff::civil::Date;
use serde_json::json;

use super::{
	DOCS_LOCK, REPOSITORY, Repo, day, document, evaluate, kinds, lockfile,
};
use crate::claims::{Diagnostic, DiagnosticKind};
use crate::config::ConfigSet;
use crate::evaluate::run::model::Evaluation;
use crate::evaluate::run::scopes::Scopes;
use crate::evaluate::schedule::{EffectiveSchedule, TimeZone};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::RepoPath;
use crate::testing::{FakeHistory, FakeSnapshot};

/// A repository config whose cadence falls on Mondays, from 5 January 2026.
const WEEKLY: &str = "version: 1
schedule:
  cadence:
    dtstart: 2026-01-05
    rrule: 'FREQ=WEEKLY'
";

/// The repository's settings with each of `graces`, and their schedules as
/// one evaluation resolves them, in that order.
fn schedules(
	scopes: &mut Scopes<'_>,
	graces: &[u32],
) -> Vec<(EffectiveSettings, EffectiveSchedule)> {
	let (defaults, _) = scopes.of_directory(&RepoPath::ROOT);
	let base = EffectiveSettings::new(&defaults, None);
	graces
		.iter()
		.map(|&grace| {
			let mut settings = base.clone();
			settings.grace.value = grace;
			let schedule = scopes.schedule(&settings).unwrap();
			(settings, schedule)
		})
		.collect()
}

/// The repository's configs.
fn configs(config: &str) -> ConfigSet {
	let repo = Repo::new(&[(REPOSITORY, config)]);
	ConfigSet::load_project(&repo.checkout(), &RepoPath::ROOT).unwrap()
}

#[test]
fn schedules_on_one_cadence_share_its_expansion_whatever_their_grace() {
	let configs = configs(WEEKLY);
	let mut scopes = Scopes::new(&configs, None);
	let resolved = schedules(&mut scopes, &[0, 3, 10, 3]);
	assert_eq!(scopes.expansions(), 1);
	let graces: Vec<u32> = resolved
		.iter()
		.map(|(_, schedule)| schedule.grace)
		.collect();
	assert_eq!(graces, [0, 3, 10, 3]);

	let (defaults, _) = scopes.of_directory(&RepoPath::ROOT);
	let mut other = EffectiveSettings::new(&defaults, None);
	let cadence = other.cadence.value.as_mut().unwrap();
	cadence.rrule = "FREQ=WEEKLY;INTERVAL=2".to_owned();
	scopes.schedule(&other).unwrap();
	assert_eq!(scopes.expansions(), 2);
}

/// Each schedule on a shared cadence keeps its own grace, whichever of them
/// first expands the cadence furthest.
#[test]
fn deadlines_on_a_shared_cadence_keep_each_schedules_grace() {
	let configs = configs(WEEKLY);
	let mut scopes = Scopes::new(&configs, None);
	let zone = TimeZone::new("UTC").unwrap();
	// A Wednesday.
	let start: jiff::Timestamp = "2026-01-07T12:00:00Z".parse().unwrap();
	let expected = [
		(400, "2027-02-15"),
		(20, "2026-02-02"),
		(6, "2026-01-19"),
		(3, "2026-01-12"),
		(0, "2026-01-12"),
	];
	let graces: Vec<u32> = expected.iter().map(|&(grace, _)| grace).collect();
	for ((settings, schedule), (grace, due)) in
		schedules(&mut scopes, &graces).iter().zip(expected)
	{
		let due: Date = due.parse().unwrap();
		let deadline = schedule.deadline(start, &zone).unwrap();
		assert_eq!(deadline.due, Some(due), "grace {grace}");
		let alone = EffectiveSchedule::new(&settings.schedule()).unwrap();
		assert_eq!(*schedule, alone, "grace {grace}");
		assert_eq!(deadline, alone.deadline(start, &zone).unwrap());
	}
	assert_eq!(scopes.expansions(), 1);
}

/// Asserts that `evaluation` reports one date outside the calendar, at
/// `expected`, and advises `remedy`.
fn assert_overflow(evaluation: &Evaluation, expected: &str, remedy: &str) {
	assert_eq!(kinds(evaluation), [DiagnosticKind::DateOutOfRange]);
	let Diagnostic {
		location, message, ..
	} = &evaluation.diagnostics[0];

	let line = location.line.expect("a written line");
	let field = location.field.as_deref().expect("a field");
	assert_eq!(format!("{}:{line} {field}", location.file), expected);
	assert!(message.ends_with(remedy), "{message}");
}

/// Evaluates `files`, committed and never reviewed.
fn evaluated(files: &[(&str, &str)]) -> Evaluation {
	Repo::new(files).evaluate(day(1), None)
}

/// The remedy for a grace period that leaves the calendar.
const SHORTEN: &str = "Shorten the grace period";

/// A document whose settings are all inherited.
const PLAIN: (&str, &str) = ("docs/a.md", "---\nsource-sentry: {}\n---\n# A\n");

/// Each declared grace period that leaves the calendar is reported on its
/// own, about its document, and only that document's deadline fails.
#[test]
fn a_declared_grace_outside_the_calendar_names_its_document() {
	let repo = Repo::new(&[
		(
			"docs/a.md",
			"---\nsource-sentry:\n  schedule:\n    grace: 4000000\n---\n# A\n",
		),
		("docs/b.md", "# B\n"),
		("docs/c.md", "---\nsource-sentry: {}\n---\n# C\n"),
		(
			DOCS_LOCK,
			&lockfile(&json!({"b.md": {"schedule": {"grace": u32::MAX}}})),
		),
	]);
	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::DateOutOfRange; 2]);

	for (file, declared_in, field) in [
		("docs/a.md", "docs/a.md", "source-sentry.schedule.grace"),
		("docs/b.md", DOCS_LOCK, "documents[\"b.md\"].schedule.grace"),
	] {
		let subject = document(&evaluation, file);
		let diagnostic = evaluation
			.diagnostics
			.iter()
			.find(|diagnostic| {
				diagnostic.document.as_ref()
					== subject.document().map(|subject| &subject.document)
			})
			.unwrap_or_else(|| panic!("no diagnostic about {file}"));
		assert_eq!(diagnostic.location.file.as_str(), declared_in);
		assert_eq!(diagnostic.location.field.as_deref(), Some(field));
		assert!(diagnostic.location.line.is_some(), "{file}");
		assert!(
			diagnostic.message.ends_with(SHORTEN),
			"{}",
			diagnostic.message
		);
		assert_eq!(
			subject.deadline_errors,
			[(diagnostic.kind, diagnostic.location.clone())].into()
		);
	}
	assert!(
		document(&evaluation, "docs/c.md")
			.deadline_errors
			.is_empty()
	);
}

/// A configured grace period that leaves the calendar is reported where the
/// config, or the preset it imports, writes it, even when another config
/// writes the cadence.
#[test]
fn a_configured_grace_outside_the_calendar_names_its_config() {
	let grace = "schedule:\n  grace: 4000000\n";
	assert_overflow(
		&evaluated(&[
			(REPOSITORY, WEEKLY),
			("docs/source-sentry.yaml", grace),
			PLAIN,
		]),
		"docs/source-sentry.yaml:2 schedule.grace",
		SHORTEN,
	);
	assert_overflow(
		&evaluated(&[
			(REPOSITORY, "version: 1\nimports: [slow]\n"),
			(".source-sentry/presets/slow.yaml", grace),
			PLAIN,
		]),
		".source-sentry/presets/slow.yaml:2 schedule.grace",
		SHORTEN,
	);
	assert_overflow(
		&evaluated(&[(REPOSITORY, &format!("version: 1\n{grace}")), PLAIN]),
		".source-sentry/source-sentry.yaml:3 schedule.grace",
		SHORTEN,
	);
}

/// A series' window that leaves the calendar names the grace period the
/// series writes, or the one it inherits.
#[test]
fn a_series_grace_outside_the_calendar_names_where_it_is_written() {
	let series = "series:
  audits:
    pattern: 'audits/audit-(?P<version>\\d+)\\.md'
    version-kind: integer
    lifecycle: records-only
";
	let own = format!(
		"version: 1\n{series}    schedule:\n      cadence:\n        dtstart: \
		 2026-01-05\n        rrule: 'FREQ=WEEKLY'\n      grace: 4000000\n"
	);
	assert_overflow(
		&evaluated(&[(REPOSITORY, &own)]),
		".source-sentry/source-sentry.yaml:11 series.audits.schedule.grace",
		SHORTEN,
	);

	let inherited = format!("{WEEKLY}  grace: 4000000\n{series}");
	assert_overflow(
		&evaluated(&[(REPOSITORY, &inherited)]),
		".source-sentry/source-sentry.yaml:6 schedule.grace",
		SHORTEN,
	);
}

/// A cadence whose next date is the last of the calendar has no overdue date
/// whatever the grace period is, so the cadence is what is reported.
#[test]
fn a_cadence_outside_the_calendar_is_not_blamed_on_the_grace() {
	let config = "version: 1
schedule:
  grace: 3
  cadence:
    dtstart: 9999-12-31
    rrule: 'FREQ=YEARLY'
";
	let mut history = FakeHistory::new();
	let at = "9800-01-01T00:00:00Z".parse().unwrap();
	history.commit(
		at,
		&[
			(REPOSITORY, Some(config.as_bytes())),
			(PLAIN.0, Some(PLAIN.1.as_bytes())),
		],
	);

	let snapshot = FakeSnapshot::checkout(&history);
	assert_overflow(
		&evaluate(&history, &snapshot, at, None),
		".source-sentry/source-sentry.yaml:4 schedule.cadence",
		"Check the cadence's dates",
	);
}
