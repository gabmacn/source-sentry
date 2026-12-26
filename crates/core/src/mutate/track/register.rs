//! Registering a document, or extending its one claim, and confirming the
//! result against discovery.

use std::collections::BTreeSet;

use super::super::MutateError;
use super::super::edits::Edits;
use super::super::lost::refuse_lost_document;
use super::super::repo::{
	LockfileEntry, Placed, Placement, Repo, remote_lockfile_path,
};
use super::super::select::declared;
use super::super::settings::dropped_classes;
use super::declaration::declaration;
use super::extend::{add, extend};
use super::lockfiles::{
	lockfile_directory, prepare_lockfile, readable_nearest_lockfile,
	readable_owner_lockfiles,
};
use super::{
	CarriedTombstone, PatternMatches, Pending, Registered, Target, TrackRequest,
};
use crate::adapters::Adapter;
use crate::claims::{Claim, Inventory, Location, ResolvedSource};
use crate::config::{ConfigSet, RootStatus};
use crate::model::{DocumentId, RepoPath, SourceDecl};
use crate::ports::Snapshot;

/// The patterns among `sources`, as written.
pub(super) fn patterns_of(sources: &[SourceDecl]) -> BTreeSet<String> {
	sources
		.iter()
		.filter_map(|source| match source {
			SourceDecl::Pattern(pattern) => Some(pattern.pattern.clone()),
			SourceDecl::Path(_) => None,
		})
		.collect()
}

/// Plans one registration in `edits`.
///
/// # Errors
///
/// Fails with the refusals of [`track`] that do not need discovery of the
/// result.
pub(in crate::mutate) fn register<S: Snapshot>(
	repo: &Repo<'_, S>,
	configs: &ConfigSet,
	edits: &mut Edits,
	carried: &mut Vec<CarriedTombstone>,
	request: &TrackRequest,
) -> Result<Pending, MutateError> {
	match registration(repo, request) {
		Registration::Extend(claim) => extend(repo, configs, edits, request, claim),
		Registration::New(target) => {
			register_new(repo, configs, edits, carried, request, target)
		}
	}
}

