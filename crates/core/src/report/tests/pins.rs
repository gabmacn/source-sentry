//! The exact project-relative JSON of every report kind, with a value in
//! every field, in a repository whose projects nest: `.`, `app` and
//! `app/sub`.

use std::collections::BTreeSet;

use jiff::civil::date;

use super::super::{
	AllProjectsReport, BaselineReport, CurrentReport, ProjectCheckReport,
};
use super::super::{
	CheckReport, ClockReport, ContextReport, DeadlineReport, DiagnosticReport,
	DiffEntryReport, DiffReport, DiffSourceReport, DocumentReport, ErrorCounts,
	GatesReport, ImpactReport, JudgementReport, LocationReport, OriginReport,
	OutcomeCounts, RecordReport, RevisionReport, RuleReport, SeriesRef,
	SeriesReport, SettingReport, SettingsReport, SourceReport, SubjectReport,
	SummaryReport, UnattestedPatternReport, UnclaimedReport, WindowReport,
	to_project_json,
};
use crate::claims::Mode;
use crate::config::{ConfigOrigin, Origin, Scope};
use crate::evaluate::settings::{Effective, EffectiveSettings, SettingOrigin};
use crate::impact::{Impact, Impacted, Input, Match, Reached};
use crate::model::{
	Cadence, ClassName, DocumentId, Fact, Outcome, RepoPath, Review,
};
use crate::ports::Revision;
use crate::testing::path;

/// The project roots of the repository.
fn roots() -> BTreeSet<RepoPath> {
	BTreeSet::from([RepoPath::ROOT, path("app"), path("app/sub")])
}

/// Strings, owned.
fn strings(values: &[&str]) -> Vec<String> {
	values.iter().map(|&value| value.to_owned()).collect()
}

/// A class name.
fn class(name: &str) -> ClassName {
	name.to_owned().try_into().unwrap()
}

/// A config origin in `app/sub`, imported through a preset outside `app`.
fn config_origin() -> OriginReport {
	OriginReport::Config {
		file: "app/sub/source-sentry.yaml".to_owned(),
		import_chain: strings(&[
			"app/sub/source-sentry.yaml",
			"shared/presets/base.yaml",
		]),
		line: Some(3),
		scope: "directory:app/sub".to_owned(),
	}
}

/// Settings with every kind of origin.
fn settings() -> SettingsReport {
	SettingsReport {
		cadence: SettingReport {
			origin: OriginReport::Config {
				file: ".source-sentry/source-sentry.yaml".to_owned(),
				import_chain: Vec::new(),
				line: None,
				scope: "repository".to_owned(),
			},
			value: Some(Cadence {
				dtstart: date(2026, 1, 15),
				rrule: "FREQ=MONTHLY".to_owned(),
			}),
		},
		classes: SettingReport {
			origin: OriginReport::Declaration {
				field: "documents[\"docs/a.md\"].classes".to_owned(),
				file: "app/source-sentry.lock".to_owned(),
			},
			value: vec![class("privacy")],
		},
		grace: SettingReport {
			origin: config_origin(),
			value: 14,
		},
		owners: SettingReport {
			origin: OriginReport::Config {
				file: "app/source-sentry.yaml".to_owned(),
				import_chain: Vec::new(),
				line: Some(1),
				scope: "remote:legal".to_owned(),
			},
			value: strings(&["app/legal", "path"]),
		},
		reread: SettingReport {
			origin: OriginReport::BuiltIn,
			value: None,
		},
	}
}

/// A judgement whose rule has an origin.
fn judgement() -> Vec<JudgementReport> {
	vec![JudgementReport {
		fact: Fact::Stale,
		outcome: Outcome::Fail,
		rule: Some(RuleReport {
			classes: vec![class("privacy")],
			facts: vec![Fact::Stale],
			origin: config_origin(),
			outcome: Outcome::Fail,
		}),
	}]
}

/// A location in `file`.
fn location(file: &str) -> LocationReport {
	LocationReport {
		project: ".".to_owned(),
		field: Some("documents[\"a.md\"].sources[0]".to_owned()),
		file: file.to_owned(),
		line: Some(2),
	}
}

