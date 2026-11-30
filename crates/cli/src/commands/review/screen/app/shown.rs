//! The document on display, as the evaluation and the comparison read it.

use std::fs;
use std::rc::Rc;

use source_sentry_core::evaluate::SourceState as State;
use source_sentry_core::model::{
	Declaration, DocumentId, ObjectId, Outcome, RepoPath,
};
use source_sentry_core::mutate::DocumentDiff;

use super::super::super::changes::{self, Entry};
use super::super::super::state::{
	Document, Key as Id, Named as _, Stamp, State as Evaluated,
};
use super::App;
use crate::workspace::Workspace;

/// The document on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Shown {
	/// The document.
	pub(in super::super) id: Id,
	/// Its name, relative to the current directory.
	pub(in super::super) name: String,
	/// Why it joined or returned during the session.
	pub(in super::super) reason: Option<String>,
	/// Its declaration in the evaluation it was read under, with every
	/// source's baseline and review.
	pub(in super::super) record: Option<Declaration>,
	/// Its lines, or why they cannot be shown.
	pub(in super::super) text: Result<Vec<String>, String>,
	/// What the evaluation and the comparison made of it.
	pub(in super::super) reading: Reading,
}

/// What the evaluation and the comparison made of the document on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum Reading {
	/// A sealed record: it can be read, but is neither evaluated nor
	/// compared, and takes no answer.
	Sealed,
	/// A live document that could not be compared, so it cannot be
	/// recorded either.
	Failed {
		/// What the evaluation said of it.
		live: Live,
		/// Why it could not be compared.
		failure: String,
	},
	/// A live document and the comparison that an answer approves.
	Compared {
		/// What the evaluation said of it.
		live: Live,
		/// Its comparison.
		compared: Compared,
	},
}

/// What the evaluation said of a live document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Live {
	/// Its outcome.
	pub(in super::super) outcome: Outcome,
	/// Its facts.
	pub(in super::super) facts: String,
	/// Whether it needs review.
	pub(in super::super) pending: bool,
	/// The evidence of the evaluation it was read under, which tells whether
	/// a later evaluation leaves it as it is.
	pub(in super::super) stamp: Stamp,
	/// Each source file as that evaluation reported it: its baseline, its
	/// current oid and how the two compare.
	pub(in super::super) reports: Vec<Report>,
	/// The upstream documents that still need review.
	pub(in super::super) upstreams: Vec<String>,
}

/// The comparison of a live document, and its changed files as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Compared {
	/// The comparison that an answer approves.
	pub(in super::super) diff: DocumentDiff,
	/// Its changed files, in the order of the sources that declare them.
	pub(in super::super) files: Vec<File>,
	/// How many files its sources hold, changed or not.
	pub(in super::super) total: usize,
	/// When a source was last reviewed, and by whom.
	pub(in super::super) reviewed: Option<String>,
}

/// A changed file of the document on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct File {
	/// The file and its changes.
	pub(in super::super) entry: Entry,
	/// The place of its source among those the document declares. The files
	/// of a pattern share one source.
	pub(in super::super) owner: usize,
}

impl Compared {
	/// The changed files of `diff`, with how many files it holds and when a
	/// source was last reviewed.
	fn of(workspace: &Workspace, diff: DocumentDiff) -> Self {
		let mut files = Vec::new();
		let mut total = 0;
		for (owner, source) in diff.sources.iter().enumerate() {
			total += source.entries.len();
			for entry in source.entries.iter().filter(|entry| entry.is_changed()) {
				files.push(File {
					entry: changes::entry(workspace, entry),
					owner,
				});
			}
		}

		let reviewed = diff
			.sources
			.iter()
			.filter_map(|source| source.reviewed.as_ref())
			.max_by_key(|review| review.at)
			.map(|review| {
				format!(
					"{} by {}",
					review.at.strftime("%Y-%m-%d %H:%M"),
					review.by.as_deref().unwrap_or("nobody named")
				)
			});
		Self {
			diff,
			files,
			total,
			reviewed,
		}
	}
}

impl Shown {
	/// What the evaluation said of it, unless it is a sealed record.
	pub(in super::super) fn live(&self) -> Option<&Live> {
		match &self.reading {
			Reading::Sealed => None,
			Reading::Failed { live, .. } | Reading::Compared { live, .. } => {
				Some(live)
			}
		}
	}

	/// What the evaluation said of it, to change in a test.
	#[cfg(test)]
	pub(in super::super) fn live_mut(&mut self) -> Option<&mut Live> {
		match &mut self.reading {
			Reading::Sealed => None,
			Reading::Failed { live, .. } | Reading::Compared { live, .. } => {
				Some(live)
			}
		}
	}

	/// Its comparison and changed files, to change in a test.
	#[cfg(test)]
	pub(in super::super) fn compared_mut(&mut self) -> Option<&mut Compared> {
		match &mut self.reading {
			Reading::Compared { compared, .. } => Some(compared),
			Reading::Sealed | Reading::Failed { .. } => None,
		}
	}

	/// Whether it is a sealed record.
	pub(in super::super) fn is_sealed(&self) -> bool {
		self.reading == Reading::Sealed
	}