/// What `track` does with a request.
enum Registration<'r, 'a> {
	/// Registers the untracked document at the target.
	New(&'r Target),
	/// Adds to the declaration of the document's one claim, where it is.
	Extend(&'a Claim),
}

/// The default target: the nearest local lockfile, or a new one in the
/// document's directory.
const NEAREST_LOCKFILE: Target = Target::Lockfile { directory: None };

/// Whether `request` registers its document or extends its one claim. A
/// request that adds nothing is a registration, so that a bare `track` of a
/// tracked document is refused as a double claim.
fn registration<'r, 'a, S: Snapshot>(
	repo: &Repo<'a, S>,
	request: &'r TrackRequest,
) -> Registration<'r, 'a> {
	if let [claim] = repo
		.inventory
		.claims_of(&request.document)
		.collect::<Vec<_>>()[..]
		&& adds_something(request)
		&& request
			.target
			.as_ref()
			.is_none_or(|target| names(target, &Placement::of(claim)))
	{
		return Registration::Extend(claim);
	}

	Registration::New(request.target.as_ref().unwrap_or(&NEAREST_LOCKFILE))
}

/// Plans registering `request`'s untracked document at `target`.
///
/// # Errors
///
/// Fails as [`register`] does.
fn register_new<S: Snapshot>(
	repo: &Repo<'_, S>,
	configs: &ConfigSet,
	edits: &mut Edits,
	carried: &mut Vec<CarriedTombstone>,
	request: &TrackRequest,
	target: &Target,
) -> Result<Pending, MutateError> {
	let document = &request.document;
	let (placed, created) = match (document, target) {
		(DocumentId::Local(path), Target::OnFile) => {
			unclaimed_local(repo, path)?;
			on_file_allowed(repo, configs, path)?;
			readable_nearest_lockfile(repo, edits, path)?;
			(Placed::OnFile(path.clone()), false)
		}
		(DocumentId::Local(path), Target::Lockfile { directory }) => {
			unclaimed_local(repo, path)?;
			let moving = BTreeSet::from([document.clone()]);
			let directory =
				lockfile_directory(repo, path, directory.as_ref(), &moving)?;
			let created =
				prepare_lockfile(repo, edits, path, &directory, &moving, carried)?;
			let entry = LockfileEntry::Local {
				path: path.clone(),
				directory,
			};
			(Placed::Lockfile(entry), created)
		}
		(DocumentId::Remote(identity), Target::Remote { project, owner }) => {
			unclaimed(repo, document)?;
			let path = remote_lockfile_path(project, owner)?;
			readable_owner_lockfiles(repo, edits)?;
			let created = !repo.tracked.contains(&path);
			let entry = LockfileEntry::Remote {
				identity: identity.clone(),
				project: project.clone(),
				owner: owner.clone(),
			};
			(Placed::Lockfile(entry), created)
		}
		(document, target) => {
			return Err(MutateError::TargetMismatch {
				document: document.clone(),
				target: target.clone(),
			});
		}
	};
	if let DocumentId::Local(path) = document {
		refuse_lost_document(repo, path, &placed)?;
	}

	let addition = declaration(repo, configs, request)?;
	let inherited = super::super::succession::inherit(repo, document)?;
	let declaration = if let Some(inherited) = &inherited {
		let mut declaration = inherited.declaration.clone();
		add(
			&repo.inventory.project,
			document,
			&mut declaration,
			addition,
		)?;
		declaration
	} else {
		addition
	};
	let declared_in = placed.location()?;
	let new_patterns = patterns_of(&declaration.sources);

	// Without options, the document would have its predecessor's declaration,
	// or an empty one.
	let unchanged = inherited
		.as_ref()
		.map(|inherited| inherited.declaration.clone())
		.unwrap_or_default();
	let dropped_classes =
		dropped_classes(configs, &placed, &declared_in, &unchanged, &declaration);

	edits.place(repo, &placed, Some(declaration))?;
	Ok(Pending {
		inherited,
		placed,
		declared_in,
		created,
		extended: false,
		dropped_classes,
		new_patterns,
	})
}

/// Whether `request` asks for anything beyond the registration itself. A
/// bare `track` of a tracked document is still refused as a double claim.
fn adds_something(request: &TrackRequest) -> bool {
	!request.sources.is_empty()
		|| !request.classes.is_empty()
		|| !request.owners.is_empty()
		|| request.schedule.is_some()
		|| request.url.is_some()
}

/// Whether `target` names `placement`. `--lockfile` without a directory
/// names any local lockfile.
fn names(target: &Target, placement: &Placement) -> bool {
	match (target, placement) {
		(Target::OnFile, Placement::OnFile)
		| (Target::Lockfile { directory: None }, Placement::Lockfile { .. }) => true,
		(
			Target::Lockfile {
				directory: Some(named),
			},
			Placement::Lockfile { directory },
		) => named == directory,
		(
			Target::Remote {
				project: named_project,
				owner: named,
			},
			Placement::Remote { project, owner },
		) => named == owner && named_project == project,
		_ => false,
	}
}

/// Confirms a registration against the discovery of the result, and refuses
/// a new pattern that matches nothing.
///
/// # Errors
///
/// Fails with [`MutateError::EmptyPattern`], or with
/// [`MutateError::RoundTrip`] when discovery does not find the declaration
/// where it was planned.
pub(in crate::mutate) fn confirm(
	before: &ConfigSet,
	after: &Inventory,
	pending: Pending,
) -> Result<Registered, MutateError> {
	let claim = rediscovered(after, &pending.placed, &pending.declared_in)?;
	let mut paths = Vec::new();
	let mut matches = Vec::new();
	for source in &claim.sources {
		match source {
			ResolvedSource::Path(path) => paths.push(path.path.clone()),
			ResolvedSource::Pattern(pattern) => {
				let found: Vec<RepoPath> =
					pattern.matches.iter().flatten().cloned().collect();
				let declared = declared(claim, pattern.index);

				// Not redundant with the check while planning. That check sees
				// only the requested patterns, not those inherited from a
				// predecessor, and verification refuses only fatal diagnostics,
				// while a pattern that matches nothing is a warning.
				if found.is_empty() && pending.new_patterns.contains(&declared) {
					return Err(MutateError::EmptyPattern {
						document: pending.placed.document(),
						pattern: declared,
					});
				}
				matches.push(PatternMatches {
					pattern: declared,
					matches: found,
				});
			}
		}
	}
	let placement = pending.placed.placement();
	let creates_root = pending.created
		&& matches!(&placement, Placement::Lockfile { directory } if matches!(
			before.root_status(directory), RootStatus::NotRoot | RootStatus::DirectoryConfig
		));

	Ok(Registered {
		inherited: pending.inherited,
		document: pending.placed.document(),
		placement,
		declared_in: pending.declared_in,
		created: pending.created,
		creates_root,
		extended: pending.extended,
		declaration: claim.declaration.clone(),
		dropped_classes: pending.dropped_classes,
		paths,
		matches,
	})
}

/// The one claim of `placed`'s document after the change, which must be
/// where `placed` says.
///
/// # Errors
///
/// Fails with [`MutateError::RoundTrip`] otherwise.
pub(in crate::mutate) fn rediscovered<'a>(
	after: &'a Inventory,
	placed: &Placed,
	declared_in: &Location,
) -> Result<&'a Claim, MutateError> {
	let claims: Vec<&'a Claim> = after
		.claims
		.iter()
		.filter(|claim| Placed::of(claim).is_ok_and(|found| found == *placed))
		.collect();
	match claims.as_slice() {
		[claim] => Ok(claim),
		_ => Err(MutateError::RoundTrip {
			path: declared_in.file.clone(),
		}),
	}
}

