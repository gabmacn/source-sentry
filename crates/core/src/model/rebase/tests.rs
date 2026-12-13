//! Re-expression preserves source identities at every directory depth.

use super::{RebaseError, rebase_path, rebase_pattern};
use crate::model::SourceGlob;
use crate::model::{RepoPath, resolve_source};

/// A canonical path for a test.
fn path(value: &str) -> RepoPath {
	RepoPath::new(value).unwrap()
}

/// Generated relative spellings retain a protective dot before a drive-like
/// first component, for both literal paths and glob suffixes.
#[test]
fn drive_like_first_components_keep_their_protective_dot() {
	let directory = path("audits");
	for declared in ["./C:source.rs", "./c:/source.rs"] {
		assert_eq!(
			rebase_path(declared, &directory, &directory).unwrap(),
			declared
		);
	}
	for declared in ["./C:*.rs", "./c:/*.rs"] {
		let rebased = rebase_pattern(declared, &directory, &directory).unwrap();
		assert_eq!(rebased, declared);
		assert_eq!(
			SourceGlob::compile(Some(&path("audits/v1.md")), declared)
				.unwrap()
				.rooted(),
			SourceGlob::compile(Some(&path("audits/v2.md")), &rebased)
				.unwrap()
				.rooted()
		);
	}
}

/// Paths and patterns retain their repository identities after rebasing.
#[test]
fn directories_and_rooted_spellings() {
	for (from, to, declared, expected) in [
		("docs", "docs", "../src/a.rs", "../src/a.rs"),
		("docs", "docs/deep", "../src/a.rs", "../../src/a.rs"),
		("docs/deep", "docs", "../../src/a.rs", "../src/a.rs"),
		("docs/old", "docs/new", "a.rs", "../old/a.rs"),
		("docs", "", "../src/a.rs", "src/a.rs"),
		("", "docs", "src/a.rs", "../src/a.rs"),
		("docs", "other", "/src/./a.rs", "/src/./a.rs"),
	] {
		let rebased = rebase_path(declared, &path(from), &path(to)).unwrap();
		assert_eq!(rebased, expected);
		assert_eq!(
			resolve_source(
				&path(format!("{from}/page.md").trim_start_matches('/')),
				declared
			),
			resolve_source(
				&path(format!("{to}/page.md").trim_start_matches('/')),
				&rebased
			)
		);
	}
	for (from, to, declared, expected) in [
		("docs", "docs", "../src/**/*.rs", "../src/**/*.rs"),
		(
			"docs",
			"docs/deep",
			"../src/{a,b}/*.rs",
			"../../src/{a,b}/*.rs",
		),
		("docs/deep", "docs", "../../src/[ab]?.rs", "../src/[ab]?.rs"),
		("docs/old", "docs/new", "*.rs", "../old/*.rs"),
		("docs/old", "docs", "../*.rs", "*.rs"),
		("docs", "other", "/src/**/*.rs", "/src/**/*.rs"),
	] {
		let rebased = rebase_pattern(declared, &path(from), &path(to)).unwrap();
		assert_eq!(rebased, expected);
		let original =
			SourceGlob::compile(Some(&path(&format!("{from}/page.md"))), declared)
				.unwrap();
		let moved =
			SourceGlob::compile(Some(&path(&format!("{to}/page.md"))), &rebased)
				.unwrap();
		assert_eq!(original.rooted(), moved.rooted());
	}
}

/// Invalid spellings are refused instead of losing sources.
#[test]
fn refuses_unresolvable_sources() {
	assert!(
		rebase_path("../../src/a.rs", &path("docs"), &path("other")).is_err()
	);
	assert!(rebase_path("", &path("docs"), &path("other")).is_err());
	assert_eq!(
		rebase_pattern("*/../a.rs", &path("docs"), &path("other")),
		Err(RebaseError::ParentAfterWildcard)
	);
	assert!(matches!(
		rebase_pattern("*.rs", &path("docs/[old]"), &path("other")),
		Err(RebaseError::PatternDirectory(_))
	));
}

/// A directory whose name holds glob metacharacters is taken literally as
/// the document's own directory: a pattern kept in it, or one that only
/// climbs out of the new directory, is re-expressed with the same target.
#[test]
fn glob_named_directories_need_not_be_spelled() {
	for (from, to, declared, expected) in [
		("docs/[draft]", "docs/[draft]", "*.rs", "*.rs"),
		("docs/{draft}", "docs/{draft}", "*.rs", "*.rs"),
		("docs/[draft]", "docs/[draft]", "sub/*.rs", "sub/*.rs"),
		("docs/{draft}", "docs/{draft}", "../src/*.rs", "../src/*.rs"),
		("docs/[draft]", "docs/[draft]", "a.rs", "a.rs"),
		("docs", "docs/[draft]", "*.rs", "../*.rs"),
		("docs/[draft]", "other", "../src/*.rs", "../docs/src/*.rs"),
		("docs/{draft}", "docs/[draft]", "../*.rs", "../*.rs"),
	] {
		let rebased = rebase_pattern(declared, &path(from), &path(to))
			.unwrap_or_else(|error| panic!("{declared} from {from}: {error}"));
		assert_eq!(rebased, expected, "{declared} from {from} to {to}");
		let original =
			SourceGlob::compile(Some(&path(&format!("{from}/page.md"))), declared)
				.unwrap();
		let moved =
			SourceGlob::compile(Some(&path(&format!("{to}/page.md"))), &rebased)
				.unwrap();
		assert_eq!(original.rooted(), moved.rooted());
	}
}

