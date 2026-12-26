//! The review session: a fresh evaluation, the queue it yields and the
//! reviews it records. Every accepted answer plans and applies one
//! attestation immediately; queue decisions always follow a fresh evaluation.
//! The line mode's loop is here; the full screen drives the same session in
//! the reviewer's own order.
//!
//! Each answer's writes are kept as a [`Step`], so that the newest answer can
//! be taken back: its files are restored through a write plan that expects
//! them exactly as the answer left them, and refuses otherwise.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::rc::Rc;

use jiff::Timestamp;

use super::state::Key as DocumentId;
use source_sentry_core::claims::{Claim, Inventory};
use source_sentry_core::model::{
	Declaration, DocumentId as Identity, ObjectId,
};
use source_sentry_core::mutate::{
	AttestRequest, AttestSummary, Baseline, Current, DocumentDiff, Expectation,
	MutateError, Placement, Planned, Selection, attest, checked_reviewer, diff,
};
use source_sentry_core::ports::{BytesHash, RepoPath};

use source_sentry_git::{ApplyError, CheckedApplyError, WorkingTreeSnapshot};

use super::closing::{Closing, Part};
use super::opening::Opening;
use super::state::{Named as _, State};
use super::{Answer, Batch, Bulk, BulkReread, Interface, View};
use crate::cli::ReviewArgs;
use crate::commands::apply::checked_write;
use crate::commands::load_project;
use crate::describe;
use crate::exit::{self, Failure};
use crate::workspace::Workspace;
use source_sentry_core::review::{
	self, Checkpoint, Restore, Unrestorable, changed_sources,
};

/// What an attempt to record a review did.
pub(super) enum Written {
	/// The comparison still matched, but there was no review to write.
	Unchanged,
	/// The review was written; `true` when it recorded a reread.
	Recorded {
		reread: bool,
		document_changed: bool,
	},
	/// The local text changed. Holds the new text for a further approval.
	DocumentChanged(DocumentText),
	/// An approved input changed, so nothing was written. Holds the notice
	/// to show after the caller refreshes the session.
	Changed(String),
	/// The planner refused this document's review, so nothing was written.
	/// The session remembers the answer as unrecorded and goes on.
	Refused(Failure),
	/// An error that ends the session, such as a failed write. A batch still
	/// attempts its other items first.
	ItemFailed(Failure),
}

/// The extra eligibility rules for an individual write of a batch.
#[derive(Clone, Copy)]
pub(super) enum Eligibility {
	/// The reviewer explicitly approved this document.
	Single,
	/// The line-mode queue must still include this document.
	LineBatch { include_later: bool },
	/// The full-screen rules must still take this answer for the document.
	ScreenBatch { include_later: bool },
}

impl Eligibility {
	fn is_batch(self) -> bool {
		!matches!(self, Self::Single)
	}
}

enum AnswerCheck {
	RestageDocument,
	Changed(String),
	DocumentChanged(DocumentText),
	/// The planner refused this document's review. Other documents can still
	/// be recorded, one at a time or in a batch.
	Refused(Failure),
	/// This item failed for a reason that ends the session, such as a failed
	/// write. A batch still attempts its other items.
	ItemFailed(Failure),
	Failed(Failure),
}

/// An answer that the planner refused, given alone or in a batch, kept until
/// a later answer records what it covered.
struct Unrecorded {
	id: DocumentId,
	selection: Selection,
	/// The exit code that its error calls for.
	code: u8,
	/// Why the review could not be recorded.
	reason: String,
}

/// Failures found while applying a confirmed batch, in the order encountered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct BatchProblems {
	/// The first nonzero exit status, if any, which ends the session.
	code: u8,
	details: Vec<BatchDetail>,
	rollback_failed: bool,
}

/// One line about a batch's failures.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BatchDetail {
	text: String,
	/// Whether the planner refused the document, so that the session also
	/// remembers the answer as unrecorded.
	refused: bool,
}

impl BatchProblems {
	/// Records an item error or the reason evaluation cannot continue.
	pub(super) fn add(&mut self, stage: &str, failure: &Failure) {
		if self.code == exit::SUCCESS {
			self.code = failure.code;
		}
		self.rollback_failed |= failure.rollback_failed;
		let outcome = if failure.rollback_failed {
			" (outcome uncertain)"
		} else {
			""
		};
		self.details.push(BatchDetail {
			text: format!("{stage}{outcome}: {}", failure.message),
			refused: false,
		});
	}

	/// Records a document that the planner refused, which does not end the
	/// session.
	pub(super) fn add_refused(&mut self, stage: &str, failure: &Failure) {
		self.details.push(BatchDetail {
			text: format!("{stage}: {}", failure.message),
			refused: true,
		});
	}

	/// Reports deferred errors that the individual items did not report.
	pub(super) fn add_deferred(
		&mut self,
		failures: impl Iterator<Item = Failure>,
	) {
		for failure in failures {
			if !self
				.details
				.iter()
				.any(|detail| detail.text.ends_with(&failure.message))
			{
				self.add("Failed to refresh after the batch", &failure);
			}
		}
	}

	/// Whether every attempted item recorded and the evaluation succeeded.
	pub(super) fn is_empty(&self) -> bool {
		self.details.is_empty()
	}

	/// Whether a failure concerns more than the document it was found on, so
	/// that the session ends after the batch.
	pub(super) fn ends_session(&self) -> bool {
		self.code != exit::SUCCESS
	}

	/// The reasons the affected items could not be recorded or evaluated.
	/// When the session ends, the documents that the planner refused are left
	/// out, since [`Session::with_unrecorded`] names them.
	pub(super) fn details(&self, separator: &str) -> String {
		let details: Vec<_> = self
			.details
			.iter()
			.filter(|detail| !(detail.refused && self.ends_session()))
			.map(|detail| detail.text.as_str())
			.collect();
		details.join(separator)
	}

	/// Returns the batch's error with the caller's summary.
	pub(super) fn failure(&self, message: String) -> Failure {
		Failure {
			code: self.code,
			message,
			rollback_failed: self.rollback_failed,
		}
	}
}

/// The result of attempting one answer in a line-mode batch.
enum LineBatchItem {
	Finished,
	Skipped,
	/// The planner refused the document, which the session remembers.
	Refused(Failure),
	Failed(Failure),
}

/// One answer's writes, kept so that the answer can be taken back.
pub(super) struct Step {
	/// When the answer was recorded.
	pub(super) at: Timestamp,
	/// The reviews it recorded, and whether each recorded a reread: one, or
	/// several for an answer given to many documents at once.
	pub(super) reviews: Vec<(DocumentId, bool)>,
	/// How many sources it covered, when it reviewed some of a document's
	/// sources alone.
	pub(super) sources: Option<usize>,
	/// What its writes changed, which taking it back restores.
	restore: Restore,
}

/// What an attempt to take back the newest answer did.
pub(super) enum Undone {
	/// The session holds no answer to take back.
	Nothing,
	/// The answer was taken back: these reviews no longer stand.
	Withdrawn(Vec<(DocumentId, bool)>),
	/// This file is no longer as the answer left it, so nothing was restored.
	Changed(String),
	/// Another program changed this file while the answer was being written,
	/// between two of its writes, so nothing was restored.
	Interleaved(String),
}

/// What identifies a comparison the reviewer was shown: each file's
/// reviewed version and its current one, and the declaration they came from.
#[derive(PartialEq, Eq)]
struct Seen {
	/// The current versions.
	expectations: Vec<Expectation>,
	/// The reviewed version of each file compared, if any.
	baselines: Vec<(RepoPath, Option<ObjectId>)>,
	declaration: Rc<ComparedDeclaration>,
	text: DocumentText,
}

impl Seen {
	/// What identifies `compared`.
	fn of(comparison: &Comparison) -> Self {
		let compared = &comparison.diff;
		Self {
			expectations: compared.expectations.clone(),
			baselines: compared
				.sources
				.iter()
				.flat_map(|source| &source.entries)
				.map(|entry| {
					let oid = match &entry.baseline {
						Baseline::Unattested => None,
						Baseline::Unavailable { oid } | Baseline::Available { oid, .. } => {
							Some(oid.clone())
						}
					};
					(entry.path.clone(), oid)
				})
				.collect(),
			declaration: Rc::clone(&comparison.declaration),
			text: comparison.text.clone(),
		}
	}
}

