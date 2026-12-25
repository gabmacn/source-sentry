//! Contexts, unclaimed files, errors and exit codes.

use serde_json::json;

use super::{
	CONFIG, DOCS_LOCK, REPOSITORY, Repo, assert_clean, attested, day, document,
	evaluate, facts, gates, kinds, lockfile, outcome, timing,
};
use crate::claims::{DiagnosticKind, Severity, discover};
use crate::config::{ConfigSet, Origin};
use crate::evaluate::run::scopes::project_location;
use crate::evaluate::run::{RuleOrigin, SubjectKind, Timing, check};
use crate::evaluate::settings::SettingOrigin;
use crate::model::{Fact, Outcome};
use crate::policy::{Basis, ContextOrigin, ExitCode, RuleRef, Threshold};
use crate::ports::{Canonical, Refusal};
use crate::testing::path;

/// A repository whose privacy policy, `docs/privacy.md`, has a week of grace
/// and a source that changed on day 2.
fn privacy_policy() -> Repo {
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("src/a.rs", "v1"),
		("docs/privacy.md", "# Privacy\n"),
		(
			DOCS_LOCK,
			&lockfile(&json!({"privacy.md": {
				"classes": ["privacy"],
				"schedule": {"grace": 7},
				"sources": [attested("/src/a.rs", "v1")],
			}})),
		),
	]);
	repo.commit(2, &[("src/a.rs", Some("v2"))]);
	repo
}

/// In production, a stale privacy policy fails both gates during its grace
/// period; the built-in default context gives it a notice until it is due,
/// and warns from its due day.
#[test]
fn a_stale_privacy_policy_fails_in_production_and_is_a_notice_by_default() {
	let repo = privacy_policy();

	let production = repo.evaluate(day(3), Some("production"));
	assert_clean(&production);
	let subject = document(&production, "docs/privacy.md");
	assert_eq!(facts(subject), [Fact::Stale]);
	assert_eq!(outcome(subject), Outcome::Fail);
	let judgement = subject.judgement.as_ref().unwrap();
	assert_eq!(judgement.facts[0].basis, Basis::Rule(RuleRef::Context(1)));
	let rule = production.rule(subject, RuleRef::Context(1)).unwrap();
	assert_eq!(rule.rule.outcome, Outcome::Fail);
	let RuleOrigin::Context { name, origin, .. } = rule.origin else {
		panic!("a context rule");
	};
	assert_eq!(
		(name.as_str(), origin),
		("production", ContextOrigin::Repository)
	);
	assert_eq!(gates(&production), (ExitCode::Failure, ExitCode::Failure));

	let default = repo.evaluate(day(3), None);
	assert_clean(&default);
	let subject = document(&default, "docs/privacy.md");
	assert_eq!(outcome(subject), Outcome::Notice);
	assert_eq!(
		default.context.as_ref().unwrap().selected.origin,
		ContextOrigin::BuiltIn { version: 1 }
	);
	assert_eq!(
		gates(&default),
		(ExitCode::BelowThreshold, ExitCode::BelowThreshold)
	);

	// Drift on 3 January plus seven days: due on 10 January.
	let due = repo.evaluate(day(9), None);
	assert_clean(&due);
	let subject = document(&due, "docs/privacy.md");
	assert_eq!(facts(subject), [Fact::Stale, Fact::Due]);
	assert_eq!(outcome(subject), Outcome::Warn);
	assert_eq!(gates(&due), (ExitCode::Warning, ExitCode::BelowThreshold));
}

/// An unclaimed file is judged with the classes its
/// directory inherits from its root's config.
#[test]
fn an_unclaimed_file_is_judged_with_its_roots_classes() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("docs/source-sentry.yaml", "classes: ['privacy']\n"),
		(DOCS_LOCK, &lockfile(&json!({}))),
		("docs/legal/stray.md", "# Stray\n"),
	]);
	let evaluation = repo.evaluate(day(1), Some("production"));
	assert_clean(&evaluation);
	let subject = evaluation
		.subjects
		.iter()
		.find(|subject| matches!(subject.kind, SubjectKind::Unclaimed(_)))
		.unwrap();
	assert_eq!(facts(subject), [Fact::Unclaimed]);
	assert_eq!(subject.settings.classes.value[0].as_str(), "privacy");
	assert!(matches!(
		subject.settings.classes.origin,
		SettingOrigin::Config(_)
	));
	assert_eq!(outcome(subject), Outcome::Fail);

	let default = repo.evaluate(day(1), None);
	assert_eq!(
		gates(&default),
		(ExitCode::Warning, ExitCode::BelowThreshold)
	);
}

