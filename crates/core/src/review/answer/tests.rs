use std::collections::BTreeMap;

use super::{RereadOnly, records_reread, reread_only, takes, yes_rereads};
use crate::model::DocumentId;
use crate::mutate::{
	Baseline, Current, DocumentDiff, EntryDiff, Expectation, SourceDiff,
};
use crate::review::{Checkpoint, Document, Reread};
use crate::testing::{fake_oid, path};

/// A comparison of `guide.md` with one path source, `src/a.rs`, changed
/// since its review when `changed` says so; without sources when `changed`
/// is `None`.
fn compared(changed: Option<bool>) -> DocumentDiff {
	let sources = changed
		.map(|changed| {
			let now: &[u8] = if changed { b"v2" } else { b"v1" };
			SourceDiff {
				declared: "/src/a.rs".to_owned(),
				pattern: false,
				entries: vec![EntryDiff {
					path: path("src/a.rs"),
					baseline: Baseline::Unavailable {
						oid: fake_oid(b"v1"),
					},
					current: Current::Present {
						oid: fake_oid(now),
						content: None,
					},
					unmerged: false,
				}],
				reviewed: None,
			}
		})
		.into_iter()
		.collect();
	DocumentDiff {
		document: DocumentId::Local(path("guide.md")),
		sources,
		expectations: Vec::new(),
	}
}

#[test]
fn a_plain_yes_rereads_when_the_reread_is_due_and_no_source_changed() {
	let due = Document::fixture(Reread::Due);
	let not_due = Document::fixture(Reread::NotDue);

	assert!(yes_rereads(Some(&due), &compared(Some(false))));
	assert!(yes_rereads(Some(&due), &compared(None)));
	assert!(!yes_rereads(Some(&due), &compared(Some(true))));
	assert!(!yes_rereads(Some(&not_due), &compared(Some(false))));
	assert!(!yes_rereads(None, &compared(Some(false))));
}

#[test]
fn a_document_without_sources_always_records_a_reread() {
	assert!(records_reread(false, &compared(None)));
	assert!(records_reread(true, &compared(Some(true))));
	assert!(!records_reread(false, &compared(Some(false))));
}

#[test]
fn a_reread_alone_is_named_with_its_reason() {
	let due = Document::fixture(Reread::Only);
	let not_due = Document::fixture(Reread::NotDue);

	assert_eq!(
		reread_only(Some(&not_due), &compared(None)),
		Some(RereadOnly::NoSources)
	);
	assert_eq!(
		reread_only(None, &compared(None)),
		Some(RereadOnly::NoSources)
	);
	assert_eq!(
		reread_only(Some(&due), &compared(Some(false))),
		Some(RereadOnly::Due)
	);
	assert_eq!(reread_only(Some(&due), &compared(Some(true))), None);
	assert_eq!(reread_only(Some(&not_due), &compared(Some(false))), None);
}

#[test]
fn a_plain_yes_given_to_several_takes_only_what_it_need_not_reread() {
	let due = Document::fixture(Reread::Due);
	let mut fresh = Document::fixture(Reread::NotDue);
	fresh.pending = false;

	assert!(takes(Some(&due), &compared(Some(true)), false));
	assert!(!takes(Some(&due), &compared(Some(false)), false));
	assert!(!takes(Some(&due), &compared(None), false));
	assert!(!takes(Some(&fresh), &compared(Some(true)), false));
	assert!(!takes(None, &compared(Some(true)), false));
}

#[test]
fn a_reread_given_to_several_takes_every_live_document() {
	let mut fresh = Document::fixture(Reread::NotDue);
	fresh.pending = false;

	assert!(takes(Some(&fresh), &compared(None), true));
	assert!(takes(Some(&fresh), &compared(Some(false)), true));
	assert!(!takes(None, &compared(Some(true)), true));
}

#[test]
fn a_reviewed_checkpoint_holds_the_sources_the_review_was_bound_to() {
	let mut document = Document::fixture(Reread::NotDue);
	document.stamp.sources = BTreeMap::from([
		(path("src/a.rs"), Some(fake_oid(b"read later"))),
		(path("src/b.rs"), Some(fake_oid(b"b"))),
		(path("db/0.sql"), Some(fake_oid(b"zero"))),
	]);
	document.stamp.upstreams = vec![path("up.md")];
	let expectations = [
		Expectation::Absent {
			path: path("db/0.sql"),
		},
		Expectation::Present {
			path: path("src/a.rs"),
			oid: fake_oid(b"bound"),
		},
		Expectation::Present {
			path: path("src/other.rs"),
			oid: fake_oid(b"other"),
		},
	];

	let Checkpoint::Reviewed(stamp) =
		Checkpoint::reviewed(&document, &expectations)
	else {
		panic!("a review makes a reviewed checkpoint");
	};

	assert_eq!(
		stamp.sources,
		BTreeMap::from([
			(path("src/a.rs"), Some(fake_oid(b"bound"))),
			(path("db/0.sql"), None),
			(path("src/other.rs"), Some(fake_oid(b"other"))),
		])
	);
	assert_eq!(stamp.upstreams, [path("up.md")]);
}

#[test]
fn a_skip_outlasts_the_review_state_and_a_review_does_not() {
	let pending = Document::fixture(Reread::NotDue);
	let mut fresh = pending.clone();
	fresh.pending = false;
	let skipped = Checkpoint::Skipped(pending.stamp.clone());
	let reviewed = Checkpoint::Reviewed(pending.stamp.clone());

	assert!(skipped.stands(Some(&fresh)) && skipped.stands(None));
	assert!(reviewed.stands(Some(&pending)));
	assert!(!reviewed.stands(Some(&fresh)) && !reviewed.stands(None));
}