/// The source comparison and the declaration it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Comparison {
	/// The source versions and expectations shown to the reviewer.
	pub(super) diff: DocumentDiff,
	// The same declaration also backs picked sources and batch comparisons.
	declaration: Rc<ComparedDeclaration>,
	/// The local text available to the reviewer for this question.
	pub(super) text: DocumentText,
	/// Upstreams that affect the approved item's eligibility even if a
	/// later evaluation cannot read one of their declarations or projects.
	upstreams: BTreeSet<DocumentId>,
}

/// The local document bytes, an unreadable file, or a remote document.
pub(super) type DocumentText = Result<Option<Rc<[u8]>>, String>;

/// Reads the same local bytes the full screen can display.
pub(super) fn document_text(
	workspace: &Workspace,
	id: &DocumentId,
) -> DocumentText {
	match &id.document {
		Identity::Local(path) => std::fs::read(workspace.file(path))
			.map(|bytes| Some(Rc::from(bytes)))
			.map_err(|error| error.to_string()),
		Identity::Remote(_) => Ok(None),
	}
}

/// The declaration and placement that give a comparison its authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComparedDeclaration {
	placement: Placement,
	record: Declaration,
}

impl ComparedDeclaration {
	/// Captures the declaration and placement from the inventory that read it.
	pub(super) fn of(claim: &Claim) -> Self {
		Self {
			placement: Placement::of(claim),
			record: claim.declaration.clone(),
		}
	}

	/// Whether this claim still has the same declaration at the same placement.
	pub(super) fn matches(&self, claim: &Claim) -> bool {
		self.record == claim.declaration && self.placement == Placement::of(claim)
	}
}

/// The refusal of a review whose sources changed after they were shown.
pub(super) const CHANGED: &str = "A source changed after it was shown; this review was not recorded. Showing the current changes again.";

/// Mutable session history; the working tree remains the source of truth.
pub(super) struct Session<'a> {
	/// The repository and path-display rules.
	pub(super) workspace: &'a Workspace,
	/// The context used for every evaluation.
	pub(super) context: String,
	/// Explicitly named documents, or an empty set for the whole repository.
	pub(super) selected: BTreeSet<DocumentId>,
	/// Whether the line mode also asks about documents that are not due yet.
	all: bool,
	/// Whether the reviewer is following changes across documents.
	pub(super) by_source: bool,
	/// Whether line mode may record an answer after the local text changes.
	force: bool,
	/// The reviewer, resolved as for `attest` when the session begins.
	pub(super) reviewer: Option<String>,
	/// The latest completed evaluation.
	pub(super) state: State,
	/// The snapshot that evaluation read.
	snapshot: WorkingTreeSnapshot<'a>,
	/// Documents needing review when the session began.
	initial: BTreeSet<DocumentId>,
	/// Answers that suppress unchanged repeat questions.
	answered: BTreeMap<DocumentId, Checkpoint>,
	/// The comparisons the user has actually seen.
	seen: BTreeMap<DocumentId, Seen>,
	/// Applied reviews, including whether each recorded a reread.
	pub(super) recorded: Vec<(DocumentId, bool)>,
	/// The answers behind those reviews, oldest first, for taking back.
	steps: Vec<Step>,
	/// The answers that the planner refused, oldest first.
	unrecorded: Vec<Unrecorded>,
	/// The explanation of changes observed since the session began.
	pub(super) reasons: BTreeMap<DocumentId, String>,
	/// Answered positions; retries and editor visits keep their position.
	finished: usize,
	/// When the session began, for its closing.
	started: std::time::Instant,
}

impl<'a> Session<'a> {
	/// Loads and validates the starting evaluation, the reviewer named in
	/// `args` and the document selection. A name that git's configuration
	/// gives is left to each mode: the full screen lets the reviewer change
	/// it.
	pub(super) fn new(
		workspace: &'a Workspace,
		args: &'a ReviewArgs,
	) -> Result<Self, Failure> {
		let (state, snapshot) = State::load_with(workspace, &args.context, false)?;
		let selected: BTreeSet<_> = args
			.documents
			.iter()
			.map(|argument| {
				workspace.document(argument).map(|document| {
					DocumentId::new(document, &workspace.projects, &workspace.scope)
				})
			})
			.collect::<Result<_, _>>()?;
		let reviewer = super::super::person(workspace, args.reviewer.as_deref())?;
		if args.reviewer.is_some() {
			check_reviewer(workspace, reviewer.as_deref())?;
		}
		for id in &selected {
			if !state.tracked.contains(id) {
				return Err(untracked(workspace, &state, &snapshot, id));
			}
		}
		let initial = state
			.documents
			.iter()
			.filter(|(_, document)| document.pending)
			.map(|(id, _)| id.clone())
			.collect();
		Ok(Self {
			workspace,
			context: args.context.clone(),
			selected,
			all: args.all,
			by_source: args.by_source,
			force: args.force,
			reviewer,
			state,
			snapshot,
			initial,
			answered: BTreeMap::new(),
			seen: BTreeMap::new(),
			recorded: Vec::new(),
			steps: Vec::new(),
			unrecorded: Vec::new(),
			reasons: BTreeMap::new(),
			finished: 0,
			started: std::time::Instant::now(),
		})
	}

	/// Rebuilds the evidence after an answer or edit.
	pub(super) fn refresh(&mut self) -> Result<(), Failure> {
		self.reload(true, false)
	}

	/// Refreshes after refusing a stale answer. If evaluation fails, the
	/// error still tells the reviewer what happened to the answer.
	pub(super) fn refresh_refused_answer(
		&mut self,
		id: &DocumentId,
	) -> Result<(), Failure> {
		self.refresh().map_err(|mut failure| {
			failure.message = format!(
				"This review of {} was not recorded.\n{}",
				id.display(self.workspace),
				failure.message
			);
			failure
		})
	}

	/// Evaluates again. `noted` says whether a document whose review state
	/// changed is told why: taking an answer back changes that state on
	/// purpose, so only a source that really changed is explained then.
	fn reload(&mut self, noted: bool, batch: bool) -> Result<(), Failure> {
		let (next, snapshot) =
			State::load_with(self.workspace, &self.context, batch)?;
		self.snapshot = snapshot;
		for (id, document) in &next.documents {
			if let Some(previous) = self.state.documents.get(id) {
				let changed =
					changed_sources(&previous.stamp.sources, &document.stamp.sources);
				if !changed.is_empty() {
					let paths: Vec<_> = changed
						.iter()
						.map(|path| self.workspace.display_path(path))
						.collect();
					self.reasons.insert(
						id.clone(),
						format!(
							"Sources changed during this session: {}.",
							paths.join(", ")
						),
					);
				} else if noted && !previous.pending && document.pending {
					self.reasons.insert(
						id.clone(),
						format!(
							"Started needing review during this session: {}.",
							document.facts
						),
					);
				} else if noted
					&& document.pending
					&& previous.stamp.upstreams != document.stamp.upstreams
				{
					self.reasons.insert(
						id.clone(),
						format!(
							"Upstream review state changed during this session: {}.",
							document.facts
						),
					);
				}
			} else if document.pending {
				self
					.reasons
					.insert(id.clone(), "Newly tracked during this session.".to_owned());
			}
		}
		self.answered.retain(|id, answer| {
			answer.stands(next.documents.get(id).map(AsRef::as_ref))
		});
		self.state = next;
		Ok(())
	}

	/// The remaining eligible queue in the current evaluation: the due
	/// documents, and with `--all` those not due yet.
	fn queue(&self) -> Result<Vec<DocumentId>, Failure> {
		self
			.state
			.queue(&self.selected, &self.answered, self.all, self.by_source)
	}

	/// Every eligible document that needs review, due or not, in queue
	/// order: the full screen lets the reviewer return to any, and marks
	/// those not due yet. Skipping is the line mode's alone, so only a
	/// review counts here: a document reviewed whole that still waits on an
	/// upstream document leaves the queue until its evidence changes.
	pub(super) fn pending(&self) -> Result<Vec<DocumentId>, Failure> {
		let reviewed: BTreeMap<_, _> = self
			.answered
			.iter()
			.filter(|(_, answer)| matches!(answer, Checkpoint::Reviewed(_)))
			.map(|(id, answer)| (id.clone(), answer.clone()))
			.collect();
		self
			.state
			.queue(&self.selected, &reviewed, true, self.by_source)
	}

