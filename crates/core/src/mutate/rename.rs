//! Updating declarations after a document has been moved in git.

pub(super) mod sources;
mod validate;

use super::edits::Edits;
use super::lost::refuse_lost_document;
use super::repo::{LockfileEntry, Placed, Repo};
use super::track::{on_file_allowed, readable_nearest_lockfile, rediscovered};
use super::verify::{CARRIED, validate_contexts, verify_renamed};
use super::{MutateError, Planned};
use crate::adapters::frontmatter;
use crate::claims::{DiagnosticKind, Inventory, Location, Mode, Version};
use crate::config::{ConfigSet, Scope};
use crate::model::{
	CadenceSetting, Declaration, DocumentId, Lifecycle, Rename, RepoPath, Review,
};
use crate::ports::{History, Revision, Snapshot};

/// The old and new filesystem identities, resolved by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameRequest {
	/// Who records the rename; names containing `@` are refused.
	pub by: Option<String>,
	/// When it is recorded, truncated to the second.
	pub at: jiff::Timestamp,
	/// The declared document whose file has already been moved.
	pub old: DocumentId,
	/// Its tracked destination, without an independent declaration.
	pub new: DocumentId,
}

/// One source spelling or reviewed member affected by a rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenamedSource {
	/// The document whose declaration changes, using its destination path.
	pub document: DocumentId,
	/// The old spelling.
	pub before: String,
	/// The new spelling, or the unchanged spelling for an unmatched pattern.
	pub after: String,
	/// What the plan does with this source.
	pub kind: RenameSourceKind,
}

/// How a source is affected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameSourceKind {
	/// An earlier document path is re-expressed for another project.
	Provenance,
	/// A path source is re-expressed or follows the renamed document.
	Path,
	/// A pattern is re-expressed for the moved document's directory.
	Pattern,
	/// A reviewed pattern member follows the document and keeps its review.
	Member,
	/// A pattern no longer matches the renamed member and remains unchanged.
	UnmatchedPattern,
	/// A sealed record retains its historical member outside the pattern.
	UnmatchedSealedPattern,
}

/// The document's place in a series before or after the rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameSeries {
	/// The scope in which the series is defined.
	pub scope: Scope,
	/// Its name.
	pub name: String,
	/// The parsed version at this path.
	pub version: Version,
}

/// Everything the rename preserves or changes, for confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameSummary {
	/// Effective settings under the source and destination projects.
	pub settings: super::SettingsPreview,
	/// The source project.
	pub project_before: RepoPath,
	/// The destination project.
	pub project_after: RepoPath,
	/// The old path.
	pub old: RepoPath,
	/// The destination path.
	pub new: RepoPath,
	/// Where the declaration was written before the file moved.
	pub from: Location,
	/// Where the declaration will be written.
	pub to: Location,
	/// Each source spelling and reviewed member affected by the move.
	pub sources: Vec<RenamedSource>,
	/// Series membership at the old path.
	pub series_before: Option<RenameSeries>,
	/// Series membership at the destination path.
	pub series_after: Option<RenameSeries>,
	/// Whether the document has completed a window of a series' cadence that
	/// it leaves, so that the window loses that credit.
	pub loses_credit: bool,
}

