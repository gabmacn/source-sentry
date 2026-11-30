//! The configuration values that a move between projects compares, each
//! with its exact name and values.

use super::super::repo::{LockfileEntry, Placed};
use super::super::settings::configuration_changes;
use super::path;
use crate::config::ConfigSet;
use crate::model::{RemoteIdentity, RepoPath};
use crate::testing::FakeSnapshot;

/// The repository's config, which sets every project-wide value.
const REPOSITORY: &str = "\
version: 1
time-zone: 'UTC'
define:
  classes:
    privacy:
      description: 'Personal data'
    legal: {}
  contexts:
    production:
      fallback: warn
      rules:
        - facts: ['stale']
          outcome: fail
";

/// The config of `docs/` in the repository.
const DOCS: &str = "\
documents:
  include: ['*.md', '*.txt']
  ignore: ['drafts/**']
  adapters:
    - match: '*.txt'
      adapter: md-utf8
rules:
  production:
    - facts: ['due']
      outcome: fail
series:
  audits:
    pattern: 'audit-(?P<version>\\d+)\\.md'
    version-kind: integer
    lifecycle: records-only
    schedule:
      grace: 14
";

/// The project `app`'s config, which differs in every project-wide value
/// and replaces the built-in default context.
const APP: &str = "\
version: 1
time-zone: 'Europe/Madrid'
define:
  classes:
    privacy: {}
  contexts:
    default:
      fallback: notice
";

/// The config of `app/docs/`.
const APP_DOCS: &str = "\
documents:
  include: ['*.md']
  ignore: ['!keep.md']
  adapters:
    - match: '*.txt'
      adapter: opaque
series:
  audits:
    pattern: 'audit-(?P<version>\\d+)\\.md'
    version-kind: integer
    lifecycle: living
";

/// The paired config of the owner `legal`, in the repository.
const LEGAL: &str = "schedule:\n  grace: 3\n";

/// The configs of the repository project and of `app`.
fn configs() -> (ConfigSet, ConfigSet) {
	let snapshot = FakeSnapshot::working_tree(None)
		.with_file(".source-sentry/source-sentry.yaml", REPOSITORY.as_bytes())
		.with_file("docs/source-sentry.yaml", DOCS.as_bytes())
		.with_file(".source-sentry/remotes/legal.yaml", LEGAL.as_bytes())
		.with_file("app/.source-sentry/source-sentry.yaml", APP.as_bytes())
		.with_file("app/docs/source-sentry.yaml", APP_DOCS.as_bytes());
	let repository = ConfigSet::load(&snapshot).unwrap();
	let app = ConfigSet::load_project(&snapshot, &path("app")).unwrap();
	(repository, app)
}

/// A local document in the lockfile of `directory`.
fn local(document: &str, directory: &str) -> Placed {
	Placed::Lockfile(LockfileEntry::Local {
		path: path(document),
		directory: path(directory),
	})
}

/// A remote document of `owner` in `project`.
fn remote(project: RepoPath, owner: &str) -> Placed {
	Placed::Lockfile(LockfileEntry::Remote {
		identity: "abstract:guide".parse::<RemoteIdentity>().unwrap(),
		project,
		owner: owner.to_owned(),
	})
}

/// Each change as `(setting, before, after)`.
fn changes(
	before: (&ConfigSet, &Placed),
	after: (&ConfigSet, &Placed),
) -> Vec<(&'static str, String, String)> {
	configuration_changes(before, after)
		.unwrap()
		.into_iter()
		.map(|change| (change.setting, change.before, change.after))
		.collect()
}

/// A local document that moves from `docs/` into `app/docs/` sees every
/// project-wide and directory value change.
#[test]
fn a_move_between_projects_lists_every_value_that_changes() {
	let (repository, app) = configs();
	let before = local("docs/audit-1.txt", "docs");
	let after = local("app/docs/audit-1.txt", "app/docs");

	assert_eq!(
		changes((&repository, &before), (&app, &after)),
		EVERY_VALUE
			.iter()
			.map(|&(setting, before, after)| (
				setting,
				before.to_owned(),
				after.to_owned()
			))
			.collect::<Vec<_>>()
	);
}

/// A move within one project and one directory changes nothing.
#[test]
fn a_move_within_a_directory_changes_nothing() {
	let (repository, _) = configs();
	let before = local("docs/a.md", "docs");
	let after = local("docs/b.md", "docs");

	assert_eq!(changes((&repository, &before), (&repository, &after)), []);
}

/// Between a local and a remote document, only the values that both have are
/// compared: the project-wide values and the rules.
#[test]
fn a_move_to_a_remote_owner_compares_only_the_shared_values() {
	let (repository, app) = configs();
	let before = local("docs/a.md", "docs");
	let after = remote(path("app"), "legal");

	assert_eq!(
		changes((&repository, &before), (&app, &after))
			.into_iter()
			.map(|(setting, ..)| setting)
			.collect::<Vec<_>>(),
		["contexts", "defined classes", "rules", "time-zone"]
	);
	assert_eq!(
		changes(
			(&repository, &remote(RepoPath::ROOT, "legal")),
			(&repository, &remote(RepoPath::ROOT, "marketing"))
		),
		[]
	);
}

/// Every change of [`a_move_between_projects_lists_every_value_that_changes`].
const EVERY_VALUE: &[(&str, &str, &str)] = &[
	("adapter", "md-utf8", "opaque"),
	(
		"contexts",
		r#"{"default":{"fallback":"warn","rules":[{"facts":["stale","upstream-stale"],"outcome":"notice"},{"facts":["missed"],"outcome":"notice"}]},"production":{"fallback":"warn","rules":[{"facts":["stale"],"outcome":"fail"}]}}"#,
		r#"{"default":{"fallback":"notice"}}"#,
	),
	(
		"defined classes",
		r#"{"legal":null,"privacy":"Personal data"}"#,
		r#"{"privacy":null}"#,
	),
	("document eligibility", "true", "false"),
	(
		"documents.adapters",
		r#"[["*.md",".","md-utf8"],["*.txt",".","md-utf8"],["*.pdf",".","opaque"],["*.txt","docs","md-utf8"]]"#,
		r#"[["*.md",".","md-utf8"],["*.txt",".","md-utf8"],["*.pdf",".","opaque"],["*.txt","docs","opaque"]]"#,
	),
	(
		"documents.ignore",
		r#"[["drafts/**","docs"]]"#,
		r#"[["!keep.md","docs"]]"#,
	),
	(
		"documents.include",
		r#"[["*.md","docs"],["*.txt","docs"]]"#,
		r#"[["*.md","docs"]]"#,
	),
	(
		"rules",
		r#"{"production":[{"facts":["due"],"outcome":"fail"}]}"#,
		"{}",
	),
	(
		"series",
		r#"[["audits","audit-(?P<version>\\d+)\\.md","docs","integer","records-only",{"grace":14}]]"#,
		r#"[["audits","audit-(?P<version>\\d+)\\.md","docs","integer","living",null]]"#,
	),
	("time-zone", "UTC", "Europe/Madrid"),
];
