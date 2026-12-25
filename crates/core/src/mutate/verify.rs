//! Checking a plan against discovery before it is returned.
//!
//! The plan is applied to an in-memory overlay of the snapshot, the configs
//! are loaded again, because a new or deleted lockfile changes the roots,
//! and discovery runs again. For dependencies, the claims also include
//! other projects, since a plan can change what their documents cite.
//! Newly introduced configuration or integrity errors refuse the plan.

use std::collections::{BTreeMap, BTreeSet};

use super::MutateError;
use super::repo::Repo;
use crate::claims::{
	Claim, Dependency, Diagnostic, DiagnosticKind, Inventory, Mode, discover,
	graph,
};
use crate::config::{ConfigSet, LoadError};
use crate::model::{DocumentId, RepoPath, SourceDecl, SourceGlob};
use crate::ports::{
	BackendError, BackendErrorKind, Canonical, Revision, Snapshot, WritePlan,
};

/// A snapshot with a plan's files written over it and its deleted files
/// removed.
struct Overlay<'a, S> {
	inner: &'a S,
	files: BTreeMap<&'a RepoPath, &'a [u8]>,
	deleted: BTreeSet<&'a RepoPath>,
}

impl<S> Overlay<'_, S> {
	/// The error for a file the plan deletes.
	fn deleted(path: &RepoPath) -> BackendError {
		BackendError::new(
			BackendErrorKind::Io,
			format!("{path} is deleted by the plan"),
		)
	}
}

impl<S: Snapshot> Snapshot for Overlay<'_, S> {
	fn revision(&self) -> &Revision {
		self.inner.revision()
	}

	fn paths(&self) -> Result<Vec<RepoPath>, BackendError> {
		let mut paths: BTreeSet<RepoPath> =
			self.inner.paths()?.into_iter().collect();
		paths.extend(self.files.keys().map(|path| (*path).clone()));
		paths.retain(|path| !self.deleted.contains(path));
		Ok(paths.into_iter().collect())
	}

	fn read(&self, path: &RepoPath) -> Result<Vec<u8>, BackendError> {
		if self.deleted.contains(path) {
			return Err(Self::deleted(path));
		}
		match self.files.get(path) {
			Some(contents) => Ok(contents.to_vec()),
			None => self.inner.read(path),
		}
	}

	/// A plan leaves the entries of the index as they are.
	fn is_unmerged(&self, path: &RepoPath) -> Result<bool, BackendError> {
		self.inner.is_unmerged(path)
	}

	fn read_index(
		&self,
		path: &RepoPath,
	) -> Result<Option<Vec<u8>>, BackendError> {
		self.inner.read_index(path)
	}

	/// Planned files have no canonical oid until the backend writes them,
	/// and deleted files have none at all. Discovery and config loading never
	/// ask for one.
	fn canonical_oids(
		&self,
		paths: &[RepoPath],
	) -> Result<Vec<Canonical>, BackendError> {
		if let Some(path) = paths.iter().find(|path| self.files.contains_key(path))
		{
			return Err(BackendError::new(
				BackendErrorKind::Io,
				format!("{path} is planned, and has no canonical oid until written"),
			));
		}
		if let Some(path) = paths.iter().find(|path| self.deleted.contains(path)) {
			return Err(Self::deleted(path));
		}
		self.inner.canonical_oids(paths)
	}
}

/// Discovers the repository as it would be once `plan` is applied.
///
/// `repo.inventory` must contain the original discovery of the starting
/// project and any other project the plan writes.
///
/// # Errors
///
/// Fails with [`MutateError::WouldIntroduce`] when the plan would introduce
/// a configuration or integrity error, with [`MutateError::InvalidConfigs`]
/// when the configs would no longer load, and when the backend fails.
pub(super) fn verify<S: Snapshot>(
	repo: &Repo<'_, S>,
	plan: &WritePlan,
) -> Result<Inventory, MutateError> {
	verify_plan(repo, plan, None)
}

/// [`verify`] for a plan that renames a document. An error of its sources or
/// a dependency that the document already had under its old path is not
/// introduced by the rename.
///
/// # Errors
///
/// Fails as [`verify`] does.
pub(super) fn verify_renamed<S: Snapshot>(
	repo: &Repo<'_, S>,
	plan: &WritePlan,
	renamed: &Renamed<'_>,
) -> Result<Inventory, MutateError> {
	verify_plan(repo, plan, Some(renamed))
}