/// A local document with every optional field present.
fn local_document() -> DocumentReport {
	DocumentReport {
		project: ".".to_owned(),
		awaiting_seal: Some(SeriesRef {
			name: "guides".to_owned(),
			scope: "directory:app/sub".to_owned(),
		}),
		deadline: Some(DeadlineReport {
			due: Some("2026-11-21".to_owned()),
			due_from: "2026-11-07T00:00:00Z".to_owned(),
			kind: "change",
			overdue_from: "2026-11-22T00:00:00Z".to_owned(),
			provisional: false,
		}),
		declared_in: "app/source-sentry.lock".to_owned(),
		document: "app/docs/a.md".to_owned(),
		facts: vec![Fact::Stale],
		field: "documents[\"docs/a.md\"]".to_owned(),
		judgement: Some(judgement()),
		mode: "lockfile",
		outcome: Some(Outcome::Fail),
		record: None,
		settings: settings(),
		sources: vec![
			SourceReport {
				attested: Some("sha1:1".to_owned()),
				clock: ClockReport::Started {
					commit: "sha1:2".to_owned(),
					since: "2026-11-01T00:00:00Z".to_owned(),
				},
				current: Some("sha1:3".to_owned()),
				path: "app/src/a.rs".to_owned(),
				pattern: None,
				state: "drifted",
			},
			SourceReport {
				attested: None,
				clock: ClockReport::NotStarted,
				current: Some("sha1:4".to_owned()),
				path: "app/src/b.rs".to_owned(),
				pattern: Some("/app/src/*.rs".to_owned()),
				state: "unattested",
			},
			SourceReport {
				attested: None,
				clock: ClockReport::Idle,
				current: None,
				path: "lib/c.rs".to_owned(),
				pattern: Some("/lib/*.rs".to_owned()),
				state: "missing",
			},
			SourceReport {
				attested: None,
				clock: ClockReport::Unknown,
				current: None,
				path: "abstract:guide".to_owned(),
				pattern: Some("app/unrooted/*.rs".to_owned()),
				state: "unhashable",
			},
		],
		stale_upstreams: strings(&["app/docs/b.md", "top.md"]),
		due_upstreams: strings(&["app/sub/c.md", "app/docs/a b.md"]),
		unattested: Some(ClockReport::Failed),
		unattested_patterns: vec![
			UnattestedPatternReport {
				clock: ClockReport::Started {
					commit: "sha1:2".to_owned(),
					since: "2026-11-01T00:00:00Z".to_owned(),
				},
				declared: "/app/gone/*.rs".to_owned(),
				pattern: "/app/gone/*.rs".to_owned(),
			},
			UnattestedPatternReport {
				clock: ClockReport::Unknown,
				declared: ":/lib/gone/*.rs".to_owned(),
				pattern: "/lib/gone/*.rs".to_owned(),
			},
		],
	}
}

/// A remote document, whose identity is not a path, and a sealed record.
fn remote_document() -> DocumentReport {
	DocumentReport {
		project: ".".to_owned(),
		awaiting_seal: None,
		deadline: None,
		declared_in: "app/.source-sentry/remotes/legal.lock".to_owned(),
		document: "abstract:guide".to_owned(),
		facts: Vec::new(),
		field: "documents[\"abstract:guide\"]".to_owned(),
		judgement: None,
		mode: "remote",
		outcome: None,
		record: Some(RecordReport {
			actual: Some("sha1:5".to_owned()),
			seal: "sha1:6".to_owned(),
			state: "broken",
		}),
		settings: settings(),
		sources: Vec::new(),
		stale_upstreams: Vec::new(),
		due_upstreams: Vec::new(),
		unattested: None,
		unattested_patterns: Vec::new(),
	}
}

/// An on-file document whose path is spelled like a remote identity.
fn identity_spelled_document() -> DocumentReport {
	DocumentReport {
		mode: "on-file",
		document: "app/abstract:guide".to_owned(),
		declared_in: "app/abstract:guide".to_owned(),
		record: None,
		..remote_document()
	}
}

/// A check report with every kind of subject and diagnostic location.
fn check_report() -> CheckReport {
	CheckReport {
		at: "2026-11-07T18:00:00Z".to_owned(),
		context: Some(ContextReport {
			name: "production".to_owned(),
			origin: config_origin(),
		}),
		diagnostics: vec![DiagnosticReport {
			code: "empty-pattern",
			location: location("app/sub/source-sentry.lock"),
			message: "The pattern `app/x` matches nothing.".to_owned(),
			related: vec![
				location("app/a.md"),
				location("top.md"),
				location("../outside.md"),
			],
			severity: "warning",
		}],
		exit_code: 2,
		gates: GatesReport {
			proceed: "fail",
			report: "fail",
		},
		revision: RevisionReport::WorkingTree {
			head: Some("sha1:7".to_owned()),
		},
		schema: 1,
		subjects: vec![
			SubjectReport::Document(Box::new(local_document())),
			SubjectReport::Document(Box::new(remote_document())),
			SubjectReport::Document(Box::new(identity_spelled_document())),
			SubjectReport::Unclaimed(UnclaimedReport {
				project: ".".to_owned(),
				inherit_from: Some("app/docs/old-1.md".to_owned()),
				facts: vec![Fact::Unclaimed],
				judgement: Some(judgement()),
				outcome: Some(Outcome::Warn),
				path: "app/docs/new.md".to_owned(),
				root: "app".to_owned(),
			}),
			SubjectReport::Unclaimed(UnclaimedReport {
				project: ".".to_owned(),
				inherit_from: None,
				facts: vec![Fact::Unclaimed],
				judgement: None,
				outcome: None,
				path: "notes.md".to_owned(),
				root: ".".to_owned(),
			}),
			SubjectReport::Series(SeriesReport {
				project: ".".to_owned(),
				facts: vec![Fact::Missed],
				judgement: Some(judgement()),
				missed: vec![WindowReport {
					after: None,
					due: "2026-09-15".to_owned(),
					last_day: "2026-09-29".to_owned(),
				}],
				name: "audits".to_owned(),
				outcome: Some(Outcome::Notice),
				scope: "directory:app/audits".to_owned(),
			}),
			SubjectReport::Series(SeriesReport {
				project: ".".to_owned(),
				facts: Vec::new(),
				judgement: None,
				missed: Vec::new(),
				name: "root".to_owned(),
				outcome: None,
				scope: "repository".to_owned(),
			}),
		],
		summary: SummaryReport {
			errors: ErrorCounts {
				configuration: 0,
				integrity: 1,
				operational: 2,
			},
			outcomes: OutcomeCounts {
				fail: 1,
				notice: 1,
				pass: 0,
				warn: 1,
			},
		},
		threshold: "warn",
	}
}

