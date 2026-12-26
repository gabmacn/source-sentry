//! The inventory: what discovery found in one snapshot.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::{Diagnostic, DiagnosticKind, Location, Version};
use crate::config::Series;
use crate::model::{Declaration, DocumentId, RepoPath, Retired};
use crate::ports::Revision;

pub use crate::model::Attestation;

/// Everything discovery found in one snapshot: claims, tombstones,
/// dependencies between documents, unclaimed files, series membership and
/// diagnostics.
///
/// Built by [`discover`](super::discover). Every list is sorted, so two
/// discoveries of the same snapshot are equal. Problems never stop
/// discovery: each is recorded in [`Inventory::diagnostics`], and the rest of
/// the inventory holds whatever could still be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
	/// The project whose declarations this inventory contains.
	pub project: RepoPath,
	/// All project roots in the snapshot, for former declaration sites.
	pub projects: BTreeSet<RepoPath>,
	/// The project's configured time zone, as written, in which people read
	/// its dates.
	pub time_zone: String,
	/// The snapshot this inventory describes.
	pub revision: Revision,
	/// Every lockfile of the project, local and remote, in path order,
	/// including those that failed to parse, then each enclosing lockfile that
	/// holds entries for the project's documents.
	pub lockfiles: Vec<LockfileInfo>,
	/// Every claim, sorted by document, then by the file and field that
	/// declare it. A document with more than one claim has a
	/// [`DoubleClaim`](super::DiagnosticKind::DoubleClaim) diagnostic, and
	/// all of its claims are kept.
	pub claims: Vec<Claim>,
	/// Every tombstone, sorted by document, then by lockfile, then by its
	/// position there, oldest retirement first.
	pub tombstones: Vec<Tombstone>,
	/// Every remote identity that another project's owner lockfiles track,
	/// with the entries that track it there. An identity may appear in only
	/// one owner lockfile in the repository, so one that this project
	/// tracks too is a [`DoubleClaim`](super::DiagnosticKind::DoubleClaim).
	pub elsewhere: BTreeMap<DocumentId, BTreeSet<Location>>,
	/// Every edge from a document to a source that is itself a
	/// lockfile-tracked document, sorted and without repeats.
	/// Sealed records contribute none.
	pub dependencies: Vec<Dependency>,
	/// Every unclaimed file, sorted by path.
	pub unclaimed: Vec<Unclaimed>,
	/// Every series in effect anywhere, with its ordered members, sorted by
	/// scope and name. A series without members is
	/// listed too.
	pub series: Vec<SeriesMembers>,
	/// Every problem found, sorted by location, then by kind.
	pub diagnostics: Vec<Diagnostic>,
}

impl Inventory {
	/// Combines inventories for one atomic operation spanning projects. Repeated
	/// stranded declarations and diagnostics are retained only once.
	pub fn extend(&mut self, other: Self) {
		self.lockfiles.extend(other.lockfiles);
		self
			.lockfiles
			.sort_by(|left, right| left.path.cmp(&right.path));
		self
			.lockfiles
			.dedup_by(|left, right| left.path == right.path);
		self.claims.extend(other.claims);
		self.claims.sort_by(claim_order);
		self
			.claims
			.dedup_by(|left, right| claim_order(left, right).is_eq());

		self.tombstones.extend(other.tombstones);
		self.tombstones.sort_by(tombstone_order);
		self.tombstones.dedup();
		for (document, locations) in other.elsewhere {
			self
				.elsewhere
				.entry(document)
				.or_default()
				.extend(locations);
		}
		// An entry of a project combined here is one of this inventory's
		// claims now, not a claim elsewhere.
		let claimed: BTreeSet<Location> =
			self.claims.iter().map(Claim::location).collect();
		self.elsewhere.retain(|_, locations| {
			locations.retain(|location| !claimed.contains(location));
			!locations.is_empty()
		});
		self.dependencies.extend(other.dependencies);
		self.dependencies.sort();
		self.dependencies.dedup();
		self.unclaimed.extend(other.unclaimed);
		self.unclaimed.sort();
		self.unclaimed.dedup();
		self.series.extend(other.series);
		self.series.sort_by(series_order);
		self.series.dedup();
		self.diagnostics.extend(other.diagnostics);
		self
			.diagnostics
			.sort_by(|left, right| left.sort_key().cmp(&right.sort_key()));
		self.diagnostics.dedup();
	}

	/// Whether any diagnostic is a configuration or integrity error, which
	/// exits 3.
	#[must_use]
	pub fn has_errors(&self) -> bool {
		self
			.diagnostics
			.iter()
			.any(|diagnostic| diagnostic.severity().is_fatal())
	}

