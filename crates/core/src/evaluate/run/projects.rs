//! Freshness across project boundaries, without applying foreign policy.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;

use super::{
	Coverage, Elsewhere, Evaluation, SubjectKind, check_within, judge_all,
	propagate, unloadable,
};
use crate::claims::{
	Claim, Diagnostic, DiagnosticKind, Inventory, LockfileInfo, LockfileKind,
	ResolvedSource, discover, graph,
};
use crate::config::{ConfigSet, LoadError, project_of};
use crate::model::{DocumentId, RepoPath};
use crate::ports::{BackendError, History, Snapshot};

/// Another project that the checked project cites, with the documents of it
/// that are cited.
struct Cited {
	configs: ConfigSet,
	found: Inventory,
	documents: BTreeSet<DocumentId>,
}

/// Evaluates one project, including the freshness of source documents in other
/// projects. Foreign contexts are never applied, and foreign subjects are not
/// reported: they are kept apart, in [`Evaluation::cited`], for the deadlines
/// a dependant's report names.
///
/// Of another project, only the cited documents are evaluated, with the
/// documents of that project that they cite in turn: their own sources are
/// hashed and their own clocks read, and nothing else of that project. Every
/// diagnostic of that evaluation is reported, among them the project's
/// configuration errors and the errors met while hashing the cited
/// documents' sources, as are the configuration errors of a project that
/// cannot be loaded when it has a current citation.
///
/// The other projects are discovered before any evaluation, so that a
/// drifted source that is a renamed document of another project is followed
/// to its earlier paths, as a source of the same project is.
///
/// # Errors
///
/// Fails when the snapshot or history cannot be read.
pub fn check<S: Snapshot, H: History>(
	snapshot: &S,
	history: &H,
	configs: &ConfigSet,
	inventory: &Inventory,
	at: Timestamp,
	context: Option<&str>,
) -> Result<Evaluation, BackendError> {
	let Discovered {
		mut combined,
		loaded,
		unloaded,
	} = discover_cited(snapshot, configs, inventory, at)?;
	let elsewhere = Elsewhere {
		projects: std::iter::once((configs, inventory))
			.chain(
				loaded
					.values()
					.flatten()
					.map(|cited| (&cited.configs, &cited.found)),
			)
			.collect(),
	};
	let mut result = check_within(
		snapshot,
		history,
		configs,
		inventory,
		at,
		Coverage::Project(context),
		&elsewhere,
	)?;

	// With no other project cited, `combined` holds only this project's
	// claims, and nothing can be unloaded, so the evaluation is already
	// propagated, sorted and judged.
	if loaded.is_empty() {
		return Ok(result);
	}

	result.diagnostics.extend(unloaded);
	let mut foreign = Vec::new();
	for cited in loaded.values().flatten() {
		if cited.documents.is_empty() {
			continue;
		}
		let evaluated = check_within(
			snapshot,
			history,
			&cited.configs,
			&narrowed(&cited.found, &cited.documents),
			at,
			Coverage::Cited(&cited.documents),
			&elsewhere,
		)?;
		foreign.extend(evaluated.subjects.into_iter().filter(|subject| {
			matches!(&subject.kind, SubjectKind::Document(document)
				if cited.documents.contains(&document.document))
		}));
		result.diagnostics.extend(evaluated.diagnostics);
		result
			.cited_time_zones
			.insert(evaluated.project, evaluated.time_zone.value);
	}

	combined
		.claims
		.sort_by(|left, right| left.document.cmp(&right.document));
	combined.dependencies =
		graph::dependencies(&combined.claims, &mut result.diagnostics);
	let count = result.subjects.len();
	result.subjects.extend(foreign);
	propagate(&mut result.subjects, &combined);
	result.cited = result.subjects.split_off(count);
	result.dependencies = combined.dependencies;
	result
		.diagnostics
		.sort_by(|left, right| left.sort_key().cmp(&right.sort_key()));
	result.diagnostics.dedup();
	result.summary = judge_all(
		&mut result.subjects,
		result.context.as_ref(),
		&result.diagnostics,
	);
	Ok(result)
}

/// What [`discover_cited`] finds: the other projects that a project cites,
/// before any of them is evaluated.
struct Discovered {
	/// The checked project's claims, with those of every cited document.
	combined: Inventory,
	/// Each project consulted for citations or lineage, by root. Failed
	/// loads retain their diagnostics until a current citation needs them.
	loaded: BTreeMap<RepoPath, Result<Cited, Vec<Diagnostic>>>,
	/// Configuration errors from failed loads needed by current citations.
	unloaded: Vec<Diagnostic>,
}

