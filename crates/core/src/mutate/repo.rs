//! What every command reads: the snapshot's paths, the one claim of a
//! document, the errors discovery reports about it, canonical oids, and
//! where a declaration is placed.

use std::collections::BTreeSet;
use std::fmt;

use super::{MutateError, RenderContext};
use crate::claims::{
	Claim, DiagnosticKind, FRONTMATTER_FIELD, Inventory, Location, LockfileKind,
	Mode, SeriesMembers, case_variants, entry_field,
};
use crate::model::{
	DocumentId, Lifecycle, ObjectId, RecordedPaths, RemoteIdentity, RepoPath,
	is_owner_name,
};
use crate::ports::{BackendError, BackendErrorKind, Canonical, Snapshot};
use crate::{DIR_NAME, LOCKFILE_NAME, REMOTES_DIR_NAME};

/// Where a document's declaration lives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Placement {
	/// In the document's own frontmatter.
	OnFile,
	/// In the local lockfile `<directory>/source-sentry.lock`.
	Lockfile {
		/// The directory that holds the lockfile.
		directory: RepoPath,
	},
	/// In the remote owner lockfile `.source-sentry/remotes/<owner>.lock`.
	Remote {
		/// The project whose remotes directory holds this owner.
		project: RepoPath,
		/// The owner, which names the lockfile and its paired config.
		owner: String,
	},
}

impl Placement {
	/// Where `claim`'s declaration lives.
	#[must_use]
	pub fn of(claim: &Claim) -> Self {
		match &claim.mode {
			Mode::OnFile => Self::OnFile,
			Mode::LocalLockfile => Self::Lockfile {
				directory: claim.declared_in.parent().unwrap_or(RepoPath::ROOT),
			},
			Mode::RemoteLockfile { owner } => Self::Remote {
				project: claim
					.declared_in
					.parent()
					.and_then(|path| path.parent())
					.and_then(|path| path.parent())
					.unwrap_or(RepoPath::ROOT),
				owner: owner.clone(),
			},
		}
	}
}

impl Placement {
	/// This placement with its lockfile and project shown by `context`.
	pub fn display<'a, C: RenderContext + ?Sized>(
		&'a self,
		context: &'a C,
	) -> impl fmt::Display + 'a {
		fmt::from_fn(move |formatter| match self {
			Self::OnFile => formatter.write_str("on-file"),
			Self::Lockfile { directory } => write!(
				formatter,
				"in {}",
				context.file_in(directory, LOCKFILE_NAME)
			),
			Self::Remote { project, owner } => write!(
				formatter,
				"in the owner lockfile of `{owner}` in project {}",
				context.path(project)
			),
		})
	}
}

/// Writes the placement with the paths the repository records.
impl fmt::Display for Placement {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.display(&RecordedPaths).fmt(formatter)
	}
}

/// A document with where its declaration lives, in the combinations that
/// exist: a local document on file or in a local lockfile, and a remote
/// document in an owner lockfile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Placed {
	/// A local document whose declaration is in its own frontmatter.
	OnFile(RepoPath),
	/// A document whose declaration is an entry of a lockfile.
	Lockfile(LockfileEntry),
}

/// A document's entry in a lockfile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LockfileEntry {
	/// A local document in the local lockfile of `directory`.
	Local {
		/// The document.
		path: RepoPath,
		/// The directory that holds the lockfile.
		directory: RepoPath,
	},
	/// A remote document in the owner lockfile of `owner` in `project`.
	Remote {
		/// The document.
		identity: RemoteIdentity,
		/// The project whose remotes directory holds the owner.
		project: RepoPath,
		/// The owner, which names the lockfile.
		owner: String,
	},
}

impl Placed {
	/// `document` at `placement`.
	///
	/// # Errors
	///
	/// Fails with [`MutateError::TargetMismatch`] when the placement does
	/// not fit the document's kind.
	pub(super) fn new(
		document: &DocumentId,
		placement: Placement,
	) -> Result<Self, MutateError> {
		match (document, placement) {
			(DocumentId::Local(path), Placement::OnFile) => {
				Ok(Self::OnFile(path.clone()))
			}
			(DocumentId::Local(path), Placement::Lockfile { directory }) => {
				Ok(Self::Lockfile(LockfileEntry::Local {
					path: path.clone(),
					directory,
				}))
			}
			(DocumentId::Remote(identity), Placement::Remote { project, owner }) => {
				Ok(Self::Lockfile(LockfileEntry::Remote {
					identity: identity.clone(),
					project,
					owner,
				}))
			}
			(document, placement) => Err(MutateError::TargetMismatch {
				document: document.clone(),
				target: (&placement).into(),
			}),
		}
	}

