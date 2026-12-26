//! `track`: registering a document as unattested.
//!
//! The lockfile helpers here are shared with `track --from` and `init`.

mod declaration;
mod extend;
mod lockfiles;
mod register;
mod schedule;

pub(super) use lockfiles::{
	carry_tombstones, lockfile_directory, prepare_lockfile,
	readable_nearest_lockfile,
};
pub(super) use register::{confirm, on_file_allowed, rediscovered, register};
use schedule::deadlines_computable;

use std::collections::BTreeSet;
use std::fmt;

use jiff::Timestamp;

use super::declare::SourceSpec;
use super::edits::Edits;
use super::repo::{Placed, Placement, Repo};
use super::verify::verify;
use super::{Inherited, MutateError, Planned, RenderContext};
use crate::claims::{Inventory, Location};
use crate::config::ConfigSet;
use crate::evaluate::settings::EffectiveSettings;
use crate::model::{
	ClassName, Declaration, DocumentId, RecordedPaths, RepoPath, Schedule,
};
use crate::ports::Snapshot;

/// Where to register a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
	/// In the document's own frontmatter. Only for documents whose adapter
	/// is `md-utf8`.
	OnFile,
	/// In a local lockfile.
	Lockfile {
		/// The lockfile's directory. By default, the nearest existing
		/// ancestor lockfile, or a new `source-sentry.lock` in the
		/// document's directory when there is none. An explicit directory
		/// must contain the document, with no nearer lockfile in between.
		directory: Option<RepoPath>,
	},
	/// In the owner lockfile `.source-sentry/remotes/<owner>.lock`, which is
	/// created when missing. Only for remote documents.
	Remote {
		/// The project that holds this remote owner.
		project: RepoPath,
		/// The owner.
		owner: String,
	},
}

impl Target {
	/// This target with its lockfile and project shown by `context`, as the
	/// placement it names, or the nearest local lockfile.
	pub fn display<'a, C: RenderContext + ?Sized>(
		&'a self,
		context: &'a C,
	) -> impl fmt::Display + 'a {
		fmt::from_fn(move |formatter| {
			let placement = match self {
				Self::Lockfile { directory: None } => {
					return formatter.write_str("in a local lockfile");
				}
				Self::OnFile => Placement::OnFile,
				Self::Lockfile {
					directory: Some(directory),
				} => Placement::Lockfile {
					directory: directory.clone(),
				},
				Self::Remote { project, owner } => Placement::Remote {
					project: project.clone(),
					owner: owner.clone(),
				},
			};

			write!(formatter, "{}", placement.display(context))
		})
	}
}

/// Writes the target with the paths the repository records.
impl fmt::Display for Target {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.display(&RecordedPaths).fmt(formatter)
	}
}

/// A resolved placement expressed as a registration target.
impl From<&Placement> for Target {
	fn from(placement: &Placement) -> Self {
		match placement {
			Placement::OnFile => Self::OnFile,
			Placement::Lockfile { directory } => Self::Lockfile {
				directory: Some(directory.clone()),
			},
			Placement::Remote { project, owner } => Self::Remote {
				project: project.clone(),
				owner: owner.clone(),
			},
		}
	}
}

/// What to register.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackRequest {
	/// The document: a local path, or a remote identity.
	pub document: DocumentId,
	/// Where to register it, when the caller names a placement. `None`
	/// registers it in the nearest local lockfile, or a new one in its
	/// directory. For a document that is already tracked, `track` adds to
	/// its declaration where it is: always without a target, and only when
	/// the target names that placement with one.
	pub target: Option<Target>,
	/// The sources to declare, unattested, in this order.
	pub sources: Vec<SourceSpec>,
	/// Classes to assign, which the repository config must declare. Empty
	/// to inherit them.
	pub classes: Vec<ClassName>,
	/// Owner identifiers. Empty to inherit them.
	pub owners: Vec<String>,
	/// A schedule that overrides the inherited one.
	pub schedule: Option<ScheduleRequest>,
	/// A link to a remote document. Remote documents only, and never part of
	/// the identity.
	pub url: Option<String>,
}

/// The schedule settings to declare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRequest {
	/// The grace, cadence and reread schedule. Each one that is absent keeps
	/// the value declared or inherited before.
	pub schedule: Schedule,
	/// The instant from which these settings must lead to deadlines that can
	/// be computed: when they are declared.
	pub at: Timestamp,
}

/// What `track` registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSummary {
	/// The registration.
	pub registered: Registered,
	/// Tombstones that a new lockfile takes over from the lockfile that
	/// listed them, because only the nearest lockfile may hold them.
	pub carried: Vec<CarriedTombstone>,
}