/// Verifies `plan`, following the document it renames, if any.
fn verify_plan<S: Snapshot>(
	repo: &Repo<'_, S>,
	plan: &WritePlan,
	renamed: Option<&Renamed<'_>>,
) -> Result<Inventory, MutateError> {
	let overlay = Overlay {
		inner: repo.snapshot,
		files: plan
			.writes
			.iter()
			.map(|write| (&write.path, write.contents.as_slice()))
			.collect(),
		deleted: plan.deletes.iter().map(|delete| &delete.path).collect(),
	};
	let mut projects: BTreeSet<_> = plan
		.writes
		.iter()
		.map(|write| {
			crate::config::project_of(&repo.inventory.projects, &write.path)
		})
		.chain(plan.deletes.iter().map(|delete| {
			crate::config::project_of(&repo.inventory.projects, &delete.path)
		}))
		.collect();
	projects.insert(repo.inventory.project.clone());
	let configs = load_after(&overlay, &repo.inventory.project)?;
	validate_contexts(&configs)?;
	let mut after = discover(&overlay, &configs)?;
	for project in projects
		.iter()
		.filter(|project| *project != &repo.inventory.project)
	{
		let configs = load_after(&overlay, project)?;
		validate_contexts(&configs)?;
		after.extend(discover(&overlay, &configs)?);
	}
	let mut errors =
		introduced(&repo.inventory.diagnostics, &after.diagnostics, renamed);
	if projects.len() > 1 || configs.projects().len() > 1 {
		let before_all =
			dependency_inventory(repo.snapshot, repo.inventory, &projects)?;
		let after_all = dependency_inventory(&overlay, &after, &projects)?;
		let mut before_errors = Vec::new();
		let mut after_errors = Vec::new();
		let before_edges =
			graph::dependency_edges(&before_all.claims, &mut before_errors);
		let after_edges =
			graph::dependency_edges(&after_all.claims, &mut after_errors);
		for error in introduced(&before_errors, &after_errors, renamed) {
			if !errors.contains(&error) {
				errors.push(error);
			}
		}
		graph::report_cycles(
			&after_all.claims,
			&after_edges,
			Some(&followed(before_edges, &before_all, renamed)),
			&mut errors,
		);
	} else {
		let edges = |inventory: &Inventory| -> BTreeSet<Dependency> {
			inventory.dependencies.iter().cloned().collect()
		};
		graph::report_cycles(
			&after.claims,
			&edges(&after),
			Some(&followed(edges(repo.inventory), repo.inventory, renamed)),
			&mut errors,
		);
	}

	if errors.is_empty() {
		Ok(after)
	} else {
		Err(MutateError::WouldIntroduce {
			diagnostics: errors,
		})
	}
}

/// Collects the claims from the other readable projects for graph checks.
/// A project outside the plan contributes claims under its own settings,
/// without its policy or unrelated diagnostics becoming a write refusal.
pub(super) fn dependency_inventory<S: Snapshot>(
	snapshot: &S,
	touched: &Inventory,
	projects: &BTreeSet<RepoPath>,
) -> Result<Inventory, BackendError> {
	let mut all = touched.clone();
	for project in touched.projects.difference(projects) {
		let configs = match ConfigSet::load_cited(snapshot, project) {
			Ok(configs) => configs,
			Err(LoadError::Invalid(_)) => continue,
			Err(LoadError::Backend(error)) => return Err(error),
		};
		all.extend(discover(snapshot, &configs)?);
	}

	Ok(all)
}

/// Refuses invalid policy contexts of a project the command operates on.
///
/// # Errors
///
/// Returns every invalid context in the project and its presets.
pub(super) fn validate_contexts(
	configs: &ConfigSet,
) -> Result<(), MutateError> {
	let diagnostics = crate::evaluate::context_errors(configs);
	if diagnostics.is_empty() {
		Ok(())
	} else {
		Err(MutateError::InvalidContexts { diagnostics })
	}
}

/// Loads the overlay's configuration, identifying failures as plan errors.
fn load_after<S: Snapshot>(
	overlay: &Overlay<'_, S>,
	project: &RepoPath,
) -> Result<ConfigSet, MutateError> {
	ConfigSet::load_project(overlay, project).map_err(|error| match error {
		LoadError::Backend(error) => MutateError::Backend(error),
		LoadError::Invalid(errors) => MutateError::InvalidConfigs { errors },
	})
}

/// The errors about a document's own sources that a rename carries along
/// unchanged when the document had them under its old path. Each source
/// keeps its target, so the errors stay as they were, and `untrack` can
/// remove the source under the new path.
pub(super) const CARRIED: &[DiagnosticKind] = &[
	DiagnosticKind::MissingSource,
	DiagnosticKind::LockfileSource,
	DiagnosticKind::InvalidPattern,
	DiagnosticKind::SelfDependency,
	DiagnosticKind::DependencyCycle,
];

/// The document that a plan renames.
pub(super) struct Renamed<'a> {
	/// Its old path.
	pub(super) old: &'a RepoPath,
	/// Its new path.
	pub(super) new: &'a RepoPath,
	/// The errors that its sources have under the new path, and already had
	/// under the old one.
	pub(super) source_errors: Vec<Diagnostic>,
}

impl Renamed<'_> {
	/// The path that `path` has once the document is renamed.
	fn follow(&self, path: &mut RepoPath) {
		if path == self.old {
			path.clone_from(self.new);
		}
	}

	/// Whether `diagnostic` is a [`CARRIED`] error of the document at its new
	/// path. The inventory read before the plan cannot tell whether the
	/// document had such an error before it moved: an on-file declaration is
	/// already read at the new path, where its relative sources can have
	/// other targets.
	fn has_source_error(&self, diagnostic: &Diagnostic) -> bool {
		CARRIED.contains(&diagnostic.kind)
			&& matches!(
				&diagnostic.document,
				Some(DocumentId::Local(path)) if path == self.new
			)
	}

	/// Whether the document already had `error` under its old path.
	fn carries(&self, error: &Diagnostic) -> bool {
		self.source_errors.iter().any(|carried| {
			carried.kind == error.kind && carried.message == error.message
		})
	}
}