	/// Whether `id` is due, or waits on an upstream document that is.
	pub(super) fn is_due(&self, id: &DocumentId) -> bool {
		self
			.state
			.documents
			.get(id)
			.is_some_and(|document| document.due)
	}

	/// Whether a plain `y` for `id` records a reread of the whole document,
	/// as `r` does: when its reread is due and none of the sources in
	/// `compared`, the comparison it answers, changed, so that nothing else
	/// is left to confirm. A document without sources records one anyway, as
	/// [`Self::write_selected`] ensures.
	pub(super) fn yes_rereads(
		&self,
		id: &DocumentId,
		compared: &DocumentDiff,
	) -> bool {
		review::yes_rereads(
			self.state.documents.get(id).map(AsRef::as_ref),
			compared,
		)
	}

	/// The confirmation of `a` for `comparisons`: the due documents first,
	/// then those not due yet, with how many of each the reviewer has not
	/// seen. Among them are named the documents that `a` can only record by
	/// a reread: those whose reread is due and none of whose sources
	/// changed, which a plain `y` rereads, and those without sources, which
	/// take no other review. `a` records them only when the reviewer
	/// includes them, so that no reread is recorded without the word before
	/// the person who confirms it.
	pub(super) fn batch(
		&self,
		comparisons: Vec<(DocumentId, Comparison)>,
	) -> Batch {
		let unseen_documents = self.unseen_documents(&comparisons);
		let rereads = comparisons
			.iter()
			.filter_map(|(id, compared)| {
				let why = review::reread_only(
					self.state.documents.get(id).map(AsRef::as_ref),
					&compared.diff,
				)?;
				let reread = BulkReread {
					name: id.display(self.workspace),
					why,
					unseen: unseen_documents.contains(id),
				};
				Some((id.clone(), reread))
			})
			.collect();

		let (due, later): (Vec<_>, Vec<_>) =
			comparisons.into_iter().partition(|(id, _)| self.is_due(id));
		Batch {
			unseen: due
				.iter()
				.filter(|(id, _)| unseen_documents.contains(id))
				.count(),
			unseen_later: later
				.iter()
				.filter(|(id, _)| unseen_documents.contains(id))
				.count(),
			unseen_documents,
			due,
			later,
			rereads,
			with_rereads: false,
		}
	}

	/// The comparison of `id` against the snapshot the latest evaluation
	/// read. It skips the reading that [`Self::compare`] repeats, so the full
	/// screen can show a document at once; a write still checks every
	/// expectation against a fresh snapshot, and refuses what has changed. A
	/// document whose project the latest evaluation did not read is compared
	/// as [`Self::compare`] does.
	pub(super) fn compare_evaluated(
		&self,
		id: &DocumentId,
	) -> Result<Comparison, Failure> {
		let Some(inventory) = self.state.inventories.get(&id.project) else {
			return self.compare(id);
		};

		self.compare_in(&self.snapshot, inventory, id)
	}

	/// Evaluates again under another context, which decides outcomes and
	/// therefore the queue's order.
	pub(super) fn set_context(&mut self, context: &str) -> Result<(), Failure> {
		(self.state, self.snapshot) =
			State::load_with(self.workspace, context, false)?;
		context.clone_into(&mut self.context);
		Ok(())
	}

	/// Notes that the reviewer has been shown this comparison.
	pub(super) fn see(&mut self, id: &DocumentId, compared: &Comparison) {
		self.seen.insert(id.clone(), Seen::of(compared));
	}

	/// The facts of the session ahead, given its starting queue.
	pub(super) fn opening(&self, queue: &[DocumentId]) -> Opening {
		Opening {
			reviewer: self.reviewer.clone(),
			context: self.context.clone(),
			projects: self.state.projects.len(),
			queued: queue.len(),
			tracked: if self.selected.is_empty() {
				self.state.tracked.len()
			} else {
				self.selected.len()
			},
			outcomes: self.state.outcomes(queue),
		}
	}