	/// `claim`'s document where its declaration lives.
	///
	/// # Errors
	///
	/// Fails as [`Placed::new`] does, which discovery never lets happen.
	pub(super) fn of(claim: &Claim) -> Result<Self, MutateError> {
		Self::new(&claim.document, Placement::of(claim))
	}

	/// The document.
	pub(super) fn document(&self) -> DocumentId {
		match self {
			Self::OnFile(path)
			| Self::Lockfile(LockfileEntry::Local { path, .. }) => {
				DocumentId::Local(path.clone())
			}
			Self::Lockfile(LockfileEntry::Remote { identity, .. }) => {
				DocumentId::Remote(identity.clone())
			}
		}
	}

	/// Where the declaration lives.
	pub(super) fn placement(&self) -> Placement {
		match self {
			Self::OnFile(_) => Placement::OnFile,
			Self::Lockfile(LockfileEntry::Local { directory, .. }) => {
				Placement::Lockfile {
					directory: directory.clone(),
				}
			}
			Self::Lockfile(LockfileEntry::Remote { project, owner, .. }) => {
				Placement::Remote {
					project: project.clone(),
					owner: owner.clone(),
				}
			}
		}
	}

	/// The file and field where the declaration lives.
	///
	/// # Errors
	///
	/// Fails with [`MutateError::InvalidOwnerName`].
	pub(super) fn location(&self) -> Result<Location, MutateError> {
		match self {
			Self::OnFile(path) => {
				Ok(Location::field(path.clone(), FRONTMATTER_FIELD))
			}
			Self::Lockfile(LockfileEntry::Local { path, directory }) => {
				let key = path.strip_prefix(directory).unwrap_or(path.as_str());
				Ok(Location::field(
					lockfile_path(directory),
					entry_field("documents", key),
				))
			}
			Self::Lockfile(LockfileEntry::Remote {
				identity,
				project,
				owner,
			}) => Ok(Location::field(
				remote_lockfile_path(project, owner)?,
				entry_field("documents", &identity.to_string()),
			)),
		}
	}
}

/// The local lockfile of `directory`.
pub(super) fn lockfile_path(directory: &RepoPath) -> RepoPath {
	#[expect(
		clippy::expect_used,
		reason = "a canonical directory joined with a constant file name is \
		          always a valid path"
	)]
	directory
		.join(LOCKFILE_NAME)
		.expect("a directory and a file name form a path")
}

/// The owner lockfile of `owner`, after checking that the name can be a
/// file name of its own.
///
/// # Errors
///
/// Fails with [`MutateError::InvalidOwnerName`] unless `owner` is a valid
/// owner name; see [`is_owner_name`].
pub(super) fn remote_lockfile_path(
	project: &RepoPath,
	owner: &str,
) -> Result<RepoPath, MutateError> {
	let invalid = || MutateError::InvalidOwnerName {
		owner: owner.to_owned(),
	};
	if !is_owner_name(owner) {
		return Err(invalid());
	}
	project
		.join(&format!("{DIR_NAME}/{REMOTES_DIR_NAME}/{owner}.lock"))
		.map_err(|_| invalid())
}

/// The name recorded by default for a review, a seal, a retirement or a
/// rename, from the two names git's configuration gives: `reviewer`, the
/// value of `source-sentry.reviewer`, when it is set, or else `user_name`,
/// the value of `user.name`; `None` when both are unset or blank.
///
/// Each value is the one git uses, the one set last. A blank value counts
/// as unset, even if another level of git's configuration sets a name.
#[must_use]
pub fn default_reviewer(
	reviewer: Option<&str>,
	user_name: Option<&str>,
) -> Option<String> {
	let set = |value: &str| !value.trim().is_empty();

	reviewer
		.filter(|value| set(value))
		.or_else(|| user_name.filter(|value| set(value)))
		.map(str::to_owned)
}

/// Checks a reviewer's name before it is written: names only,
/// never emails, and never blank.
///
/// # Errors
///
/// Fails with [`MutateError::InvalidReviewer`] when the name is blank,
/// contains a control character, or contains `@`, which would make it an
/// email address or part of one.
pub fn checked_reviewer(
	reviewer: Option<&str>,
) -> Result<Option<String>, MutateError> {
	let Some(name) = reviewer else {
		return Ok(None);
	};
	let reason = if name.trim().is_empty() {
		Some("it is blank; omit it to use the default name, if one is configured")
	} else if name.chars().any(char::is_control) {
		Some("it contains a control character")
	} else if name.contains('@') {
		Some("only names are recorded, never email addresses")
	} else {
		None
	};
	match reason {
		Some(reason) => Err(MutateError::InvalidReviewer {
			reviewer: name.to_owned(),
			reason,
		}),
		None => Ok(Some(name.to_owned())),
	}
}