/// The dependencies found before the plan, under the paths they have after
/// it. `before` holds the claims they were found from, in which the renamed
/// document's file has already left its old path, so the patterns that
/// matched it there no longer show it; their dependencies are added.
fn followed(
	edges: BTreeSet<Dependency>,
	before: &Inventory,
	renamed: Option<&Renamed<'_>>,
) -> BTreeSet<Dependency> {
	let Some(renamed) = renamed else {
		return edges;
	};
	let old = DocumentId::Local(renamed.old.clone());
	let in_lockfile = before
		.claims_of(&old)
		.any(|claim| claim.mode != Mode::OnFile);
	let through_patterns = before
		.claims
		.iter()
		.filter(|claim| {
			in_lockfile
				&& !claim.is_sealed()
				&& claim.document != old
				&& has_pattern_matching(claim, &before.projects, renamed.old)
		})
		.map(|claim| Dependency {
			dependent: claim.document.clone(),
			upstream: renamed.old.clone(),
		});

	edges
		.into_iter()
		.chain(through_patterns)
		.map(|mut edge| {
			if let DocumentId::Local(path) = &mut edge.dependent {
				renamed.follow(path);
			}
			renamed.follow(&mut edge.upstream);
			edge
		})
		.collect()
}

/// Whether a pattern source of `claim` matches `path`, tracked or not.
fn has_pattern_matching(
	claim: &Claim,
	projects: &BTreeSet<RepoPath>,
	path: &RepoPath,
) -> bool {
	let project = crate::config::project_of(projects, &claim.declared_in);
	let document = match &claim.document {
		DocumentId::Local(document) => Some(document),
		DocumentId::Remote(_) => None,
	};

	claim.declaration.sources.iter().any(|source| match source {
		SourceDecl::Path(_) => false,
		SourceDecl::Pattern(source) => {
			SourceGlob::compile_project(&project, document, &source.pattern)
				.is_ok_and(|glob| glob.is_match(path))
		}
	})
}

/// What identifies a diagnostic across a change that moves declarations: its
/// kind and the document it concerns, or, without a document, its kind and
/// file.
type Key = (DiagnosticKind, Option<DocumentId>, Option<RepoPath>);

fn key(diagnostic: &Diagnostic) -> Key {
	match &diagnostic.document {
		Some(document) => (diagnostic.kind, Some(document.clone()), None),
		None => (
			diagnostic.kind,
			None,
			Some(diagnostic.location.file.clone()),
		),
	}
}

/// Whether the files with a duplicate version were already among those that
/// one of the duplicates in `before` names. A group that only loses files
/// stays the same problem, though it may then concern another document.
fn known_duplicate(before: &[Diagnostic], diagnostic: &Diagnostic) -> bool {
	let files = |diagnostic: &Diagnostic| -> BTreeSet<RepoPath> {
		std::iter::once(&diagnostic.location)
			.chain(&diagnostic.related)
			.map(|location| location.file.clone())
			.collect()
	};

	diagnostic.kind == DiagnosticKind::DuplicateVersion
		&& before
			.iter()
			.filter(|known| known.kind == DiagnosticKind::DuplicateVersion)
			.any(|known| files(diagnostic).is_subset(&files(known)))
}

/// The new fatal diagnostics, counting repeats. Cycle diagnostics are
/// compared separately using the dependency edges that can form cycles, and
/// duplicate versions by the files that share them. The source errors of a
/// `renamed` document are compared with those it had under its old path.
fn introduced(
	before: &[Diagnostic],
	after: &[Diagnostic],
	renamed: Option<&Renamed<'_>>,
) -> Vec<Diagnostic> {
	let comparable = |diagnostic: &Diagnostic| {
		diagnostic.severity().is_fatal()
			&& diagnostic.kind != DiagnosticKind::DependencyCycle
	};
	let mut known: BTreeMap<Key, usize> = BTreeMap::new();
	for diagnostic in before.iter().filter(|diagnostic| comparable(diagnostic)) {
		*known.entry(key(diagnostic)).or_default() += 1;
	}
	let mut introduced = Vec::new();
	for diagnostic in after.iter().filter(|diagnostic| comparable(diagnostic)) {
		if let Some(renamed) =
			renamed.filter(|renamed| renamed.has_source_error(diagnostic))
		{
			if !renamed.carries(diagnostic) {
				introduced.push(diagnostic.clone());
			}
			continue;
		}

		if known_duplicate(before, diagnostic) {
			continue;
		}

		match known.get_mut(&key(diagnostic)) {
			Some(count) if *count > 0 => *count -= 1,
			_ => introduced.push(diagnostic.clone()),
		}
	}
	introduced
}
