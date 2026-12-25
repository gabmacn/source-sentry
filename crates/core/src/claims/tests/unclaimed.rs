//! Unclaimed files: roots, nested roots, ignores and claims anywhere.

use super::{
	BASE, REPOSITORY, assert_clean, inventory, local, lockfile, markdown, only,
	paths, snapshot,
};
use crate::claims::{DiagnosticKind, Inventory, discover};
use crate::config::ConfigSet;
use crate::testing::path;

/// Every unclaimed file with its root, as strings.
fn unclaimed(inventory: &Inventory) -> Vec<(String, String)> {
	inventory
		.unclaimed
		.iter()
		.map(|file| (file.path.to_string(), file.root.to_string()))
		.collect()
}

/// An empty lockfile.
fn empty() -> String {
	lockfile(&[], &[])
}

#[test]
fn a_scan_stops_where_a_nested_root_begins() {
	let inventory = inventory(&[
		(
			"docs/source-sentry.lock",
			&lockfile(&[("tracked.md", "{}")], &[]),
		),
		("docs/tracked.md", ""),
		("docs/new.md", ""),
		("docs/guide/new.txt", ""),
		("docs/policy.pdf", ""),
		("docs/main.rs", ""),
		("docs/api/source-sentry.lock", &empty()),
		("docs/api/auth.md", ""),
		("notes/outside.md", ""),
	]);
	assert_clean(&inventory);
	assert_eq!(
		unclaimed(&inventory),
		[
			("docs/api/auth.md".to_owned(), "docs/api".to_owned()),
			("docs/guide/new.txt".to_owned(), "docs".to_owned()),
			("docs/new.md".to_owned(), "docs".to_owned()),
			("docs/policy.pdf".to_owned(), "docs".to_owned()),
		]
	);
}

/// A UTF-16 document with a declaration is unclaimed with a warning that says
/// why. A lockfile entry settles it, and one without a declaration is only
/// unclaimed.
#[test]
fn a_utf_16_declaration_is_reported_as_unread() {
	let discovered = |listed: &str, contents: &str| {
		let utf_16: Vec<u8> = format!("\u{FEFF}{contents}")
			.encode_utf16()
			.flat_map(u16::to_le_bytes)
			.collect();
		let snapshot = snapshot(&[("docs/source-sentry.lock", listed)])
			.with_file("docs/guide.md", &utf_16);
		let configs = ConfigSet::load(&snapshot).unwrap();
		discover(&snapshot, &configs).unwrap()
	};
	let declared = markdown("  owners: [legal]\n");
	let guide = [("docs/guide.md".to_owned(), "docs".to_owned())];

	let unread = discovered(&empty(), &declared);
	let diagnostic = only(&unread, DiagnosticKind::UnreadDeclaration);
	assert_eq!(diagnostic.document, Some(local("docs/guide.md")));
	assert!(!unread.has_errors());
	assert_eq!(unclaimed(&unread), guide);

	let listed = discovered(&lockfile(&[("guide.md", "{}")], &[]), &declared);
	assert_clean(&listed);
	assert_eq!(unclaimed(&listed), []);

	let plain = discovered(&empty(), "---\ntitle: Guide\n---\n# Guide\n");
	assert_clean(&plain);
	assert_eq!(unclaimed(&plain), guide);
}

#[test]
fn ignored_files_are_not_unclaimed() {
	let inventory = inventory(&[
		(REPOSITORY, BASE),
		(
			"docs/source-sentry.yaml",
			"documents:\n  ignore:\n    - 'scratch/'\n    - '!scratch/keep.md'\n",
		),
		("docs/source-sentry.lock", &empty()),
		("docs/scratch/draft.md", ""),
		("docs/scratch/keep.md", ""),
	]);
	assert_clean(&inventory);
	assert_eq!(
		unclaimed(&inventory),
		[("docs/scratch/keep.md".to_owned(), "docs".to_owned())]
	);
}

#[test]
fn root_false_lets_the_outer_scan_continue() {
	let inventory = inventory(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.lock", &empty()),
		("docs/sub/source-sentry.yaml", "root: false\n"),
		("docs/sub/source-sentry.lock", &empty()),
		("docs/sub/page.md", ""),
	]);
	assert_clean(&inventory);
	assert_eq!(
		unclaimed(&inventory),
		[("docs/sub/page.md".to_owned(), "docs".to_owned())]
	);
	// The lockfile keeps its authority, whatever `root` says.
	assert_eq!(
		inventory
			.lockfile_for(&path("docs/sub/page.md"))
			.map(|lockfile| lockfile.path.to_string()),
		Some("docs/sub/source-sentry.lock".to_owned())
	);
}

#[test]
fn a_config_alone_makes_a_root_only_with_root_true() {
	let alone = inventory(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.yaml", "owners: ['platform']\n"),
		("docs/page.md", ""),
	]);
	assert_eq!(alone.unclaimed, []);

	let explicit = inventory(&[
		(REPOSITORY, BASE),
		("docs/source-sentry.yaml", "root: true\n"),
		("docs/page.md", ""),
	]);
	assert_eq!(
		unclaimed(&explicit),
		[("docs/page.md".to_owned(), "docs".to_owned())]
	);
}

#[test]
fn a_claim_from_anywhere_counts_and_own_files_are_never_unclaimed() {
	let inventory = inventory(&[
		(
			REPOSITORY,
			&format!("{BASE}documents:\n  include: ['*.md', '*.yaml', '*.lock']\n"),
		),
		("source-sentry.lock", &empty()),
		("docs/on-file.md", &markdown("  owners: ['platform']\n")),
		("docs/source-sentry.yaml", "owners: ['platform']\n"),
		(".source-sentry/presets/README.md", ""),
		("docs/left.md", ""),
	]);
	assert_clean(&inventory);
	let found: Vec<_> = inventory
		.unclaimed
		.iter()
		.map(|file| file.path.clone())
		.collect();
	assert_eq!(found, paths(&["docs/left.md"]));
}