/// Plans updating Source Sentry's records after a document is moved.
///
/// Both identities must be local. The old file must be absent, and the new
/// file must be tracked and present. A lockfile declaration moves to the
/// nearest destination lockfile, or a new one beside the destination. Its
/// old tombstones stay in place. Relative sources and reviewed members are
/// re-expressed, retaining every review, seal and completion.
///
/// An on-file declaration must have existed at the old path in `HEAD`, and
/// arrive unchanged in the new file. This proves that the destination's
/// declaration travelled with the file rather than belonging to a different
/// document. No history walk or content-based rename guessing is performed.
///
/// Errors that the document's sources had before the rename, such as a
/// missing source, stay with the declaration and do not refuse the plan.
/// Neither does a series error of the old path that the new path does not
/// have, such as an invalid or a duplicate version, since the rename
/// resolves it.
///
/// # Errors
///
/// Refuses remote identities, files that have not been moved, an untracked
/// destination, independent destination declarations, ambiguous on-file
/// provenance, sources that cannot be re-expressed, conflicting reviewed
/// members, broken seals, series errors that the new path has, other errors
/// that either path already has, and newly introduced configuration or
/// integrity errors. A nearest lockfile of the destination that cannot be
/// read also refuses ([`MutateError::InvalidLockfile`]), since it may already
/// list the destination. So does one of the old path when no declaration of
/// the document is found, since it may hold that declaration. Fails when the
/// backend cannot read the repository.
pub fn rename<S: Snapshot, H: History>(
	snapshot: &S,
	history: &H,
	configs: &ConfigSet,
	inventory: &Inventory,
	request: &RenameRequest,
) -> Result<Planned<RenameSummary>, MutateError> {
	let (old, new) = validate::paths(snapshot, request)?;
	let combined = all_projects(snapshot, configs, inventory)?;
	let inventory = &combined;
	let repo = Repo::new(snapshot, inventory)?;
	let destination_configs = ConfigSet::load_project(snapshot, new)?;
	validate_contexts(&destination_configs)?;
	let (mut declaration, original, from) = origin(
		&repo,
		history,
		request,
		configs,
		&destination_configs,
		old,
		new,
	)?;
	let mut edits = Edits::default();
	let destination =
		destination(&repo, &mut edits, &original, &destination_configs, new)?;
	let to = destination.location()?;
	let unmoved = declaration.clone();
	let mut changes = Vec::new();
	super::settings::validate_classes(&destination_configs, &declaration)?;
	sources::rebase(
		&mut declaration,
		configs.project(),
		destination_configs.project(),
		old,
		new,
		&mut changes,
	)?;
	let review = Review::new(
		request.at,
		super::repo::checked_reviewer(request.by.as_deref())?,
	);
	declaration.renamed.push(Rename {
		at: review.at,
		by: review.by,
		from: old
			.strip_prefix(destination_configs.project())
			.map_or_else(|| format!(":/{old}"), |relative| format!("/{relative}")),
	});
	let settings = settings_preview(
		(configs, &original, &unmoved, &from),
		(&destination_configs, &destination, &declaration, &to),
	)?;
	let carried = matches!(original, Placed::OnFile(_));
	if !carried {
		edits.place(&repo, &original, None)?;
	}
	sources::update(
		destination_configs.project(),
		&request.new,
		&mut declaration,
		old,
		new,
		&mut changes,
	)?;
	let moved = sources::moved(
		(old, configs.project(), &unmoved),
		(new, destination_configs.project(), &declaration),
		&repo.tracked,
	);
	if carried {
		edits.renamed_frontmatter(old, new, declaration);
	} else {
		edits.place(&repo, &destination, Some(declaration))?;
	}
	update_dependents(
		&repo,
		request,
		old,
		new,
		carried,
		&mut edits,
		&mut changes,
	)?;
	let plan = edits.finish(&repo)?;
	let after = verify_renamed(&repo, &plan, &moved)?;
	let renamed = rediscovered(&after, &destination, &to)?;
	validate::integrity(&repo, &after, renamed, configs, old, new)?;

	let (series_before, series_after, loses_credit) = series_change(
		(configs, inventory, old, &unmoved),
		(&destination_configs, &after, new),
	);

	Ok(Planned {
		plan,
		summary: RenameSummary {
			settings,
			project_before: configs.project().clone(),
			project_after: destination_configs.project().clone(),
			old: old.clone(),
			new: new.clone(),
			from,
			to,
			sources: changes,
			series_before,
			series_after,
			loses_credit,
		},
	})
}

/// The declaration's settings before and after the rename, each read from
/// its configs, placement, declaration and location.
fn settings_preview(
	before: (&ConfigSet, &Placed, &Declaration, &Location),
	after: (&ConfigSet, &Placed, &Declaration, &Location),
) -> Result<super::SettingsPreview, MutateError> {
	let effective = |(configs, placed, declaration, location)| {
		super::settings::effective(configs, placed, declaration, location)
	};
	let mut settings =
		super::settings::preview(effective(before), effective(after));
	settings.configuration = super::settings::configuration_changes(
		(before.0, before.1),
		(after.0, after.1),
	)?;

	Ok(settings)
}

/// An actionable refusal tied to both requested identities.
fn refused(request: &RenameRequest, reason: &'static str) -> MutateError {
	MutateError::RenameRefused {
		old: request.old.clone(),
		new: request.new.clone(),
		reason,
	}
}

/// The errors about a document's place in its series. They come from its
/// path, so a rename can resolve them; [`validate::integrity`] refuses those
/// that the new path has.
const SERIES: &[DiagnosticKind] = &[
	DiagnosticKind::InvalidVersion,
	DiagnosticKind::SeriesOverlap,
	DiagnosticKind::DuplicateVersion,
];