/// Checks that `path` can be registered: a tracked document that is not one
/// of Source Sentry's own files, and that nothing claims.
///
/// # Errors
///
/// Fails with [`MutateError::NotADocument`],
/// [`MutateError::DocumentNotFound`], or as [`unclaimed`] does.
fn unclaimed_local<S: Snapshot>(
	repo: &Repo<'_, S>,
	path: &RepoPath,
) -> Result<(), MutateError> {
	if crate::claims::is_source_sentry_file(path) {
		return Err(MutateError::NotADocument { path: path.clone() });
	}
	if !repo.tracked.contains(path) {
		return Err(MutateError::DocumentNotFound {
			path: path.clone(),
			spellings: repo.spellings(path),
		});
	}
	unclaimed(repo, &DocumentId::Local(path.clone()))
}

/// Checks that nothing claims `document`, in this project or, for a remote
/// identity, in another project's owner lockfiles, and that discovery
/// reports no configuration or integrity error about it.
///
/// # Errors
///
/// Fails with [`MutateError::AlreadyClaimed`] or
/// [`MutateError::DocumentHasErrors`].
fn unclaimed<S: Snapshot>(
	repo: &Repo<'_, S>,
	document: &DocumentId,
) -> Result<(), MutateError> {
	let sites: Vec<Location> = repo
		.inventory
		.claims_of(document)
		.map(Claim::location)
		.chain(
			repo
				.inventory
				.elsewhere
				.get(document)
				.into_iter()
				.flatten()
				.cloned(),
		)
		.collect();
	if !sites.is_empty() {
		return Err(MutateError::AlreadyClaimed {
			document: document.clone(),
			sites,
		});
	}
	repo.refuse_errors(document, &[])
}

/// Checks that `path` may carry an on-file declaration: its adapter is
/// `md-utf8`, and no other document uses it as a source.
///
/// # Errors
///
/// Fails with [`MutateError::NotDeclarationCapable`] or
/// [`MutateError::UsedAsSource`].
pub(in crate::mutate) fn on_file_allowed<S: Snapshot>(
	repo: &Repo<'_, S>,
	configs: &ConfigSet,
	path: &RepoPath,
) -> Result<(), MutateError> {
	let adapter = configs.adapter(path);
	if !adapter.is_some_and(Adapter::carries_declaration) {
		return Err(MutateError::NotDeclarationCapable {
			document: DocumentId::Local(path.clone()),
			adapter,
		});
	}
	let dependents = repo.dependents_of(path);
	if dependents.is_empty() {
		Ok(())
	} else {
		Err(MutateError::UsedAsSource {
			document: DocumentId::Local(path.clone()),
			dependents,
		})
	}
}
