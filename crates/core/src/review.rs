//! The rules of interactive review, apart from any interaction with a person.
//!
//! A review session evaluates the working tree, presents the documents that
//! need review one at a time or several at once, and records each answer
//! through [`attest`](crate::mutate::attest). This module decides what such a
//! session presents and records, so that every frontend applies the same
//! rules: which documents are queued and in what order, when a review records
//! a reread, which answers suppress a repeat question, what a review of some
//! of a document's sources binds, and how an answer is taken back. Prompts,
//! keys and the screen belong to the frontend.
//!
//! Nothing here performs I/O. A session reads the repository through
//! [`Snapshot`](crate::ports::Snapshot), and takes an answer back through a
//! [`WritePlan`](crate::ports::WritePlan) that the backend applies.

mod answer;
mod partial;
mod queue;
mod undo;

pub use answer::{RereadOnly, records_reread, reread_only, takes, yes_rereads};
pub use partial::{narrowed, selection};
pub use queue::{
	Checkpoint, Cycle, Document, Key, Live, NotJudged, Reread, Sources, Stamp,
	changed_sources, close, eligible, live, outcomes, queue, queue_by_source,
};
pub use undo::{Restore, Unrestorable};