/// One registered document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registered {
	/// The predecessor and declaration copied before command-line additions.
	pub inherited: Option<Inherited>,
	/// The document.
	pub document: DocumentId,
	/// Where its declaration lives.
	pub placement: Placement,
	/// The file and field of the declaration.
	pub declared_in: Location,
	/// Whether the plan creates that lockfile.
	pub created: bool,
	/// Whether the new local lockfile makes its directory a documentation root.
	pub creates_root: bool,
	/// Whether the document was already tracked, so the plan adds to its
	/// declaration instead of registering it.
	pub extended: bool,
	/// The declaration. A new one carries no attestation and no review; an
	/// extended one keeps those it had, and its new sources are unattested.
	pub declaration: Declaration,
	/// The classes that the document inherits from the configuration without
	/// this plan, and that its declared classes replace.
	pub dropped_classes: Vec<ClassName>,
	/// Canonical repository paths of the declared path sources, in order.
	pub paths: Vec<RepoPath>,
	/// What each declared pattern matches now.
	pub matches: Vec<PatternMatches>,
}

/// The files one pattern matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternMatches {
	/// The pattern, as declared.
	pub pattern: String,
	/// The tracked files it matches, sorted.
	pub matches: Vec<RepoPath>,
}

/// A document whose whole tombstone list moves with a lockfile change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CarriedTombstone {
	/// The retired document.
	pub document: DocumentId,
	/// The lockfile it leaves.
	pub from: RepoPath,
	/// The lockfile it joins.
	pub to: RepoPath,
}

/// Plans registering a document as unattested: its declared sources carry
/// no oids and no reviews, and the document has no `reviewed`.
/// Classes, owners and a schedule are optional.
/// A new series entry starts with the newest earlier declared entry's
/// settings and rebased sources, without reviews, seal or completion.
/// Options add to that declaration as they do when extending a document.
///
/// The declaration goes in the document's frontmatter, in a local lockfile,
/// or in a remote owner's lockfile, as [`Target`] describes. A missing
/// lockfile is created. A new local lockfile nested in another one's
/// authority takes over that lockfile's tombstones below its directory.
///
/// # Errors
///
/// Refuses, planning nothing:
///
/// - a document that is already claimed ([`MutateError::AlreadyClaimed`]),
///   since that would be a double claim;
/// - a local document that the snapshot lacks, one of Source Sentry's own
///   files, or a document with configuration or integrity errors;
/// - a target that does not fit the document's kind, and a `url` for a
///   local document;
/// - on-file tracking of a document whose adapter is not `md-utf8`, or that
///   is a source of another document;
/// - a lockfile directory that does not contain the document, or with a
///   nearer lockfile in between, and a new lockfile that would
///   take authority over another lockfile's entries;
/// - a local document whose nearest lockfile cannot be read
///   ([`MutateError::InvalidLockfile`]), since it may already list the
///   document, or entries that a new nested lockfile would take over;
/// - a local document whose entry stands in a lockfile that was deleted only
///   from the working tree ([`MutateError::LockfileDeleted`]), or may stand
///   in one that is missing in a merge conflict
///   ([`MutateError::LockfileUnmerged`]);
/// - a remote document while an owner lockfile of any project cannot be read
///   ([`MutateError::InvalidLockfile`],
///   [`MutateError::InvalidOwnerLockfileName`]), since it may already list
///   the identity;
/// - a source path that does not resolve or is not tracked, a remote
///   document's source that is not `/`-rooted, a source that is
///   the document itself, a repeated source, and a new pattern that matches
///   nothing ([`MutateError::EmptyPattern`]);
/// - an undeclared class, an empty owner, an invalid owner name or an
///   invalid schedule;
/// - a grace period that leads past the calendar
///   ([`MutateError::GraceOutOfRange`]), and a cadence or a reread schedule
///   without a due date that can be computed ([`MutateError::NoDueDate`]);
/// - an inherited source that cannot be re-expressed or registered;
/// - a change that would introduce any other configuration or integrity
///   error, such as a dependency cycle.
///
/// Fails when the backend fails.
pub fn track<S: Snapshot>(
	snapshot: &S,
	configs: &ConfigSet,
	inventory: &Inventory,
	request: &TrackRequest,
) -> Result<Planned<TrackSummary>, MutateError> {
	let repo = Repo::new(snapshot, inventory)?;
	let mut edits = Edits::default();
	let mut carried = Vec::new();
	let pending = register(&repo, configs, &mut edits, &mut carried, request)?;
	let plan = edits.finish(&repo)?;
	let after = verify(&repo, &plan)?;
	let registered = confirm(configs, &after, pending)?;
	if let Some(schedule) = &request.schedule {
		for claim in after.claims_of(&request.document) {
			let settings = EffectiveSettings::of_claim_in(configs, claim);
			deadlines_computable(configs, &settings, &claim.declaration, schedule)?;
		}
	}

	Ok(Planned {
		plan,
		summary: TrackSummary {
			registered,
			carried,
		},
	})
}

/// A registration planned in [`Edits`], to confirm once discovery has seen
/// the result.
pub(super) struct Pending {
	/// The declaration copied before command-line additions.
	inherited: Option<Inherited>,
	/// The document where its declaration is planned.
	placed: Placed,
	declared_in: Location,
	created: bool,
	extended: bool,
	/// The inherited classes that the declaration replaces.
	dropped_classes: Vec<ClassName>,
	/// The patterns this plan declares, as written, which must match a file.
	/// Patterns declared before may have lost their matches since; that is
	/// for `check` to report, not a reason to refuse the plan.
	new_patterns: BTreeSet<String>,
}
