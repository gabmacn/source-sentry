//! `include` patterns with a backslash that match nothing.

use super::{
	REPOSITORY, assert_clean, inventory, kinds, only, project_inventory,
};
use crate::claims::{DiagnosticKind, Inventory, Location, Severity};
use crate::testing::path;

/// A config whose `documents.include` holds `patterns`.
fn including(patterns: &[&str]) -> String {
	let patterns: Vec<String> = patterns
		.iter()
		.map(|pattern| format!("    - '{pattern}'\n"))
		.collect();
	format!("documents:\n  include:\n{}", patterns.concat())
}

/// A project config whose `documents.include` holds `patterns`.
fn project(patterns: &[&str]) -> String {
	format!("version: 1\n{}", including(patterns))
}

/// The message of the only diagnostic, an empty pattern.
fn message(inventory: &Inventory) -> &str {
	&only(inventory, DiagnosticKind::EmptyPattern).message
}

#[test]
fn a_backslash_that_matches_nothing_is_a_warning() {
	let inventory = inventory(&[
		(REPOSITORY, &project(&["*.txt", r"docs\*.md"])),
		("docs/guide.md", ""),
	]);

	let warning = only(&inventory, DiagnosticKind::EmptyPattern);
	assert_eq!(warning.severity(), Severity::Warning);
	assert_eq!(
		warning.location,
		Location::field(path(REPOSITORY), "documents.include[1]")
			.at(Some(5), Some(7))
	);
	assert_eq!(warning.document, None);
	assert_eq!(
		warning.message,
		r"`docs\*.md` matches no tracked file. A backslash escapes the character after it, as in .gitignore, and only `/` separates directories. If it was meant to separate directories, use 'docs/*.md'; otherwise correct the pattern, or remove it"
	);
	assert!(!inventory.has_errors());
}

/// A pattern whose escape matches a file is correct, and one without a
/// backslash, the suggested one included, may await its first file.
#[test]
fn a_working_escape_or_no_backslash_gives_no_warning() {
	assert_clean(&inventory(&[
		(
			REPOSITORY,
			&project(&[r"\#x.md", r"\!y.md", r"\[draft\].md", "docs/*.md"]),
		),
		("#x.md", ""),
		("notes/!y.md", ""),
		("[draft].md", ""),
	]));
}

/// An escape that cannot have been meant as a separator is reported without a
/// suggested pattern.
#[test]
fn a_deliberate_escape_gets_no_suggestion() {
	for pattern in [r"\#x.md", r"\!x.md", r"\[draft\].md"] {
		let inventory = inventory(&[(REPOSITORY, &project(&[pattern]))]);
		let message = message(&inventory);
		assert!(
			message.starts_with(&format!("`{pattern}` matches no tracked file.")),
			"{message}"
		);
		assert!(
			message.ends_with("directories. Correct the pattern, or remove it"),
			"{message}"
		);
	}
}

/// A directory config's pattern is relative to its directory, and one that
/// several directories inherit is reported once.
#[test]
fn a_directory_config_is_judged_from_its_own_directory() {
	let files = |pattern: &str| {
		inventory(&[
			("site/source-sentry.yaml", &including(&[pattern])),
			("site/docs/source-sentry.yaml", "owners: ['docs']\n"),
			("site/docs/#guide.md", ""),
			("#top.md", ""),
		])
	};

	let separator = files(r"docs\#*.md");
	assert_eq!(
		only(&separator, DiagnosticKind::EmptyPattern).location.file,
		path("site/source-sentry.yaml")
	);
	assert!(message(&separator).contains("use 'docs/#*.md'"));

	assert_clean(&files(r"\#guide.md"));
	assert_eq!(kinds(&files(r"\#top.md")), [DiagnosticKind::EmptyPattern]);
}

/// A preset may match nothing for some or all of its importers. It is
/// reported once, and only when no importer matches it and `/` would match.
#[test]
fn a_preset_is_reported_only_when_a_slash_would_match() {
	const PRESET: &str = ".source-sentry/presets/shared.yaml";
	let files = |pattern: &str, document: &str| {
		inventory(&[
			(PRESET, &including(&[pattern])),
			("a/source-sentry.yaml", "imports: ['shared']\n"),
			("b/source-sentry.yaml", "imports: ['shared']\n"),
			(document, ""),
		])
	};

	let separator = files(r"docs\*.md", "b/docs/guide.md");
	assert_eq!(
		only(&separator, DiagnosticKind::EmptyPattern).location.file,
		path(PRESET)
	);
	assert!(message(&separator).contains("use 'docs/*.md'"));

	assert_clean(&files(r"docs\*.md", "docs/guide.md"));
	assert_clean(&files(r"\#x.md", "b/x.md"));
	assert_clean(&files(r"\#x.md", "b/#x.md"));
}

/// A list that the importing config replaces selects nothing, so its patterns
/// are not judged.
#[test]
fn a_replaced_list_is_not_judged() {
	assert_clean(&inventory(&[
		(
			".source-sentry/presets/shared.yaml",
			&including(&[r"docs\*.md"]),
		),
		(
			REPOSITORY,
			&format!("{}imports: ['shared']\n", project(&["*.md"])),
		),
		("docs/guide.md", ""),
	]));
}

/// Another project's patterns are reported when that project is checked.
#[test]
fn each_project_reports_its_own_patterns() {
	let files = [
		(REPOSITORY, "version: 1\n"),
		(
			"app/.source-sentry/source-sentry.yaml",
			&project(&[r"docs\*.md"]),
		),
		("app/docs/guide.md", ""),
	];
	assert_clean(&project_inventory(&files, ""));

	let nested = project_inventory(&files, "app");
	assert!(message(&nested).contains("use 'docs/*.md'"));
}
