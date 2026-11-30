//! Fresh evaluations, and the review rules' reading of them. The rules
//! themselves, from dependency ordering to answered-document checkpoints,
//! live in [`source_sentry_core::review`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use source_sentry_core::claims::Inventory;
use source_sentry_core::evaluate::check;
use source_sentry_core::model::{DocumentId, Outcome, RepoPath};
use source_sentry_core::policy::Threshold;
use source_sentry_core::review::{self, Checkpoint};
use source_sentry_git::WorkingTreeSnapshot;

use crate::commands::load_project;
use crate::exit::{self, Failure};
use crate::workspace::Workspace;
use source_sentry_core::config::{project_of, project_roots};
use source_sentry_core::ports::Snapshot;

pub(super) use source_sentry_core::review::{Key, Stamp};

/// Shows a document identity as the session names it.
pub(super) trait Named {
	/// Displays a remote project's name when needed to disambiguate
	/// identities.
	fn display(&self, workspace: &Workspace) -> String;
}

impl Named for Key {
	fn display(&self, workspace: &Workspace) -> String {
		let shown = workspace.display_document(&self.document);
		if matches!(self.document, DocumentId::Remote(_)) && !self.project.is_root()
		{
			format!(
				"{shown} (project {})",
				workspace.display_path(&self.project)
			)
		} else {
			shown
		}
	}
}

/// A live document in a completed, valid evaluation: what the review rules
/// make of it, and its facts as people read them.
pub(super) struct Document {
	/// What the review rules make of it.
	rules: review::Document,
	/// Its current facts as people read them, for the prompt and closing
	/// summary: `stale (review by 2026-11-20)`.
	pub(super) facts: String,
}

/// Reads the rules' fields of a document directly: `document.pending`.
impl std::ops::Deref for Document {
	type Target = review::Document;
	fn deref(&self) -> &review::Document {
		&self.rules
	}
}

impl AsRef<review::Document> for Document {
	fn as_ref(&self) -> &review::Document {
		&self.rules
	}
}

impl AsMut<review::Document> for Document {
	fn as_mut(&mut self) -> &mut review::Document {
		&mut self.rules
	}
}

/// The live documents of a fresh evaluation. Sealed records never enter it.
pub(super) struct State {
	/// Projects ordered by their default because the requested context is absent.
	pub(super) fallbacks: Vec<RepoPath>,
	/// Live documents, sorted by repository identity.
	pub(super) documents: BTreeMap<Key, Document>,
	/// Every tracked identity, including records that cannot be queued.
	pub(super) tracked: BTreeSet<Key>,
	/// The projects the evaluation traversed, by their roots.
	pub(super) projects: Vec<RepoPath>,
	/// Every context that a traversed project declares.
	pub(super) contexts: BTreeSet<String>,
	/// Each traversed project's inventory, as the evaluation discovered it.
	pub(super) inventories: BTreeMap<RepoPath, Inventory>,
}

impl State {
	/// Evaluates the working tree under `context`, refusing the same fatal
	/// diagnostics as `check` before presenting any document.
	#[cfg(test)]
	pub(super) fn load(
		workspace: &Workspace,
		context: &str,
	) -> Result<Self, Failure> {
		Self::load_with(workspace, context).map(|(state, _)| state)
	}

