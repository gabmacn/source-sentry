//! Refusals of a path that is tracked only in another letter case.

use super::{
	BASE, REPOSITORY, SOURCE, Tree, at, attested, local, lockfile, path, remote,
};
use crate::claims::case_variants;
use crate::model::RepoPath;
use crate::mutate::{
	AttestRequest, Candidates, InitRequest, MutateError, RenameRequest,
	RetireRequest, SealRequest, Selection, SourceSpec, Target, TrackFromRequest,
	TrackRequest, UntrackRequest, attest, diff, init, rename, retire, seal,
	track, track_from, untrack,
};
use crate::testing::FakeHistory;

/// The advice that names `spelling`, as a refusal ends with it.
fn advice(spelling: &str) -> String {
	format!(
		"Paths are case-sensitive, and the tracked spelling is `{spelling}`; \
		 correct the path"
	)
}

/// Registering `document` with `sources` in the nearest lockfile.
fn refused_track(tree: &Tree, document: &str, sources: &[&str]) -> MutateError {
	track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&TrackRequest {
			document: local(document),
			target: None,
			sources: sources
				.iter()
				.map(|source| SourceSpec::Path((*source).to_owned()))
				.collect(),
			classes: Vec::new(),
			owners: Vec::new(),
			schedule: None,
			url: None,
		},
	)
	.unwrap_err()
}

/// The refusal of the rename of `old` to `new`.
fn refused_rename(tree: &Tree, old: &str, new: &str) -> MutateError {
	rename(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			at: at(),
			by: None,
			old: local(old),
			new: local(new),
		},
	)
	.unwrap_err()
}

/// A repository with a tracked document `docs/a.md`, a document `docs/b.md`
/// without a declaration, their source and a nested project.
fn tree() -> Tree {
	let lock = lockfile(
		&[(
			"a.md",
			&format!(r#"{{"sources": [{}]}}"#, attested("../src/s.rs", SOURCE)),
		)],
		&[],
	);
	Tree::new(&[
		(REPOSITORY, BASE),
		("docs/a.md", "# A\n"),
		("docs/b.md", "# B\n"),
		("docs/source-sentry.lock", &lock),
		("src/s.rs", SOURCE),
		("app/.source-sentry/source-sentry.yaml", "version: 1\n"),
		("app/guide.md", "# Guide\n"),
	])
}

/// Case is folded in directories as in file names, and with Unicode rules.
/// Every variant is found, unless the path itself is known.
#[test]
fn case_variants_are_the_known_spellings_of_an_unknown_path() {
	let known =
		["Docs/a.md", "docs/a.md", "docs/a.txt", "docs/É.md", "a.md"].map(path);
	let variants = |wanted: &str| -> Vec<String> {
		case_variants(&path(wanted), &known)
			.iter()
			.map(RepoPath::to_string)
			.collect()
	};

	assert_eq!(variants("DOCS/A.md"), ["Docs/a.md", "docs/a.md"]);
	assert_eq!(variants("docs/é.md"), ["docs/É.md"]);
	assert_eq!(variants("docs/a.md"), [""; 0]);
	assert_eq!(variants("docs/new.md"), [""; 0]);
	assert_eq!(variants("docs"), [""; 0]);
}

/// A document or a source to register is refused with its tracked spelling,
/// and a path that has none is still to be added to git.
#[test]
fn registering_another_case_names_the_tracked_spelling() {
	let tree = tree();

	for (document, spelling) in [
		("docs/B.md", "docs/b.md"),
		("Docs/b.md", "docs/b.md"),
		("APP/guide.md", "app/guide.md"),
	] {
		assert_eq!(
			refused_track(&tree, document, &[]).to_string(),
			format!(
				"`{document}` is not tracked in this snapshot. {}",
				advice(spelling)
			)
		);
	}
	assert_eq!(
		refused_track(&tree, "docs/new.md", &[]).to_string(),
		"`docs/new.md` is not tracked in this snapshot; add it to git first"
	);
	assert_eq!(
		refused_track(&tree, "docs/b.md", &["../src/S.rs"]).to_string(),
		format!(
			"the source `../src/S.rs` of `docs/b.md` is `src/S.rs`, which is not \
			 tracked in this snapshot. {}",
			advice("src/s.rs")
		)
	);
}

/// Several tracked paths that differ only in letter case are all named.
#[test]
fn every_tracked_spelling_is_named() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("Docs/a.md", "# A\n"),
		("docs/a.md", "# a\n"),
	]);

	assert_eq!(
		refused_track(&tree, "DOCS/a.md", &[]).to_string(),
		"`DOCS/a.md` is not tracked in this snapshot. Paths are \
		 case-sensitive, and the tracked spellings are `Docs/a.md`, \
		 `docs/a.md`; use one of them"
	);
}