/// The declaration to carry and its original site. A missing origin, the
/// [`CARRIED`] errors and the [`SERIES`] errors of the old path are
/// tolerated; other errors must be corrected first. `old` and `new` are the
/// request's two paths.
fn origin<S: Snapshot, H: History>(
	repo: &Repo<'_, S>,
	history: &H,
	request: &RenameRequest,
	configs: &ConfigSet,
	destination_configs: &ConfigSet,
	old: &RepoPath,
	new: &RepoPath,
) -> Result<(Declaration, Placed, Location), MutateError> {
	if repo.inventory.claims_of(&request.old).next().is_some() {
		let claim = repo.claim(&request.old)?;
		let mut tolerated = vec![
			DiagnosticKind::MissingDocument,
			DiagnosticKind::MissingRecord,
		];
		tolerated.extend_from_slice(CARRIED);
		tolerated.extend_from_slice(SERIES);
		repo.refuse_errors(&request.old, &tolerated)?;
		if repo.inventory.claims_of(&request.new).next().is_some() {
			return Err(refused(
				request,
				"the destination already has a declaration; choose an unclaimed destination",
			));
		}
		return Ok((
			claim.declaration.clone(),
			Placed::of(claim)?,
			claim.location(),
		));
	}
	let previous = committed_declaration(repo.snapshot, history, configs, old)?;
	let Some(previous) = previous else {
		// An unreadable lockfile may hold the declaration.
		readable_nearest_lockfile(repo, &mut Edits::default(), old)?;

		// A document that has just moved is still claimed at its old path, in
		// a lockfile. The new file is not a spelling of the old path.
		let mut spellings = repo.document_spellings(old);
		spellings.retain(|path| path != new);
		if !spellings.is_empty() {
			return Err(MutateError::NotTracked {
				document: request.old.clone(),
				retired: false,
				spellings,
			});
		}

		return Err(refused(
			request,
			"the old path has no live declaration; restore it, or commit its on-file declaration before moving it",
		));
	};
	let claims: Vec<_> = repo.inventory.claims_of(&request.new).collect();
	if !matches!(
		claims.as_slice(),
		[] | [crate::claims::Claim {
			mode: Mode::OnFile,
			..
		}]
	) {
		return Err(refused(
			request,
			"the destination already has a declaration; choose an unclaimed destination",
		));
	}
	let bytes = repo.snapshot.read(new)?;
	let arrived = frontmatter::read_in_project(configs.project(), old, &bytes)
		.map_err(|error| MutateError::InvalidFrontmatter {
			document: new.clone(),
			error,
		})?;
	if arrived.as_ref() != Some(&previous) {
		return Err(refused(
			request,
			"the destination declaration does not match the old file's committed frontmatter; restore the carried declaration before renaming",
		));
	}
	if committed_declaration(repo.snapshot, history, destination_configs, new)?
		.is_some()
	{
		return Err(refused(
			request,
			"the destination already had an on-file declaration; choose an unclaimed destination",
		));
	}
	Ok((
		previous,
		Placed::OnFile(old.clone()),
		Location::field(old.clone(), crate::claims::FRONTMATTER_FIELD),
	))
}

/// Reads a path's declaration at `HEAD` when its configured adapter carries
/// declarations. Provenance comes from this path alone.
fn committed_declaration<S: Snapshot, H: History>(
	snapshot: &S,
	history: &H,
	configs: &ConfigSet,
	path: &RepoPath,
) -> Result<Option<Declaration>, MutateError> {
	let Some(adapter) = configs
		.adapter(path)
		.filter(|adapter| adapter.carries_declaration())
		.filter(|_| !crate::claims::is_source_sentry_file(path))
	else {
		return Ok(None);
	};

	let Revision::WorkingTree { head: Some(head) } = snapshot.revision() else {
		return Ok(None);
	};
	let Some(oid) = history
		.blobs_at(head, std::slice::from_ref(path))?
		.pop()
		.flatten()
	else {
		return Ok(None);
	};
	let Some(bytes) = history.blob(&oid)? else {
		return Ok(None);
	};
	adapter
		.read_declaration(configs.project(), path, &bytes)
		.map_err(|error| MutateError::InvalidFrontmatter {
			document: path.clone(),
			error,
		})
}

/// Membership at a declared or unclaimed path. Config matching covers the
/// old path after an on-file declaration has already travelled away.
fn membership(
	inventory: &Inventory,
	path: &RepoPath,
	configs: &ConfigSet,
) -> Option<RenameSeries> {
	if let Some((series, member)) = inventory.series_of(path) {
		return Some(RenameSeries {
			scope: series.series.scope.clone(),
			name: series.series.name.clone(),
			version: member.version.clone(),
		});
	}
	let settings = configs.settings(&path.parent().unwrap_or(RepoPath::ROOT));
	let found = settings.series_of(path);
	let [(series, version)] = found.as_slice() else {
		return None;
	};
	Some(RenameSeries {
		scope: series.scope.clone(),
		name: series.name.clone(),
		version: Version::parse(series.version_kind, version).ok()?,
	})
}

