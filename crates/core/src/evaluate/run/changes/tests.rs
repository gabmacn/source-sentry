//! Effects that depend on the intersection of multiple policy settings.

use serde_json::{Value, json};

use super::Policy;
use crate::claims::discover;
use crate::config::ConfigSet;
use crate::report::{ChangesReport, to_project_json};
use crate::testing::FakeSnapshot;

const CONFIG: &str = ".source-sentry/source-sentry.yaml";

fn changes(before: &FakeSnapshot, after: &FakeSnapshot) -> Value {
	let resolve = |snapshot| {
		let configs = ConfigSet::load(snapshot).unwrap();
		let inventory = discover(snapshot, &configs).unwrap();
		Policy::resolve(&configs, &inventory, "default").unwrap()
	};
	let base = resolve(before);
	let target = resolve(after);
	let report = ChangesReport::new(&base, &target);
	let result =
		to_project_json(&report, &target.project, &target.projects).unwrap();
	serde_json::from_str::<Value>(&result).unwrap()["changes"].take()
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