	/// Evaluates the working tree under `context`, refusing the same fatal
	/// diagnostics as `check` before presenting any document. Also returns
	/// the snapshot that was read, so that comparisons need not read the
	/// repository again.
	pub(super) fn load_with<'a>(
		workspace: &'a Workspace,
		context: &str,
	) -> Result<(Self, WorkingTreeSnapshot<'a>), Failure> {
		let snapshot = workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		let roots = project_roots(
			&snapshot
				.paths()
				.map_err(|error| Failure::backend_in(workspace, &error))?,
		);
		let start = project_of(&roots, &workspace.scope);
		let mut state = Self {
			fallbacks: Vec::new(),
			documents: BTreeMap::new(),
			tracked: BTreeSet::new(),
			projects: Vec::new(),
			contexts: BTreeSet::new(),
			inventories: BTreeMap::new(),
		};
		for project in roots.iter().filter(|project| project.starts_with(&start)) {
			let one = Self::project(workspace, &snapshot, context, project)?;
			state.fallbacks.extend(one.fallbacks);
			state.documents.extend(one.documents);
			state.tracked.extend(one.tracked);
			state.projects.extend(one.projects);
			state.contexts.extend(one.contexts);
			state.inventories.extend(one.inventories);
		}
		review::close(&mut state.documents);
		Ok((state, snapshot))
	}

	/// Evaluates one project's live documents under its own declared context.
	fn project<S: Snapshot>(
		workspace: &Workspace,
		snapshot: &S,
		requested: &str,
		project: &RepoPath,
	) -> Result<Self, Failure> {
		let (configs, inventory) = load_project(workspace, snapshot, project)?;
		let fallback = !configs.is_declared_context(requested);
		let context = if fallback { "default" } else { requested };
		let evaluation = check(
			snapshot,
			&workspace.repository,
			&configs,
			&inventory,
			super::super::now(),
			Some(context),
		)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
		valid(workspace, &evaluation)?;
		let live = review::live(
			&evaluation,
			&inventory,
			configs.projects(),
			configs.project(),
		)
		.map_err(|unjudged| {
			Failure::new(
				exit::CONFIGURATION,
				format!(
					"cannot judge `{}` under context `{context}`",
					workspace.display_document(&unjudged.document)
				),
			)
		})?;
		let documents = live
			.into_iter()
			.map(|live| {
				let document = Document {
					rules: live.document,
					facts: crate::describe::facts(live.subject, evaluation.at),
				};
				(live.key, document)
			})
			.collect();
		Ok(Self {
			fallbacks: fallback.then(|| project.clone()).into_iter().collect(),
			documents,
			tracked: inventory
				.claims
				.iter()
				.map(|claim| {
					Key::new(
						claim.document.clone(),
						configs.projects(),
						configs.project(),
					)
				})
				.collect(),
			projects: vec![project.clone()],
			contexts: configs.contexts().keys().cloned().collect(),
			inventories: BTreeMap::from([(project.clone(), inventory)]),
		})
	}

	/// How many of `queue`'s documents have each outcome, worst first.
	pub(super) fn outcomes(&self, queue: &[Key]) -> Vec<(Outcome, usize)> {
		review::outcomes(&self.documents, queue)
	}

	/// Orders eligible documents as [`review::queue`] does. A pending
	/// document that is not due is eligible only when `later` says so, or
	/// when it was selected by name.
	pub(super) fn queue(
		&self,
		selected: &BTreeSet<Key>,
		answered: &BTreeMap<Key, Checkpoint>,
		later: bool,
	) -> Result<Vec<Key>, Failure> {
		review::queue(&self.documents, selected, answered, later).map_err(|_| {
			Failure::new(
				exit::CONFIGURATION,
				"cannot order the review queue: document dependencies contain a cycle",
			)
		})
	}
}

/// Refuses fatal diagnostics before a project contributes to the review queue.
fn valid(
	workspace: &Workspace,
	evaluation: &source_sentry_core::evaluate::Evaluation,
) -> Result<(), Failure> {
	let code = evaluation.exit_code(Threshold::Warn).code();
	if code >= exit::CONFIGURATION {
		let mut message = String::from("cannot review this working tree:");
		for diagnostic in evaluation
			.diagnostics
			.iter()
			.filter(|diagnostic| diagnostic.severity().is_fatal())
		{
			let _ = write!(
				message,
				"\n  {}:{}: {}: {}",
				workspace.display_path(&diagnostic.location.file),
				diagnostic.location.line.unwrap_or(1),
				diagnostic.kind.code(),
				diagnostic.message
			);
		}
		return Err(Failure::new(code, message));
	}
	Ok(())
}
