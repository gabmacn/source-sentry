//! A file comparison can be presented once across several documents. It
//! carries no authority to record an answer or mark another document seen.

use std::collections::BTreeMap;

use source_sentry_core::model::{ObjectId, RepoPath};
use source_sentry_core::mutate::{Baseline, Current, EntryDiff};

use super::state::{Key, State};

/// The repository path and both full object names. A new file has no
/// baseline and a removed pattern member has no current version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Change {
	path: RepoPath,
	baseline: Option<ObjectId>,
	current: Option<ObjectId>,
}

impl Change {
	/// Reads the actual comparison, which may be newer than the evaluation.
	pub(super) fn of(entry: &EntryDiff) -> Self {
		Self {
			path: entry.path.clone(),
			baseline: match &entry.baseline {
				Baseline::Unattested => None,
				Baseline::Unavailable { oid } | Baseline::Available { oid, .. } => {
					Some(oid.clone())
				}
			},
			current: match &entry.current {
				Current::Missing => None,
				Current::Present { oid, .. } => Some(oid.clone()),
			},
		}
	}
}

/// An unavailable side can become readable without either object name
/// changing. Always show its warning and allow a later complete comparison.
pub(super) fn available(entry: &EntryDiff) -> bool {
	!matches!(entry.baseline, Baseline::Unavailable { .. })
		&& !matches!(entry.current, Current::Present { content: None, .. })
}

/// The queued documents for each distinct change, in queue order. Indices
/// refer only to the queue from which this index was built.
pub(super) type Groups = BTreeMap<Change, Vec<usize>>;

/// Uses the evaluation's canonical paths and versions, without loading the
/// bodies of other documents or comparing all their files ahead of time.
pub(super) fn groups(state: &State, queue: &[Key]) -> Groups {
	let mut groups = Groups::new();
	for (index, id) in queue.iter().enumerate() {
		for report in &state.documents[id].reports {
			if !report.state.is_stale() {
				continue;
			}
			let change = Change {
				path: report.path.clone(),
				baseline: report.attested.clone(),
				current: report.current.clone(),
			};
			let documents = groups.entry(change).or_default();
			// A direct source and a pattern can cite the same file.
			if documents.last() != Some(&index) {
				documents.push(index);
			}
		}
	}
	groups
}

#[cfg(test)]
mod tests {
	use super::*;

	fn oid(last: char) -> ObjectId {
		format!("sha1:{}{last}", "0".repeat(39)).parse().unwrap()
	}

	#[test]
	fn abbreviated_names_and_the_same_content_at_other_paths_do_not_match() {
		let mut entry = EntryDiff {
			path: RepoPath::new("a.rs").unwrap(),
			baseline: Baseline::Available {
				oid: oid('1'),
				content: vec![1],
			},
			current: Current::Present {
				oid: oid('2'),
				content: Some(vec![2]),
			},
			unmerged: false,
		};
		let first = Change::of(&entry);
		assert!(available(&entry));
		entry.path = RepoPath::new("b.rs").unwrap();
		assert_ne!(first, Change::of(&entry));
		entry.path = first.path.clone();
		entry.baseline = Baseline::Available {
			oid: oid('3'),
			content: vec![3],
		};
		assert_ne!(first, Change::of(&entry));
		entry.baseline = Baseline::Unavailable { oid: oid('1') };
		assert_eq!(first, Change::of(&entry));
		assert!(!available(&entry));
		entry.baseline = Baseline::Unattested;
		assert_ne!(first, Change::of(&entry));
		let added = Change::of(&entry);
		entry.current = Current::Present {
			oid: oid('3'),
			content: None,
		};
		assert_ne!(added, Change::of(&entry));
		assert!(!available(&entry));
		entry.current = Current::Missing;
		entry.baseline = Baseline::Available {
			oid: oid('2'),
			content: vec![2],
		};
		assert!(available(&entry));
		assert_ne!(added, Change::of(&entry));
	}
}