	/// The configuration and integrity errors that concern `document`, which
	/// refuse most changes to it.
	pub fn errors_of<'a>(
		&'a self,
		document: &DocumentId,
	) -> impl Iterator<Item = &'a Diagnostic> + use<'a> {
		let document = document.clone();
		self.diagnostics.iter().filter(move |diagnostic| {
			diagnostic.severity().is_fatal() && diagnostic.concerns(&document)
		})
	}

	/// The claims of `document`: none when it is untracked, one normally,
	/// and more for a double claim. The iterator keeps its own copy of
	/// `document`, which may therefore be a temporary.
	pub fn claims_of<'a>(
		&'a self,
		document: &DocumentId,
	) -> impl Iterator<Item = &'a Claim> + use<'a> {
		let document = document.clone();
		self
			.claims
			.iter()
			.filter(move |claim| claim.document == document)
	}

	/// The documents that `document` depends on through its sources, which
	/// [`ResolvedSource`]s name and which are themselves lockfile-tracked
	/// documents. Evaluation derives `upstream-stale` from them.
	/// The iterator keeps its own copy of `document`, which may therefore be
	/// a temporary.
	pub fn upstreams_of<'a>(
		&'a self,
		document: &DocumentId,
	) -> impl Iterator<Item = &'a RepoPath> + use<'a> {
		let document = document.clone();
		self
			.dependencies
			.iter()
			.filter(move |dependency| dependency.dependent == document)
			.map(|dependency| &dependency.upstream)
	}

	/// The local lockfile whose authority covers `path`: the nearest one in
	/// a directory that contains it. This is where `track` would
	/// list `path`. `None` when no local lockfile contains it.
	#[must_use]
	pub fn lockfile_for(&self, path: &RepoPath) -> Option<&LockfileInfo> {
		let project = crate::config::project_of(&self.projects, path);
		nearest_lockfile(
			self.lockfiles.iter().filter(|lockfile| {
				crate::config::project_of(&self.projects, &lockfile.path) == project
			}),
			path,
		)
	}

	/// The error from the unreadable local lockfile whose authority covers
	/// `path`, if discovery could not read its declarations.
	#[must_use]
	pub fn unreadable_local_lockfile(
		&self,
		path: &RepoPath,
	) -> Option<&Diagnostic> {
		let lockfile = self.lockfile_for(path).filter(|file| !file.parsed)?;
		self.diagnostics.iter().find(|diagnostic| {
			matches!(
				diagnostic.kind,
				DiagnosticKind::InvalidLockfile | DiagnosticKind::InvalidSchedule
			) && diagnostic.location.file == lockfile.path
		})
	}

	/// The series that `path` belongs to, with its membership, when it is a
	/// member of exactly one.
	#[must_use]
	pub fn series_of(
		&self,
		path: &RepoPath,
	) -> Option<(&SeriesMembers, &SeriesMember)> {
		self.series.iter().find_map(|series| {
			series
				.members
				.iter()
				.find(|member| &member.path == path)
				.map(|member| (series, member))
		})
	}

	/// The newest strictly earlier member of `path`'s series with a live
	/// declaration. Sealed declarations qualify; tombstones do not.
	#[must_use]
	pub fn predecessor(&self, path: &RepoPath) -> Option<&Claim> {
		let (series, member) = self.series_of(path)?;
		series
			.members
			.iter()
			.rev()
			.filter(|earlier| earlier.version < member.version)
			.find_map(|earlier| {
				self
					.claims_of(&DocumentId::Local(earlier.path.clone()))
					.next()
			})
	}
}

/// The order of [`Inventory::claims`]: by document, then by the file and
/// field that declare it.
pub(super) fn claim_order(left: &Claim, right: &Claim) -> Ordering {
	(&left.document, &left.declared_in, &left.field).cmp(&(
		&right.document,
		&right.declared_in,
		&right.field,
	))
}

/// The order of [`Inventory::tombstones`]: by document, then by lockfile,
/// then by position in the lockfile's list, oldest retirement first.
///
/// The tombstones of one document in one lockfile have fields that differ
/// only in their final `[<index>]`, so a shorter field has a smaller index,
/// and fields of equal length compare as their indices do.
pub(super) fn tombstone_order(left: &Tombstone, right: &Tombstone) -> Ordering {
	(
		&left.document,
		&left.lockfile,
		left.field.len(),
		&left.field,
	)
		.cmp(&(
			&right.document,
			&right.lockfile,
			right.field.len(),
			&right.field,
		))
}

/// The order of [`Inventory::series`]: by scope, then by name, as discovery
/// lists them. The anchor tells apart the series of two projects that share
/// a scope and a name.
fn series_order(left: &SeriesMembers, right: &SeriesMembers) -> Ordering {
	(&left.series.scope, &left.series.name, &left.series.anchor).cmp(&(
		&right.series.scope,
		&right.series.name,
		&right.series.anchor,
	))
}