/// An unknown context is a configuration error, and no
/// subject is judged.
#[test]
fn an_unknown_context_is_a_configuration_error() {
	let repo = privacy_policy();
	let evaluation = repo.evaluate(day(3), Some("prodution"));
	assert_eq!(kinds(&evaluation), [DiagnosticKind::UnknownContext]);
	assert!(evaluation.context.is_none());
	assert!(
		evaluation
			.subjects
			.iter()
			.all(|subject| subject.judgement.is_none())
	);
	// Facts do not depend on the context.
	assert_eq!(
		facts(document(&evaluation, "docs/privacy.md")),
		[Fact::Stale]
	);
	assert_eq!(
		gates(&evaluation),
		(
			ExitCode::ConfigurationOrIntegrity,
			ExitCode::ConfigurationOrIntegrity
		)
	);
}

/// An unknown context points at the config of the project being checked:
/// a nested project's own config, not the repository's.
#[test]
fn an_unknown_context_points_at_its_projects_config() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("child/.source-sentry/source-sentry.yaml", "version: 1\n"),
		("child/doc.md", "# Doc\n"),
	]);
	let snapshot = repo.checkout();
	for (start, config) in [
		("child", "child/.source-sentry/source-sentry.yaml"),
		("", REPOSITORY),
	] {
		let configs = ConfigSet::load_project(&snapshot, &path(start)).unwrap();
		let inventory = discover(&snapshot, &configs).unwrap();
		let evaluation = check(
			&snapshot,
			&repo.history,
			&configs,
			&inventory,
			day(1),
			Some("nonexistent"),
		)
		.unwrap();
		assert_eq!(kinds(&evaluation), [DiagnosticKind::UnknownContext]);
		let location = &evaluation.diagnostics[0].location;
		assert_eq!(location.file, path(config), "{start:?}");
		assert_eq!(location.field.as_deref(), Some("define.contexts"));
	}
}

/// A setting with no file of its own, such as the built-in time zone, is
/// located at the config of the project being checked: a nested project's
/// own config, not the repository's.
#[test]
fn a_built_in_setting_is_located_at_its_projects_config() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("child/.source-sentry/source-sentry.yaml", "version: 1\n"),
	]);
	let snapshot = repo.checkout();
	for (start, config) in [
		("child", "child/.source-sentry/source-sentry.yaml"),
		("", REPOSITORY),
	] {
		let configs = ConfigSet::load_project(&snapshot, &path(start)).unwrap();
		let zone = configs.time_zone();
		assert_eq!(zone.origin, Origin::BuiltIn, "{start:?}");
		let location = project_location(&configs, &zone.origin, "time-zone");
		assert_eq!(location.file, path(config), "{start:?}");
		assert_eq!(location.field.as_deref(), Some("time-zone"));
		assert_eq!((location.line, location.column), (None, None));
	}
}

/// A preset that defines a context whose only rule has an empty `facts`
/// list.
const EMPTY_FACTS_PRESET: &str = "define:
  contexts:
    never:
      fallback: pass
      rules:
        - facts: []
          outcome: fail
";

/// A defining preset's invalid context is one configuration error at its
/// rule, whether or not the repository config imports the preset.
#[test]
fn a_presets_invalid_context_is_reported_whether_or_not_it_is_imported() {
	let preset = ".source-sentry/presets/unused.yaml";
	for config in [
		"version: 1
",
		"version: 1
imports: [unused]
",
	] {
		let repo = Repo::new(&[(REPOSITORY, config), (preset, EMPTY_FACTS_PRESET)]);
		let evaluation = repo.evaluate(day(1), None);
		assert_eq!(
			kinds(&evaluation),
			[DiagnosticKind::InvalidContext],
			"{config}"
		);
		let diagnostic = &evaluation.diagnostics[0];
		assert_eq!(diagnostic.location.file.as_str(), preset);
		assert_eq!(
			(diagnostic.location.line, diagnostic.location.column),
			(Some(6), Some(11))
		);
		assert_eq!(
			diagnostic.location.field.as_deref(),
			Some("define.contexts.never.rules[0]")
		);
		assert!(
			diagnostic
				.message
				.contains("rule 1 has an empty `facts` list")
		);
		assert_eq!(
			gates(&evaluation),
			(
				ExitCode::ConfigurationOrIntegrity,
				ExitCode::ConfigurationOrIntegrity
			)
		);
	}
}

