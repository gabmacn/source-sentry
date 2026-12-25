//! Creating a lockfile again that was deleted only from the working tree, or
//! declaring one of its documents elsewhere.

use super::{
	BASE, PLAIN, REPOSITORY, REVIEW, SOURCE, Tree, at, attested, local, lockfile,
	remote,
};
use crate::config::ConfigSet;
use crate::model::{DocumentId, RepoPath};
use crate::mutate::{
	InitRequest, MutateError, Placement, RenameRequest, RetireRequest, Target,
	TrackFromRequest, TrackRequest, init, rename, retire, track, track_from,
};
use crate::ports::Snapshot as _;
use crate::testing::{FakeHistory, FakeSnapshot, path};

/// The lockfile that the tests delete.
const LOCKFILE: &str = "docs/source-sentry.lock";

/// The owner lockfile that the tests delete.
const OWNER: &str = ".source-sentry/remotes/legal.lock";

/// A lockfile with a reviewed entry for `a.md`.
fn reviewed() -> String {
	lockfile(
		&[(
			"a.md",
			&format!(r#"{{"sources": [{}]}}"#, attested("/src/a.rs", SOURCE)),
		)],
		&[],
	)
}

/// A working tree with a source and two documents, and no lockfile.
fn files() -> FakeSnapshot {
	[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/a.md", PLAIN),
		("docs/b.md", PLAIN),
	]
	.into_iter()
	.fold(
		FakeSnapshot::working_tree(None),
		|snapshot, (file, text)| snapshot.with_file(file, text.as_bytes()),
	)
}

/// A registration of `document` at `target`.
fn request(document: DocumentId, target: Option<Target>) -> TrackRequest {
	TrackRequest {
		document,
		target,
		sources: Vec::new(),
		classes: Vec::new(),
		owners: Vec::new(),
		schedule: None,
		url: None,
	}
}

/// Registers `docs/b.md` in the lockfile of its directory.
fn track_b(tree: &Tree) -> Result<Tree, MutateError> {
	let target = Target::Lockfile {
		directory: Some(path("docs")),
	};
	track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/b.md"), Some(target)),
	)
	.map(|planned| tree.apply(&planned.plan))
}

/// Asserts that `result` refuses to create `lockfile` because the entries of
/// `documents` would be lost.
fn assert_lost<T: std::fmt::Debug>(
	result: Result<T, MutateError>,
	lockfile: &str,
	documents: &[DocumentId],
) {
	match result {
		Err(MutateError::LockfileDeleted {
			path: refused,
			documents: lost,
		}) => {
			assert_eq!(refused, path(lockfile));
			assert_eq!(lost, documents);
		}
		other => panic!("expected a refusal, got {other:?}"),
	}
}

/// Registration, also of the very document whose entry is gone, adoption
/// and a move all refuse to replace the entries that the index still holds.
#[test]
fn commands_do_not_replace_a_lockfile_deleted_from_disk() {
	let tree = Tree::of(
		files()
			.with_index(LOCKFILE, reviewed().as_bytes())
			.with_file("docs/c.md", b"---\nsource-sentry: {}\n---\n# C\n"),
	);

	for document in ["docs/a.md", "docs/b.md"] {
		let result = track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(local(document), None),
		);
		assert_lost(result, LOCKFILE, &[local("docs/a.md")]);
	}

	let moved = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&TrackFromRequest {
			documents: vec![local("docs/c.md")],
			from: Placement::OnFile,
			to: Target::Lockfile {
				directory: Some(path("docs")),
			},
		},
	);
	assert_lost(moved, LOCKFILE, &[local("docs/a.md")]);

	let rooted = Tree::of(
		files()
			.with_file("docs/source-sentry.yaml", b"root: true\n")
			.with_index(LOCKFILE, reviewed().as_bytes()),
	);
	let adopted = init(
		&rooted.snapshot,
		&rooted.configs,
		&rooted.inventory,
		&InitRequest::default(),
	);
	assert_lost(adopted, LOCKFILE, &[local("docs/a.md")]);
}

