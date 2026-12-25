//! The document on display, as the evaluation and the comparison read it.

use std::rc::Rc;

use source_sentry_core::claims::Claim;
use source_sentry_core::evaluate::SourceState as State;
use source_sentry_core::model::{ObjectId, Outcome, RepoPath, Review};

use super::super::super::by_source::Change;
use super::super::super::changes::{self, Entry};
use super::super::super::session::{
	ComparedDeclaration, Comparison, DocumentText, document_text,
};
use super::super::super::state::{
	Document, Key as Id, Named as _, Stamp, State as Evaluated,
};
use super::App;
use super::browser::Browser;
use crate::describe;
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
	/// Its declaration and placement in the evaluation it was read under.
	record: Option<ComparedDeclaration>,
	text_bytes: DocumentText,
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
	pub(in super::super) comparison: Comparison,
	/// Its changed files, in the order of the sources that declare them.
	pub(in super::super) files: Vec<File>,
	/// How many files its sources hold, changed or not.
	pub(in super::super) total: usize,
	/// When a source was last reviewed, and by whom.
	pub(in super::super) reviewed: Option<Review>,
}

/// A changed file of the document on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct File {
	/// The file and its changes.
	pub(in super::super) entry: Rc<Entry>,
	/// Its full identity when following changes across documents.
	pub(super) change: Option<Change>,
	/// The place of its source among those the document declares. The files
	/// of a pattern share one source.
	pub(in super::super) owner: usize,
}

impl Compared {
	/// The changed files of `diff`, with how many files it holds and when a
	/// source was last reviewed.
	fn of(
		workspace: &Workspace,
		comparison: Comparison,
		mut browser: Option<&mut Browser>,
	) -> Self {
		let mut files = Vec::new();
		let mut total = 0;
		for (owner, source) in comparison.diff.sources.iter().enumerate() {
			total += source.entries.len();
			for entry in source.entries.iter().filter(|entry| entry.is_changed()) {
				let (entry, change) = if let Some(browser) = &mut browser {
					let change = Change::of(entry);
					(browser.entry(workspace, &change, entry), Some(change))
				} else {
					(Rc::new(changes::entry(workspace, entry)), None)
				};
				files.push(File {
					entry,
					change,
					owner,
				});
			}
		}

		let reviewed = comparison
			.diff
			.sources
			.iter()
			.filter_map(|source| source.reviewed.as_ref())
			.max_by_key(|review| review.at)
			.cloned();
		Self {
			comparison,
			files,
			total,
			reviewed,
		}
	}
}

impl Shown {
	/// Whether the text available for this question is still current.
	pub(super) fn text_is_current(&self, workspace: &Workspace) -> bool {
		self.text_bytes == document_text(workspace, &self.id)
	}

	/// Whether the latest evaluation saw the same declaration and placement.
	pub(super) fn declaration_is_current(&self, state: &Evaluated) -> bool {
		match (&self.record, claim(state, &self.id)) {
			(Some(record), Some(claim)) => record.matches(claim),
			(None, None) => true,
			_ => false,
		}
	}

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
	pub(in super::super) fn comparison(&self) -> Option<&Comparison> {
		self.compared().map(|compared| &compared.comparison)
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

	/// Whether it declares a source, even a pattern that matches no file.
	pub(in super::super) fn has_sources(&self) -> bool {
		self
			.comparison()
			.is_some_and(|compared| !compared.diff.sources.is_empty())
	}

	/// Whether it declares a pattern that no review can be recorded for; see
	/// [`changes::is_unmatched`].
	pub(in super::super) fn has_unmatched_pattern(&self) -> bool {
		self.comparison().is_some_and(|compared| {
			compared.diff.sources.iter().any(changes::is_unmatched)
		})
	}

	/// When a source was last reviewed, and by whom.
	pub(in super::super) fn reviewed(&self) -> Option<&Review> {
		self.compared()?.reviewed.as_ref()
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

/// The claim of `id` in an evaluation's inventory.
fn claim<'s>(state: &'s Evaluated, id: &Id) -> Option<&'s Claim> {
	state
		.inventories
		.get(&id.project)?
		.claims
		.iter()
		.find(|claim| claim.document == id.document)
}

/// A document's lines as the pane shows them, or why they cannot be shown.
fn text_lines(text: &DocumentText) -> Result<Vec<String>, String> {
	match text {
		Ok(Some(bytes)) => std::str::from_utf8(bytes)
			.map(|text| text.lines().map(changes::expand_tabs).collect())
			.map_err(|error| format!("The document cannot be read: {error}.")),
		Ok(None) => {
			Err("A remote document is read in its source application.".to_owned())
		}
		Err(error) => Err(format!("The document cannot be read: {error}.")),
	}
}

impl App<'_> {
	/// When `review` was made, in the time zone of the project of `id`.
	pub(super) fn review_instant(&self, id: &Id, review: &Review) -> String {
		describe::review_instant(
			review.at,
			self.session.state.time_zone(&id.project),
		)
	}

	/// When `review` of the document `id` was made, and by whom.
	pub(in super::super) fn signed(&self, id: &Id, review: &Review) -> String {
		format!(
			"{} by {}",
			self.review_instant(id, review),
			review.by.as_deref().unwrap_or("nobody named")
		)
	}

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
	pub(super) fn read(&mut self, id: &Id) -> Shown {
		let workspace = self.workspace();
		let compared = self
			.session
			.state
			.documents
			.get(id)
			.map(|_| self.session.compare_evaluated(id));
		let text_bytes = match &compared {
			Some(Ok(compared)) => compared.text.clone(),
			_ => document_text(workspace, id),
		};
		let mut shown = Shown {
			id: id.clone(),
			name: id.display(workspace),
			reason: self.session.reasons.get(id).cloned(),
			record: claim(&self.session.state, id).map(ComparedDeclaration::of),
			text: text_lines(&text_bytes),
			text_bytes,
			reading: Reading::Sealed,
		};
		let (Some(document), Some(compared)) =
			(self.session.state.documents.get(id), compared)
		else {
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
		shown.reading = match compared {
			Ok(diff) => Reading::Compared {
				live,
				compared: Compared::of(workspace, diff, self.browser.as_mut()),
			},
			Err(failure) => Reading::Failed {
				live,
				failure: failure.message,
			},
		};
		shown
	}
}
