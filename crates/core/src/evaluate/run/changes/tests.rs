//! Effects that depend on the intersection of multiple policy settings.

use serde_json::{Value, json};

use super::Policy;
use crate::claims::discover;
use crate::config::ConfigSet;
use crate::model::RepoPath;
use crate::report::{ChangesReport, to_project_json};
use crate::testing::FakeSnapshot;

const CONFIG: &str = ".source-sentry/source-sentry.yaml";

fn report(before: &FakeSnapshot, after: &FakeSnapshot) -> Value {
	report_in("", before, after)
}

/// The report of the project whose root is `project`.
fn report_in(
	project: &str,
	before: &FakeSnapshot,
	after: &FakeSnapshot,
) -> Value {
	let project = if project.is_empty() {
		RepoPath::ROOT
	} else {
		RepoPath::new(project).unwrap()
	};
	let load = |snapshot| {
		let configs = ConfigSet::load_project(snapshot, &project).unwrap();
		let inventory = discover(snapshot, &configs).unwrap();
		(configs, inventory)
	};
	let (configs, inventory) = load(before);
	let base = Policy::resolve_base(&configs, &inventory, "default").unwrap();
	let (configs, inventory) = load(after);
	let target = Policy::resolve(&configs, &inventory, "default").unwrap();
	let report = ChangesReport::new(&base, &target);
	let result =
		to_project_json(&report, &target.project, &target.projects).unwrap();
	serde_json::from_str(&result).unwrap()
}

/// The changes between two snapshots, neither of which has an error.
fn changes(before: &FakeSnapshot, after: &FakeSnapshot) -> Value {
	let mut report = report(before, after);
	assert_eq!(report["base-errors"], json!([]));
	assert_eq!(report["not-compared"], json!([]));
	report["changes"].take()
}

/// The codes of the base's errors.
fn codes(report: &Value) -> Vec<&str> {
	report["base-errors"]
		.as_array()
		.unwrap()
		.iter()
		.map(|error| error["code"].as_str().unwrap())
		.collect()
}

#[test]
fn assigning_a_class_activates_rules_without_a_rule_edit() {
	let before = FakeSnapshot::working_tree(None)
		.with_file(
			CONFIG,
			b"version: 1
define:
  classes: {public: {}}
rules:
  default:
    - {classes: [public], facts: [stale], outcome: fail}
",
		)
		.with_file("src/lib.rs", b"")
		.with_file(
			"doc.md",
			b"---\nsource-sentry:\n  sources: [{path: src/lib.rs}]\n---\n",
		);
	let after = before
		.clone()
		.with_file("source-sentry.yaml", b"classes: [public]\nowners: [docs]\n");
	assert_eq!(
		changes(&before, &after)[0]["fields"],
		json!({
			"classes":{"before":null,"after":["public"]},
			"owners":{"before":null,"after":["docs"]},
			"stale":{"before":"notice","after":"fail"}
		})
	);
}

#[test]
fn a_new_head_suspends_the_predecessors_reread_and_changes_the_series() {
	let before = FakeSnapshot::working_tree(None)
		.with_file(
			"docs/source-sentry.yaml",
			br"schedule:
  grace: 2
  reread: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}
series:
  guide:
    pattern: 'v(?P<version>\d+)\.md'
    version-kind: integer
    lifecycle: living
    schedule:
      cadence: {dtstart: 2026-01-01, rrule: FREQ=WEEKLY}
",
		)
		.with_file("docs/v1.md", b"---\nsource-sentry: {}\n---\n");
	let after = before
		.clone()
		.with_file("docs/v2.md", b"# Newest\n")
		.with_file(
			CONFIG,
			b"version: 1
rules:
  default:
    - {facts: [missed], outcome: fail}
",
		);
	let rows = changes(&before, &after);
	assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");
	assert_eq!(rows[0]["document"], "docs/v1.md");
	assert_eq!(rows[0]["fields"]["tracking"]["after"], "awaiting-seal");
	assert_eq!(
		rows[0]["fields"]["reread"]["before"]["rrule"],
		"FREQ=MONTHLY"
	);
	assert_eq!(rows[0]["fields"]["reread"]["after"], Value::Null);
	assert_eq!(rows[1]["subject"], "series");
	assert_eq!(rows[1]["scope"], "directory:docs");
	assert_eq!(
		rows[1]["fields"],
		json!({
			"head":{"before":["docs/v1.md"],"after":["docs/v2.md"]},
			"missed":{"before":"notice","after":"fail"}
		})
	);
}

