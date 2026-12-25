//! Source documents in other projects: what is read of the other project,
//! and which of its errors reach the citing project's report.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{
	CONFIG, DOCS_LOCK, REPOSITORY, Repo, assert_clean, attested, day, document,
	evaluate, facts, gates, kinds, lockfile, outcome, review, started, timing,
};
use crate::claims::{DiagnosticKind, discover};
use crate::config::ConfigSet;
use crate::evaluate::run::projects::narrowed;
use crate::evaluate::run::{Coverage, Evaluation, check, check_local};
use crate::model::{DocumentId, Fact, Outcome, RepoPath};
use crate::policy::ExitCode;
use crate::ports::{BackendError, BackendErrorKind, Canonical, Refusal};
use crate::testing::{FakeHistory, FakeSnapshot, fake_oid, path};

/// The other project's config.
const UP_CONFIG: &str = "up/.source-sentry/source-sentry.yaml";

/// The other project's top lockfile.
const UP_LOCK: &str = "up/source-sentry.lock";

/// The other project's own document, which `docs/guide.md` cites.
const UP_GUIDE: &str = "# Upstream guide\n";

/// The lockfile entry of a reviewed document whose only source is `source`,
/// attested at `content`.
fn reviewed(source: &str, content: &str) -> Value {
	json!({"reviewed": review(), "sources": [attested(source, content)]})
}

/// A repository with the project `up`, whose config is `up_config` and whose
/// top lockfile lists `up_documents`, and whose files include `files`. The
/// root project's `docs/guide.md` cites each of `cited`, a path in `up`,
/// attested at its current content in `files`. `up/guide.md`, with the
/// content [`UP_GUIDE`], and its source `up/code.rs`, at `v1`, are always
/// there.
fn citing(
	up_config: &str,
	up_documents: &Value,
	cited: &[&str],
	files: &[(&str, &str)],
) -> Repo {
	let mut all: Vec<(&str, &str)> = vec![
		(REPOSITORY, CONFIG),
		(UP_CONFIG, up_config),
		("up/guide.md", UP_GUIDE),
		("up/code.rs", "v1"),
		("docs/guide.md", "# Guide\n"),
	];
	all.extend_from_slice(files);
	let sources: Vec<Value> = cited
		.iter()
		.map(|cited| {
			let content = all
				.iter()
				.find(|(file, _)| file == cited)
				.map_or_else(|| panic!("no file {cited}"), |(_, content)| *content);
			attested(&format!("/{cited}"), content)
		})
		.collect();
	let root = lockfile(&json!({"guide.md": {
		"reviewed": review(), "sources": sources,
	}}));
	let up = lockfile(up_documents);
	all.push((DOCS_LOCK, &root));
	all.push((UP_LOCK, &up));
	Repo::new(&all)
}

/// The usual other project: `up/guide.md` reviewed against `up/code.rs`.
fn up_guide() -> Value {
	json!({"guide.md": reviewed("/code.rs", "v1")})
}

/// A check of the project containing `start`, as `-C <start> check` runs it.
fn check_project(
	history: &FakeHistory,
	snapshot: &FakeSnapshot,
	start: &str,
	at: jiff::Timestamp,
) -> Result<Evaluation, BackendError> {
	let configs = ConfigSet::load_project(snapshot, &path(start)).unwrap();
	let inventory = discover(snapshot, &configs).unwrap();
	check(snapshot, history, &configs, &inventory, at, None)
}