/// A diff report of `document`.
fn diff_report(document: &str) -> DiffReport {
	DiffReport {
		project: ".".to_owned(),
		attest: Some(strings(&[
			"source-sentry",
			"attest",
			"app/docs/a.md",
			"--expect",
			"app/src/a.rs@absent",
		])),
		document: document.to_owned(),
		expectations: strings(&["app/src/a.rs@sha1:8", "lib/b.rs@absent"]),
		revision: RevisionReport::Commit {
			commit: "sha1:9".to_owned(),
		},
		schema: 1,
		sources: vec![DiffSourceReport {
			declared: "/app/src/*.rs".to_owned(),
			entries: vec![DiffEntryReport {
				baseline: BaselineReport {
					oid: Some("sha1:10".to_owned()),
					state: "available",
				},
				changed: true,
				current: CurrentReport {
					oid: Some("sha1:8".to_owned()),
					state: "present",
				},
				diff: Some("@@ -1 +1 @@\n-app/src/a.rs\n+path\n".to_owned()),
				path: "app/src/a.rs".to_owned(),
			}],
			pattern: true,
			reviewed: Some(Review {
				at: "2026-11-01T00:00:00Z".parse().unwrap(),
				by: Some("app/reviewer".to_owned()),
			}),
		}],
	}
}

/// Effective settings with a config origin in `app/sub`.
fn effective_settings() -> EffectiveSettings {
	let config = SettingOrigin::Config(Origin::Config(ConfigOrigin {
		file: path("app/sub/source-sentry.yaml"),
		position: None,
		import_chain: vec![
			path("app/sub/source-sentry.yaml"),
			path("shared/p.yaml"),
		],
		scope: Scope::Directory(path("app/sub")),
	}));
	EffectiveSettings {
		classes: Effective {
			value: Vec::new(),
			origin: SettingOrigin::BuiltIn,
		},
		owners: Effective {
			value: strings(&["legal"]),
			origin: SettingOrigin::Declaration {
				file: path("app/sub/source-sentry.lock"),
				field: "documents[\"d.md\"].owners".to_owned(),
			},
		},
		grace: Effective {
			value: 3,
			origin: config.clone(),
		},
		cadence: Effective {
			value: None,
			origin: config,
		},
		reread: Effective {
			value: None,
			origin: SettingOrigin::BuiltIn,
		},
	}
}

/// An impact report from `app`, reaching documents in `app/sub` and `app`.
fn impact_report() -> ImpactReport {
	let impact = Impact {
		documents: vec![
			Impacted {
				document: DocumentId::Local(path("app/sub/d.md")),
				project: path("app/sub"),
				mode: Mode::LocalLockfile,
				declared_in: path("app/sub/source-sentry.lock"),
				field: "documents[\"d.md\"]".to_owned(),
				sealed: false,
				depth: 1,
				reached: Reached::Direct(vec![
					Match {
						input: path("app/src/a.rs"),
						source: "../src/a.rs".to_owned(),
					},
					Match {
						input: path("lib/b.rs"),
						source: ":/lib/*.rs".to_owned(),
					},
				]),
				settings: effective_settings(),
			},
			Impacted {
				document: DocumentId::Remote("abstract:guide".parse().unwrap()),
				project: path("app"),
				mode: Mode::RemoteLockfile {
					owner: "legal".to_owned(),
				},
				declared_in: path("app/.source-sentry/remotes/legal.lock"),
				field: "documents[\"abstract:guide\"]".to_owned(),
				sealed: false,
				depth: 2,
				reached: Reached::Via(path("app/sub/d.md")),
				settings: effective_settings(),
			},
			Impacted {
				document: DocumentId::Local(path("app/abstract:guide")),
				project: path("app"),
				mode: Mode::OnFile,
				declared_in: path("app/abstract:guide"),
				field: "source-sentry".to_owned(),
				sealed: true,
				depth: 3,
				reached: Reached::Via(path("app/abstract:guide")),
				settings: effective_settings(),
			},
		],
		inputs: vec![
			Input {
				path: path("app/src/a.rs"),
				matched: true,
			},
			Input {
				path: path("lib/b.rs"),
				matched: true,
			},
		],
	};
	let mut report = ImpactReport::new(
		&impact,
		&path("app"),
		&roots(),
		&BTreeSet::from([path("app/sub")]),
		&Revision::WorkingTree { head: None },
		&[],
	);
	report.diagnostics = vec![DiagnosticReport {
		code: "dependency-cycle",
		location: location("app/sub/source-sentry.lock"),
		message: "A cycle.".to_owned(),
		related: vec![location("top.md")],
		severity: "configuration-error",
	}];
	report
}