	/// Captures exactly the comparison whose expectations an answer approves.
	pub(super) fn compare(&self, id: &DocumentId) -> Result<Comparison, Failure> {
		let snapshot = self
			.workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(self.workspace, &error))?;
		let (_, inventory) = load_project(self.workspace, &snapshot, &id.project)?;
		self.compare_in(&snapshot, &inventory, id)
	}

	/// Captures the declaration from the same inventory as the comparison.
	#[expect(
		clippy::expect_used,
		reason = "diff requires a unique claim in this inventory"
	)]
	fn compare_in(
		&self,
		snapshot: &WorkingTreeSnapshot<'_>,
		inventory: &Inventory,
		id: &DocumentId,
	) -> Result<Comparison, Failure> {
		let diff = diff(
			snapshot,
			&self.workspace.repository,
			inventory,
			id,
			&Selection::All,
		)
		.map_err(|error| Failure::mutate(self.workspace, &error))?;
		let claim = inventory
			.claims_of(id)
			.next()
			.expect("a successful diff compared the inventory's sole claim");
		Ok(Comparison {
			diff,
			declaration: Rc::new(ComparedDeclaration::of(claim)),
			text: document_text(self.workspace, id),
			upstreams: self
				.state
				.documents
				.get(id)
				.map(|document| document.ancestors().clone())
				.unwrap_or_default(),
		})
	}

	/// Writes one approved comparison. A refused answer needs
	/// [`Self::refresh_refused_answer`]. An accepted answer needs [`Self::settle`]
	/// even when it made no changes, to avoid repeating the question.
	pub(super) fn write(
		&mut self,
		id: &DocumentId,
		compared: &Comparison,
		reread: bool,
		eligibility: Eligibility,
	) -> Result<Written, Failure> {
		self.write_selected(id, compared, &Selection::All, reread, eligibility)
	}

	/// Writes a review of the selected sources alone, as `attest` does with
	/// `--source`. `comparison.diff` must be the comparison of that selection.
	/// Otherwise as [`Self::write`].
	pub(super) fn write_selected(
		&mut self,
		id: &DocumentId,
		comparison: &Comparison,
		selection: &Selection,
		reread: bool,
		eligibility: Eligibility,
	) -> Result<Written, Failure> {
		let compared = &comparison.diff;
		let reread = review::records_reread(reread, compared);
		let at = super::super::now();
		let request = AttestRequest {
			document: compared.document.clone(),
			selection: selection.clone(),
			expectations: Some(compared.expectations.clone()),
			reviewer: self.reviewer.clone(),
			at,
			reread,
		};
		let (restore, document_changed) =
			match self.apply_answer(id, comparison, &request, eligibility) {
				Ok(Some(applied)) => applied,
				Ok(None) => {
					self.forget_unrecorded(id, selection);
					self.finished += 1;
					return Ok(Written::Unchanged);
				}
				Err(AnswerCheck::Changed(message)) => {
					return Ok(Written::Changed(message));
				}
				Err(AnswerCheck::DocumentChanged(current)) => {
					return Ok(Written::DocumentChanged(current));
				}
				Err(AnswerCheck::RestageDocument) => {
					return Ok(Written::Changed(self.changed_answer(
						id,
						"The document changed again while recording the answer.",
					)));
				}
				Err(AnswerCheck::Refused(error)) => {
					self.forget_unrecorded(id, selection);
					self.unrecorded.push(Unrecorded {
						id: id.clone(),
						selection: selection.clone(),
						code: error.code,
						reason: error.message.clone(),
					});
					return Ok(Written::Refused(error));
				}
				Err(AnswerCheck::ItemFailed(error)) => {
					return Ok(Written::ItemFailed(error));
				}
				Err(AnswerCheck::Failed(error)) => return Err(error),
			};
		self.forget_unrecorded(id, selection);
		self.recorded.push((id.clone(), reread));
		self.steps.push(Step {
			at,
			reviews: vec![(id.clone(), reread)],
			sources: match selection {
				Selection::All => None,
				Selection::Sources(names) => Some(names.len()),
				Selection::Declared(specs) => Some(specs.len()),
			},
			restore,
		});
		self.finished += 1;
		Ok(Written::Recorded {
			reread,
			document_changed,
		})
	}

	/// Drops the failed answers for `id` that a review of `selection` covers:
	/// all of them for the whole document, and otherwise those for the same
	/// sources.
	fn forget_unrecorded(&mut self, id: &DocumentId, selection: &Selection) {
		self.unrecorded.retain(|answer| {
			answer.id != *id
				|| (*selection != Selection::All && answer.selection != *selection)
		});
	}

	/// Retries once if a forced on-file answer needs a plan that preserves a
	/// concurrent text edit. The second attempt binds the same attestation
	/// decision and captures undo for the bytes it will actually replace.
	/// An empty plan still has to pass the checks, but has nothing to undo.
	fn apply_answer(
		&self,
		id: &DocumentId,
		comparison: &Comparison,
		request: &AttestRequest,
		eligibility: Eligibility,
	) -> Result<Option<(Restore, bool)>, AnswerCheck> {
		let mut original_summary = None;
		loop {
			let snapshot = self
				.workspace
				.repository
				.working_tree_snapshot()
				.map_err(|error| {
					AnswerCheck::Failed(Failure::backend_in(self.workspace, &error))
				})?;
			let planned = self.plan_answer(id, comparison, &snapshot, request)?;
			if let Some(original) = &original_summary
				&& (*original != planned.summary
					|| on_file_read_hash(id, comparison, &planned).is_none())
			{
				return Err(AnswerCheck::Changed(self.changed_answer(
					id,
					"The declaration, sources or series completion inputs changed.",
				)));
			}

			let text_changed = self
				.check_document_text(id, &comparison.text)
				.map_err(AnswerCheck::DocumentChanged)?;
			let restore =
				Restore::capture(&snapshot, &planned.plan).map_err(|error| {
					AnswerCheck::Failed(Failure::backend_in(self.workspace, &error))
				})?;
			match self.commit_answer(id, comparison, request, &planned, eligibility) {
				Ok(_) if planned.plan.writes.is_empty() => return Ok(None),
				Ok(changed) => {
					return Ok(Some((
						restore,
						text_changed || changed || original_summary.is_some(),
					)));
				}
				Err(AnswerCheck::RestageDocument) if original_summary.is_none() => {
					original_summary = Some(planned.summary);
				}
				Err(error) => return Err(error),
			}
		}
	}

	/// Plans the original answer against the current claim and source evidence.
	fn plan_answer(
		&self,
		id: &DocumentId,
		comparison: &Comparison,
		snapshot: &WorkingTreeSnapshot<'_>,
		request: &AttestRequest,
	) -> Result<Planned<AttestSummary>, AnswerCheck> {
		let inventory = self.answer_inventory(snapshot, id)?;
		self.check_declaration(id, comparison, &inventory)?;

		let planned = match attest(snapshot, &inventory, request) {
			Ok(planned) => planned,
			Err(MutateError::ExpectationMismatch { .. }) => {
				return Err(AnswerCheck::Changed(CHANGED.to_owned()));
			}
			// These checks also had to pass to show the comparison. They can
			// now fail before attest reaches its expectation check.
			Err(
				error @ (MutateError::MissingSource { .. }
				| MutateError::NotCanonical { .. }
				| MutateError::DocumentHasErrors { .. }),
			) => {
				let failure = Failure::mutate(self.workspace, &error);
				return Err(AnswerCheck::Changed(
					self.changed_answer(id, &failure.message),
				));
			}
			Err(error @ MutateError::Backend(_)) => {
				return Err(AnswerCheck::Failed(Failure::mutate(
					self.workspace,
					&error,
				)));
			}
			// Every answer of the session carries the same reviewer.
			Err(error @ MutateError::InvalidReviewer { .. }) => {
				return Err(AnswerCheck::ItemFailed(Failure::mutate(
					self.workspace,
					&error,
				)));
			}
			Err(error) => {
				return Err(AnswerCheck::Refused(Failure::mutate(
					self.workspace,
					&error,
				)));
			}
		};
		if !same_comparison(&comparison.diff, &planned.summary) {
			return Err(AnswerCheck::Changed(CHANGED.to_owned()));
		}
		Ok(planned)
	}

	/// Checks that the original declaration still gives the answer authority.
	fn check_declaration(
		&self,
		id: &DocumentId,
		comparison: &Comparison,
		inventory: &Inventory,
	) -> Result<(), AnswerCheck> {
		let mut claims = inventory.claims_of(id);
		if claims
			.next()
			.is_some_and(|claim| comparison.declaration.matches(claim))
			&& claims.next().is_none()
		{
			return Ok(());
		}
		Err(AnswerCheck::Changed(self.changed_answer(
			id,
			"The declaration changed after it was shown.",
		)))
	}

	/// Reports a text change for line-mode force or returns the changed text
	/// so the interface can refuse the answer or ask for further approval.
	fn check_document_text(
		&self,
		id: &DocumentId,
		approved: &DocumentText,
	) -> Result<bool, DocumentText> {
		let current = document_text(self.workspace, id);
		let changed = current != *approved;
		if changed && !self.force {
			return Err(current);
		}
		Ok(changed)
	}

	/// Names the answer that was refused and why the session will refresh.
	fn changed_answer(&self, id: &DocumentId, detail: &str) -> String {
		format!(
			"{detail} This review of {} was not recorded. Showing the current changes again.",
			id.display(self.workspace)
		)
	}

	/// An invalid config after display invalidates the answer. A backend
	/// failure while reading the inventory still stops the session.
	fn answer_inventory(
		&self,
		snapshot: &WorkingTreeSnapshot<'_>,
		id: &DocumentId,
	) -> Result<Inventory, AnswerCheck> {
		load_project(self.workspace, snapshot, &id.project)
			.map(|(_, inventory)| inventory)
			.map_err(|error| {
				if error.code == exit::CONFIGURATION {
					AnswerCheck::Changed(self.changed_answer(id, &error.message))
				} else {
					AnswerCheck::Failed(error)
				}
			})
	}

	/// Applies the original review after rechecking its decision and eligibility.
	fn commit_answer(
		&self,
		id: &DocumentId,
		comparison: &Comparison,
		request: &AttestRequest,
		planned: &Planned<AttestSummary>,
		eligibility: Eligibility,
	) -> Result<bool, AnswerCheck> {
		let changed =
			|detail: &str| AnswerCheck::Changed(self.changed_answer(id, detail));
		let mut document_changed = false;
		let result = checked_write(self.workspace, &planned.plan, |fresh| {
			let inventory = self.answer_inventory(fresh, id)?;
			self.check_declaration(id, comparison, &inventory)?;
			let fresh_plan = attest(fresh, &inventory, request).map_err(|error| {
				let failure = Failure::mutate(self.workspace, &error);
				if matches!(error, MutateError::Backend(_)) {
					AnswerCheck::Failed(failure)
				} else {
					changed(&failure.message)
				}
			})?;
			if *planned != fresh_plan {
				// An on-file review writes the document, so a text edit can
				// change the plan as well as the text behind the question.
				self
					.check_document_text(id, &comparison.text)
					.map_err(AnswerCheck::DocumentChanged)?;
				if self.force
					&& planned.summary == fresh_plan.summary
					&& let (Some(before), Some(after)) = (
						on_file_read_hash(id, comparison, planned),
						on_file_read_hash(id, comparison, &fresh_plan),
					) && before != after
				{
					return Err(AnswerCheck::RestageDocument);
				}
				return Err(changed(
					"The declaration, sources or series completion inputs changed.",
				));
			}
			if !self.still_eligible(
				fresh,
				id,
				comparison,
				request.reread,
				eligibility,
			)? {
				return Err(changed("Eligibility for this batch changed."));
			}
			document_changed = self
				.check_document_text(id, &comparison.text)
				.map_err(AnswerCheck::DocumentChanged)?;
			Ok(())
		});
		result
			.map(|()| document_changed)
			.map_err(|error| match error {
				CheckedApplyError::Check(error) => error,
				CheckedApplyError::Apply(
					ApplyError::Stale { path, .. }
					| ApplyError::ChangedDuringVerification(path),
				) => {
					if matches!(&id.document, Identity::Local(document) if *document == path)
						&& let Err(current) = self.check_document_text(id, &comparison.text)
					{
						return AnswerCheck::DocumentChanged(current);
					}
					if self.force
						&& matches!(&id.document, Identity::Local(document) if *document == path)
						&& let Some(before) = on_file_read_hash(id, comparison, planned)
						&& let Ok(Some(current)) = document_text(self.workspace, id)
						&& before != BytesHash::of(&current)
					{
						return AnswerCheck::RestageDocument;
					}
					let target = self.workspace.display_path(&path);
					changed(&format!("{target} changed after the plan was made."))
				}
				CheckedApplyError::Apply(
					error @ (ApplyError::Unwritable { .. }
					| ApplyError::Unverifiable { .. }
					| ApplyError::WriteFailed { .. }
					| ApplyError::DeleteFailed { .. }),
				) => AnswerCheck::ItemFailed(Failure::apply(self.workspace, &error)),
				CheckedApplyError::Apply(error) => {
					AnswerCheck::Failed(Failure::apply(self.workspace, &error))
				}
			})
	}

	/// Checks the same batch admission rule that was used before planning.
	fn still_eligible(
		&self,
		snapshot: &WorkingTreeSnapshot<'_>,
		id: &DocumentId,
		comparison: &Comparison,
		reread: bool,
		eligibility: Eligibility,
	) -> Result<bool, AnswerCheck> {
		let include_later = match eligibility {
			Eligibility::Single => return Ok(true),
			Eligibility::LineBatch { include_later }
			| Eligibility::ScreenBatch { include_later } => include_later,
		};
		let state = State::evaluate(self.workspace, snapshot, &self.context, true)
			.map_err(AnswerCheck::Failed)?;
		state
			.validate_batch_item(self.workspace, id, &comparison.upstreams)
			.map_err(AnswerCheck::ItemFailed)?;
		let document = state.documents.get(id).map(AsRef::as_ref);
		if !include_later && !document.is_some_and(|document| document.due) {
			return Ok(false);
		}
		match eligibility {
			Eligibility::Single => Ok(true),
			Eligibility::LineBatch { .. } => Ok(self.line_eligible(&state, id)),
			Eligibility::ScreenBatch { .. } => {
				Ok(review::takes(document, &comparison.diff, reread))
			}
		}
	}

	fn line_eligible(&self, state: &State, id: &DocumentId) -> bool {
		state.documents.get(id).is_some_and(|document| {
			review::eligible(
				id,
				document.as_ref(),
				&self.selected,
				&self.answered,
				self.all,
			)
		})
	}

	/// Refreshes eligibility while deferring document and project errors.
	pub(super) fn refresh_batch(&mut self) -> Result<(), Failure> {
		self.reload(true, true)
	}

	/// Checks the deferred diagnostics that affect this item's eligibility.
	pub(super) fn check_batch_item(
		&self,
		id: &DocumentId,
		comparison: &Comparison,
	) -> Result<(), Failure> {
		self
			.state
			.validate_batch_item(self.workspace, id, &comparison.upstreams)
	}

	/// Reports any remaining diagnostic in the review scope.
	pub(super) fn deferred_batch_errors(
		&self,
	) -> impl Iterator<Item = Failure> + '_ {
		self.state.batch_errors(self.workspace, None)
	}

	/// Refreshes after a stale batch answer. If there is a diagnostic for
	/// this document, report its error and status. Other documents still
	/// get their own eligibility checks.
	pub(super) fn refresh_batch_refusal(
		&mut self,
		id: &DocumentId,
		comparison: &Comparison,
		detail: String,
	) -> Result<Failure, Failure> {
		self.refresh_batch().map_err(|mut failure| {
			failure.message = format!("{detail}\n{}", failure.message);
			failure
		})?;
		Ok(self.check_batch_item(id, comparison).err().unwrap_or_else(|| {
			let detail = if detail == CHANGED {
				"A source changed after the confirmation. The answer was not recorded.".to_owned()
			} else {
				detail
			};
			Failure::new(exit::SUCCESS, detail)
		}))
	}

	/// The answers recorded in this session that still stand, oldest first.
	pub(super) fn steps(&self) -> &[Step] {
		&self.steps
	}

	/// Makes one answer of every step from the `from`-th onwards, for an
	/// answer given to several documents at once: taking it back takes all
	/// of its reviews back. A file keeps what it held before the first of
	/// them and after the last. A file that changed between two of them was
	/// changed by another program, whose change restoring the first state
	/// would erase, so the answer can no longer be taken back.
	pub(super) fn join(&mut self, from: usize) {
		if self.steps.len() <= from + 1 {
			return;
		}
		let mut later = self.steps.split_off(from + 1);
		let Some(first) = self.steps.last_mut() else {
			return;
		};
		first.sources = None;
		for step in later.drain(..) {
			first.reviews.extend(step.reviews);
			first.restore.then(step.restore);
		}
	}

	/// Takes back the newest answer of the session: every file it wrote
	/// returns to what it held before, and the working tree is evaluated
	/// again. Nothing is restored unless each of those files is still
	/// exactly as the answer left it, which the write itself checks again.
	///
	/// # Errors
	///
	/// Fails when the working tree cannot be read, when the restoring write
	/// fails otherwise than on a changed file, or when the evaluation fails.
	pub(super) fn undo(&mut self) -> Result<Undone, Failure> {
		let Some(step) = self.steps.last() else {
			return Ok(Undone::Nothing);
		};
		if let Some(path) = step.restore.interleaved() {
			return Ok(Undone::Interleaved(self.workspace.display_path(path)));
		}
		let snapshot = self
			.workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(self.workspace, &error))?;
		let changed =
			|path: &RepoPath| Ok(Undone::Changed(self.workspace.display_path(path)));
		let plan = match step.restore.plan(&snapshot) {
			Ok(plan) => plan,
			Err(Unrestorable::Changed(path)) => return changed(&path),
			Err(Unrestorable::Backend(error)) => {
				return Err(Failure::backend_in(self.workspace, &error));
			}
		};
		match checked_write(self.workspace, &plan, |fresh| {
			let current = step.restore.plan(fresh)?;
			if let Some((original, _)) =
				plan
					.writes
					.iter()
					.zip(&current.writes)
					.find(|(original, current)| {
						original.precondition != current.precondition
					}) {
				return Err(Unrestorable::Changed(original.path.clone()));
			}
			Ok(())
		}) {
			Ok(()) => {}
			Err(
				CheckedApplyError::Apply(
					ApplyError::Stale { path, .. }
					| ApplyError::ChangedDuringVerification(path),
				)
				| CheckedApplyError::Check(Unrestorable::Changed(path)),
			) => return changed(&path),
			Err(CheckedApplyError::Check(Unrestorable::Backend(error))) => {
				return Err(Failure::backend_in(self.workspace, &error));
			}
			Err(CheckedApplyError::Apply(error)) => {
				return Err(Failure::apply(self.workspace, &error));
			}
		}
		let Some(step) = self.steps.pop() else {
			return Ok(Undone::Nothing);
		};
		let standing = self.recorded.len().saturating_sub(step.reviews.len());
		self.recorded.truncate(standing);
		self.finished = self.finished.saturating_sub(step.reviews.len());
		for (id, _) in &step.reviews {
			self.answered.remove(id);
		}
		self.reload(false, false)?;
		Ok(Undone::Withdrawn(step.reviews))
	}

	/// Evaluates again after a written review. A review of the whole
	/// document that leaves it needing review, as when it waits on an
	/// upstream document, is remembered so that it is not presented again
	/// until its evidence changes. What is remembered is the sources as
	/// `compared` bound them, not as this evaluation reads them, so a source
	/// changed after the write, even before this evaluation, presents the
	/// document again. A review of picked sources alone leaves it in the
	/// queue, since another source may still need review.
	pub(super) fn settle(
		&mut self,
		id: &DocumentId,
		compared: &DocumentDiff,
		selection: &Selection,
		eligibility: Eligibility,
	) -> Result<(), Failure> {
		self.reload(true, eligibility.is_batch())?;
		if !matches!(selection, Selection::All) {
			return Ok(());
		}
		if let Some(document) = self.state.documents.get(id)
			&& document.pending
		{
			self.answered.insert(
				id.clone(),
				Checkpoint::reviewed(document, &compared.expectations),
			);
		}
		Ok(())
	}

	/// Records one approved comparison for the line mode. A changed input
	/// refuses this answer and refreshes the queue.
	fn record(
		&mut self,
		id: &DocumentId,
		compared: &Comparison,
		reread: bool,
		ui: &mut impl Interface,
	) -> Result<bool, Failure> {
		match self.write(id, compared, reread, Eligibility::Single)? {
			Written::Unchanged => {
				self.settle(
					id,
					&compared.diff,
					&Selection::All,
					Eligibility::Single,
				)?;
				ui.message(&self.unchanged_notice(id));
				Ok(true)
			}
			Written::DocumentChanged(_) => {
				ui.message(&self.document_changed_notice(id));
				self.refresh_refused_answer(id)?;
				Ok(false)
			}
			Written::Changed(message) => {
				self.refresh_refused_answer(id)?;
				ui.message(&message);
				Ok(false)
			}
			Written::Recorded {
				reread,
				document_changed,
			} => {
				self.announce_recorded(id, compared, reread, document_changed, ui);
				self.settle(
					id,
					&compared.diff,
					&Selection::All,
					Eligibility::Single,
				)?;
				Ok(true)
			}
			Written::Refused(failure) => {
				ui.message(&self.unrecorded_notice(id, &failure));
				self.refresh_refused_answer(id)?;
				Ok(false)
			}
			Written::ItemFailed(failure) => Err(failure),
		}
	}

	/// Names the document whose review could not be recorded, and why.
	pub(super) fn unrecorded_notice(
		&self,
		id: &DocumentId,
		failure: &Failure,
	) -> String {
		format!(
			"{} was not recorded: {}",
			id.display(self.workspace),
			failure.message
		)
	}

	fn document_changed_notice(&self, id: &DocumentId) -> String {
		format!(
			"{} changed after the question was asked. The answer was not recorded. Answer again, or restart with `review --plain --force` to record despite changes to the document text.",
			id.display(self.workspace)
		)
	}

	fn announce_recorded(
		&self,
		id: &DocumentId,
		compared: &Comparison,
		reread: bool,
		document_changed: bool,
		ui: &mut impl Interface,
	) {
		if document_changed {
			ui.message(&format!(
				"{} changed after the question was asked. Recording anyway because of `--force`.",
				id.display(self.workspace)
			));
		}
		ui.message(&self.recorded_notice(&compared.diff, reread));
	}

	/// A pending document can be waiting solely on an upstream review.
	pub(super) fn unchanged_notice(&self, id: &DocumentId) -> String {
		let name = id.display(self.workspace);
		let mut notice = format!("No new review to record for {name}.");
		if let Some(document) = self.state.documents.get(id)
			&& !document.stamp.upstreams.is_empty()
		{
			let upstreams = document
				.stamp
				.upstreams
				.iter()
				.map(|path| self.workspace.display_path(path))
				.collect::<Vec<_>>()
				.join(", ");
			let _ = write!(notice, " Waiting for review of {upstreams}.");
		}
		notice
	}

	/// The sentence that reports a written review.
	pub(super) fn recorded_notice(
		&self,
		compared: &DocumentDiff,
		reread: bool,
	) -> String {
		format!(
			"Recorded {}{}.",
			self.workspace.display_document(&compared.document),
			if reread { " (reread)" } else { "" }
		)
	}

	/// The comparison of every document in the evaluated queue, with every
	/// source expectation frozen. `shown` is reused for the document on display.
	pub(super) fn comparisons(
		&self,
		queue: &[DocumentId],
		shown: Option<(&DocumentId, &Comparison)>,
	) -> Result<Vec<(DocumentId, Comparison)>, Failure> {
		queue
			.iter()
			.map(|id| {
				let compared = match shown {
					Some((current, compared)) if current == id => compared.clone(),
					_ => self.compare_evaluated(id)?,
				};
				Ok((id.clone(), compared))
			})
			.collect()
	}

	/// Which comparisons the reviewer has not seen in their current form.
	pub(super) fn unseen_documents(
		&self,
		comparisons: &[(DocumentId, Comparison)],
	) -> BTreeSet<DocumentId> {
		comparisons
			.iter()
			.filter(|(id, compared)| !self.has_seen(id, compared))
			.map(|(id, _)| id.clone())
			.collect()
	}

	/// Whether the comparison was shown and its local text is still current.
	/// The confirmation retains the original evidence for the eventual write.
	pub(super) fn has_seen(
		&self,
		id: &DocumentId,
		compared: &Comparison,
	) -> bool {
		self.seen.get(id) == Some(&Seen::of(compared))
			&& compared.text == document_text(self.workspace, id)
	}

	/// Refreshes the queue before confirmation so documents that have left it
	/// are excluded. Every source expectation is frozen before confirmation;
	/// cascades outside this batch and changed comparisons return for
	/// individual prompts.
	/// The confirmation records the due documents by default, offers to
	/// include those not due yet, which the queue holds with `--all`, and
	/// asks whether to include those that can only be recorded by a reread,
	/// which are then each recorded as reread.
	fn all(
		&mut self,
		current: &DocumentId,
		shown: &Comparison,
		ui: &mut impl Interface,
		retry: &mut Option<DocumentId>,
	) -> Result<bool, Failure> {
		self.refresh()?;
		let queue = self.queue()?;
		if queue.is_empty() {
			return Ok(true);
		}

		let batch = self.batch(self.comparisons(&queue, Some((current, shown)))?);
		let (comparisons, later) = match ui.confirm_all(&batch)? {
			None => return Ok(false),
			Some(Bulk::Leave) => return Ok(true),
			Some(Bulk::Record { later, rereads }) => {
				(batch.chosen(later, rereads), later)
			}
		};
		self.record_line_batch(&comparisons, later, ui, retry)?;
		Ok(true)
	}

	/// Attempts each confirmed item, retaining successful reviews and
	/// reporting failures after the remaining eligible items have run. The
	/// first document that was refused, or whose evidence changed, is the next
	/// one asked about, unless a failure ends the session.
	fn record_line_batch(
		&mut self,
		comparisons: &[(DocumentId, Comparison, bool)],
		include_later: bool,
		ui: &mut impl Interface,
		retry: &mut Option<DocumentId>,
	) -> Result<(), Failure> {
		let from_step = self.steps.len();
		let first_recorded = self.recorded.len();
		let mut problems = BatchProblems::default();
		let mut not_attempted = Vec::new();
		let mut stopped = false;
		for (index, (id, compared, reread)) in comparisons.iter().enumerate() {
			let before = self.recorded.len();
			let name = id.display(self.workspace);
			match self.record_line_item(id, compared, *reread, include_later, ui) {
				Ok(LineBatchItem::Finished) => {}
				Ok(LineBatchItem::Skipped) => not_attempted.push(id),
				Ok(LineBatchItem::Refused(failure)) => {
					retry.get_or_insert_with(|| id.clone());
					problems
						.add_refused(&format!("Failed while reviewing {name}"), &failure);
				}
				Ok(LineBatchItem::Failed(failure)) => {
					if failure.code == exit::SUCCESS {
						retry.get_or_insert_with(|| id.clone());
					}
					problems.add(&format!("Failed while reviewing {name}"), &failure);
				}
				Err(failure) => {
					let stage = if self.recorded.len() > before {
						format!("Failed to refresh after recording {name}")
					} else {
						format!("Failed while reviewing {name}")
					};
					problems.add(&stage, &failure);
					not_attempted
						.extend(comparisons[index + 1..].iter().map(|(id, _, _)| id));
					stopped = true;
					break;
				}
			}
		}
		self.join(from_step);
		if !stopped {
			problems.add_deferred(self.deferred_batch_errors());
		}
		if !problems.is_empty() {
			let summary =
				self.batch_summary(&problems, first_recorded, &not_attempted, stopped);
			if problems.ends_session() {
				return Err(problems.failure(summary));
			}
			ui.message(&summary);
		}
		Ok(())
	}

	fn record_line_item(
		&mut self,
		id: &DocumentId,
		compared: &Comparison,
		reread: bool,
		include_later: bool,
		ui: &mut impl Interface,
	) -> Result<LineBatchItem, Failure> {
		if let Err(failure) = self.check_batch_item(id, compared) {
			return Ok(LineBatchItem::Failed(failure));
		}
		if self.state.tracked.contains(id) && !self.line_eligible(&self.state, id) {
			return Ok(LineBatchItem::Skipped);
		}
		let eligibility = Eligibility::LineBatch { include_later };
		let detail = match self.write(id, compared, reread, eligibility)? {
			Written::Unchanged => {
				self.settle(id, &compared.diff, &Selection::All, eligibility)?;
				ui.message(&self.unchanged_notice(id));
				return Ok(LineBatchItem::Finished);
			}
			Written::Recorded {
				reread,
				document_changed,
			} => {
				self.announce_recorded(id, compared, reread, document_changed, ui);
				self.settle(id, &compared.diff, &Selection::All, eligibility)?;
				return Ok(LineBatchItem::Finished);
			}
			Written::Refused(failure) => {
				self.refresh_batch()?;
				return Ok(LineBatchItem::Refused(failure));
			}
			Written::ItemFailed(failure) => {
				return Ok(LineBatchItem::Failed(failure));
			}
			Written::DocumentChanged(_) => self.document_changed_notice(id),
			Written::Changed(detail) => detail,
		};
		let failure = self.refresh_batch_refusal(id, compared, detail)?;
		Ok(LineBatchItem::Failed(failure))
	}

	/// Accounts for every partially applied batch even if the tree cannot be read.
	fn batch_summary(
		&self,
		problems: &BatchProblems,
		first_recorded: usize,
		not_attempted: &[&DocumentId],
		stopped: bool,
	) -> String {
		let recorded = batch_names(self.recorded[first_recorded..].iter().map(
			|(id, reread)| {
				let name = id.display(self.workspace);
				if *reread {
					format!("{name} (reread)")
				} else {
					name
				}
			},
		));
		let remaining =
			batch_names(not_attempted.iter().map(|id| id.display(self.workspace)));
		let title = if stopped {
			"Review batch stopped."
		} else {
			"Review batch finished with failures."
		};
		format!(
			"{title}\n  Recorded in this batch:{recorded}\n  {}\n  Not attempted:{remaining}",
			problems.details("\n  ")
		)
	}

	/// Ends the session: shows at once the part of the closing that the
	/// session itself knows, then evaluates the working tree a final time and
	/// shows what remains, so that a change made outside the session, such as
	/// an edit that makes other documents stale, is reported.
	///
	/// # Errors
	///
	/// Fails when the final evaluation fails; the first part is shown then,
	/// and the error names the answers that could not be recorded. Fails after
	/// both parts when an answer could not be recorded and no later answer
	/// recorded what it covered.
	pub(super) fn finish(
		&mut self,
		mut show: impl FnMut(&Closing, Part),
	) -> Result<(), Failure> {
		show(&self.closing(), Part::Known);
		self
			.refresh()
			.map_err(|failure| self.with_unrecorded(failure))?;
		show(&self.closing(), Part::Evaluated);
		self.unrecorded_failure().map_or(Ok(()), Err)
	}

	/// Adds the answers that could not be recorded to `failure`, the error
	/// that ends the session, whose exit code stands.
	pub(super) fn with_unrecorded(&self, mut failure: Failure) -> Failure {
		if let Some(unrecorded) = self.unrecorded_failure() {
			let _ = write!(failure.message, "\n{}", unrecorded.message);
		}
		failure
	}

	/// The answers that could not be recorded, with the first one's exit
	/// code, or `None` when there are none.
	fn unrecorded_failure(&self) -> Option<Failure> {
		let first = self.unrecorded.first()?;
		let count =
			describe::count(self.unrecorded.len(), "answer was", "answers were");
		let mut message = format!("{count} not recorded:");
		for answer in &self.unrecorded {
			let name = answer.id.display(self.workspace);
			let _ = write!(message, "\n  - {name}: {}", answer.reason);
		}
		Some(Failure::new(first.code, message))
	}

	/// What the session did and what remains, from the latest evaluation,
	/// including documents outside an explicit selection.
	pub(super) fn closing(&self) -> Closing {
		Closing {
			reviewer: self.reviewer.clone(),
			recorded: self
				.recorded
				.iter()
				.map(|(id, reread)| (id.display(self.workspace), *reread))
				.collect(),
			remaining: self
				.state
				.documents
				.iter()
				.filter(|(_, document)| document.pending)
				.map(|(id, document)| {
					let mut line =
						format!("{}: {}", id.display(self.workspace), document.facts);
					if !self.initial.contains(id) {
						line.push_str("; started needing review during this session");
					}
					if !self.selected.is_empty() && !self.selected.contains(id) {
						line.push_str("; outside the selected documents");
					}
					line
				})
				.collect(),
			seconds: self.started.elapsed().as_secs(),
			check: format!("{} check", self.workspace.command_prefix()),
		}
	}
}