#[test]
fn a_healthy_citation_reports_only_the_citing_project() {
	let mut repo = citing("version: 1\n", &up_guide(), &["up/guide.md"], &[]);
	let fresh = repo.evaluate(day(1), None);
	assert_clean(&fresh);
	assert_eq!(fresh.subjects.len(), 1, "{:#?}", fresh.subjects);
	assert_eq!(facts(document(&fresh, "docs/guide.md")), [Fact::Fresh]);
	assert_eq!(
		gates(&fresh),
		(ExitCode::BelowThreshold, ExitCode::BelowThreshold)
	);

	repo.commit(5, &[("up/code.rs", Some("v2"))]);
	let stale = repo.evaluate(day(6), None);
	assert_clean(&stale);
	assert_eq!(stale.subjects.len(), 1, "{:#?}", stale.subjects);
	assert_eq!(
		facts(document(&stale, "docs/guide.md")),
		[Fact::UpstreamStale, Fact::UpstreamDue]
	);
}

#[test]
fn a_history_only_project_error_reaches_the_gate_only_with_a_current_citation()
{
	let lock = |current: bool| {
		let mut sources = vec![json!({
			"pattern": "/up/src/*.rs",
			"reviewed": review(),
			"members": [attested("/up/src/old.rs", "v1")],
		})];
		if current {
			sources.push(attested("/up/z.rs", "current"));
		}
		lockfile(&json!({"guide.md": {"sources": sources}}))
	};
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(DOCS_LOCK, &lock(false)),
		("docs/guide.md", "# Guide\n"),
		(UP_CONFIG, "version: 1\n"),
		("up/src/old.rs", "v1"),
		("up/z.rs", "current"),
	]);
	repo.commit(2, &[("up/src/old.rs", None)]);
	repo.commit(3, &[(UP_CONFIG, Some("version: 1\nextra: true\n"))]);

	let historical = repo.evaluate(day(4), None);
	assert_eq!(kinds(&historical), [DiagnosticKind::EmptyPattern]);
	assert_eq!(gates(&historical).0, ExitCode::Warning);

	// The removed member sorts before the current citation from that project.
	repo.commit(4, &[(DOCS_LOCK, Some(&lock(true)))]);
	let current = repo.evaluate(day(5), None);
	assert_eq!(gates(&current).0, ExitCode::ConfigurationOrIntegrity);
	assert_eq!(
		current
			.diagnostics
			.iter()
			.filter(|error| error.location.file == path(UP_CONFIG))
			.count(),
		1
	);
}

#[test]
fn a_hashing_error_on_a_cited_documents_source_is_reported() {
	let repo = citing("version: 1\n", &up_guide(), &["up/guide.md"], &[]);
	for canonical in [
		Canonical::Refused(Refusal::CrlfInIndex),
		Canonical::Refused(Refusal::UnsupportedLfsExtension),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "custom".to_owned(),
			attribute_origin: ".gitattributes".to_owned(),
		}),
	] {
		let snapshot = repo.checkout().with_canonical("up/code.rs", canonical);
		let evaluation = evaluate(&repo.history, &snapshot, day(1), None);
		let direct = check_project(&repo.history, &snapshot, "up", day(1)).unwrap();
		assert_eq!(evaluation.diagnostics, direct.diagnostics);
		assert_eq!(evaluation.diagnostics.len(), 1);
		assert_eq!(evaluation.diagnostics[0].location.file, path("up/code.rs"));
		assert!(!evaluation.is_complete());
		assert_eq!(
			gates(&evaluation),
			(ExitCode::Operational, ExitCode::Operational)
		);
	}
}

#[test]
fn a_hashing_error_on_an_unrelated_documents_source_is_not_reported() {
	let documents = json!({
		"guide.md": reviewed("/code.rs", "v1"),
		"other.md": reviewed("/other.rs", "o1"),
	});
	let repo = citing(
		"version: 1\n",
		&documents,
		&["up/guide.md"],
		&[("up/other.md", "# Other\n"), ("up/other.rs", "o1")],
	);
	let snapshot = repo
		.checkout()
		.with_canonical("up/other.rs", Canonical::Refused(Refusal::CrlfInIndex));
	let direct = check_project(&repo.history, &snapshot, "up", day(1)).unwrap();
	assert_eq!(kinds(&direct), [DiagnosticKind::CrlfInIndex]);

	let evaluation = evaluate(&repo.history, &snapshot, day(1), None);
	assert_clean(&evaluation);
	assert_eq!(facts(document(&evaluation, "docs/guide.md")), [Fact::Fresh]);
	assert_eq!(
		gates(&evaluation),
		(ExitCode::BelowThreshold, ExitCode::BelowThreshold)
	);
}

