//! Fresh evaluations, and the review rules' reading of them. The rules
//! themselves, from dependency ordering to answered-document checkpoints,
//! live in [`source_sentry_core::review`].

use std::collections::{BTreeMap, BTreeSet};

use source_sentry_core::claims::{Diagnostic, Inventory, Severity};
use source_sentry_core::evaluate::check;
use source_sentry_core::evaluate::schedule::TimeZone;
use source_sentry_core::model::{DocumentId, Outcome, RepoPath};
use source_sentry_core::review::{self, Checkpoint};
use source_sentry_git::WorkingTreeSnapshot;

use crate::commands::check::add_hints;
use crate::commands::{load_project, unique};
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
	/// summary: `stale (review by 2026-11-20 UTC)`.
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
	/// The time zone in which each traversed project's dates are shown.
	time_zones: BTreeMap<RepoPath, TimeZone>,
	/// Fatal diagnostics deferred during a confirmed batch.
	problems: BTreeMap<RepoPath, ProjectProblems>,
}

/// A project's diagnostics, each with the documents it concerns, or a failure
/// to load the project. A diagnostic without documents concerns the project.
enum ProjectProblems {
	Diagnostics(Vec<(Vec<Key>, Diagnostic)>),
	Load(Failure),
}

impl State {
	/// Evaluates the working tree under `context`, refusing the same fatal
	/// diagnostics as `check` before presenting any document.
	#[cfg(test)]
	pub(super) fn load(
		workspace: &Workspace,
		context: &str,
	) -> Result<Self, Failure> {
		Self::load_with(workspace, context, false).map(|(state, _)| state)
	}