/// Returns the raw input hash only for a plan whose sole change rewrites
/// the existing document's frontmatter. Lockfile saves cannot be restaged.
fn on_file_read_hash(
	id: &DocumentId,
	comparison: &Comparison,
	planned: &Planned<AttestSummary>,
) -> Option<BytesHash> {
	let (Identity::Local(document), Placement::OnFile, [write], []) = (
		&id.document,
		&comparison.declaration.placement,
		planned.plan.writes.as_slice(),
		planned.plan.deletes.as_slice(),
	) else {
		return None;
	};
	if write.path != *document {
		return None;
	}
	write.precondition.read_hash()
}

/// Tests the comparison per source, including its baseline and the members
/// of each pattern. Flattened expectations alone lose overlapping members.
fn same_comparison(compared: &DocumentDiff, approved: &AttestSummary) -> bool {
	compared.sources.len() == approved.sources.len()
		&& compared
			.sources
			.iter()
			.zip(&approved.sources)
			.all(|(shown, planned)| {
				shown.declared == planned.declared
					&& shown.pattern == planned.pattern
					&& shown.entries.len() == planned.entries.len()
					&& shown.entries.iter().zip(&planned.entries).all(
						|(shown, planned)| {
							let previous = match &shown.baseline {
								Baseline::Unattested => None,
								Baseline::Unavailable { oid }
								| Baseline::Available { oid, .. } => Some(oid),
							};
							let current = match &shown.current {
								Current::Missing => None,
								Current::Present { oid, .. } => Some(oid),
							};
							shown.path == planned.path
								&& previous == planned.previous.as_ref()
								&& current == planned.recorded.as_ref()
						},
					)
			})
}