/// A preset that is not imported is validated against the classes it defines
/// itself as well as the declared ones.
#[test]
fn an_unimported_presets_context_may_use_the_classes_it_defines() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(
			".source-sentry/presets/legal.yaml",
			"define:
  classes:
    legal: {}
  contexts:
    audit:
      fallback: pass
      rules:
        - classes: ['legal', 'privacy']
          facts: ['stale']
          outcome: fail
",
		),
	]);
	assert_clean(&repo.evaluate(day(1), None));
}

/// A source behind an unsupported filter is left out of
/// the facts, and the evaluation is incomplete: exit 4.
#[test]
fn an_unsupported_filter_is_an_operational_error() {
	let repo = privacy_policy();
	let snapshot = repo.checkout().with_canonical(
		"src/a.rs",
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "crypt".to_owned(),
			attribute_origin: ".gitattributes:3".to_owned(),
		}),
	);
	let evaluation = evaluate(&repo.history, &snapshot, day(3), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::UnsupportedFilter]);
	let diagnostic = &evaluation.diagnostics[0];
	assert_eq!(diagnostic.severity(), Severity::Operational);
	assert!(
		diagnostic
			.message
			.contains("unsupported clean filter crypt")
	);
	// A source that cannot be hashed leaves the document with no fact: the
	// error says why, and `fresh` would claim more than is known.
	assert_eq!(facts(document(&evaluation, "docs/privacy.md")), []);
	assert!(!evaluation.is_complete());
	assert_eq!(
		gates(&evaluation),
		(ExitCode::Operational, ExitCode::Operational)
	);
}

/// A submodule source is a configuration error at the
/// declaration that names it.
#[test]
fn a_submodule_source_is_a_configuration_error() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("vendor/lib", "Subproject commit"),
		("docs/a.md", "# A\n"),
		(
			DOCS_LOCK,
			&lockfile(&json!({"a.md": {
				"sources": [attested("/vendor/lib", "Subproject commit")],
			}})),
		),
	]);
	let snapshot = repo
		.checkout()
		.with_canonical("vendor/lib", Canonical::Refused(Refusal::Submodule));
	let evaluation = evaluate(&repo.history, &snapshot, day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::Submodule]);
	let diagnostic = &evaluation.diagnostics[0];
	assert_eq!(diagnostic.location.file.as_str(), DOCS_LOCK);
	assert_eq!(
		diagnostic.location.field.as_deref(),
		Some("documents[\"a.md\"].sources[0].path")
	);
	assert_eq!(
		gates(&evaluation),
		(
			ExitCode::ConfigurationOrIntegrity,
			ExitCode::ConfigurationOrIntegrity
		)
	);
}

/// A drift search that reaches a shallow boundary is exit 4.
#[test]
fn a_shallow_history_is_an_operational_error() {
	let mut repo = privacy_policy();
	let head = repo.commit(3, &[("src/a.rs", Some("v3"))]);
	repo.history.make_shallow_at(&head);
	let evaluation = repo.evaluate(day(4), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::ShallowHistory]);
	assert!(
		evaluation.diagnostics[0]
			.message
			.contains("the history is shallow")
	);
	assert_eq!(
		timing(&evaluation, "docs/privacy.md", "src/a.rs"),
		&Timing::Failed
	);
	// Still stale, but without a deadline.
	let subject = document(&evaluation, "docs/privacy.md");
	assert_eq!(facts(subject), [Fact::Stale]);
	assert_eq!(subject.deadline, None);
	assert_eq!(
		gates(&evaluation),
		(ExitCode::Operational, ExitCode::Operational)
	);
}

/// A clock dated more than a day after the evaluation instant is
/// an operational error, never replaced by the instant.
#[test]
fn a_future_dated_clock_is_an_operational_error() {
	let repo = privacy_policy();
	let evaluation = repo.evaluate(day(0), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::FutureDated]);
	assert_eq!(
		timing(&evaluation, "docs/privacy.md", "src/a.rs"),
		&Timing::Failed
	);
	assert_eq!(
		gates(&evaluation),
		(ExitCode::Operational, ExitCode::Operational)
	);
}