	/// Evaluates the working tree under `context`, refusing the same fatal
	/// diagnostics as `check` before presenting any document. Also returns
	/// the snapshot that was read, so that comparisons need not read the
	/// repository again.
	pub(super) fn load_with<'a>(
		workspace: &'a Workspace,
		context: &str,
		batch: bool,
	) -> Result<(Self, WorkingTreeSnapshot<'a>), Failure> {
		let snapshot = workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		let state = Self::evaluate(workspace, &snapshot, context, batch)?;
		Ok((state, snapshot))
	}

	/// Evaluates review eligibility using an already captured snapshot.
	/// A confirmed batch can defer project and document errors until they
	/// affect one of its answers.
	pub(super) fn evaluate(
		workspace: &Workspace,
		snapshot: &WorkingTreeSnapshot<'_>,
		context: &str,
		batch: bool,
	) -> Result<Self, Failure> {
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
			time_zones: BTreeMap::new(),
			problems: BTreeMap::new(),
		};
		for project in roots.iter().filter(|project| project.starts_with(&start)) {
			let one =
				match Self::project(workspace, snapshot, context, project, batch) {
					Ok(one) => one,
					Err(failure) if batch && failure.code == exit::CONFIGURATION => {
						state
							.problems
							.insert(project.clone(), ProjectProblems::Load(failure));
						continue;
					}
					Err(failure) => return Err(failure),
				};
			state.fallbacks.extend(one.fallbacks);
			state.documents.extend(one.documents);
			state.tracked.extend(one.tracked);
			state.projects.extend(one.projects);
			state.contexts.extend(one.contexts);
			state.inventories.extend(one.inventories);
			state.time_zones.extend(one.time_zones);
			state.problems.extend(one.problems);
		}
		review::close(&mut state.documents);
		Ok(state)
	}

	/// Evaluates one project's live documents under its own declared context.
	fn project<S: Snapshot>(
		workspace: &Workspace,
		snapshot: &S,
		requested: &str,
		project: &RepoPath,
		batch: bool,
	) -> Result<Self, Failure> {
		let (configs, inventory) = load_project(workspace, snapshot, project)?;
		let fallback = !configs.is_declared_context(requested);
		let context = if fallback { "default" } else { requested };
		let mut evaluation = check(
			snapshot,
			&workspace.repository,
			&configs,
			&inventory,
			super::super::now(),
			Some(context),
		)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
		add_hints(workspace, &configs, &mut evaluation);

		let fatal = evaluation
			.diagnostics
			.iter()
			.filter(|diagnostic| diagnostic.severity().is_fatal());
		let mut problems = BTreeMap::new();
		if batch {
			let diagnostics: Vec<_> = fatal
				.map(|diagnostic| {
					let keys = diagnostic
						.documents()
						.map(|document| {
							Key::new(document, configs.projects(), configs.project())
						})
						.collect();
					(keys, diagnostic.clone())
				})
				.collect();
			if !diagnostics.is_empty() {
				problems
					.insert(project.clone(), ProjectProblems::Diagnostics(diagnostics));
				evaluation
					.subjects
					.retain(|subject| subject.outcome().is_some());
			}
		} else {
			valid(workspace, fatal)?;
		}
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
		let zone = evaluation.display_zone();
		let documents = live
			.into_iter()
			.map(|live| {
				let document = Document {
					rules: live.document,
					facts: crate::describe::facts(live.subject, evaluation.at, &zone),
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
			time_zones: BTreeMap::from([(project.clone(), zone)]),
			problems,
		})
	}

	/// Checks deferred errors for one approved item and its upstreams. The
	/// approved comparison supplies dependencies that an error may obscure.
	pub(super) fn validate_batch_item(
		&self,
		workspace: &Workspace,
		focus: &Key,
		approved_upstreams: &BTreeSet<Key>,
	) -> Result<(), Failure> {
		self
			.batch_errors(workspace, Some((focus, approved_upstreams)))
			.next()
			.map_or(Ok(()), Err)
	}

	/// Reports deferred errors in each project. A focus limits the report
	/// to the projects and documents that affect one approved batch item.
	pub(super) fn batch_errors<'a>(
		&'a self,
		workspace: &'a Workspace,
		focus: Option<(&'a Key, &'a BTreeSet<Key>)>,
	) -> impl Iterator<Item = Failure> + 'a {
		self.problems.iter().filter_map(move |(project, problems)| {
			let relevant = |concerned: &[Key]| {
				focus.is_none_or(|(focus, approved_upstreams)| {
					let matches = |key: &Key| {
						if concerned.is_empty() {
							&key.project == project
						} else {
							concerned.contains(key)
						}
					};
					matches(focus)
						|| approved_upstreams.iter().any(matches)
						|| self
							.documents
							.get(focus)
							.is_some_and(|document| document.ancestors().iter().any(matches))
				})
			};
			match problems {
				ProjectProblems::Load(failure) if relevant(&[]) => {
					Some(Failure::new(failure.code, failure.message.clone()))
				}
				ProjectProblems::Load(_) => None,
				ProjectProblems::Diagnostics(diagnostics) => valid(
					workspace,
					diagnostics
						.iter()
						.filter(|(keys, _)| relevant(keys))
						.map(|(_, diagnostic)| diagnostic),
				)
				.err(),
			}
		})
	}

	/// The time zone in which the dates and times of `project` are shown: the
	/// configured one, or UTC when this evaluation could not load the project.
	pub(super) fn time_zone(&self, project: &RepoPath) -> TimeZone {
		self.time_zones.get(project).cloned().unwrap_or_default()
	}

	/// How many of `queue`'s documents have each outcome, worst first.
	pub(super) fn outcomes(&self, queue: &[Key]) -> Vec<(Outcome, usize)> {
		review::outcomes(&self.documents, queue)
	}

	/// Orders eligible documents by document or by source. A pending
	/// document that is not due is eligible only when `later` says so, or
	/// when it was selected by name.
	pub(super) fn queue(
		&self,
		selected: &BTreeSet<Key>,
		answered: &BTreeMap<Key, Checkpoint>,
		later: bool,
		by_source: bool,
	) -> Result<Vec<Key>, Failure> {
		let order = if by_source {
			review::queue_by_source
		} else {
			review::queue
		};
		order(&self.documents, selected, answered, later).map_err(|_| {
			Failure::new(
				exit::CONFIGURATION,
				"cannot order the review queue: document dependencies contain a cycle",
			)
		})
	}
}

/// Refuses fatal diagnostics before a project contributes to the review queue.
fn valid<'a>(
	workspace: &Workspace,
	diagnostics: impl Iterator<Item = &'a Diagnostic>,
) -> Result<(), Failure> {
	let mut code = exit::SUCCESS;
	let mut details = Vec::new();
	for diagnostic in diagnostics {
		code = code.max(if diagnostic.severity() == Severity::Operational {
			exit::OPERATIONAL
		} else {
			exit::CONFIGURATION
		});
		details.push(format!(
			"\n  {}:{}: {}: {}",
			workspace.display_path(&diagnostic.location.file),
			diagnostic.location.line.unwrap_or(1),
			diagnostic.kind.code(),
			diagnostic.message
		));
	}
	if code == exit::SUCCESS {
		Ok(())
	} else {
		Err(Failure::new(
			code,
			format!(
				"cannot review this working tree:{}",
				unique(details).concat()
			),
		))
	}
}