/// Lists each item on its own line, or says when the list is empty.
fn batch_names(mut names: impl Iterator<Item = String>) -> String {
	let Some(first) = names.next() else {
		return " none".to_owned();
	};
	let mut list = format!("\n    - {first}");
	for name in names {
		list.push_str("\n    - ");
		list.push_str(&name);
	}
	list
}

/// The refusal of a named document that no traversed project tracks as `id`.
/// A document of an outer or a sibling project may still be tracked there:
/// the refusal then names its declaration. Otherwise it is the refusal that
/// `diff` gives for the document.
fn untracked(
	workspace: &Workspace,
	state: &State,
	snapshot: &WorkingTreeSnapshot<'_>,
	id: &DocumentId,
) -> Failure {
	let loaded;
	let inventory = if let Some(inventory) = state.inventories.get(&id.project) {
		inventory
	} else {
		match load_project(workspace, snapshot, &id.project) {
			Ok((_, inventory)) => {
				loaded = inventory;
				&loaded
			}
			Err(failure) => return failure,
		}
	};

	let sites: Vec<_> = inventory
		.claims_of(id)
		.map(|claim| crate::workspace::location(workspace, &claim.location()))
		.collect();
	if sites.is_empty()
		&& let Err(error) = diff(
			snapshot,
			&workspace.repository,
			inventory,
			id,
			&Selection::All,
		) {
		return Failure::mutate(workspace, &error);
	}

	Failure::new(
		exit::REFUSED,
		format!(
			"`{}` is tracked in another project ({}). Run the command from that \
			 project",
			id.display(workspace),
			sites.join(", ")
		),
	)
}