#[test]
fn roots_and_time_zones_are_reported_once_even_without_claims() {
	let before = FakeSnapshot::working_tree(None).with_file("guide.md", b"");
	let after = before
		.clone()
		.with_file(CONFIG, b"version: 1\ntime-zone: America/Bogota\n")
		.with_file("source-sentry.yaml", b"root: true\n");
	let rows = changes(&before, &after);
	assert_eq!(rows[0]["subject"], "project");
	assert_eq!(
		rows[0]["fields"],
		json!({
			"roots":{"before":null,"after":["."]},
			"time-zone":{"before":"UTC","after":"America/Bogota"}
		})
	);
	assert_eq!(rows[1]["fields"]["tracking"]["after"], "unclaimed");
	let stricter = after.clone().with_file(
		"source-sentry.yaml",
		b"root: true\nrules:\n  default: [{facts: [unclaimed], outcome: fail}]\n",
	);
	assert_eq!(
		changes(&after, &stricter)[0]["fields"],
		json!({
			"unclaimed":{"before":"warn","after":"fail"}
		})
	);
}

#[test]
fn frozen_records_do_not_inherit_new_review_obligations() {
	let before = FakeSnapshot::working_tree(None)
		.with_file("record.md", b"Frozen\n")
		.with_file(
			"source-sentry.lock",
			br#"{
			"schema":1,"retired":{},"documents":{"record.md":{
				"seal":{"at":"2026-10-01T00:00:00Z","by":"QA",
					"oid":"sha1:1111111111111111111111111111111111111111"}
			}}
		}"#,
		);
	let after = before.clone().with_file(
		CONFIG,
		b"version: 1
schedule:
  grace: 2
  reread: {dtstart: 2026-01-01, rrule: FREQ=MONTHLY}
rules:
  default: [{facts: [overdue], outcome: fail}]
",
	);
	assert_eq!(changes(&before, &after), json!([]));
}

/// A local lockfile that tracks `document` from `sources`.
fn lockfile(document: &str, sources: &str) -> Vec<u8> {
	format!(
		r#"{{"schema":1,"retired":{{}},"documents":{{"{document}":{{"sources":[{sources}]}}}}}}"#
	)
	.into_bytes()
}