#[test]
fn broken_foreign_policy_does_not_hide_a_cited_document() {
	for policy in [
		"define: {contexts: {default: {fallback: banana}}}",
		"define: {contexts: {default: {fallback: true}}}",
		"define: {contexts: {default: {fallback: warn, rules: [{facts: [fresh], outcome: fail}]}}}",
		"define: {contexts: {default: {fallback: warn, rules: [{classes: [missing], facts: [stale], outcome: fail}]}}}",
		"rules: {default: [{facts: [stale], outcome: banana}]}",
	] {
		let config = format!("version: 1\n{policy}\n");
		let mut repo = citing(&config, &up_guide(), &["up/guide.md"], &[]);
		assert!(ConfigSet::load_project(&repo.checkout(), &path("up")).is_err());

		repo.commit(3, &[("up/code.rs", Some("v2"))]);
		let evaluation = repo.evaluate(day(4), None);
		assert_clean(&evaluation);
		assert!(
			facts(document(&evaluation, "docs/guide.md"))
				.contains(&Fact::UpstreamStale),
			"{policy}"
		);
	}
}

#[test]
fn a_broken_foreign_context_does_not_hide_other_config_errors() {
	let repo = citing(
		"version: 1\ndefine: {contexts: {default: {fallback: banana}}}\nowners: [123]\n",
		&up_guide(),
		&["up/guide.md"],
		&[],
	);
	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidConfig]);
	assert_eq!(
		evaluation.diagnostics[0].location.field.as_deref(),
		Some("owners[0]")
	);
}

#[test]
fn the_other_projects_invalid_time_zone_is_reported_once() {
	let documents = json!({
		"guide.md": reviewed("/code.rs", "v1"),
		"notes.md": reviewed("/code.rs", "v1"),
	});
	let repo = citing(
		"version: 1\ntime-zone: Not/AZone\n",
		&documents,
		&["up/guide.md", "up/notes.md"],
		&[("up/notes.md", "# Notes\n")],
	);
	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidTimeZone]);
	assert_eq!(evaluation.diagnostics[0].location.file, path(UP_CONFIG));
	assert_eq!(
		gates(&evaluation),
		(
			ExitCode::ConfigurationOrIntegrity,
			ExitCode::ConfigurationOrIntegrity
		)
	);
}

/// A cadence with no occurrence within the supported range leaves the
/// documents under it without a deadline.
#[test]
fn an_inherited_schedule_without_a_deadline_is_reported_for_its_citation() {
	let config = "version: 1\nschedule:\n  grace: 5\n  cadence:\n    dtstart: \
	              2026-01-02\n    rrule: 'FREQ=YEARLY;INTERVAL=500'\n";
	let mut repo =
		citing(config, &json!({}), &["up/a.md"], &[("up/a.md", "# A\n")]);
	repo.commit(30, &[(UP_LOCK, Some(&lockfile(&json!({"a.md": {}}))))]);
	let snapshot = repo.checkout();
	let direct = check_project(&repo.history, &snapshot, "up", day(31)).unwrap();
	assert_eq!(kinds(&direct), [DiagnosticKind::InvalidSchedule]);
	assert_eq!(direct.diagnostics[0].location.file, path(UP_CONFIG));

	let evaluation = repo.evaluate(day(31), None);
	assert_eq!(evaluation.diagnostics, direct.diagnostics);
	assert_eq!(
		gates(&evaluation),
		(
			ExitCode::ConfigurationOrIntegrity,
			ExitCode::ConfigurationOrIntegrity
		)
	);
}

