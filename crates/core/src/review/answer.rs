//! What an answer records: when a review is a reread, which documents an
//! answer given to several at once takes, and what a recorded review
//! suppresses.

use super::queue::{Checkpoint, Document};
use crate::mutate::{DocumentDiff, Expectation};

/// Whether a plain yes for a document records a reread of it whole, as an
/// explicit reread does: when its reread is due and none of the sources in
/// `compared`, the comparison the answer approves, changed, so that nothing
/// else is left to confirm. `document` is the latest evaluation's reading,
/// and a document it does not hold never rereads this way. A document
/// without sources records a reread anyway; see [`records_reread`].
#[must_use]
pub fn yes_rereads(
	document: Option<&Document>,
	compared: &DocumentDiff,
) -> bool {
	let rereads = document.is_some_and(|document| document.reread.is_due());
	rereads
		&& compared
			.sources
			.iter()
			.flat_map(|source| &source.entries)
			.all(|entry| !entry.is_changed())
}

/// Whether a review of `compared` records a reread: when one was `asked`
/// for, and always for a document without sources, which takes no other
/// review.
#[must_use]
pub fn records_reread(asked: bool, compared: &DocumentDiff) -> bool {
	asked || compared.sources.is_empty()
}

/// Why a review of a document can only be recorded as a reread of it whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RereadOnly {
	/// Its reread is due and none of its sources changed, so a reread is all
	/// that is left to confirm, as a plain yes records it.
	Due,
	/// It has no sources, so a reread is the only review it can take.
	NoSources,
}

/// Whether, and why, a review of `compared` can only be a reread: see
/// [`RereadOnly`]. `document` is as for [`yes_rereads`].
#[must_use]
pub fn reread_only(
	document: Option<&Document>,
	compared: &DocumentDiff,
) -> Option<RereadOnly> {
	if compared.sources.is_empty() {
		Some(RereadOnly::NoSources)
	} else if yes_rereads(document, compared) {
		Some(RereadOnly::Due)
	} else {
		None
	}
}

/// Whether a document takes an answer given to several at once, by the
/// latest evaluation's reading `document` and `compared`, the comparison the
/// answer records: a reread takes every live document, and a plain yes one
/// that needs review. A plain yes leaves out a document that it could only
/// record by a reread (see [`reread_only`]), since nothing is reread without
/// the word before the person who confirms it. A document the evaluation does
/// not hold as live, such as a sealed record, takes neither.
#[must_use]
pub fn takes(
	document: Option<&Document>,
	compared: &DocumentDiff,
	reread: bool,
) -> bool {
	document.is_some_and(|document| {
		reread
			|| (document.pending
				&& !compared.sources.is_empty()
				&& !yes_rereads(Some(document), compared))
	})
}

impl Checkpoint {
	/// The checkpoint of a review of the whole of `document` that leaves it
	/// needing review, as when it waits on an upstream document: the
	/// evidence of the latest evaluation, with each source as `expectations`,
	/// those the review was bound to, state it rather than as that
	/// evaluation read it. A source changed after the review, even before the
	/// evaluation, therefore presents the document again.
	#[must_use]
	pub fn reviewed(document: &Document, expectations: &[Expectation]) -> Self {
		let mut stamp = document.stamp.clone();
		for expectation in expectations {
			if let Some(state) = stamp.sources.get_mut(expectation.path()) {
				*state = match expectation {
					Expectation::Present { oid, .. } => Some(oid.clone()),
					Expectation::Absent { .. } => None,
				};
			}
		}
		Self::Reviewed(stamp)
	}

	/// Whether the checkpoint still stands after a new evaluation, whose
	/// reading of the document is `document`: a skip stands until its
	/// sources change, and a review only while the document still needs
	/// review.
	#[must_use]
	pub fn stands(&self, document: Option<&Document>) -> bool {
		matches!(self, Self::Skipped(_))
			|| document.is_some_and(|document| document.pending)
	}
}

#[cfg(test)]
mod tests;