/// Declaring a document elsewhere, on file or in a lockfile above or below,
/// would start it anew as much as replacing its lockfile. Another document is
/// free to go where the deleted lockfile is not needed.
#[test]
fn a_document_in_a_deleted_lockfile_is_not_declared_elsewhere() {
	let retired = format!(r#"{{"retired": {REVIEW}}}"#);
	let held = lockfile(
		&[("a.md", r#"{"classes": ["policy"]}"#), ("deep/c.md", "{}")],
		&[("back.md", &retired)],
	);
	let tree = Tree::of(
		files()
			.with_file("docs/deep/c.md", PLAIN.as_bytes())
			.with_file("docs/back.md", PLAIN.as_bytes())
			.with_file("source-sentry.lock", lockfile(&[], &[]).as_bytes())
			.with_index(LOCKFILE, held.as_bytes()),
	);
	let register = |document: &str, target: Option<Target>| {
		track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(local(document), target),
		)
	};
	let below = Target::Lockfile {
		directory: Some(path("docs/deep")),
	};

	for (document, target) in [
		("docs/a.md", None),
		("docs/a.md", Some(Target::OnFile)),
		("docs/deep/c.md", Some(below)),
		("docs/back.md", None),
	] {
		assert_lost(register(document, target), LOCKFILE, &[local(document)]);
	}

	let other = register("docs/b.md", None).unwrap();
	tree.apply(&other.plan).assert_clean();
}

/// A lockfile that cannot be read as the index holds it, or that a merge
/// conflict leaves undecided, may list any document below it. A present
/// lockfile nearer to the document lists it instead.
#[test]
fn an_undecided_deleted_lockfile_refuses_what_it_may_list() {
	let on_file = |snapshot: FakeSnapshot| {
		let tree = Tree::of(snapshot);
		track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(local("docs/b.md"), Some(Target::OnFile)),
		)
	};

	assert_lost(on_file(files().with_index(LOCKFILE, b"{")), LOCKFILE, &[]);
	let conflicted = on_file(files().with_conflict(LOCKFILE));
	assert!(
		matches!(&conflicted, Err(MutateError::LockfileUnmerged { path: refused })
			if refused == &path(LOCKFILE)),
		"{conflicted:?}"
	);

	let nearer = files()
		.with_index("source-sentry.lock", b"{")
		.with_file(LOCKFILE, lockfile(&[], &[]).as_bytes());
	on_file(nearer).unwrap();
}

/// A rename does not place its document at a path whose own entry stands in a
/// deleted lockfile, although it would create no lockfile there.
#[test]
fn a_rename_onto_a_document_of_a_deleted_lockfile_refuses() {
	let tree = Tree::of(
		files()
			.with_file(
				"source-sentry.lock",
				lockfile(&[("old.md", "{}")], &[]).as_bytes(),
			)
			.with_index(LOCKFILE, reviewed().as_bytes()),
	);

	let result = rename(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			old: local("old.md"),
			new: local("docs/a.md"),
			at: at(),
			by: None,
		},
	);

	assert_lost(result, LOCKFILE, &[local("docs/a.md")]);
}

/// A rename that would create the lockfile of its destination refuses.
#[test]
fn a_rename_does_not_replace_a_lockfile_deleted_from_disk() {
	let tree = Tree::of(
		files()
			.with_file("guides/new.md", PLAIN.as_bytes())
			.with_file(
				"old/source-sentry.lock",
				lockfile(&[("new.md", "{}")], &[]).as_bytes(),
			)
			.with_index(
				"guides/source-sentry.lock",
				lockfile(&[("other.md", "{}")], &[]).as_bytes(),
			),
	);

	let result = rename(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			old: local("old/new.md"),
			new: local("guides/new.md"),
			at: at(),
			by: None,
		},
	);

	assert_lost(
		result,
		"guides/source-sentry.lock",
		&[local("guides/other.md")],
	);
}

/// An owner lockfile is protected as a local one is.
#[test]
fn an_owner_lockfile_deleted_from_disk_is_not_replaced() {
	let held = lockfile(&[("google-drive:held", "{}")], &[]);
	let tree = Tree::of(files().with_index(OWNER, held.as_bytes()));

	let result = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			remote("google-drive:new"),
			Some(Target::Remote {
				project: RepoPath::ROOT,
				owner: "legal".to_owned(),
			}),
		),
	);

	assert_lost(result, OWNER, &[remote("google-drive:held")]);
}