#[test]
fn a_backend_failure_in_an_unrelated_document_does_not_stop_the_check() {
	const BAD_LOCK: &str = "up/bad/source-sentry.lock";
	let first = lockfile(&json!({"bad.md": {"sources": [{"path": "code.rs"}]}}));
	let second = lockfile(&json!({"bad.md": {
		"schedule": {"grace": 3}, "sources": [{"path": "code.rs"}],
	}}));
	let mut repo = citing(
		"version: 1\n",
		&up_guide(),
		&["up/guide.md"],
		&[
			("up/bad/bad.md", "# Bad\n"),
			("up/bad/code.rs", "b1"),
			(BAD_LOCK, &first),
		],
	);
	repo.commit(1, &[(BAD_LOCK, Some(&second))]);
	repo.history.forget_blob(&fake_oid(first.as_bytes()));
	let snapshot = repo.checkout();
	let direct = check_project(&repo.history, &snapshot, "up", day(2));
	assert!(
		matches!(&direct, Err(error) if error.kind == BackendErrorKind::MissingObject),
		"{direct:#?}"
	);

	let evaluation = repo.evaluate(day(2), None);
	assert_clean(&evaluation);
	assert_eq!(facts(document(&evaluation, "docs/guide.md")), [Fact::Fresh]);
}

/// A living series whose older entry `up/notes/v1.md` awaits its seal, has
/// a stale source and cites the stale `up/base.md`; `up/other.md` is
/// unrelated.
#[test]
fn a_cited_documents_subject_matches_a_check_of_its_own_project() {
	let config = "version: 1\nschedule: {grace: 4}\nseries:\n  notes:\n    \
	              pattern: 'notes/v(?P<version>\\d+)\\.md'\n    version-kind: \
	              integer\n    lifecycle: living\n";
	let documents = json!({
		"base.md": reviewed("/lib.rs", "l1"),
		"other.md": reviewed("/other.rs", "o1"),
		"notes/v1.md": {"reviewed": review(), "sources": [
			attested("/code.rs", "v1"), attested("/base.md", "# Base\n"),
		]},
		"notes/v2.md": reviewed("/code.rs", "v1"),
	});
	let mut repo = citing(
		config,
		&documents,
		&["up/notes/v1.md"],
		&[
			("up/base.md", "# Base\n"),
			("up/lib.rs", "l1"),
			("up/other.md", "# Other\n"),
			("up/other.rs", "o1"),
			("up/notes/v1.md", "# V1\n"),
			("up/notes/v2.md", "# V2\n"),
		],
	);
	repo.commit(
		5,
		&[
			("up/code.rs", Some("v2")),
			("up/lib.rs", Some("l2")),
			("up/notes/v2.md", Some("# V2, revised\n")),
		],
	);
	let snapshot = repo.checkout();
	let configs = ConfigSet::load_project(&snapshot, &path("up")).unwrap();
	let found = discover(&snapshot, &configs).unwrap();
	let full = check_local(
		&snapshot,
		&repo.history,
		&configs,
		&found,
		day(6),
		Coverage::Project(None),
	)
	.unwrap();
	let cited: BTreeSet<DocumentId> = ["up/notes/v1.md", "up/base.md"]
		.into_iter()
		.map(|file| DocumentId::Local(path(file)))
		.collect();
	let restricted = check_local(
		&snapshot,
		&repo.history,
		&configs,
		&narrowed(&found, &cited),
		day(6),
		Coverage::Cited(&cited),
	)
	.unwrap();

	assert_clean(&restricted);
	assert_eq!(restricted.subjects.len(), 2, "{:#?}", restricted.subjects);
	assert_eq!(
		facts(document(&restricted, "up/notes/v1.md")),
		[Fact::Stale, Fact::UpstreamStale, Fact::AwaitingSeal]
	);
	for file in ["up/notes/v1.md", "up/base.md"] {
		let (whole, alone) = (document(&full, file), document(&restricted, file));
		assert_eq!(alone.kind, whole.kind);
		assert_eq!(alone.facts, whole.facts);
		assert_eq!(alone.deadline, whole.deadline);
		assert_eq!(alone.settings, whole.settings);
		assert!(alone.judgement.is_none());
	}

	let evaluation = repo.evaluate(day(6), None);
	assert_clean(&evaluation);
	assert_eq!(
		facts(document(&evaluation, "docs/guide.md")),
		[Fact::UpstreamStale]
	);
}

