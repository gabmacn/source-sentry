use super::{Restore, Unrestorable};
use crate::model::RepoPath;
use crate::ports::{
	BytesHash, Canonical, PlannedWrite, Precondition, Refusal, Snapshot as _,
	WritePlan,
};
use crate::testing::{FakeHistory, FakeSnapshot, fake_oid, path};

/// A plan that writes `contents` to each file of `writes`, expecting the
/// file as `snapshot` holds it, or absent when it holds none.
fn plan(snapshot: &FakeSnapshot, writes: &[(&str, &str)]) -> WritePlan {
	WritePlan {
		writes: writes
			.iter()
			.map(|(file, contents)| {
				let precondition = match snapshot.read(&path(file)) {
					Ok(now) => Precondition::Present {
						expected: fake_oid(&now),
						read_hash: BytesHash::of(&now),
					},
					Err(_) => Precondition::Absent,
				};
				PlannedWrite {
					path: path(file),
					precondition,
					contents: contents.as_bytes().to_vec(),
				}
			})
			.collect(),
		deletes: Vec::new(),
	}
}

/// `snapshot` once `plan` is applied.
fn applied(snapshot: &FakeSnapshot, plan: &WritePlan) -> FakeSnapshot {
	plan
		.writes
		.iter()
		.fold(snapshot.clone(), |snapshot, write| {
			snapshot.with_file(write.path.as_str(), &write.contents)
		})
}

/// The path of the file an answer cannot be taken back for.
fn changed(result: Result<WritePlan, Unrestorable>) -> RepoPath {
	match result {
		Err(Unrestorable::Changed(path)) => path,
		other => panic!("expected a changed file, got {other:?}"),
	}
}

#[test]
fn taking_an_answer_back_restores_each_file_as_the_answer_left_it() {
	let before = FakeSnapshot::working_tree(None)
		.with_file("docs/source-sentry.lock", b"lock v1")
		.with_file("docs/guide.md", b"guide v1");
	let answer = plan(
		&before,
		&[
			("docs/source-sentry.lock", "lock v2"),
			("docs/guide.md", "guide v2"),
		],
	);
	let restore = Restore::capture(&before, &answer).unwrap();
	let after = applied(&before, &answer);

	let undo = restore.plan(&after).unwrap();

	assert_eq!(
		undo,
		WritePlan {
			writes: vec![
				PlannedWrite {
					path: path("docs/guide.md"),
					precondition: Precondition::Present {
						expected: fake_oid(b"guide v2"),
						read_hash: BytesHash::of(b"guide v2"),
					},
					contents: b"guide v1".to_vec(),
				},
				PlannedWrite {
					path: path("docs/source-sentry.lock"),
					precondition: Precondition::Present {
						expected: fake_oid(b"lock v2"),
						read_hash: BytesHash::of(b"lock v2"),
					},
					contents: b"lock v1".to_vec(),
				},
			],
			deletes: Vec::new(),
		}
	);
	assert_eq!(
		applied(&after, &undo).read(&path("docs/guide.md")).unwrap(),
		b"guide v1"
	);
}

#[test]
fn a_file_changed_since_the_answer_refuses_the_whole_restore() {
	let before = FakeSnapshot::working_tree(None)
		.with_file("a.lock", b"a v1")
		.with_file("b.lock", b"b v1");
	let answer = plan(&before, &[("a.lock", "a v2"), ("b.lock", "b v2")]);
	let restore = Restore::capture(&before, &answer).unwrap();
	let after = applied(&before, &answer).with_file("b.lock", b"b v3");

	assert_eq!(changed(restore.plan(&after)), path("b.lock"));
	assert_eq!(
		changed(restore.plan(&after.clone().without_file("b.lock"))),
		path("b.lock")
	);
}

#[test]
fn an_answer_that_created_a_file_cannot_be_taken_back() {
	let before = FakeSnapshot::working_tree(None).with_file("a.lock", b"a v1");
	let answer = plan(&before, &[("a.lock", "a v2"), ("b.lock", "b v1")]);
	let restore = Restore::capture(&before, &answer).unwrap();

	assert_eq!(
		changed(restore.plan(&applied(&before, &answer))),
		path("b.lock")
	);
}

#[test]
fn a_file_without_a_canonical_oid_cannot_be_restored() {
	let before = FakeSnapshot::working_tree(None).with_file("a.lock", b"a v1");
	let answer = plan(&before, &[("a.lock", "a v2")]);
	let restore = Restore::capture(&before, &answer).unwrap();
	let after = applied(&before, &answer).with_canonical(
		"a.lock",
		Canonical::Refused(Refusal::UnsupportedLfsExtension),
	);

	assert_eq!(changed(restore.plan(&after)), path("a.lock"));
}

#[test]
fn a_file_that_cannot_be_read_cannot_be_captured() {
	let mut history = FakeHistory::new();
	history.commit(
		"2026-11-01T00:00:00Z".parse().unwrap(),
		&[("a.lock", Some(b"a v1".as_slice()))],
	);
	history.forget_blob(&fake_oid(b"a v1"));
	let before = FakeSnapshot::checkout(&history);
	let answer = WritePlan {
		writes: vec![PlannedWrite {
			path: path("a.lock"),
			precondition: Precondition::Present {
				expected: fake_oid(b"a v1"),
				read_hash: BytesHash::of(b"a v1"),
			},
			contents: b"a v2".to_vec(),
		}],
		deletes: Vec::new(),
	};

	assert!(Restore::capture(&before, &answer).is_err());
}

#[test]
fn an_answer_of_several_writes_restores_what_preceded_the_first() {
	let first = FakeSnapshot::working_tree(None).with_file("a.lock", b"a v1");
	let one = plan(&first, &[("a.lock", "a v2")]);
	let mut restore = Restore::capture(&first, &one).unwrap();
	let second = applied(&first, &one);
	let two = plan(&second, &[("a.lock", "a v3")]);
	restore.then(Restore::capture(&second, &two).unwrap());
	let after = applied(&second, &two);

	assert_eq!(restore.interleaved(), None);
	let undo = restore.plan(&after).unwrap();
	assert_eq!(
		applied(&after, &undo).read(&path("a.lock")).unwrap(),
		b"a v1"
	);
}

#[test]
fn a_change_between_two_writes_of_one_answer_forbids_taking_it_back() {
	let first = FakeSnapshot::working_tree(None)
		.with_file("a.lock", b"a v1")
		.with_file("b.lock", b"b v1");
	let one = plan(&first, &[("b.lock", "b v2"), ("a.lock", "a v2")]);
	let mut restore = Restore::capture(&first, &one).unwrap();
	// Another program saves both files before the second write.
	let second = applied(&first, &one)
		.with_file("a.lock", b"a edited")
		.with_file("b.lock", b"b edited");
	let two = plan(&second, &[("a.lock", "a v3"), ("b.lock", "b v3")]);
	restore.then(Restore::capture(&second, &two).unwrap());

	assert_eq!(restore.interleaved(), Some(&path("a.lock")));
}

#[test]
fn undo_cannot_capture_bytes_the_answer_would_not_replace() {
	let before =
		FakeSnapshot::working_tree(None).with_file("a.lock", b"owner Alice");
	let answer = plan(&before, &[("a.lock", "review for Alice")]);
	let interleaved = before.with_file("a.lock", b"owner Bob");

	let error = Restore::capture(&interleaved, &answer).unwrap_err();
	assert_eq!(
		error.source.to_string(),
		"a.lock changed before review could capture its undo"
	);
}
