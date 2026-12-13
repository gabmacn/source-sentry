//! Explicit path boundaries on a backwards declaration-history walk.

use jiff::Timestamp;

use super::{Query, Site, SiteKind, TombstoneLineage};
use crate::model::{
	Declaration, DocumentId, Rename, RepoPath, Retired, resolve_project_source,
};
use crate::ports::{BackendError, BackendErrorKind};

/// Evidence read at the active identity for one historical commit.
#[derive(Default)]
pub(super) struct Evidence {
	/// Matching obligations or completion markers across declaring sites.
	pub(super) occurrences: usize,
	/// Matching markers in live declarations, independently of tombstones.
	pub(super) live_occurrences: usize,
	/// An authoritative declaration could not be read.
	pub(super) unreadable: bool,
	/// A matching tombstone carries the active chain at this commit.
	pub(super) tombstone_keeps_chain: bool,
	/// Rename markers from readable declarations, with resolved identities.
	markers: Vec<Link>,
}

impl Evidence {
	/// Keeps only a declaration's explicit path boundaries, without copying
	/// its sources and reviews for every clock question.
	pub(super) fn record(
		&mut self,
		project: &RepoPath,
		declaration: &Declaration,
	) -> Result<(), BackendError> {
		for rename in &declaration.renamed {
			self.markers.push(Link::new(project, rename)?);
		}
		Ok(())
	}
}

/// A rename marker with its former path resolved, independent of spelling.
#[derive(PartialEq, Eq)]
struct Link {
	/// The former repository identity.
	from: RepoPath,
	/// Informational instant, used only to identify the exact marker.
	at: Timestamp,
	/// Informational recorder, used only to identify the exact marker.
	by: Option<String>,
}

impl Link {
	/// Resolves a validated marker at its declaring project.
	fn new(project: &RepoPath, rename: &Rename) -> Result<Self, BackendError> {
		Ok(Self {
			from: resolve_project_source(project, None, &rename.from).map_err(
				|error| BackendError::new(BackendErrorKind::Io, error.to_string()),
			)?,
			at: rename.at,
			by: rename.by.clone(),
		})
	}
}

/// The active document and the boundaries still ahead in the backwards walk.
pub(super) struct Provenance {
	/// The current historical identity.
	document: DocumentId,
	/// The sites for that identity, nearest lockfiles first.
	sites: Vec<Site>,
	/// Known projects used to read each historical site's rooted spellings.
	projects: std::collections::BTreeSet<RepoPath>,
	/// The rename chain, and how far the walk has followed it.
	chain: Chain,
	/// Which tombstones at the original identity can confirm the chain.
	tombstone: TombstoneLineage,
}

/// A walk's rename chain. Crossing a boundary needs a link, so a walk that
/// knows no chain is still at the query's own identity.
enum Chain {
	/// No live or historical declaration has supplied a chain yet. The walk
	/// is at the query's own identity.
	Unknown,
	/// The chain's boundaries, oldest first. The walk is still at the
	/// query's own identity, so its batched blobs still apply.
	Original(Vec<Link>),
	/// The boundaries still ahead, oldest first, after the walk crossed at
	/// least one to a former identity.
	Crossed(Vec<Link>),
}

impl Chain {
	/// The boundaries still ahead, oldest first.
	fn links(&self) -> &[Link] {
		match self {
			Self::Unknown => &[],
			Self::Original(links) | Self::Crossed(links) => links,
		}
	}
}

impl Provenance {
	/// Starts with an explicit chain when available, or learns it when the
	/// former live declaration first appears during the walk.
	pub(super) fn new(query: &Query) -> Result<Self, BackendError> {
		let chain = if query.renamed.is_empty() {
			Chain::Unknown
		} else {
			Chain::Original(
				query
					.renamed
					.iter()
					.map(|rename| Link::new(&query.project, rename))
					.collect::<Result<_, _>>()?,
			)
		};
		Ok(Self {
			document: query.document.clone(),
			sites: query.sites.clone(),
			projects: query.projects.clone(),
			chain,
			tombstone: query.tombstone.clone(),
		})
	}