/// Both sides use the same project coordinates, even when a source leaves
/// that project. Owner names that look like paths stay literal.
#[test]
fn the_changes_report_is_pinned_relative_to_its_project() {
	use crate::claims::discover;
	use crate::config::ConfigSet;
	use crate::evaluate::changes::Policy;
	use crate::report::ChangesReport;
	use crate::testing::FakeSnapshot;

	let root = path("app");
	let resolve = |snapshot| {
		let configs = ConfigSet::load_project(snapshot, &root).unwrap();
		let inventory = discover(snapshot, &configs).unwrap();
		Policy::resolve(&configs, &inventory, "default").unwrap()
	};
	let before = FakeSnapshot::working_tree(None)
		.with_file("app/.source-sentry/source-sentry.yaml", b"version: 1\n")
		.with_file("app/sub/.source-sentry/source-sentry.yaml", b"version: 1\n")
		.with_file("app/src/a.rs", b"")
		.with_file("lib/b.rs", b"")
		.with_file("app/docs/a.md", b"---\nsource-sentry:\n  sources: [{path: /src/a.rs}, {pattern: '/src/*.rs'}]\n---\n");
	let after = before.clone().with_file("app/docs/a.md", b"---\nsource-sentry:\n  owners: [app/legal]\n  sources: [{path: ':/lib/b.rs'}, {pattern: ':/lib/*.rs'}]\n---\n");
	let report = ChangesReport::new(&resolve(&before), &resolve(&after));
	let json = to_project_json(&report, &root, &roots()).unwrap();
	assert_eq!(
		json,
		r#"{
  "base": {
    "head": null,
    "kind": "working-tree"
  },
  "base-errors": [],
  "changes": [
    {
      "document": "docs/a.md",
      "fields": {
        "owners": {
          "after": [
            "app/legal"
          ],
          "before": null
        },
        "patterns": {
          "after": [
            "../lib/*.rs"
          ],
          "before": [
            "/src/*.rs"
          ]
        },
        "sources": {
          "after": [
            "../lib/b.rs"
          ],
          "before": [
            "src/a.rs"
          ]
        }
      },
      "kind": "changed",
      "remote": false,
      "subject": "document"
    }
  ],
  "context": "default",
  "not-compared": [],
  "project": "app",
  "revision": {
    "head": null,
    "kind": "working-tree"
  },
  "schema": 1
}"#
	);
}

/// The check report of `app`.
#[test]
fn the_check_report_is_pinned_relative_to_its_project() {
	let json = to_project_json(&check_report(), &path("app"), &roots()).unwrap();
	assert_eq!(json, CHECK);
}

/// The check report of `app/sub`, whose paths climb out through parents.
#[test]
fn the_check_report_is_pinned_relative_to_a_deeper_project() {
	let json =
		to_project_json(&check_report(), &path("app/sub"), &roots()).unwrap();
	assert_eq!(json, CHECK_DEEPER);
}

/// The same canonical paths have different spellings in the two checks.
/// The combined format keeps every key and adds each project's identity.
#[test]
fn the_combined_check_rebases_each_entry_independently() {
	let report = AllProjectsReport {
		at: "2026-11-07T18:00:00Z".to_owned(),
		exit_code: 4,
		gates: GatesReport {
			proceed: "fail",
			report: "fail",
		},
		project: ".".to_owned(),
		projects: ["app", "app/sub"]
			.map(|name| ProjectCheckReport {
				project: path(name),
				report: check_report(),
			})
			.into(),
		revision: RevisionReport::WorkingTree {
			head: Some("sha1:7".to_owned()),
		},
		schema: 1,
		summary: SummaryReport {
			errors: ErrorCounts {
				configuration: 0,
				integrity: 2,
				operational: 4,
			},
			outcomes: OutcomeCounts {
				fail: 2,
				notice: 2,
				pass: 0,
				warn: 2,
			},
		},
		threshold: "warn",
	};
	let expected = |project: &str, check: &str| {
		let mut entry: serde_json::Value = serde_json::from_str(check).unwrap();
		entry["project"] = project.into();
		entry
	};
	let json = to_project_json(&report, &path("app"), &roots()).unwrap();
	let expected = serde_json::json!({
		"at": "2026-11-07T18:00:00Z",
		"exit-code": 4,
		"gates": {"continue": "fail", "report": "fail"},
		"project": "app",
		"projects": [expected("app", CHECK), expected("app/sub", CHECK_DEEPER)],
		"revision": {"head":"sha1:7", "kind":"working-tree"},
		"schema": 1,
		"summary": {
			"errors": {"configuration":0, "integrity":2, "operational":4},
			"outcomes": {"fail":2, "notice":2, "pass":0, "warn":2}
		},
		"threshold": "warn"
	});
	assert_eq!(json, serde_json::to_string_pretty(&expected).unwrap());
}