/// The local lockfile among `lockfiles` whose directory is the nearest that
/// strictly contains `path`, parsed or not.
pub(crate) fn nearest_lockfile<'a>(
	lockfiles: impl IntoIterator<Item = &'a LockfileInfo>,
	path: &RepoPath,
) -> Option<&'a LockfileInfo> {
	lockfiles
		.into_iter()
		.filter_map(|lockfile| match &lockfile.kind {
			LockfileKind::Local { directory }
				if path != directory && path.starts_with(directory) =>
			{
				Some((directory.components().count(), lockfile))
			}
			LockfileKind::Local { .. } | LockfileKind::Remote { .. } => None,
		})
		.max_by_key(|(depth, _)| *depth)
		.map(|(_, lockfile)| lockfile)
}

/// A lockfile that discovery found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockfileInfo {
	/// Where it lives.
	pub path: RepoPath,
	/// Whether it is local or a remote owner's.
	pub kind: LockfileKind,
	/// Whether it parsed. When it did not, none of its documents or
	/// tombstones appear in the inventory, an
	/// [`InvalidLockfile`](super::DiagnosticKind::InvalidLockfile) or
	/// [`InvalidSchedule`](super::DiagnosticKind::InvalidSchedule) diagnostic
	/// says why, and a mutation must not rewrite it.
	pub parsed: bool,
}

/// The two kinds of lockfile.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LockfileKind {
	/// `<directory>/source-sentry.lock`, whose authority is its directory's
	/// subtree minus the subtrees of nested lockfiles.
	Local {
		/// The directory that holds it, which its keys are relative to.
		directory: RepoPath,
	},
	/// `.source-sentry/remotes/<owner>.lock`.
	Remote {
		/// The owner, which also names the paired config.
		owner: String,
	},
}

/// How a document is tracked.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
	/// By the `source-sentry` key of the document's own frontmatter.
	OnFile,
	/// By the `source-sentry.lock` whose authority covers the document.
	LocalLockfile,
	/// By a remote owner lockfile.
	RemoteLockfile {
		/// The owner, whose paired config supplies the document's defaults
		/// through [`remote_settings`](crate::config::ConfigSet::remote_settings).
		owner: String,
	},
}

/// Whether a claimed document exists in the snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Presence {
	/// The snapshot has the file.
	Present,
	/// A lockfile lists a local file that the snapshot lacks. The claim has a
	/// [`MissingDocument`](super::DiagnosticKind::MissingDocument) or
	/// [`MissingRecord`](super::DiagnosticKind::MissingRecord) diagnostic.
	Missing,
	/// A remote document, whose existence Source Sentry cannot know.
	Unknown,
}

/// One declaration of a document: on-file, or an entry of a lockfile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
	/// The document claimed.
	pub document: DocumentId,
	/// How it is tracked.
	pub mode: Mode,
	/// The file that holds the declaration: the document itself when
	/// on-file, otherwise the lockfile.
	pub declared_in: RepoPath,
	/// The declaration's field in that file: `source-sentry` in
	/// frontmatter, or `documents["<key>"]` in a lockfile.
	pub field: String,
	/// The declaration as written.
	pub declaration: Declaration,
	/// The declaration's sources, resolved, in declared order. A source that
	/// could not be resolved is left out and has a diagnostic; each entry
	/// names its index in [`Declaration::sources`].
	pub sources: Vec<ResolvedSource>,
	/// Whether the document exists.
	pub presence: Presence,
	/// Where each declaration field starts, by its diagnostic path, such as
	/// `source-sentry.classes[1]` or `documents["docs/a.md"].classes[1]`.
	pub lines: BTreeMap<String, u64>,
}

impl Claim {
	/// Where the declaration is, with the line where it begins when known:
	/// its entry's key in a lockfile, or the `source-sentry` key in
	/// frontmatter.
	#[must_use]
	pub fn location(&self) -> Location {
		self.location_of(self.field.clone())
	}

	/// Where `field` of the declaration is, with its line when known.
	#[must_use]
	pub fn location_of(&self, field: String) -> Location {
		let line = self.lines.get(&field).copied();
		Location::field(self.declared_in.clone(), field).at(line, None)
	}

	/// Whether the document is a sealed record, whose sources are frozen.
	/// Only local lockfile entries can be.
	#[must_use]
	pub fn is_sealed(&self) -> bool {
		self.declaration.seal.is_some()
	}