#[test]
fn the_other_projects_contexts_are_never_applied() {
	let failing = "version: 1\ndefine:\n  contexts:\n    default:\n      \
	               fallback: fail\n";
	let mut evaluations = Vec::new();
	for config in ["version: 1\n", failing] {
		let mut repo = citing(config, &up_guide(), &["up/guide.md"], &[]);
		repo.commit(5, &[("up/code.rs", Some("v2"))]);
		let direct =
			check_project(&repo.history, &repo.checkout(), "up", day(6)).unwrap();
		let expected = if config == failing {
			Outcome::Fail
		} else {
			Outcome::Warn
		};
		assert_eq!(outcome(document(&direct, "up/guide.md")), expected);
		evaluations.push(repo.evaluate(day(6), None));
	}
	let (plain, under_failing) = (&evaluations[0], &evaluations[1]);
	assert_clean(plain);
	assert_eq!(plain.subjects, under_failing.subjects);
	assert_eq!(plain.diagnostics, under_failing.diagnostics);
	assert_eq!(plain.summary, under_failing.summary);
}

#[test]
fn an_unreadable_declaration_of_a_cited_document_is_reported() {
	let unreadable =
		"---\nsource-sentry:\n  unknown-field: true\n---\n# Source\n";
	let repo = citing(
		"version: 1\n",
		&up_guide(),
		&["up/source.md"],
		&[("up/source.md", unreadable)],
	);
	let direct =
		check_project(&repo.history, &repo.checkout(), "up", day(1)).unwrap();
	assert!(
		kinds(&direct).contains(&DiagnosticKind::InvalidDeclaration),
		"{:#?}",
		direct.diagnostics
	);

	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidDeclaration]);
	assert_eq!(
		evaluation.diagnostics[0].location.file,
		path("up/source.md")
	);
	assert_eq!(
		gates(&evaluation),
		(
			ExitCode::ConfigurationOrIntegrity,
			ExitCode::ConfigurationOrIntegrity
		)
	);

	let unrelated = citing(
		"version: 1\n",
		&up_guide(),
		&["up/guide.md"],
		&[("up/source.md", unreadable)],
	);
	let evaluation = unrelated.evaluate(day(1), None);
	assert_clean(&evaluation);
	assert_eq!(facts(document(&evaluation, "docs/guide.md")), [Fact::Fresh]);
}

#[test]
fn a_duplicate_version_is_reported_whichever_member_is_cited() {
	let config = "version: 1\nseries:\n  audit:\n    pattern: \
	              'v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    \
	              lifecycle: records-only\n";
	let documents = json!({
		"guide.md": reviewed("/code.rs", "v1"),
		"v1.md": {},
	});
	let members = [("up/v01.md", "# V01\n"), ("up/v1.md", "# V1\n")];
	for cited in ["up/v1.md", "up/v01.md"] {
		let repo = citing(config, &documents, &[cited], &members);
		let evaluation = repo.evaluate(day(1), None);
		assert_eq!(
			kinds(&evaluation),
			[DiagnosticKind::DuplicateVersion],
			"{cited}"
		);
		assert_eq!(
			gates(&evaluation),
			(
				ExitCode::ConfigurationOrIntegrity,
				ExitCode::ConfigurationOrIntegrity
			),
			"{cited}"
		);
	}

	let unrelated = citing(config, &documents, &["up/guide.md"], &members);
	let evaluation = unrelated.evaluate(day(1), None);
	assert_clean(&evaluation);
}