/// The diff report of a local document, and of one spelled like a remote
/// identity, which the diff report cannot tell apart without a mode.
#[test]
fn the_diff_report_is_pinned_relative_to_its_project() {
	let local =
		to_project_json(&diff_report("app/docs/a.md"), &path("app"), &roots())
			.unwrap();
	assert_eq!(local, DIFF);
	let identity =
		to_project_json(&diff_report("abstract:guide"), &path("app"), &roots())
			.unwrap();
	assert_eq!(
		identity,
		DIFF.replace("\"docs/a.md\"", "\"abstract:guide\"")
	);
}

/// The impact report, each document relative to its own project.
#[test]
fn the_impact_report_is_pinned_relative_to_each_project() {
	assert_eq!(impact_report().to_json(&roots()).unwrap(), IMPACT);
}

/// The check report of `app`.
const CHECK: &str = r#"{
  "at": "2026-11-07T18:00:00Z",
  "context": {
    "name": "production",
    "origin": {
      "file": "sub/source-sentry.yaml",
      "import-chain": [
        "sub/source-sentry.yaml",
        "../shared/presets/base.yaml"
      ],
      "kind": "config",
      "line": 3,
      "scope": "directory:sub"
    }
  },
  "diagnostics": [
    {
      "code": "empty-pattern",
      "location": {
        "field": "documents[\"a.md\"].sources[0]",
        "file": "source-sentry.lock",
        "line": 2,
        "project": "app/sub"
      },
      "message": "The pattern `app/x` matches nothing.",
      "related": [
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "a.md",
          "line": 2,
          "project": "app"
        },
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "top.md",
          "line": 2,
          "project": "."
        },
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "../outside.md",
          "line": 2,
          "project": "app"
        }
      ],
      "severity": "warning"
    }
  ],
  "exit-code": 2,
  "gates": {
    "continue": "fail",
    "report": "fail"
  },
  "revision": {
    "head": "sha1:7",
    "kind": "working-tree"
  },
  "schema": 1,
  "subjects": [
    {
      "awaiting-seal": {
        "name": "guides",
        "scope": "directory:sub"
      },
      "deadline": {
        "due": "2026-11-21",
        "due-from": "2026-11-07T00:00:00Z",
        "kind": "change",
        "overdue-from": "2026-11-22T00:00:00Z",
        "provisional": false
      },
      "declared-in": "source-sentry.lock",
      "document": "docs/a.md",
      "due-upstreams": [
        "sub/c.md",
        "docs/a b.md"
      ],
      "facts": [
        "stale"
      ],
      "field": "documents[\"docs/a.md\"]",
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "sub/source-sentry.yaml",
              "import-chain": [
                "sub/source-sentry.yaml",
                "../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:sub"
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "document",
      "mode": "lockfile",
      "outcome": "fail",
      "project": "app",
      "settings": {
        "cadence": {
          "origin": {
            "file": "../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:sub"
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": [
        {
          "attested": "sha1:1",
          "clock": {
            "commit": "sha1:2",
            "since": "2026-11-01T00:00:00Z"
          },
          "current": "sha1:3",
          "path": "src/a.rs",
          "state": "drifted"
        },
        {
          "attested": null,
          "clock": "not-started",
          "current": "sha1:4",
          "path": "src/b.rs",
          "pattern": "/src/*.rs",
          "state": "unattested"
        },
        {
          "attested": null,
          "clock": null,
          "current": null,
          "path": "../lib/c.rs",
          "pattern": "../lib/*.rs",
          "state": "missing"
        },
        {
          "attested": null,
          "clock": "unknown",
          "current": null,
          "path": "../abstract:guide",
          "pattern": "app/unrooted/*.rs",
          "state": "unhashable"
        }
      ],
      "stale-upstreams": [
        "docs/b.md",
        "../top.md"
      ],
      "unattested": "failed",
      "unattested-patterns": [
        {
          "clock": {
            "commit": "sha1:2",
            "since": "2026-11-01T00:00:00Z"
          },
          "declared": "/app/gone/*.rs",
          "pattern": "/gone/*.rs"
        },
        {
          "clock": "unknown",
          "declared": ":/lib/gone/*.rs",
          "pattern": "../lib/gone/*.rs"
        }
      ]
    },
    {
      "deadline": null,
      "declared-in": ".source-sentry/remotes/legal.lock",
      "document": "abstract:guide",
      "facts": [],
      "field": "documents[\"abstract:guide\"]",
      "judgement": null,
      "kind": "document",
      "mode": "remote",
      "outcome": null,
      "project": "app",
      "record": {
        "actual": "sha1:5",
        "seal": "sha1:6",
        "state": "broken"
      },
      "settings": {
        "cadence": {
          "origin": {
            "file": "../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:sub"
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": []
    },
    {
      "deadline": null,
      "declared-in": "abstract:guide",
      "document": "abstract:guide",
      "facts": [],
      "field": "documents[\"abstract:guide\"]",
      "judgement": null,
      "kind": "document",
      "mode": "on-file",
      "outcome": null,
      "project": "app",
      "settings": {
        "cadence": {
          "origin": {
            "file": "../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:sub"
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": []
    },
    {
      "facts": [
        "unclaimed"
      ],
      "inherit-from": "docs/old-1.md",
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "sub/source-sentry.yaml",
              "import-chain": [
                "sub/source-sentry.yaml",
                "../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:sub"
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "unclaimed",
      "outcome": "warn",
      "path": "docs/new.md",
      "project": "app",
      "root": "."
    },
    {
      "facts": [
        "unclaimed"
      ],
      "judgement": null,
      "kind": "unclaimed",
      "outcome": null,
      "path": "../notes.md",
      "project": "app",
      "root": ".."
    },
    {
      "facts": [
        "missed"
      ],
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "sub/source-sentry.yaml",
              "import-chain": [
                "sub/source-sentry.yaml",
                "../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:sub"
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "series",
      "missed": [
        {
          "after": null,
          "due": "2026-09-15",
          "last-day": "2026-09-29"
        }
      ],
      "name": "audits",
      "outcome": "notice",
      "project": "app",
      "scope": "directory:audits"
    },
    {
      "facts": [],
      "judgement": null,
      "kind": "series",
      "missed": [],
      "name": "root",
      "outcome": null,
      "project": "app",
      "scope": "repository"
    }
  ],
  "summary": {
    "errors": {
      "configuration": 0,
      "integrity": 1,
      "operational": 2
    },
    "outcomes": {
      "fail": 1,
      "notice": 1,
      "pass": 0,
      "warn": 1
    }
  },
  "threshold": "warn"
}"#;

/// The check report of `app/sub`.
const CHECK_DEEPER: &str = r#"{
  "at": "2026-11-07T18:00:00Z",
  "context": {
    "name": "production",
    "origin": {
      "file": "source-sentry.yaml",
      "import-chain": [
        "source-sentry.yaml",
        "../../shared/presets/base.yaml"
      ],
      "kind": "config",
      "line": 3,
      "scope": "directory:."
    }
  },
  "diagnostics": [
    {
      "code": "empty-pattern",
      "location": {
        "field": "documents[\"a.md\"].sources[0]",
        "file": "source-sentry.lock",
        "line": 2,
        "project": "app/sub"
      },
      "message": "The pattern `app/x` matches nothing.",
      "related": [
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "a.md",
          "line": 2,
          "project": "app"
        },
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "top.md",
          "line": 2,
          "project": "."
        },
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "../outside.md",
          "line": 2,
          "project": "app/sub"
        }
      ],
      "severity": "warning"
    }
  ],
  "exit-code": 2,
  "gates": {
    "continue": "fail",
    "report": "fail"
  },
  "revision": {
    "head": "sha1:7",
    "kind": "working-tree"
  },
  "schema": 1,
  "subjects": [
    {
      "awaiting-seal": {
        "name": "guides",
        "scope": "directory:."
      },
      "deadline": {
        "due": "2026-11-21",
        "due-from": "2026-11-07T00:00:00Z",
        "kind": "change",
        "overdue-from": "2026-11-22T00:00:00Z",
        "provisional": false
      },
      "declared-in": "../source-sentry.lock",
      "document": "../docs/a.md",
      "due-upstreams": [
        "c.md",
        "../docs/a b.md"
      ],
      "facts": [
        "stale"
      ],
      "field": "documents[\"docs/a.md\"]",
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "source-sentry.yaml",
              "import-chain": [
                "source-sentry.yaml",
                "../../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:."
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "document",
      "mode": "lockfile",
      "outcome": "fail",
      "project": "app/sub",
      "settings": {
        "cadence": {
          "origin": {
            "file": "../../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "../source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [
              "source-sentry.yaml",
              "../../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:."
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "../source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": [
        {
          "attested": "sha1:1",
          "clock": {
            "commit": "sha1:2",
            "since": "2026-11-01T00:00:00Z"
          },
          "current": "sha1:3",
          "path": "../src/a.rs",
          "state": "drifted"
        },
        {
          "attested": null,
          "clock": "not-started",
          "current": "sha1:4",
          "path": "../src/b.rs",
          "pattern": "../src/*.rs",
          "state": "unattested"
        },
        {
          "attested": null,
          "clock": null,
          "current": null,
          "path": "../../lib/c.rs",
          "pattern": "../../lib/*.rs",
          "state": "missing"
        },
        {
          "attested": null,
          "clock": "unknown",
          "current": null,
          "path": "../../abstract:guide",
          "pattern": "app/unrooted/*.rs",
          "state": "unhashable"
        }
      ],
      "stale-upstreams": [
        "../docs/b.md",
        "../../top.md"
      ],
      "unattested": "failed",
      "unattested-patterns": [
        {
          "clock": {
            "commit": "sha1:2",
            "since": "2026-11-01T00:00:00Z"
          },
          "declared": "/app/gone/*.rs",
          "pattern": "../gone/*.rs"
        },
        {
          "clock": "unknown",
          "declared": ":/lib/gone/*.rs",
          "pattern": "../../lib/gone/*.rs"
        }
      ]
    },
    {
      "deadline": null,
      "declared-in": "../.source-sentry/remotes/legal.lock",
      "document": "abstract:guide",
      "facts": [],
      "field": "documents[\"abstract:guide\"]",
      "judgement": null,
      "kind": "document",
      "mode": "remote",
      "outcome": null,
      "project": "app/sub",
      "record": {
        "actual": "sha1:5",
        "seal": "sha1:6",
        "state": "broken"
      },
      "settings": {
        "cadence": {
          "origin": {
            "file": "../../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "../source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [
              "source-sentry.yaml",
              "../../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:."
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "../source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": []
    },
    {
      "deadline": null,
      "declared-in": "../abstract:guide",
      "document": "../abstract:guide",
      "facts": [],
      "field": "documents[\"abstract:guide\"]",
      "judgement": null,
      "kind": "document",
      "mode": "on-file",
      "outcome": null,
      "project": "app/sub",
      "settings": {
        "cadence": {
          "origin": {
            "file": "../../.source-sentry/source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": null,
            "scope": "repository"
          },
          "value": {
            "dtstart": "2026-01-15",
            "rrule": "FREQ=MONTHLY"
          }
        },
        "classes": {
          "origin": {
            "field": "documents[\"docs/a.md\"].classes",
            "file": "../source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "privacy"
          ]
        },
        "grace": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [
              "source-sentry.yaml",
              "../../shared/presets/base.yaml"
            ],
            "kind": "config",
            "line": 3,
            "scope": "directory:."
          },
          "value": 14
        },
        "owners": {
          "origin": {
            "file": "../source-sentry.yaml",
            "import-chain": [],
            "kind": "config",
            "line": 1,
            "scope": "remote:legal"
          },
          "value": [
            "app/legal",
            "path"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      },
      "sources": []
    },
    {
      "facts": [
        "unclaimed"
      ],
      "inherit-from": "../docs/old-1.md",
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "source-sentry.yaml",
              "import-chain": [
                "source-sentry.yaml",
                "../../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:."
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "unclaimed",
      "outcome": "warn",
      "path": "../docs/new.md",
      "project": "app/sub",
      "root": ".."
    },
    {
      "facts": [
        "unclaimed"
      ],
      "judgement": null,
      "kind": "unclaimed",
      "outcome": null,
      "path": "../../notes.md",
      "project": "app/sub",
      "root": "../.."
    },
    {
      "facts": [
        "missed"
      ],
      "judgement": [
        {
          "fact": "stale",
          "outcome": "fail",
          "rule": {
            "classes": [
              "privacy"
            ],
            "facts": [
              "stale"
            ],
            "origin": {
              "file": "source-sentry.yaml",
              "import-chain": [
                "source-sentry.yaml",
                "../../shared/presets/base.yaml"
              ],
              "kind": "config",
              "line": 3,
              "scope": "directory:."
            },
            "outcome": "fail"
          }
        }
      ],
      "kind": "series",
      "missed": [
        {
          "after": null,
          "due": "2026-09-15",
          "last-day": "2026-09-29"
        }
      ],
      "name": "audits",
      "outcome": "notice",
      "project": "app/sub",
      "scope": "directory:../audits"
    },
    {
      "facts": [],
      "judgement": null,
      "kind": "series",
      "missed": [],
      "name": "root",
      "outcome": null,
      "project": "app/sub",
      "scope": "repository"
    }
  ],
  "summary": {
    "errors": {
      "configuration": 0,
      "integrity": 1,
      "operational": 2
    },
    "outcomes": {
      "fail": 1,
      "notice": 1,
      "pass": 0,
      "warn": 1
    }
  },
  "threshold": "warn"
}"#;

/// The diff report of `app/docs/a.md`, from `app`.
const DIFF: &str = r#"{
  "attest": [
    "source-sentry",
    "attest",
    "app/docs/a.md",
    "--expect",
    "app/src/a.rs@absent"
  ],
  "document": "docs/a.md",
  "expectations": [
    "src/a.rs@sha1:8",
    "../lib/b.rs@absent"
  ],
  "project": "app",
  "revision": {
    "commit": "sha1:9",
    "kind": "commit"
  },
  "schema": 1,
  "sources": [
    {
      "declared": "/app/src/*.rs",
      "entries": [
        {
          "baseline": {
            "oid": "sha1:10",
            "state": "available"
          },
          "changed": true,
          "current": {
            "oid": "sha1:8",
            "state": "present"
          },
          "diff": "@@ -1 +1 @@\n-app/src/a.rs\n+path\n",
          "path": "src/a.rs"
        }
      ],
      "pattern": true,
      "reviewed": {
        "at": "2026-11-01T00:00:00Z",
        "by": "app/reviewer"
      }
    }
  ]
}"#;

/// The impact report from `app`.
const IMPACT: &str = r#"{
  "diagnostics": [
    {
      "code": "dependency-cycle",
      "location": {
        "field": "documents[\"a.md\"].sources[0]",
        "file": "source-sentry.lock",
        "line": 2,
        "project": "app/sub"
      },
      "message": "A cycle.",
      "related": [
        {
          "field": "documents[\"a.md\"].sources[0]",
          "file": "top.md",
          "line": 2,
          "project": "."
        }
      ],
      "severity": "configuration-error"
    }
  ],
  "documents": [
    {
      "declared-in": "source-sentry.lock",
      "depth": 1,
      "document": "d.md",
      "field": "documents[\"d.md\"]",
      "mode": "lockfile",
      "owner": null,
      "project": "app/sub",
      "reached": {
        "kind": "direct",
        "matches": [
          {
            "path": "../src/a.rs",
            "source": "../src/a.rs"
          },
          {
            "path": "../../lib/b.rs",
            "source": ":/lib/*.rs"
          }
        ]
      },
      "sealed": false,
      "settings": {
        "cadence": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [
              "source-sentry.yaml",
              "../../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:."
          },
          "value": null
        },
        "classes": {
          "origin": {
            "kind": "built-in"
          },
          "value": []
        },
        "grace": {
          "origin": {
            "file": "source-sentry.yaml",
            "import-chain": [
              "source-sentry.yaml",
              "../../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:."
          },
          "value": 3
        },
        "owners": {
          "origin": {
            "field": "documents[\"d.md\"].owners",
            "file": "source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "legal"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      }
    },
    {
      "declared-in": ".source-sentry/remotes/legal.lock",
      "depth": 2,
      "document": "abstract:guide",
      "field": "documents[\"abstract:guide\"]",
      "mode": "remote",
      "owner": "legal",
      "project": "app",
      "reached": {
        "document": "sub/d.md",
        "kind": "via"
      },
      "sealed": false,
      "settings": {
        "cadence": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:sub"
          },
          "value": null
        },
        "classes": {
          "origin": {
            "kind": "built-in"
          },
          "value": []
        },
        "grace": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:sub"
          },
          "value": 3
        },
        "owners": {
          "origin": {
            "field": "documents[\"d.md\"].owners",
            "file": "sub/source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "legal"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      }
    },
    {
      "declared-in": "abstract:guide",
      "depth": 3,
      "document": "abstract:guide",
      "field": "source-sentry",
      "mode": "on-file",
      "owner": null,
      "project": "app",
      "reached": {
        "document": "abstract:guide",
        "kind": "via"
      },
      "sealed": true,
      "settings": {
        "cadence": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:sub"
          },
          "value": null
        },
        "classes": {
          "origin": {
            "kind": "built-in"
          },
          "value": []
        },
        "grace": {
          "origin": {
            "file": "sub/source-sentry.yaml",
            "import-chain": [
              "sub/source-sentry.yaml",
              "../shared/p.yaml"
            ],
            "kind": "config",
            "line": null,
            "scope": "directory:sub"
          },
          "value": 3
        },
        "owners": {
          "origin": {
            "field": "documents[\"d.md\"].owners",
            "file": "sub/source-sentry.lock",
            "kind": "declaration"
          },
          "value": [
            "legal"
          ]
        },
        "reread": {
          "origin": {
            "kind": "built-in"
          },
          "value": null
        }
      }
    }
  ],
  "inputs": [
    {
      "matched": true,
      "path": "src/a.rs",
      "searched": true
    },
    {
      "matched": true,
      "path": "../lib/b.rs",
      "searched": false
    }
  ],
  "not-searched": [
    ".",
    "app/sub"
  ],
  "project": "app",
  "revision": {
    "head": null,
    "kind": "working-tree"
  },
  "schema": 1
}"#;