/// An error that leaves the declaration readable hides nothing: the source
/// that the base lacks still counts as one that the target removed.
#[test]
fn a_base_with_a_missing_source_is_compared_in_full() {
	let before = FakeSnapshot::working_tree(None)
		.with_file("src/a.rs", b"")
		.with_file("doc.md", b"# Guide\n")
		.with_file(
			"source-sentry.lock",
			&lockfile("doc.md", r#"{"path":"src/a.rs"},{"path":"src/gone.rs"}"#),
		);
	let after = before.clone().with_file(
		"source-sentry.lock",
		&lockfile("doc.md", r#"{"path":"src/a.rs"}"#),
	);

	let report = report(&before, &after);
	assert_eq!(codes(&report), ["missing-source"]);
	assert_eq!(
		report["base-errors"][0]["location"]["file"],
		"source-sentry.lock"
	);
	assert_eq!(report["not-compared"], json!([]));
	assert_eq!(
		report["changes"][0]["fields"],
		json!({
			"sources":{"before":["src/a.rs","src/gone.rs"],"after":["src/a.rs"]}
		})
	);
}

/// Nothing is said to be added or unchanged where the base's lockfile could
/// not be read, whether or not the target still tracks the document. A
/// document with a readable declaration of its own is still compared.
#[test]
fn an_unreadable_lockfile_in_the_base_is_named_with_what_it_may_hide() {
	let before = FakeSnapshot::working_tree(None)
		.with_file(CONFIG, b"version: 1\n")
		.with_file("source-sentry.yaml", b"root: true\n")
		.with_file("src/a.rs", b"")
		.with_file("docs/kept.md", b"# Kept\n")
		.with_file("docs/dropped.md", b"# Dropped\n")
		.with_file("docs/file.md", b"---\nsource-sentry: {}\n---\n")
		.with_file("docs/source-sentry.lock", b"not a lockfile\n")
		.with_file(".source-sentry/remotes/media.lock", b"not a lockfile\n");
	let after = before
		.clone()
		.with_file(
			"docs/source-sentry.lock",
			&lockfile("kept.md", r#"{"path":"../src/a.rs"}"#),
		)
		.with_file(
			"docs/file.md",
			b"---\nsource-sentry: {owners: [docs]}\n---\n",
		)
		.with_file("other.md", b"# Other\n")
		.with_file(
			".source-sentry/remotes/media.lock",
			br#"{"schema":1,"retired":{},"documents":{"abstract:tour":{"sources":[]}}}"#,
		);

	let report = report(&before, &after);
	assert_eq!(codes(&report), ["invalid-lockfile", "invalid-lockfile"]);
	assert_eq!(
		report["not-compared"],
		json!([
			{"subject":"lockfile","lockfile":".source-sentry/remotes/media.lock"},
			{"subject":"lockfile","lockfile":"docs/source-sentry.lock"},
			{"subject":"document","document":"docs/dropped.md","remote":false},
			{"subject":"document","document":"docs/kept.md","remote":false},
			{"subject":"document","document":"abstract:tour","remote":true}
		])
	);
	let changed: Vec<_> = report["changes"]
		.as_array()
		.unwrap()
		.iter()
		.map(|change| (change["document"].as_str(), change["kind"].as_str()))
		.collect();
	assert_eq!(
		changed,
		[
			(Some("docs/file.md"), Some("changed")),
			(Some("other.md"), Some("added"))
		]
	);
}

/// A declaration that could not be read, that names a source which does not
/// resolve, or that is one of two does not tell what the base asked for. Each
/// is named, even when the target no longer declares the document at all.
#[test]
fn a_document_whose_base_declaration_is_unclear_is_not_compared() {
	let plain = b"# Plain\n";
	let before = FakeSnapshot::working_tree(None)
		.with_file("src/a.rs", b"")
		.with_file(
			"broken.md",
			b"---\nsource-sentry: {unknown: 1}\n---\n",
		)
		.with_file(
			"dated.md",
			b"---\nsource-sentry: {schedule: {cadence: {dtstart: no, rrule: FREQ=DAILY}}}\n---\n",
		)
		.with_file(
			"partial.md",
			b"---\nsource-sentry: {sources: [{path: src/a.rs}, {path: ../../b.rs}]}\n---\n",
		)
		.with_file("twice.md", b"---\nsource-sentry: {}\n---\n")
		.with_file("source-sentry.lock", &lockfile("twice.md", ""));
	let after = before
		.clone()
		.with_file("broken.md", plain)
		.with_file("dated.md", plain)
		.with_file(
			"partial.md",
			b"---\nsource-sentry: {sources: [{path: src/a.rs}]}\n---\n",
		)
		.with_file("twice.md", plain);

	let report = report(&before, &after);
	assert_eq!(report["changes"], json!([]));
	let named: Vec<_> = report["not-compared"]
		.as_array()
		.unwrap()
		.iter()
		.map(|part| part["document"].as_str().unwrap())
		.collect();
	assert_eq!(named, ["broken.md", "dated.md", "partial.md", "twice.md"]);
	assert_eq!(codes(&report).len(), 4, "{report}");
}

/// Moving a declaration into a new nested project repairs the base. What the
/// enclosing lockfile asked for is known, so only a real change shows. An
/// enclosing lockfile that cannot be read may have held it.
#[test]
fn a_declaration_left_in_an_enclosing_lockfile_is_compared() {
	let before = FakeSnapshot::working_tree(None)
		.with_file("sub/.source-sentry/source-sentry.yaml", b"version: 1\n")
		.with_file("sub/source-sentry.yaml", b"root: true\n")
		.with_file("sub/a.rs", b"")
		.with_file("sub/b.rs", b"")
		.with_file("sub/doc.md", b"# Guide\n")
		.with_file(
			"source-sentry.lock",
			&lockfile("sub/doc.md", r#"{"path":"a.rs"},{"path":"b.rs"}"#),
		);
	let after = before
		.clone()
		.with_file(
			"source-sentry.lock",
			br#"{"schema":1,"retired":{},"documents":{}}"#,
		)
		.with_file(
			"sub/source-sentry.lock",
			&lockfile("doc.md", r#"{"path":"a.rs"}"#),
		);

	let known = report_in("sub", &before, &after);
	assert_eq!(codes(&known), ["outside-authority"]);
	assert_eq!(known["not-compared"], json!([]));
	assert_eq!(
		known["changes"][0]["fields"],
		json!({"sources":{"before":["a.rs","b.rs"],"after":["a.rs"]}})
	);

	let hidden = before.with_file("source-sentry.lock", b"not a lockfile\n");
	let unknown = report_in("sub", &hidden, &after);
	assert_eq!(unknown["changes"], json!([]));
	assert_eq!(
		unknown["not-compared"],
		json!([
			{"subject":"lockfile","lockfile":"../source-sentry.lock"},
			{"subject":"document","document":"doc.md","remote":false}
		])
	);
}

/// Only the compared context decides outcomes, so the base may have another
/// invalid one. The target may not.
#[test]
fn an_invalid_context_stops_only_a_comparison_that_uses_it() {
	let snapshot = FakeSnapshot::working_tree(None).with_file(
		CONFIG,
		b"version: 1
define:
  contexts:
    staging: {fallback: warn, rules: [{facts: [], outcome: fail}]}
",
	);
	let configs = ConfigSet::load(&snapshot).unwrap();
	let inventory = discover(&snapshot, &configs).unwrap();

	let base = Policy::resolve_base(&configs, &inventory, "default").unwrap();
	assert_eq!(base.errors.len(), 1, "{:?}", base.errors);
	Policy::resolve_base(&configs, &inventory, "staging").unwrap_err();
	Policy::resolve_base(&configs, &inventory, "unknown").unwrap_err();
	Policy::resolve(&configs, &inventory, "default").unwrap_err();
}