#[test]
fn an_unreadable_lockfile_that_could_declare_a_cited_document_is_reported() {
	let truncated = r#"{"schema":1,"documents":{"source.md":{}},"retired":"#;
	for cited in ["up/sub/source.md", "up/sub/deep/source.md"] {
		let files = [
			("up/sub/source-sentry.lock", truncated),
			("up/sub/source.md", "# Source\n"),
			("up/sub/deep/source.md", "# Deep source\n"),
		];
		let repo = citing("version: 1\n", &up_guide(), &[cited], &files);
		let direct =
			check_project(&repo.history, &repo.checkout(), "up", day(1)).unwrap();
		assert_eq!(kinds(&direct), [DiagnosticKind::InvalidLockfile]);

		let evaluation = repo.evaluate(day(1), None);
		assert_eq!(
			kinds(&evaluation),
			[DiagnosticKind::InvalidLockfile],
			"{cited}"
		);
		assert_eq!(
			evaluation.diagnostics[0].location.file,
			path("up/sub/source-sentry.lock")
		);
		assert_eq!(
			gates(&evaluation),
			(
				ExitCode::ConfigurationOrIntegrity,
				ExitCode::ConfigurationOrIntegrity
			),
			"{cited}"
		);
	}

	// Neither the cited document's directory nor one above it.
	for cited in ["up/guide.md", "up/other/source.md"] {
		let files = [
			("up/sub/source-sentry.lock", truncated),
			("up/other/source.md", "# Other source\n"),
		];
		let repo = citing("version: 1\n", &up_guide(), &[cited], &files);
		assert_clean(&repo.evaluate(day(1), None));
	}
}

#[test]
fn an_impossible_start_date_still_makes_the_whole_lockfile_unreadable() {
	let lock = r#"{
		"schema": 1,
		"documents": {
			"invalid.md": {"schedule": {"reread": {
				"dtstart": "2026-02-29", "rrule": "FREQ=MONTHLY"
			}}},
			"source.md": {}
		}
	}"#;
	let files = [
		("up/sub/source-sentry.lock", lock),
		("up/sub/source.md", "# Source\n"),
		("up/sub/invalid.md", "# Invalid\n"),
	];
	let repo = citing("version: 1\n", &up_guide(), &["up/sub/source.md"], &files);
	let evaluation = repo.evaluate(day(1), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::InvalidSchedule]);
	assert!(
		evaluation.diagnostics[0]
			.message
			.contains("none of its documents or tombstones are read")
	);

	let unrelated = citing("version: 1\n", &up_guide(), &["up/guide.md"], &files);
	assert_clean(&unrelated.evaluate(day(1), None));
}

/// A citing project reports a future reread of a cited document. The
/// reread deadline and facts stay with the document's own project.
#[test]
fn a_cited_documents_future_reread_reaches_the_citing_project() {
	let config = "version: 1\nschedule:\n  reread:\n    dtstart: 2026-01-01\n    \
	              rrule: 'FREQ=MONTHLY'\n";
	let up = json!({
		"guide.md": {
			"reviewed": {"at": "2026-12-01T00:00:00Z", "by": null},
			"sources": [attested("/code.rs", "v1")],
		},
		"unrelated.md": {"reviewed": {"at": "2027-12-01T00:00:00Z", "by": null}},
	});
	let repo = citing(
		config,
		&up,
		&["up/guide.md"],
		&[("up/unrelated.md", "# Unrelated\n")],
	);
	let snapshot = repo.checkout();
	let direct = check_project(&repo.history, &snapshot, "up", day(100)).unwrap();
	assert_eq!(kinds(&direct), [DiagnosticKind::FutureReread; 2]);

	let evaluation = repo.evaluate(day(100), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::FutureReread]);
	assert_eq!(evaluation.diagnostics[0], direct.diagnostics[0]);

	let later = "2027-01-02T00:00:00Z".parse().unwrap();
	let direct = check_project(&repo.history, &snapshot, "up", later).unwrap();
	assert!(
		facts(document(&direct, "up/guide.md")).contains(&Fact::RereadOverdue)
	);

	let citing = repo.evaluate(later, None);
	assert_clean(&citing);
	let guide = document(&citing, "docs/guide.md");
	assert_eq!(facts(guide), [Fact::Fresh]);
	assert_eq!(guide.deadline, None);
	assert!(
		citing
			.cited
			.iter()
			.all(|subject| subject.deadline.is_none())
	);
}