/// A new spelling that would have to name a directory whose name holds
/// glob metacharacters is refused, since it would be read as glob syntax.
#[test]
fn spelling_a_glob_named_directory_is_refused() {
	for (from, to, declared) in [
		("docs/[draft]", "docs", "*.rs"),
		("docs/{draft}", "other", "*.rs"),
		("docs/[draft]", "docs", "a.rs"),
		("docs/[draft]/deep", "docs", "../*.rs"),
	] {
		assert_eq!(
			rebase_pattern(declared, &path(from), &path(to)),
			Err(RebaseError::PatternDirectory(path(from))),
			"{declared} from {from} to {to}"
		);
	}
}

/// Paths retain their target across sibling, parent and root directories.
#[test]
fn paths_keep_their_target() {
	for (declared, from, to, expected) in [
		("crates/cli.rs", "", "docs", "../crates/cli.rs"),
		("../src/a.rs", "docs", "docs/deep", "../../src/a.rs"),
		("./a.rs", "src", "", "src/a.rs"),
		("a.rs", "src", "src", "a.rs"),
		(".", "src", "src", "."),
		("/src/./a.rs", "docs", "elsewhere", "/src/./a.rs"),
	] {
		assert_eq!(
			rebase_path(declared, &path(from), &path(to)).unwrap(),
			expected
		);
	}
	assert!(rebase_path("../outside", &RepoPath::ROOT, &path("docs")).is_err());
	assert!(rebase_path("", &RepoPath::ROOT, &path("docs")).is_err());
}

/// Glob syntax remains intact while the literal prefix changes base.
#[test]
fn patterns_rebase_only_the_literal_prefix() {
	for (declared, from, to, expected) in [
		("src/**/*.rs", "", "docs", "../src/**/*.rs"),
		("../src/{a,b}/*.rs", "docs", "src", "{a,b}/*.rs"),
		("*.rs", "src", "docs/deep", "../../src/*.rs"),
		("{src,lib}/**", "", "docs", "../{src,lib}/**"),
		("src/../lib/a?.rs", "", "docs", "../lib/a?.rs"),
		("src/*/fixed/../a.rs", "", "docs", "../src/*/fixed/../a.rs"),
		("src/a.rs", "", "docs", "../src/a.rs"),
		("/src/*.rs", "docs", "", "/src/*.rs"),
	] {
		assert_eq!(
			rebase_pattern(declared, &path(from), &path(to)).unwrap(),
			expected
		);
	}
}

#[test]
fn rebasing_preserves_arms_that_return_to_a_directory_below_the_root() {
	let from = path("docs");
	let to = path("docs/deep");
	let files = ["docs", "docs/leaf.rs", "docs/aleaf.rs", "docs/deep/leaf.rs"];
	for declared in [
		"{.,leaf.rs}",
		"{sub/..,leaf.rs}",
		"{{sub/..,aleaf.rs},leaf.rs}",
	] {
		let original =
			SourceGlob::compile(Some(&path("docs/page.md")), declared).unwrap();
		let rebased = rebase_pattern(declared, &from, &to).unwrap();
		let moved =
			SourceGlob::compile(Some(&path("docs/deep/page.md")), &rebased).unwrap();
		let rooted = SourceGlob::compile(None, &original.rooted()).unwrap();
		assert!(original.is_match(&from), "{declared}");
		assert!(original.is_match(&path("docs/leaf.rs")), "{declared}");
		for file in files.map(path) {
			assert_eq!(
				moved.is_match(&file),
				original.is_match(&file),
				"{rebased}: {file}"
			);
			assert_eq!(
				rooted.is_match(&file),
				original.is_match(&file),
				"{declared}: {file}"
			);
		}
	}
}

/// Unsafe or invalid spellings carry a reason instead of changing meaning.
#[test]
fn unsafe_patterns_are_rejected() {
	for invalid in [
		"",
		"../*.rs",
		"src/*/../a.rs",
		"src/{a,b",
		"src\\*.rs",
		"src/{,a.rs}",
	] {
		assert!(
			rebase_pattern(invalid, &RepoPath::ROOT, &path("docs")).is_err(),
			"{invalid}"
		);
	}
	assert!(matches!(
		rebase_pattern("*.rs", &path("src[*]"), &path("docs")),
		Err(RebaseError::PatternDirectory(_))
	));
}