/// The document's membership of a series before and after the rename, and
/// whether it leaves a series in whose cadence it can hold a credit.
///
/// Each side is the configs of the document's project, the inventory and the
/// path; the first also has the declaration as it was at the old path.
fn series_change(
	(configs, inventory, old, declaration): (
		&ConfigSet,
		&Inventory,
		&RepoPath,
		&Declaration,
	),
	(destination_configs, after, new): (&ConfigSet, &Inventory, &RepoPath),
) -> (Option<RenameSeries>, Option<RenameSeries>, bool) {
	let series_before = membership(inventory, old, configs);
	let series_after = membership(after, new, destination_configs);

	let leaves = series_before.as_ref().is_some_and(|before| {
		configs.project() != destination_configs.project()
			|| series_after.as_ref().is_none_or(|after| {
				before.scope != after.scope || before.name != after.name
			})
	});
	let loses_credit = leaves && earns_credit(configs, old, declaration);

	(series_before, series_after, loses_credit)
}

/// Whether `declaration`, at `path`, can hold a credit in its series'
/// cadence: the series has a cadence, and the document is complete under
/// its lifecycle.
fn earns_credit(
	configs: &ConfigSet,
	path: &RepoPath,
	declaration: &Declaration,
) -> bool {
	let settings = configs.settings(&path.parent().unwrap_or(RepoPath::ROOT));
	let found = settings.series_of(path);
	let [(series, _)] = found.as_slice() else {
		return false;
	};

	let complete = match series.lifecycle {
		Lifecycle::Living => declaration.completed.is_some(),
		Lifecycle::RecordsOnly => declaration.seal.is_some(),
	};
	let own = series.schedule.as_ref().map(|schedule| &schedule.cadence);
	let has_cadence = match own {
		Some(CadenceSetting::Set(_)) => true,
		Some(CadenceSetting::Remove) => false,
		Some(CadenceSetting::Inherit) | None => configs
			.settings(&series.anchor)
			.defaults
			.cadence
			.is_some_and(|cadence| cadence.value.is_some()),
	};

	complete && has_cadence
}

/// Updates source references in every affected project, preserving their
/// reviews. `old` and `new` are the request's two paths.
fn update_dependents<S: Snapshot>(
	repo: &Repo<'_, S>,
	request: &RenameRequest,
	old: &RepoPath,
	new: &RepoPath,
	carried: bool,
	edits: &mut Edits,
	changes: &mut Vec<RenamedSource>,
) -> Result<(), MutateError> {
	for claim in &repo.inventory.claims {
		if claim.document == request.old
			|| (carried && claim.document == request.new)
		{
			continue;
		}
		let mut declaration = claim.declaration.clone();
		if sources::update(
			&crate::config::project_of(&repo.inventory.projects, &claim.declared_in),
			&claim.document,
			&mut declaration,
			old,
			new,
			changes,
		)? {
			edits.set(repo, claim, Some(declaration))?;
		}
	}
	Ok(())
}

/// Reads every project so references to the renamed document can all be rewritten.
fn all_projects<S: Snapshot>(
	snapshot: &S,
	configs: &ConfigSet,
	inventory: &Inventory,
) -> Result<Inventory, MutateError> {
	let mut combined = inventory.clone();
	for project in configs
		.projects()
		.iter()
		.filter(|project| *project != configs.project())
	{
		let other = ConfigSet::load_project(snapshot, project)?;
		combined.extend(crate::claims::discover(snapshot, &other)?);
	}
	Ok(combined)
}

/// Places the document at `new`, where `original` placed it at its old
/// path, under the destination project's adapters: on file, or in the
/// nearest lockfile of `new`. Both paths are local, so a declaration in a
/// lockfile is a local entry.
///
/// # Errors
///
/// Fails when `new` cannot carry a declaration on file, and with
/// [`MutateError::InvalidLockfile`] when its nearest lockfile cannot be
/// read, since that lockfile may already list `new`. Fails as
/// [`refuse_lost_document`] does when an earlier entry of `new` stands in a
/// lockfile that was deleted only from the working tree.
fn destination<S: Snapshot>(
	repo: &Repo<'_, S>,
	edits: &mut Edits,
	original: &Placed,
	configs: &ConfigSet,
	new: &RepoPath,
) -> Result<Placed, MutateError> {
	let on_file = matches!(original, Placed::OnFile(_));
	if on_file {
		on_file_allowed(repo, configs, new)?;
	}

	let nearest = readable_nearest_lockfile(repo, edits, new)?;
	let placed = if on_file {
		Placed::OnFile(new.clone())
	} else {
		Placed::Lockfile(LockfileEntry::Local {
			path: new.clone(),
			directory: nearest
				.unwrap_or_else(|| new.parent().unwrap_or(RepoPath::ROOT)),
		})
	};

	refuse_lost_document(repo, new, &placed)?;
	Ok(placed)
}