/// Two projects can have different time zones: a cited document's dates are in
/// those of its own project, in its diagnostics and for whoever names its
/// deadline.
#[test]
fn a_cited_document_keeps_the_time_zone_of_its_project() {
	let up = json!({"guide.md": {
		"reviewed": {"at": "2026-12-01T12:00:00Z", "by": null},
		"sources": [attested("/code.rs", "v1")],
	}});
	let repo = citing(
		"version: 1\ntime-zone: Pacific/Kiritimati\nschedule:\n  reread:\n    \
		 dtstart: 2026-01-01\n    rrule: 'FREQ=MONTHLY'\n",
		&up,
		&["up/guide.md"],
		&[],
	);

	let evaluation = repo.evaluate(day(100), None);
	assert_eq!(kinds(&evaluation), [DiagnosticKind::FutureReread]);
	let message = &evaluation.diagnostics[0].message;
	assert!(message.contains("2026-12-02 02:00 UTC+14"), "{message}");

	let zone = |path: &str| {
		let document = DocumentId::Local(RepoPath::new(path).unwrap());
		evaluation.cited_display_zone(&document).name().to_owned()
	};
	assert_eq!(evaluation.display_zone().name(), "UTC");
	assert_eq!(zone("up/guide.md"), "Pacific/Kiritimati");
}

/// The marker of the project `docs`.
const DOCS_CONFIG: &str = "docs/.source-sentry/source-sentry.yaml";

/// The lockfile of `docs/`, whose `guide.md` declares `sources`.
fn guide_lock(sources: &Value) -> String {
	lockfile(&json!({"guide.md": {"reviewed": review(), "sources": sources}}))
}

/// Making a directory a project, and respelling its declarations so that they
/// still name the same files, keeps every running clock, whether the source is
/// a path, reviewed or not, or a pattern.
#[test]
fn a_new_project_marker_keeps_clocks() {
	let sources = |root: &str| {
		guide_lock(&json!([
			attested(&format!("{root}src/a.rs"), "v1"),
			{"path": format!("{root}src/new.rs")},
			{
				"pattern": format!("{root}lib/*.rs"),
				"reviewed": review(),
				"members": [attested(&format!("{root}lib/b.rs"), "v1")],
			},
		]))
	};
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(DOCS_LOCK, &sources("/")),
		("docs/guide.md", "# Guide\n"),
		("src/a.rs", "v1"),
		("src/new.rs", "v1"),
		("lib/b.rs", "v1"),
	]);
	let first = repo.history.head().unwrap();
	let change =
		repo.commit(2, &[("src/a.rs", Some("v2")), ("lib/b.rs", Some("v2"))]);

	let respelled = sources(":/");
	let pending = repo
		.checkout()
		.with_file(DOCS_CONFIG, CONFIG.as_bytes())
		.with_file(DOCS_LOCK, respelled.as_bytes());
	let uncommitted =
		check_project(&repo.history, &pending, "docs", day(8)).unwrap();
	repo.commit(
		7,
		&[(DOCS_CONFIG, Some(CONFIG)), (DOCS_LOCK, Some(&respelled))],
	);
	let committed =
		check_project(&repo.history, &repo.checkout(), "docs", day(8)).unwrap();

	for evaluation in [&uncommitted, &committed] {
		assert_clean(evaluation);
		let clock = |source| started(timing(evaluation, "docs/guide.md", source));
		assert_eq!(clock("src/a.rs"), (&change, day(2)));
		assert_eq!(clock("lib/b.rs"), (&change, day(2)));
		assert_eq!(clock("src/new.rs"), (&first, day(0)));
	}
}

