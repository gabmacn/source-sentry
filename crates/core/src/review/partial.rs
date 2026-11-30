//! A review of some of a document's sources alone: the selection it
//! covers, and the comparison it is bound to.

use std::collections::{BTreeMap, BTreeSet};

use crate::mutate::{
	Current, DocumentDiff, Expectation, Selection, SourceSpec,
};

/// The comparison on display narrowed to the picked sources, by their
/// places among those the document declares, for a review of them alone.
/// Its expectations are those a write of that selection checks, taken from
/// what was displayed: each current file of a picked source, and each
/// former member of a picked pattern that no picked source still includes,
/// as a [`diff`](crate::mutate::diff) of that selection would bind them.
#[must_use]
pub fn narrowed(
	whole: &DocumentDiff,
	picked: &BTreeSet<usize>,
) -> DocumentDiff {
	let sources: Vec<_> = picked
		.iter()
		.filter_map(|place| whole.sources.get(*place))
		.cloned()
		.collect();
	let mut present = BTreeMap::new();
	let mut removed = BTreeSet::new();
	for entry in sources.iter().flat_map(|source| &source.entries) {
		match &entry.current {
			Current::Present { oid, .. } => {
				present.insert(entry.path.clone(), oid.clone());
			}
			Current::Missing => {
				removed.insert(entry.path.clone());
			}
		}
	}
	DocumentDiff {
		document: whole.document.clone(),
		sources,
		expectations: Expectation::describe(&present, &removed),
	}
}

/// The sources of `whole` at the places `picked`, among those the document
/// declares, as the selection of a review of them alone. Each is named by
/// its declared spelling and kind, so that a path and a pattern spelled
/// alike stay apart. A place beyond `whole`'s sources is passed over.
#[must_use]
pub fn selection(whole: &DocumentDiff, picked: &BTreeSet<usize>) -> Selection {
	Selection::Declared(
		picked
			.iter()
			.filter_map(|index| whole.sources.get(*index))
			.map(|source| {
				if source.pattern {
					SourceSpec::Pattern(source.declared.clone())
				} else {
					SourceSpec::Path(source.declared.clone())
				}
			})
			.collect(),
	)
}

#[cfg(test)]
mod tests;
