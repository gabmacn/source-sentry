//! Discovery within one project of several, and owner lockfile names.

use super::{DiagnosticKind, discover, snapshot};
use crate::config::ConfigSet;
use crate::model::DocumentId;
use crate::testing::path;

/// Each project loads only its own settings, and discovers only its own
/// claims.
#[test]
fn projects_load_only_their_own_settings_and_claims() {
	let snapshot = snapshot(&[
		(
			".source-sentry/source-sentry.yaml",
			"version: 1\nclasses: []\nschedule: {grace: 9}\n",
		),
		(
			"source-sentry.lock",
			"{\"schema\":1,\"documents\":{},\"retired\":{}}",
		),
		("parent.md", "# Parent\n"),
		(
			"app/.source-sentry/source-sentry.yaml",
			"version: 1\nschedule: {grace: 2}\n",
		),
		(
			"app/source-sentry.lock",
			"{\"schema\":1,\"documents\":{\"a.md\":{\"sources\":[{\"path\":\"/code.rs\"},{\"path\":\":/code.rs\"}]}},\"retired\":{}}",
		),
		("app/a.md", "# App\n"),
		("app/code.rs", "app"),
		("code.rs", "parent"),
		(
			"app/nested/.source-sentry/source-sentry.yaml",
			"broken: true\n",
		),
		("app/nested/a.md", "# Nested\n"),
	]);
	let parent = ConfigSet::load(&snapshot).unwrap();
	let found = discover(&snapshot, &parent).unwrap();
	assert_eq!(found.unclaimed.len(), 1);
	assert_eq!(found.unclaimed[0].path, path("parent.md"));
	let app = ConfigSet::load_project(&snapshot, &path("app/a.md")).unwrap();
	assert_eq!(app.project(), &path("app"));
	assert_eq!(app.settings(&path("app")).defaults.grace.unwrap().value, 2);
	let found = discover(&snapshot, &app).unwrap();
	assert!(!found.has_errors(), "{:?}", found.diagnostics);
	assert_eq!(found.claims.len(), 1);
	assert_eq!(
		found.claims[0].document,
		DocumentId::Local(path("app/a.md"))
	);
	assert_eq!(
		found.claims[0].source_paths(),
		std::collections::BTreeSet::from([&path("app/code.rs"), &path("code.rs")])
	);
	assert_eq!(app.root_of(&path("app/nested/a.md")), None);
}

/// An owner lockfile whose name the commands could not write is refused,
/// and its documents are not claimed. This covers the placement separator
/// `@` too.
#[test]
fn owner_lockfiles_with_names_the_commands_cannot_write_are_refused() {
	let lockfile = r#"{"schema":1,"documents":{"abstract:a":{}},"retired":{}}"#;
	for owner in ["team@other", "legal team", "über", ".hidden"] {
		let file = format!(".source-sentry/remotes/{owner}.lock");
		let remote = snapshot(&[(file.as_str(), lockfile)]);
		let configs = ConfigSet::load(&remote).unwrap();
		let inventory = discover(&remote, &configs).unwrap();
		assert!(inventory.claims.is_empty(), "{owner}");
		let [diagnostic] = inventory.diagnostics.as_slice() else {
			panic!("one diagnostic for `{owner}`: {:?}", inventory.diagnostics);
		};
		assert_eq!(diagnostic.kind, DiagnosticKind::InvalidLockfile, "{owner}");
		assert_eq!(diagnostic.location.file, path(&file));
		assert_eq!(
			diagnostic.message,
			format!(
				"`{owner}` cannot name an owner lockfile. Rename the owner lockfile \
				 and its paired config; owner names use ASCII letters, digits, `-`, \
				 `_` and `.`, not starting with `.`"
			)
		);
	}
}

/// An owner lockfile named after a Windows device is refused with the rule
/// it breaks, since Git for Windows cannot check it out.
#[test]
fn owner_lockfiles_named_after_windows_devices_are_refused() {
	let lockfile = r#"{"schema":1,"documents":{"abstract:a":{}},"retired":{}}"#;
	for owner in ["con", "NUL", "com1", "lpt9.team"] {
		let file = format!(".source-sentry/remotes/{owner}.lock");
		let remote = snapshot(&[(file.as_str(), lockfile)]);
		let configs = ConfigSet::load(&remote).unwrap();
		let inventory = discover(&remote, &configs).unwrap();
		assert!(inventory.claims.is_empty(), "{owner}");

		let [diagnostic] = inventory.diagnostics.as_slice() else {
			panic!("one diagnostic for `{owner}`: {:?}", inventory.diagnostics);
		};
		assert_eq!(diagnostic.kind, DiagnosticKind::InvalidLockfile, "{owner}");
		assert_eq!(
			diagnostic.message,
			format!(
				"`{owner}` cannot name an owner lockfile. Rename the owner lockfile \
				 and its paired config; owner names avoid the names Windows \
				 reserves for devices: `con`, `prn`, `aux`, `nul`, `com1` to `com9` \
				 and `lpt1` to `lpt9`, in any case, alone or before a `.`"
			)
		);
	}
}

/// Owner lockfiles with valid names are read as before.
#[test]
fn owner_lockfiles_with_valid_names_are_read() {
	let lockfile = r#"{"schema":1,"documents":{"abstract:a":{}},"retired":{}}"#;
	for owner in ["legal", "Legal-Team_2.0", "a.b"] {
		let file = format!(".source-sentry/remotes/{owner}.lock");
		let remote = snapshot(&[(file.as_str(), lockfile)]);
		let configs = ConfigSet::load(&remote).unwrap();
		let inventory = discover(&remote, &configs).unwrap();
		assert!(inventory.diagnostics.is_empty(), "{owner}");
		assert_eq!(inventory.claims.len(), 1, "{owner}");
	}
}