/// The other projects whose documents the claims of `inventory` cite, and
/// those that the cited documents cite in turn, each loaded and discovered
/// once, with the documents of it that are cited. Nothing is evaluated.
///
/// # Errors
///
/// Fails when the snapshot cannot be read.
fn discover_cited<S: Snapshot>(
	snapshot: &S,
	configs: &ConfigSet,
	inventory: &Inventory,
	at: Timestamp,
) -> Result<Discovered, BackendError> {
	let mut unloaded = Vec::new();
	let mut combined = inventory.clone();
	let mut loaded = BTreeMap::new();
	let mut visited = BTreeSet::new();
	loop {
		let needed: BTreeSet<(RepoPath, bool)> = combined
			.claims
			.iter()
			.filter(|claim| !claim.is_sealed())
			.flat_map(cited_paths)
			.map(|(path, current)| (path.clone(), current))
			.filter(|citation| {
				!configs.owns(&citation.0) && !visited.contains(citation)
			})
			.collect();
		if needed.is_empty() {
			break;
		}
		for (path, current) in needed {
			visited.insert((path.clone(), current));
			let project = project_of(configs.projects(), &path);
			let entry = match loaded.entry(project) {
				Entry::Occupied(entry) => entry.into_mut(),
				Entry::Vacant(entry) => {
					let loaded = match ConfigSet::load_cited(snapshot, entry.key()) {
						Ok(configs) => Ok(Cited {
							found: discover(snapshot, &configs)?,
							configs,
							documents: BTreeSet::new(),
						}),
						Err(LoadError::Backend(error)) => return Err(error),
						Err(LoadError::Invalid(errors)) => {
							Err(unloadable(snapshot.revision(), at, &errors).diagnostics)
						}
					};
					entry.insert(loaded)
				}
			};
			if !current {
				continue;
			}
			let cited = match entry {
				Ok(cited) => cited,
				Err(diagnostics) => {
					unloaded.append(diagnostics);
					continue;
				}
			};

			let document = DocumentId::Local(path);
			let before = combined.claims.len();
			combined
				.claims
				.extend(cited.found.claims_of(&document).cloned());
			// A declaration that cannot be read, on file or in a lockfile that
			// cannot be read, leaves no claim, only its diagnostic, which must
			// still reach the citing project.
			let one = BTreeSet::from([document]);
			if combined.claims.len() > before
				|| cited
					.found
					.diagnostics
					.iter()
					.any(|diagnostic| concerns(diagnostic, &one, &cited.found.lockfiles))
			{
				cited.documents.extend(one);
			}
		}
	}
	Ok(Discovered {
		combined,
		loaded,
		unloaded,
	})
}

/// Current citations reach the dependency graph. Removed pattern members
/// only reach project discovery, so their historical lineage can be read.
fn cited_paths(claim: &Claim) -> impl Iterator<Item = (&RepoPath, bool)> {
	let current = claim.source_paths();
	let removed = claim
		.sources
		.iter()
		.filter_map(|source| match source {
			ResolvedSource::Path(_) => None,
			ResolvedSource::Pattern(source) => {
				Some(source.members.keys().filter(|path| {
					source
						.matches
						.as_ref()
						.is_some_and(|matches| !matches.contains(*path))
				}))
			}
		})
		.flatten();

	current
		.into_iter()
		.map(|path| (path, true))
		.chain(removed.map(|path| (path, false)))
}

/// `found` narrowed to the claims of `cited` documents: no other claim and
/// no unclaimed file, and of discovery's diagnostics only those that
/// [concern](concerns) a cited document. Lockfiles, tombstones, dependencies and series stay whole,
/// because the cited documents' declaration sites, upstreams and series
/// membership are read from them.
pub(super) fn narrowed(
	found: &Inventory,
	cited: &BTreeSet<DocumentId>,
) -> Inventory {
	Inventory {
		project: found.project.clone(),
		projects: found.projects.clone(),
		time_zone: found.time_zone.clone(),
		revision: found.revision.clone(),
		lockfiles: found.lockfiles.clone(),
		tombstones: found.tombstones.clone(),
		elsewhere: found.elsewhere.clone(),
		dependencies: found.dependencies.clone(),
		series: found.series.clone(),
		claims: found
			.claims
			.iter()
			.filter(|claim| cited.contains(&claim.document))
			.cloned()
			.collect(),
		unclaimed: Vec::new(),
		diagnostics: found
			.diagnostics
			.iter()
			.filter(|diagnostic| concerns(diagnostic, cited, &found.lockfiles))
			.cloned()
			.collect(),
	}
}

/// Whether `diagnostic` concerns one of the `cited` documents: it is about
/// one, or it is about a document and names a cited one among its other
/// places, as a duplicate version names every member of its group but is
/// about the first, or it says that a local lockfile that could hold a cited
/// document's declaration cannot be read.
///
/// A local lockfile could hold that declaration when it lies in the
/// document's directory or in a directory between it and the project root.
/// Of `lockfiles`, those of the diagnostic's project, only unparsed ones
/// count; any other unreadable lockfile is a fault elsewhere in that project.
fn concerns(
	diagnostic: &Diagnostic,
	cited: &BTreeSet<DocumentId>,
	lockfiles: &[LockfileInfo],
) -> bool {
	let Some(document) = &diagnostic.document else {
		return matches!(
			diagnostic.kind,
			DiagnosticKind::InvalidLockfile | DiagnosticKind::InvalidSchedule
		) && lockfiles.iter().any(|lockfile| {
			lockfile.path == diagnostic.location.file
				&& !lockfile.parsed
				&& matches!(&lockfile.kind, LockfileKind::Local { directory }
						if cited.iter().any(|document| matches!(document,
							DocumentId::Local(path) if path.starts_with(directory))))
		});
	};
	cited.contains(document)
		|| diagnostic
			.related
			.iter()
			.any(|location| cited.contains(&DocumentId::Local(location.file.clone())))
}