/// The message about a clock that cannot be dated shows its instants in the
/// project's time zone.
#[test]
fn a_future_dated_clock_is_shown_in_the_time_zone_of_the_project() {
	let mut repo = privacy_policy();
	repo.commit(
		3,
		&[(
			REPOSITORY,
			Some(&format!("{CONFIG}time-zone: Pacific/Kiritimati\n")),
		)],
	);
	let evaluation = repo.evaluate(day(0), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::FutureDated]);
	let message = &evaluation.diagnostics[0].message;
	assert_eq!(message.matches(" UTC+14").count(), 2, "{message}");
	assert!(!message.contains('Z'), "{message}");
}

/// A date that a cadence search reached is a local date and names the
/// project's time zone; a start date is quoted as the configuration has it.
#[test]
fn a_cadence_without_a_next_date_names_the_zone_of_the_date_it_reached() {
	let cadence = |rrule: &str| {
		let repo = Repo::new(&[
			(
				REPOSITORY,
				&format!("{CONFIG}time-zone: Pacific/Kiritimati\n"),
			),
			("docs/a.md", "# A\n"),
			(
				DOCS_LOCK,
				&lockfile(&json!({"a.md": {"schedule": {"cadence": {
					"dtstart": "2000-01-01", "rrule": rrule,
				}}}})),
			),
		]);
		let evaluation = repo.evaluate(day(1), None);
		assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidSchedule]);
		evaluation.diagnostics[0].message.clone()
	};

	let reached = cadence("FREQ=YEARLY;INTERVAL=1000");
	assert!(
		reached.contains("146 097 days) from 2026-")
			&& reached.contains(" UTC+14."),
		"{reached}"
	);
	let declared = cadence("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30");
	assert!(declared.contains("from 2000-01-01. "), "{declared}");
}

/// A time zone that is not an IANA name is a
/// configuration error, and deadlines cannot be computed.
#[test]
fn an_invalid_time_zone_is_a_configuration_error() {
	let mut repo = privacy_policy();
	repo.commit(
		3,
		&[(
			REPOSITORY,
			Some(&format!("{CONFIG}time-zone: 'Mars/Olympus'\n")),
		)],
	);
	let evaluation = repo.evaluate(day(4), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidTimeZone]);
	assert_eq!(document(&evaluation, "docs/privacy.md").deadline, None);
	assert_eq!(
		evaluation.exit_code(Threshold::Fail),
		ExitCode::ConfigurationOrIntegrity
	);
}

/// An invalid cadence is a configuration error at the
/// declaration that sets it.
#[test]
fn an_invalid_cadence_is_a_configuration_error() {
	let repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		("src/a.rs", "v1"),
		("docs/a.md", "# A\n"),
		(
			DOCS_LOCK,
			&lockfile(&json!({"a.md": {
				"schedule": {"cadence": {"dtstart": "2026-01-02", "rrule": "FREQ=MONTHLY;BYMONTHDAY=1"}},
				"sources": [attested("/src/a.rs", "v1")],
			}})),
		),
	]);
	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidSchedule]);
	assert_eq!(
		evaluation.diagnostics[0].location.field.as_deref(),
		Some("documents[\"a.md\"].schedule.cadence")
	);
}

/// Each threshold's exit code, from the most severe outcome or
/// error. Errors outrank outcomes, and operational errors outrank the rest.
#[test]
fn each_threshold_gives_its_exit_code() {
	let fresh = Repo::new(&[
		(REPOSITORY, CONFIG),
		("src/a.rs", "v1"),
		(
			"docs/a.md",
			"# A
",
		),
		(
			DOCS_LOCK,
			&lockfile(&json!({"a.md": {"sources": [attested("/src/a.rs", "v1")]}})),
		),
	])
	.evaluate(day(1), None);
	let repo = privacy_policy();
	let warned = repo.evaluate(day(9), None);
	let failed = repo.evaluate(day(3), Some("production"));
	let configuration = repo.evaluate(day(3), Some("unknown"));
	let snapshot = repo
		.checkout()
		.with_canonical("src/a.rs", Canonical::Refused(Refusal::CrlfInIndex));
	let operational = evaluate(&repo.history, &snapshot, day(3), Some("unknown"));

	let codes: Vec<(u8, u8)> =
		[&fresh, &warned, &failed, &configuration, &operational]
			.iter()
			.map(|evaluation| {
				(
					evaluation.exit_code(Threshold::Warn).code(),
					evaluation.exit_code(Threshold::Fail).code(),
				)
			})
			.collect();
	assert_eq!(codes, [(0, 0), (1, 0), (2, 2), (3, 3), (4, 4)]);
}