	/// Its comparison and changed files, when it could be compared.
	pub(in super::super) fn compared(&self) -> Option<&Compared> {
		match &self.reading {
			Reading::Compared { compared, .. } => Some(compared),
			Reading::Sealed | Reading::Failed { .. } => None,
		}
	}

	/// The comparison that an answer approves, when it could be compared.
	pub(in super::super) fn diff(&self) -> Option<&DocumentDiff> {
		self.compared().map(|compared| &compared.diff)
	}

	/// Why it could not be compared, if it could not.
	pub(in super::super) fn failure(&self) -> Option<&str> {
		match &self.reading {
			Reading::Failed { failure, .. } => Some(failure),
			Reading::Sealed | Reading::Compared { .. } => None,
		}
	}

	/// Its outcome, unless it is a sealed record.
	pub(in super::super) fn outcome(&self) -> Option<Outcome> {
		self.live().map(|live| live.outcome)
	}

	/// Its facts; a sealed record's say that it is sealed.
	pub(in super::super) fn facts(&self) -> &str {
		self.live().map_or("sealed", |live| &live.facts)
	}

	/// Whether it needs review.
	pub(in super::super) fn pending(&self) -> bool {
		self.live().is_some_and(|live| live.pending)
	}

	/// The upstream documents that still need review.
	pub(in super::super) fn upstreams(&self) -> &[String] {
		self.live().map_or(&[], |live| &live.upstreams)
	}

	/// Its changed files; none when it could not be compared.
	pub(in super::super) fn files(&self) -> &[File] {
		self.compared().map_or(&[], |compared| &compared.files)
	}

	/// For each changed file, the place of its source among those the
	/// document declares.
	pub(in super::super) fn owners(&self) -> Vec<usize> {
		self.files().iter().map(|file| file.owner).collect()
	}

	/// How many files its sources hold, changed or not.
	pub(in super::super) fn total(&self) -> usize {
		self.compared().map_or(0, |compared| compared.total)
	}

	/// When a source was last reviewed, and by whom.
	pub(in super::super) fn reviewed(&self) -> Option<&str> {
		self.compared()?.reviewed.as_deref()
	}
}

/// What an evaluation reports of one source file, apart from its clock,
/// which the screen always reads from the latest evaluation: its path, the
/// oid it was attested at, its current oid, and how the two compare.
pub(in super::super) type Report =
	(RepoPath, Option<ObjectId>, Option<ObjectId>, State);

/// What the evaluation reports of each source file of `document`; see
/// [`Report`].
pub(super) fn reports(document: &Document) -> Vec<Report> {
	document
		.reports
		.iter()
		.map(|report| {
			(
				report.path.clone(),
				report.attested.clone(),
				report.current.clone(),
				report.state,
			)
		})
		.collect()
}

/// The declaration of `id` in an evaluation's inventory.
pub(super) fn declaration<'s>(
	state: &'s Evaluated,
	id: &Id,
) -> Option<&'s Declaration> {
	state
		.inventories
		.get(&id.project)?
		.claims
		.iter()
		.find(|claim| claim.document == id.document)
		.map(|claim| &claim.declaration)
}

/// A document's lines as the pane shows them, or why they cannot be shown.
pub(super) fn text(
	workspace: &Workspace,
	id: &Id,
) -> Result<Vec<String>, String> {
	match &id.document {
		DocumentId::Local(path) => fs::read_to_string(workspace.file(path))
			.map(|text| text.lines().map(changes::expand_tabs).collect())
			.map_err(|error| format!("The document cannot be read: {error}.")),
		DocumentId::Remote(_) => {
			Err("A remote document is read in its source application.".to_owned())
		}
	}
}

impl App<'_> {
	/// The loaded document, read once per evaluation.
	pub(super) fn cached(&mut self, id: &Id) -> Rc<Shown> {
		if let Some(shown) = self.cache.get(id) {
			return Rc::clone(shown);
		}
		let shown = Rc::new(self.read(id));
		self.cache.insert(id.clone(), Rc::clone(&shown));
		shown
	}

	/// Loads a document: its comparison, its changed files and its text.
	pub(super) fn read(&self, id: &Id) -> Shown {
		let workspace = self.workspace();
		let mut shown = Shown {
			id: id.clone(),
			name: id.display(workspace),
			reason: self.session.reasons.get(id).cloned(),
			record: declaration(&self.session.state, id).cloned(),
			text: text(workspace, id),
			reading: Reading::Sealed,
		};
		let Some(document) = self.session.state.documents.get(id) else {
			return shown;
		};

		let live = Live {
			outcome: document.outcome(),
			facts: document.facts.clone(),
			pending: document.pending,
			stamp: document.stamp.clone(),
			reports: reports(document),
			upstreams: document
				.stamp
				.upstreams
				.iter()
				.map(|path| workspace.display_path(path))
				.collect(),
		};
		shown.reading = match self.session.compare_evaluated(id) {
			Ok(diff) => Reading::Compared {
				live,
				compared: Compared::of(workspace, diff),
			},
			Err(failure) => Reading::Failed {
				live,
				failure: failure.message,
			},
		};
		shown
	}
}