	/// Every current source path, without repeats: each path source, and
	/// each current match of each pattern. A sealed record's
	/// patterns are not expanded, so only its path sources appear.
	#[must_use]
	pub fn source_paths(&self) -> BTreeSet<&RepoPath> {
		let mut paths = BTreeSet::new();
		for source in &self.sources {
			match source {
				ResolvedSource::Path(source) => {
					paths.insert(&source.path);
				}
				ResolvedSource::Pattern(source) => {
					paths.extend(source.matches.iter().flatten());
				}
			}
		}
		paths
	}
}

/// A declared source, resolved against the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedSource {
	/// A single path.
	Path(ResolvedPath),
	/// A pattern, with its current matches and its attested members.
	Pattern(ResolvedPattern),
}

impl ResolvedSource {
	/// The source's index in [`Declaration::sources`].
	#[must_use]
	pub fn index(&self) -> usize {
		match self {
			Self::Path(source) => source.index,
			Self::Pattern(source) => source.index,
		}
	}
}

/// A path source, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPath {
	/// The index in [`Declaration::sources`].
	pub index: usize,
	/// The canonical path.
	pub path: RepoPath,
	/// Whether the snapshot has it. A missing source of a live obligation
	/// has a [`MissingSource`](super::DiagnosticKind::MissingSource)
	/// diagnostic; a sealed record's sources are frozen, so theirs is only
	/// recorded.
	pub exists: bool,
	/// The attestation, or `None` when the source was never attested.
	pub attestation: Option<Attestation>,
}

/// A pattern source, resolved and expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPattern {
	/// The index in [`Declaration::sources`].
	pub index: usize,
	/// The pattern resolved against the repository root, written with a
	/// leading `/`, such as `/docs/*.md` for `*.md` declared in
	/// `docs/a.md`.
	pub glob: String,
	/// The tracked paths it matches now, or `None` for a sealed record,
	/// whose patterns are not expanded. Evaluation compares them
	/// with [`ResolvedPattern::members`] to find additions and removals.
	pub matches: Option<BTreeSet<RepoPath>>,
	/// The members as last attested, by canonical path. A member whose path
	/// cannot be resolved is left out and has a diagnostic.
	pub members: BTreeMap<RepoPath, Attestation>,
}

/// A tombstone left by `retire`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tombstone {
	/// The retired document.
	pub document: DocumentId,
	/// The lockfile that holds the tombstone.
	pub lockfile: RepoPath,
	/// Its field there: `retired["<key>"][<index>]`.
	pub field: String,
	/// Who retired it, and when, and the seal of a retired record.
	pub retired: Retired,
	/// Whether a file exists at the retired path again. A local path may be
	/// reused, and is then claimed anew or unclaimed. Remote
	/// documents are [`Presence::Unknown`].
	pub presence: Presence,
	/// Where each tombstone field starts, by its diagnostic path, such as
	/// `retired["docs/a.md"][0].completed`.
	pub lines: BTreeMap<String, u64>,
}

impl Tombstone {
	/// Where `field` of the tombstone is, with its line when known.
	#[must_use]
	pub fn location_of(&self, field: String) -> Location {
		let line = self.lines.get(&field).copied();
		Location::field(self.lockfile.clone(), field).at(line, None)
	}
}

/// One document depending on another through a source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dependency {
	/// The document with the source.
	pub dependent: DocumentId,
	/// The source, which is a lockfile-tracked document.
	pub upstream: RepoPath,
}

/// An eligible file inside a root that nothing claims.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unclaimed {
	/// The file.
	pub path: RepoPath,
	/// The root whose scan found it, which supplies its default classes.
	pub root: RepoPath,
	/// The predecessor whose declaration registration would inherit, if any.
	/// `None` while registration would be refused, because of an error that
	/// concerns the file or because the lockfile that governs it cannot be
	/// read.
	pub inherit_from: Option<RepoPath>,
}

/// A series and its members, ordered by version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesMembers {
	/// The series, whose identity is its scope plus its name.
	pub series: Series,
	/// The members, from the oldest version to the newest, ties broken by
	/// path. A member whose version does not parse, or which matches more
	/// than one series, is left out and has a diagnostic; members with equal
	/// versions are kept and have a diagnostic.
	pub members: Vec<SeriesMember>,
}

/// One member of a series.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesMember {
	/// The member's path.
	pub path: RepoPath,
	/// Its version, parsed.
	pub version: Version,
	/// Whether it exists, is listed but missing, or is only retired.
	pub state: MemberState,
	/// Whether any declaration claims it. An unclaimed member is still a
	/// member.
	pub claimed: bool,
}

/// Why a path counts as a series member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemberState {
	/// The snapshot has the file.
	Present,
	/// A local lockfile lists the file, but the snapshot lacks it.
	Missing,
	/// Only a tombstone names the path, and the snapshot lacks it.
	Retired,
}