/// Removing a project marker keeps the clocks of the declarations it covered.
#[test]
fn a_removed_project_marker_keeps_clocks() {
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(DOCS_CONFIG, CONFIG),
		(DOCS_LOCK, &guide_lock(&json!([attested("/a.rs", "v1")]))),
		("docs/guide.md", "# Guide\n"),
		("docs/a.rs", "v1"),
	]);
	let change = repo.commit(2, &[("docs/a.rs", Some("v2"))]);
	let respelled = guide_lock(&json!([attested("/docs/a.rs", "v1")]));
	repo.commit(7, &[(DOCS_CONFIG, None), (DOCS_LOCK, Some(&respelled))]);

	let evaluation = repo.evaluate(day(8), None);
	assert_clean(&evaluation);
	let clock = timing(&evaluation, "docs/guide.md", "docs/a.rs");
	assert_eq!(started(clock), (&change, day(2)));
}

/// A new project marker changes which file an unchanged `/` spelling names.
/// The file it names now has been a source only since the marker.
#[test]
fn a_new_project_marker_dates_the_source_a_kept_spelling_now_names() {
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(DOCS_LOCK, &guide_lock(&json!([{"path": "/a.rs"}]))),
		("docs/guide.md", "# Guide\n"),
		("a.rs", "outer"),
		("docs/a.rs", "inner"),
	]);
	let marker = repo.commit(3, &[(DOCS_CONFIG, Some(CONFIG))]);

	let evaluation =
		check_project(&repo.history, &repo.checkout(), "docs", day(8)).unwrap();
	assert_clean(&evaluation);
	let clock = timing(&evaluation, "docs/guide.md", "docs/a.rs");
	assert_eq!(started(clock), (&marker, day(3)));
}

/// A rename recorded before a project marker appeared is still followed when
/// the record's former path is respelled for the new project.
#[test]
fn a_new_project_marker_keeps_the_clocks_of_a_renamed_document() {
	let lock = |document: &str, root: &str, renamed: bool| {
		let mut entry = json!({"sources": [{"path": format!("{root}src/a.rs")}]});
		if renamed {
			entry["renamed"] = json!([{
				"from": format!("{root}docs/old.md"),
				"at": "2026-01-03T00:00:00Z",
				"by": null,
			}]);
		}
		entry["reviewed"] = review();
		lockfile(&json!({document: entry}))
	};
	let mut repo = Repo::new(&[
		(REPOSITORY, CONFIG),
		(DOCS_LOCK, &lock("old.md", "/", false)),
		("docs/old.md", "# Guide\n"),
		("src/a.rs", "v1"),
	]);
	let first = repo.history.head().unwrap();
	repo.commit(
		2,
		&[
			("docs/old.md", None),
			("docs/guide.md", Some("# Guide\n")),
			(DOCS_LOCK, Some(&lock("guide.md", "/", true))),
		],
	);
	repo.commit(4, &[("other.txt", Some("other"))]);
	repo.commit(
		7,
		&[
			(DOCS_CONFIG, Some(CONFIG)),
			(DOCS_LOCK, Some(&lock("guide.md", ":/", true))),
		],
	);

	let evaluation =
		check_project(&repo.history, &repo.checkout(), "docs", day(8)).unwrap();
	assert_clean(&evaluation);
	let clock = timing(&evaluation, "docs/guide.md", "src/a.rs");
	assert_eq!(started(clock), (&first, day(0)));
}