/// Refuses a reviewer under whose name no review can be recorded, as
/// `attest` does. An unknown reviewer is accepted.
///
/// # Errors
///
/// Exit 2, with the reason, when the name cannot be recorded.
pub(super) fn check_reviewer(
	workspace: &Workspace,
	reviewer: Option<&str>,
) -> Result<(), Failure> {
	checked_reviewer(reviewer)
		.map(|_| ())
		.map_err(|error| Failure::mutate(workspace, &error))
}

/// Runs the session through `ui`, unless its reviewer cannot be recorded:
/// the line mode has no way to change the name. A final evaluation precedes
/// both an empty queue's completion and a quit summary; answers never stand in
/// for freshness. An error that ends the session before its closing names the
/// answers that could not be recorded: the reviews recorded before it were
/// reported as they were made.
pub(super) fn run(
	workspace: &Workspace,
	args: &ReviewArgs,
	ui: &mut impl Interface,
) -> Result<(), Failure> {
	let mut session = Session::new(workspace, args)?;
	check_reviewer(workspace, session.reviewer.as_deref())?;
	let starting = session.queue()?;
	if !starting.is_empty() {
		ui.open(&session.opening(&starting));
	}
	for project in &session.state.fallbacks {
		ui.message(&format!("Project {} does not declare context `{}`; ordering its documents by its own `default`.", workspace.display_path(project), args.context));
	}

	if let Err(failure) = ask(&mut session, ui) {
		return Err(session.with_unrecorded(failure));
	}
	session.finish(|closing, part| ui.close(closing, part))
}