/// The snapshot and its inventory, as one command reads them.
pub(super) struct Repo<'a, S> {
	/// The snapshot that the inventory was discovered from.
	pub(super) snapshot: &'a S,
	/// The inventory.
	pub(super) inventory: &'a Inventory,
	/// Every tracked path of the snapshot.
	pub(super) tracked: BTreeSet<RepoPath>,
}

impl<'a, S: Snapshot> Repo<'a, S> {
	/// Reads the snapshot's paths.
	///
	/// # Errors
	///
	/// Fails when the backend cannot list them.
	pub(super) fn new(
		snapshot: &'a S,
		inventory: &'a Inventory,
	) -> Result<Self, MutateError> {
		Ok(Self {
			snapshot,
			inventory,
			tracked: snapshot.paths()?.into_iter().collect(),
		})
	}

	/// The one claim of `document`.
	///
	/// # Errors
	///
	/// Fails with [`MutateError::DocumentHasErrors`] if a declaration could
	/// not be read, [`MutateError::NotTracked`] when nothing claims it,
	/// [`MutateError::TrackedElsewhere`] for a remote claim in another project, or
	/// [`MutateError::DoubleClaim`] when more than one declaration does.
	pub(super) fn claim(
		&self,
		document: &DocumentId,
	) -> Result<&'a Claim, MutateError> {
		let inventory = self.inventory;
		let claims: Vec<&'a Claim> = inventory
			.claims
			.iter()
			.filter(|claim| &claim.document == document)
			.collect();
		match claims.as_slice() {
			[claim] => Ok(claim),
			// A declaration that cannot be read makes no claim; its errors,
			// not `track`, are what to fix.
			[] => {
				self.refuse_errors(document, &[])?;
				if let DocumentId::Local(path) = document
					&& let Some(diagnostic) = inventory.unreadable_local_lockfile(path)
				{
					return Err(MutateError::DocumentHasErrors {
						document: document.clone(),
						diagnostics: vec![diagnostic.clone()],
					});
				}

				if let Some(sites) = inventory.elsewhere.get(document) {
					return Err(MutateError::TrackedElsewhere {
						document: document.clone(),
						sites: sites.iter().cloned().collect(),
					});
				}

				Err(MutateError::NotTracked {
					document: document.clone(),
					spellings: match document {
						DocumentId::Local(path) => self.document_spellings(path),
						DocumentId::Remote(_) => Vec::new(),
					},
					retired: inventory
						.tombstones
						.iter()
						.any(|tombstone| &tombstone.document == document),
				})
			}
			_ => Err(MutateError::DoubleClaim {
				document: document.clone(),
				sites: claims.iter().map(|claim| claim.location()).collect(),
			}),
		}
	}

	/// The files of the snapshot that differ from `path` only in letter case,
	/// for a refusal of `path`; none when the snapshot holds `path` itself.
	pub(super) fn spellings(&self, path: &RepoPath) -> Vec<RepoPath> {
		case_variants(path, &self.tracked)
	}

	/// [`Repo::spellings`], and the claimed documents that differ from `path`
	/// only in letter case, since a claimed document may have been deleted or
	/// moved.
	pub(super) fn document_spellings(&self, path: &RepoPath) -> Vec<RepoPath> {
		let claimed = self.inventory.claims.iter().filter_map(|claim| match &claim
			.document
		{
			DocumentId::Local(path) => Some(path),
			DocumentId::Remote(_) => None,
		});

		case_variants(path, self.tracked.iter().chain(claimed))
	}

	/// Refuses when discovery reports a configuration or integrity error
	/// that concerns `document`, other than the kinds in `tolerated`. Warnings
	/// never refuse.
	///
	/// # Errors
	///
	/// Fails with [`MutateError::DocumentHasErrors`], listing the errors.
	pub(super) fn refuse_errors(
		&self,
		document: &DocumentId,
		tolerated: &[DiagnosticKind],
	) -> Result<(), MutateError> {
		let diagnostics: Vec<_> = self
			.inventory
			.errors_of(document)
			.filter(|diagnostic| !tolerated.contains(&diagnostic.kind))
			.cloned()
			.collect();
		if diagnostics.is_empty() {
			Ok(())
		} else {
			Err(MutateError::DocumentHasErrors {
				document: document.clone(),
				diagnostics,
			})
		}
	}

	/// The canonical values of `paths`, in order, which must all be tracked.
	///
	/// # Errors
	///
	/// Fails when the backend fails, or returns a different number of values
	/// than paths.
	pub(super) fn canonical(
		&self,
		paths: &[RepoPath],
	) -> Result<Vec<Canonical>, MutateError> {
		if paths.is_empty() {
			return Ok(Vec::new());
		}
		let values = self.snapshot.canonical_oids(paths)?;
		if values.len() != paths.len() {
			return Err(MutateError::Backend(BackendError::new(
				BackendErrorKind::Git,
				format!(
					"the backend returned {} canonical oids for {} paths",
					values.len(),
					paths.len()
				),
			)));
		}
		Ok(values)
	}

	/// The canonical oids of `paths`, in order, which must all be tracked.
	///
	/// # Errors
	///
	/// Fails as [`Repo::canonical`] does, and with
	/// [`MutateError::NotCanonical`] for the first path whose canonical value
	/// is not an oid.
	pub(super) fn oids(
		&self,
		paths: &[RepoPath],
	) -> Result<Vec<ObjectId>, MutateError> {
		paths
			.iter()
			.zip(self.canonical(paths)?)
			.map(|(path, canonical)| match canonical {
				Canonical::Oid(oid) => Ok(oid),
				Canonical::Refused(reason) => Err(MutateError::NotCanonical {
					path: path.clone(),
					reason,
				}),
			})
			.collect()
	}

	/// The canonical oid of one tracked path.
	///
	/// # Errors
	///
	/// Fails as [`Repo::oids`] does.
	pub(super) fn oid(&self, path: &RepoPath) -> Result<ObjectId, MutateError> {
		self.oids(std::slice::from_ref(path))?.pop().ok_or_else(|| {
			MutateError::Backend(BackendError::new(
				BackendErrorKind::Git,
				format!("the backend returned no canonical oid for {path}"),
			))
		})
	}

	/// The `living` series whose newest entry is `path`, if any.
	pub(super) fn living_head(
		&self,
		path: &RepoPath,
	) -> Option<&'a SeriesMembers> {
		let inventory = self.inventory;
		inventory.series.iter().find(|series| {
			series.series.lifecycle == Lifecycle::Living
				&& series.members.last().is_some_and(|head| &head.path == path)
		})
	}

	/// The directory of the nearest local lockfile whose authority covers
	/// `path`.
	pub(super) fn nearest_lockfile(&self, path: &RepoPath) -> Option<RepoPath> {
		self.inventory.lockfile_for(path).and_then(|lockfile| {
			match &lockfile.kind {
				LockfileKind::Local { directory } => Some(directory.clone()),
				LockfileKind::Remote { .. } => None,
			}
		})
	}

	/// The directories of the local lockfiles strictly between `document`
	/// and `directory`: inside `directory`, and holding `document` in their
	/// subtree. The nearest to `document` comes first. A lockfile that failed
	/// to parse is included.
	pub(super) fn lockfiles_between(
		&self,
		document: &RepoPath,
		directory: &RepoPath,
	) -> Vec<RepoPath> {
		let mut between: Vec<RepoPath> = self
			.inventory
			.lockfiles
			.iter()
			.filter_map(|lockfile| match &lockfile.kind {
				LockfileKind::Local { directory: inner }
					if inner != directory
						&& inner.starts_with(directory)
						&& inner != document
						&& document.starts_with(inner) =>
				{
					Some(inner.clone())
				}
				LockfileKind::Local { .. } | LockfileKind::Remote { .. } => None,
			})
			.collect();
		between.sort_by_key(|inner| std::cmp::Reverse(inner.components().count()));
		between
	}

	/// The documents that the local lockfile at `lockfile` lists, sorted.
	pub(super) fn entries_of(&self, lockfile: &RepoPath) -> Vec<DocumentId> {
		self
			.inventory
			.claims
			.iter()
			.filter(|claim| {
				claim.mode == Mode::LocalLockfile && &claim.declared_in == lockfile
			})
			.map(|claim| claim.document.clone())
			.collect()
	}

	/// The documents whose live sources include `path`: each path source and
	/// each current pattern match, sealed records excepted.
	pub(super) fn dependents_of(&self, path: &RepoPath) -> Vec<DocumentId> {
		let mut dependents: Vec<DocumentId> = self
			.inventory
			.claims
			.iter()
			.filter(|claim| {
				!claim.is_sealed()
					&& claim.document != DocumentId::Local(path.clone())
					&& claim.source_paths().contains(path)
			})
			.map(|claim| claim.document.clone())
			.collect();
		dependents.sort();
		dependents.dedup();
		dependents
	}
}