/// Every command that needs a tracked document names its spelling, also when
/// the file itself has been deleted.
#[test]
fn commands_on_a_tracked_document_name_its_spelling() {
	let mut deleted = tree();
	deleted = Tree::of(deleted.snapshot.without_file("docs/a.md"));
	let document = || local("docs/A.md");

	for tree in [tree(), deleted] {
		let (snapshot, inventory) = (&tree.snapshot, &tree.inventory);
		let errors: [Result<(), MutateError>; 6] = [
			attest(
				snapshot,
				inventory,
				&AttestRequest {
					document: document(),
					selection: Selection::All,
					expectations: None,
					reviewer: None,
					at: at(),
					reread: false,
				},
			)
			.map(drop),
			diff(
				snapshot,
				&FakeHistory::new(),
				inventory,
				&document(),
				&Selection::All,
			)
			.map(drop),
			untrack(
				snapshot,
				inventory,
				&UntrackRequest {
					document: document(),
					sources: Vec::new(),
					at: at(),
					recorder: None,
				},
			)
			.map(drop),
			seal(
				snapshot,
				inventory,
				&SealRequest {
					document: document(),
					by: None,
					at: at(),
				},
			)
			.map(drop),
			retire(
				snapshot,
				inventory,
				&RetireRequest {
					document: document(),
					by: None,
					at: at(),
				},
			)
			.map(drop),
			track_from(
				snapshot,
				&tree.configs,
				inventory,
				&TrackFromRequest {
					documents: vec![document()],
					from: crate::mutate::Placement::OnFile,
					to: Target::OnFile,
				},
			)
			.map(drop),
		];

		for error in errors {
			assert_eq!(
				error.unwrap_err().to_string(),
				format!("`docs/A.md` is not tracked. {}", advice("docs/a.md"))
			);
		}
	}
}

/// A declared source whose file is tracked in another case names that case.
#[test]
fn a_declared_source_in_another_case_names_the_tracked_spelling() {
	let lock = lockfile(&[("a.md", r#"{"sources": [{"path": "S.rs"}]}"#)], &[]);
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("a.md", "# A\n"),
		("s.rs", SOURCE),
		("source-sentry.lock", &lock),
	]);

	let error = diff(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.inventory,
		&local("a.md"),
		&Selection::All,
	)
	.unwrap_err();

	assert!(error.to_string().ends_with(&advice("s.rs")), "{error}");
}

/// A source to remove is refused with the spelling that its declaration
/// resolves to.
#[test]
fn removing_a_source_in_another_case_names_the_declared_file() {
	let tree = tree();
	let refused = |source: &str| {
		untrack(
			&tree.snapshot,
			&tree.inventory,
			&UntrackRequest {
				document: local("docs/a.md"),
				sources: vec![SourceSpec::Path(source.to_owned())],
				at: at(),
				recorder: None,
			},
		)
		.unwrap_err()
		.to_string()
	};

	assert_eq!(
		refused(":/src/S.rs"),
		format!(
			"`docs/a.md` declares no source `:/src/S.rs`. {}",
			advice("src/s.rs")
		)
	);
	assert_eq!(
		refused(":/src/other.rs"),
		"`docs/a.md` declares no source `:/src/other.rs`; `explain` lists the \
		 sources it declares"
	);
}

/// `init` names the tracked spelling of a candidate, and keeps its own
/// reason for a file whose spelling is right.
#[test]
fn adopting_another_case_names_the_tracked_spelling() {
	let tree = tree();
	let refused = |candidate: &str| {
		init(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&InitRequest {
				candidates: Candidates::Only(vec![path(candidate)]),
				..InitRequest::default()
			},
		)
		.unwrap_err()
		.to_string()
	};

	assert_eq!(
		refused("docs/B.md"),
		format!(
			"`docs/B.md` is not an unclaimed candidate. {}",
			advice("docs/b.md")
		)
	);
	assert!(
		refused("src/s.rs").contains("`init` registers only files"),
		"{}",
		refused("src/s.rs")
	);
}

/// The old path of a rename is looked up among the declarations, since git no
/// longer tracks it. The new file is never offered as a spelling of it.
#[test]
fn a_rename_names_the_declared_spelling_of_the_old_path() {
	let mut tree = tree();
	tree = Tree::of(
		tree
			.snapshot
			.without_file("docs/a.md")
			.with_file("docs/c.md", b"# A\n"),
	);

	assert_eq!(
		refused_rename(&tree, "docs/A.md", "docs/c.md").to_string(),
		format!("`docs/A.md` is not tracked. {}", advice("docs/a.md"))
	);
	assert!(
		matches!(
			refused_rename(&tree, "docs/C.md", "docs/c.md"),
			MutateError::RenameRefused { .. }
		),
		"the new file is not a spelling of the old path"
	);
}

/// A new path that git tracks in another case cannot be corrected by naming
/// the tracked spelling, since the file has the case that was named.
#[test]
fn a_rename_to_an_untracked_case_asks_for_git_mv() {
	let mut tree = tree();
	tree = Tree::of(
		tree
			.snapshot
			.without_file("docs/a.md")
			.with_file("docs/c.md", b"# A\n"),
	);

	let error = refused_rename(&tree, "docs/a.md", "docs/C.md");

	assert_eq!(
		error.to_string(),
		"git does not track `docs/C.md`, but it tracks `docs/c.md` in another \
		 letter case. If they are the same file, change the case in git with \
		 `git mv`; if not, add the new file with `git add -N`"
	);
}

/// A remote identity has no spelling to look up.
#[test]
fn a_remote_document_keeps_the_advice_to_register_it() {
	let tree = tree();
	let error = diff(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.inventory,
		&remote("abstract:video"),
		&Selection::All,
	)
	.unwrap_err();

	assert_eq!(
		error.to_string(),
		"`abstract:video` is not tracked. Register it with `track` first"
	);
}