/// Asks about each document of the queue until none is left or the reviewer
/// quits, recording each answer as it is given.
fn ask(
	session: &mut Session<'_>,
	ui: &mut impl Interface,
) -> Result<(), Failure> {
	let workspace = session.workspace;
	let mut retry = None;
	let mut previews = BTreeMap::new();
	'session: loop {
		let mut queue = session.queue()?;
		if queue.is_empty() {
			session.refresh()?;
			queue = session.queue()?;
		}
		let Some(id) = retry
			.take()
			.filter(|id| queue.contains(id))
			.or_else(|| queue.first().cloned())
		else {
			break;
		};
		let view = View {
			project: id.project.clone(),
			compared: session.compare(&id)?,
			position: session.finished + 1,
			total: session.finished + queue.len(),
			reason: session.reasons.get(&id).cloned(),
			facts: session.state.documents[&id].facts.clone(),
			outcome: session.state.documents[&id].outcome(),
			rereads: session.state.documents[&id].reread.is_due(),
		};
		session.see(&id, &view.compared);
		let shared = session.by_source.then(|| super::render::Shared {
			groups: super::by_source::groups(&session.state, &queue),
			queue: &queue,
			current: &id,
			previews: &mut previews,
		});
		ui.show(workspace, &view, shared);
		loop {
			match ui.answer()? {
				None | Some(Answer::Quit) => break 'session,
				Some(Answer::Diff) => {
					if let Err(error) = ui.full_diff(workspace, &view.compared.diff) {
						ui.message(&error.message);
					}
				}
				Some(Answer::Edit) => {
					if let Err(error) = ui.edit(workspace, &id) {
						ui.message(&error.message);
					}
					session.refresh()?;
					retry = Some(id.clone());
					break;
				}
				Some(Answer::Next) => {
					session.finished += 1;
					session.refresh()?;
					// `n` leaves the state at the answer, including any edit made
					// while its prompt was open. Only a later source change retries.
					if let Some(document) = session.state.documents.get(&id) {
						session
							.answered
							.insert(id.clone(), Checkpoint::Skipped(document.stamp.clone()));
					}
					break;
				}
				Some(answer @ (Answer::Yes | Answer::Reread)) => {
					// These variants share the expectation-bound write path.
					let reread = answer == Answer::Reread
						|| session.yes_rereads(&id, &view.compared.diff);
					if !session.record(&id, &view.compared, reread, ui)? {
						retry = Some(id.clone());
					}
					break;
				}
				Some(Answer::All) => {
					if !session.all(&id, &view.compared, ui, &mut retry)? {
						break 'session;
					}
					break;
				}
			}
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use std::io;

	use serde_json::json;

	use super::super::tests::support::Repo;
	use super::*;
	use crate::commands::apply::tests::save_before_commit_check;

	#[test]
	fn an_answer_detects_a_document_edit_after_staging() {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		let original = repo.read("source-sentry.lock");
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut session = Session::new(&workspace, &args).unwrap();
		let id = session.queue().unwrap().remove(0);
		let compared = session.compare(&id).unwrap();
		let document = repo.directory.path().join("docs/a.md");
		save_before_commit_check(move || {
			std::fs::write(document, "# Saved while staging\n").unwrap();
		});

		assert!(matches!(
			session
				.write(&id, &compared, true, Eligibility::Single)
				.unwrap(),
			Written::DocumentChanged(_)
		));
		assert!(session.steps().is_empty());
		assert_eq!(repo.read("source-sentry.lock"), original);
	}

	#[test]
	fn an_answer_refreshes_if_its_source_changes_after_staging() {
		let repo =
			Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
		let original = repo.read("source-sentry.lock");
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut session = Session::new(&workspace, &args).unwrap();
		let id = session.queue().unwrap().remove(0);
		let compared = session.compare(&id).unwrap();
		let source = repo.directory.path().join("src/a.rs");
		save_before_commit_check(move || {
			std::fs::write(source, "saved\n").unwrap();
		});

		let outcome = session
			.write(&id, &compared, false, Eligibility::Single)
			.unwrap();
		let Written::Changed(message) = outcome else {
			panic!("the answer was recorded")
		};
		assert!(message.contains("src/a.rs"), "{message}");
		assert!(session.steps().is_empty());
		assert_eq!(repo.read("source-sentry.lock"), original);
		assert_ne!(
			session.compare(&id).unwrap().diff.expectations,
			compared.diff.expectations
		);
	}

	#[test]
	fn a_due_only_batch_refuses_a_document_that_can_now_wait() {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		repo.write("docs/source-sentry.yaml", "schedule:\n  grace: 0\n");
		repo.git(&["add", "docs/source-sentry.yaml"]);
		let original = repo.read("source-sentry.lock");
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut session = Session::new(&workspace, &args).unwrap();
		let id = session.queue().unwrap().remove(0);
		let compared = session.compare(&id).unwrap();
		let config = repo.directory.path().join("docs/source-sentry.yaml");
		save_before_commit_check(move || {
			std::fs::write(config, "schedule:\n  grace: 3650\n").unwrap();
		});

		let outcome = session
			.write(
				&id,
				&compared,
				true,
				Eligibility::LineBatch {
					include_later: false,
				},
			)
			.unwrap();
		assert!(
			matches!(outcome, Written::Changed(message) if message.contains("Eligibility for this batch changed"))
		);
		session.refresh_refused_answer(&id).unwrap();
		assert_eq!(session.queue().unwrap(), [] as [DocumentId; 0]);
		assert_eq!(repo.read("source-sentry.lock"), original);
	}

	#[test]
	fn undo_refuses_if_attributes_change_the_canonical_target_after_staging() {
		let repo = Repo::new(json!({"docs/a.md": {"owners": ["$Id: expanded $"]}}));
		repo.write(".gitattributes", "# no conversions\n");
		repo.git(&["add", ".gitattributes"]);
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let mut session = Session::new(&workspace, &args).unwrap();
		let id = session.queue().unwrap().remove(0);
		let compared = session.compare(&id).unwrap();
		assert!(matches!(
			session
				.write(&id, &compared, true, Eligibility::Single)
				.unwrap(),
			Written::Recorded { reread: true, .. }
		));
		let recorded = repo.read("source-sentry.lock");
		let attributes = repo.directory.path().join(".gitattributes");
		save_before_commit_check(move || {
			std::fs::write(attributes, "source-sentry.lock ident\n").unwrap();
		});

		assert!(
			matches!(session.undo().unwrap(), Undone::Changed(path) if path == "source-sentry.lock")
		);
		assert_eq!(session.steps().len(), 1);
		assert_eq!(repo.read("source-sentry.lock"), recorded);
	}

	#[test]
	fn a_failed_batch_rollback_reports_the_outcome_as_uncertain() {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		let (workspace, args) = (repo.workspace(), repo.args(&[]));
		let session = Session::new(&workspace, &args).unwrap();
		let error = ApplyError::RollbackFailed {
			path: RepoPath::new("source-sentry.lock").unwrap(),
			source: io::Error::other("write interrupted"),
			unrestored: vec![RepoPath::new("docs/a.md").unwrap()],
			changed: Vec::new(),
		};
		let failure = Failure::apply(&workspace, &error);
		let mut problems = BatchProblems::default();
		problems.add("Failed while reviewing docs/a.md", &failure);
		let failure =
			problems.failure(session.batch_summary(&problems, 0, &[], true));

		assert_eq!(failure.code, exit::OPERATIONAL);
		assert!(failure.message.contains("Recorded in this batch: none"));
		assert!(
			failure
				.message
				.contains("Failed while reviewing docs/a.md (outcome uncertain):")
		);
		assert!(failure.message.contains("cannot restore docs/a.md"));
		assert!(failure.message.contains("write interrupted"));
		assert!(failure.message.ends_with("Not attempted: none"));
	}
}