/// Content that cannot be read may hold any entry, while a path that is only
/// marked intent-to-add holds none.
#[test]
fn unreadable_content_refuses_and_empty_content_does_not() {
	let broken = Tree::of(files().with_index(LOCKFILE, b"{"));
	assert_lost(track_b(&broken).map(|_| ()), LOCKFILE, &[]);

	let marked = Tree::of(files().with_index(LOCKFILE, b""));
	track_b(&marked).unwrap().assert_clean();
}

/// A lockfile that a merge conflict leaves undecided is not created, whatever
/// its stages hold.
#[test]
fn an_unmerged_lockfile_is_not_created() {
	let tree = Tree::of(files().with_conflict(LOCKFILE));

	let result = track_b(&tree).map(|_| ());

	assert!(
		matches!(&result, Err(MutateError::LockfileUnmerged { path: refused })
			if refused == &path(LOCKFILE)),
		"{result:?}"
	);
}

/// A tombstone is an entry too, and a present lockfile declares it only when
/// it holds the same retirement.
#[test]
fn a_lost_tombstone_refuses() {
	let tombstone = format!(r#"{{"retired": {REVIEW}}}"#);
	let held = lockfile(&[], &[("gone.md", &tombstone)]);

	let tree = Tree::of(files().with_index(LOCKFILE, held.as_bytes()));
	assert_lost(
		track_b(&tree).map(|_| ()),
		LOCKFILE,
		&[local("docs/gone.md")],
	);

	let carried = lockfile(&[], &[("docs/gone.md", &tombstone)]);
	let tree = Tree::of(
		files()
			.with_index(LOCKFILE, held.as_bytes())
			.with_file("source-sentry.lock", carried.as_bytes()),
	);
	// The new lockfile takes the tombstone over from the root's.
	let after = track_b(&tree).unwrap();
	assert!(after.text(LOCKFILE).contains("gone.md"));
}

/// The commands themselves delete a lockfile when its last entry moves away.
/// The index still holds it until that is staged, and creating it again is
/// allowed, also after the entry was renamed or retired where it went.
#[test]
fn a_lockfile_that_a_move_emptied_can_be_created_again() {
	let staged = reviewed();
	let tree = Tree::of(
		files()
			.without_file("docs/a.md")
			.with_file("guides/a.md", PLAIN.as_bytes())
			.with_file(LOCKFILE, staged.as_bytes())
			.with_index(LOCKFILE, staged.as_bytes()),
	);

	let renamed = rename(
		&tree.snapshot,
		&FakeHistory::new(),
		&tree.configs,
		&tree.inventory,
		&RenameRequest {
			old: local("docs/a.md"),
			new: local("guides/a.md"),
			at: at(),
			by: None,
		},
	)
	.unwrap();
	let renamed = tree.apply(&renamed.plan);
	assert!(!renamed.snapshot.paths().unwrap().contains(&path(LOCKFILE)));
	track_b(&renamed).unwrap().assert_clean();

	// A new document may take the path that the entry left.
	let taken =
		Tree::of(renamed.snapshot.with_file("docs/a.md", PLAIN.as_bytes()));
	track(
		&taken.snapshot,
		&taken.configs,
		&taken.inventory,
		&request(local("docs/a.md"), Some(Target::OnFile)),
	)
	.unwrap();
	let renamed = Tree::of(taken.snapshot.without_file("docs/a.md"));

	let retired = retire(
		&renamed.snapshot,
		&renamed.inventory,
		&RetireRequest {
			document: local("guides/a.md"),
			at: at(),
			by: None,
		},
	)
	.unwrap();
	let retired = renamed.apply(&retired.plan);
	track_b(&retired).unwrap().assert_clean();
}

/// An entry that moved to another project, which the command does not work
/// on, is found there.
#[test]
fn an_entry_renamed_into_another_project_is_not_lost() {
	let moved = lockfile(
		&[(
			"a.md",
			r#"{"renamed": [{"at": "2026-11-01T00:00:00Z", "by": null, "from": ":/docs/a.md"}]}"#,
		)],
		&[],
	);
	let snapshot = files()
		.without_file("docs/a.md")
		.with_index(LOCKFILE, reviewed().as_bytes())
		.with_file("app/.source-sentry/source-sentry.yaml", BASE.as_bytes())
		.with_file("app/a.md", PLAIN.as_bytes())
		.with_file("app/source-sentry.lock", moved.as_bytes());
	assert_eq!(ConfigSet::load(&snapshot).unwrap().projects().len(), 2);

	track_b(&Tree::of(snapshot)).unwrap();
}