	/// The active historical identity.
	pub(super) fn document(&self) -> &DocumentId {
		&self.document
	}

	/// Its possible declaring files.
	pub(super) fn sites(&self) -> &[Site] {
		&self.sites
	}

	/// Whether the query's original batched blob view can be used.
	pub(super) fn original(&self) -> bool {
		!matches!(self.chain, Chain::Crossed(_))
	}

	/// The former identity's declaring paths for an additional batched read.
	pub(super) fn paths(&self) -> Vec<RepoPath> {
		self.sites.iter().map(|site| site.path.clone()).collect()
	}

	/// Whether the original identity's tombstone confirms the active chain.
	/// An earlier identity's tombstones can belong to a different incarnation.
	pub(super) fn tombstones_keep_chain(
		&self,
		project: &RepoPath,
		tombstones: &[Retired],
	) -> Result<bool, BackendError> {
		let Chain::Original(links) = &self.chain else {
			return Ok(false);
		};
		let retirement = match &self.tombstone {
			TombstoneLineage::None => return Ok(false),
			TombstoneLineage::Retirement(review) => Some(review),
			TombstoneLineage::Chain => None,
		};

		'candidates: for tombstone in tombstones {
			if retirement.is_some_and(|review| review != &tombstone.retired) {
				continue;
			}
			let Some(renamed) = &tombstone.renamed else {
				continue;
			};
			if renamed.len() != links.len() {
				continue;
			}

			for (rename, link) in renamed.iter().zip(links) {
				if Link::new(project, rename)? != *link {
					continue 'candidates;
				}
			}
			return Ok(true);
		}
		Ok(false)
	}

	/// Crosses a boundary only before its marker existed at the active path.
	/// Unreadable authoritative declarations never establish that boundary.
	/// Each successful call consumes one link, including when several renames
	/// were committed together or a chain returns to an earlier spelling.
	pub(super) fn follow(
		&mut self,
		evidence: &Evidence,
		required: usize,
		obligation: bool,
	) -> Result<bool, BackendError> {
		let recorded = &evidence.markers;
		// A retired incarnation may share its marker with a later live one.
		// Learn a chain only where this query actually names that live marker.
		let live =
			evidence.live_occurrences > 0 && evidence.occurrences == required;
		if matches!(self.chain, Chain::Unknown)
			&& !recorded.is_empty()
			&& (obligation || live)
		{
			self.chain = Chain::Original(
				evidence
					.markers
					.iter()
					.map(|link| Link {
						from: link.from.clone(),
						at: link.at,
						by: link.by.clone(),
					})
					.collect(),
			);
			return Ok(false);
		}
		if evidence.unreadable
			|| evidence.tombstone_keeps_chain
			|| recorded.starts_with(self.chain.links())
		{
			return Ok(false);
		}

		let (Chain::Original(links) | Chain::Crossed(links)) = &mut self.chain
		else {
			return Ok(false);
		};
		let Some(link) = links.pop() else {
			return Ok(false);
		};
		self.chain = Chain::Crossed(std::mem::take(links));

		let path = link.from;
		self.document = DocumentId::Local(path.clone());
		self.sites = vec![Site {
			project: crate::config::project_of(&self.projects, &path),
			path: path.clone(),
			kind: SiteKind::Frontmatter,
			former: false,
		}];
		let mut directory = path.parent();
		while let Some(current) = directory {
			let lockfile = current.join(crate::LOCKFILE_NAME).map_err(|error| {
				BackendError::new(BackendErrorKind::Io, error.to_string())
			})?;
			self.sites.push(Site {
				project: crate::config::project_of(&self.projects, &lockfile),
				path: lockfile,
				kind: SiteKind::LocalLockfile {
					directory: current.clone(),
				},
				former: true,
			});
			directory = current.parent();
		}
		Ok(true)
	}
}
