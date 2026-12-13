//! The files that may declare a document across history, and the rename
//! lineage that a drift search follows.

use super::super::history::{
	Condition, Query, Site, SiteKind, TombstoneLineage,
};
use super::super::scopes::Scopes;
use crate::LOCKFILE_NAME;
use crate::claims::{Claim, Inventory, Mode};
use crate::config::ConfigSet;
use crate::model::{DocumentId, RepoPath};

/// The projects, each with its configs and its discovery, whose
/// declarations are read for a drift question's source that the evaluated
/// inventory does not track: a document of another project. Reading a
/// declaration evaluates nothing of that project.
#[derive(Default)]
pub(in crate::evaluate::run) struct Elsewhere<'a> {
	pub(in crate::evaluate::run) projects: Vec<(&'a ConfigSet, &'a Inventory)>,
}

impl Elsewhere<'_> {
	/// The query that reads the declaration of `document` in the project
	/// that owns it, as [`lineage`] or [`retired_lineage`] builds it there. A
	/// document of a project that is not among these, or that this project
	/// neither tracks nor has retired, has none.
	pub(super) fn lineage(&self, document: &DocumentId) -> Option<Query> {
		let DocumentId::Local(path) = document else {
			return None;
		};
		let (configs, inventory) = self
			.projects
			.iter()
			.find(|(configs, _)| configs.owns(path))?;
		inventory
			.claims_of(document)
			.next()
			.and_then(|claim| {
				lineage(claim, inventory, &mut Scopes::new(configs, None))
			})
			.or_else(|| retired_lineage(document, inventory))
	}
}

/// The query that reads the declaration of `claim`'s document, found in
/// `inventory`, when it is a renamed document, so that a drift search
/// follows it to its earlier paths. A document that was never renamed has
/// none and is searched at its path alone. Of several claims of one
/// document, the caller passes the first.
pub(super) fn lineage(
	claim: &Claim,
	inventory: &Inventory,
	scopes: &mut Scopes<'_>,
) -> Option<Query> {
	if claim.declaration.renamed.is_empty() {
		return None;
	}
	Some(Query {
		project: inventory.project.clone(),
		projects: inventory.projects.clone(),
		renamed: claim.declaration.renamed.clone(),
		tombstone: TombstoneLineage::None,
		document: claim.document.clone(),
		sites: sites(claim, inventory, scopes),
		condition: Condition::Declared,
	})
}

/// The query that reads the declaration that `document`, a document that
/// `inventory` has retired and no longer tracks, had before its
/// retirement, so that a drift search follows it to its earlier paths if
/// it was renamed. Use the stored chain when the tombstones agree on one.
/// Otherwise the search can still learn a chain from the last committed
/// live declaration. A document without a tombstone has no query.
pub(super) fn retired_lineage(
	document: &DocumentId,
	inventory: &Inventory,
) -> Option<Query> {
	if !matches!(document, DocumentId::Local(_)) {
		return None;
	}
	let mut tombstones = inventory
		.tombstones
		.iter()
		.filter(|tombstone| &tombstone.document == document)
		.peekable();
	let first = *tombstones.peek()?;
	let project = crate::config::project_of(&inventory.projects, &first.lockfile);
	let mut shared_renames = first.retired.renamed.as_ref();
	let mut sites = Vec::new();
	for tombstone in tombstones {
		let owner =
			crate::config::project_of(&inventory.projects, &tombstone.lockfile);
		if owner != project || tombstone.retired.renamed.as_ref() != shared_renames
		{
			shared_renames = None;
		}
		if !sites
			.iter()
			.any(|site: &Site| site.path == tombstone.lockfile)
		{
			sites.push(local_lockfile_site(owner, tombstone.lockfile.clone()));
		}
	}
	let mut query = historical_lineage(document, inventory, sites);
	if let Some(renamed) = shared_renames.filter(|renamed| !renamed.is_empty()) {
		query.project = project;
		query.renamed.clone_from(renamed);
		query.tombstone = TombstoneLineage::Chain;
	}
	Some(query)
}

/// Looks for previously committed renames of a pattern member that has
/// left the pattern. The walk begins at the last matching path.
pub(super) fn removed_lineage(path: &RepoPath, inventory: &Inventory) -> Query {
	historical_lineage(&DocumentId::Local(path.clone()), inventory, Vec::new())
}

/// A query that learns renames from committed declarations, beginning with
/// the supplied authoritative sites and then checking former sites.
fn historical_lineage(
	document: &DocumentId,
	inventory: &Inventory,
	mut sites: Vec<Site>,
) -> Query {
	add_former_sites(document, inventory, &mut sites);
	Query {
		project: inventory.project.clone(),
		projects: inventory.projects.clone(),
		renamed: Vec::new(),
		tombstone: TombstoneLineage::None,
		document: document.clone(),
		sites,
		condition: Condition::Declared,
	}
}

/// The files that may declare `claim`'s document in any commit: its own
/// frontmatter when its adapter can carry a declaration, and the local
/// lockfile whose authority covers it; or a remote document's owner
/// lockfile. A remote document's other owner lockfiles are listed during
/// the walk, at each commit where its own does not settle the question.
pub(in crate::evaluate::run) fn sites(
	claim: &Claim,
	inventory: &Inventory,
	scopes: &mut Scopes<'_>,
) -> Vec<Site> {
	let path = match &claim.document {
		DocumentId::Local(path) => path,
		DocumentId::Remote(_) => {
			return vec![Site {
				project: inventory.project.clone(),
				path: claim.declared_in.clone(),
				kind: SiteKind::RemoteLockfile,
				former: false,
			}];
		}
	};
	let mut sites = Vec::new();
	let carries = claim.mode == Mode::OnFile
		|| scopes
			.directory(&path.parent().unwrap_or(RepoPath::ROOT))
			.adapter(path)
			.is_some_and(|mapping| mapping.value.adapter.carries_declaration());
	if carries {
		sites.push(Site {
			project: inventory.project.clone(),
			path: path.clone(),
			kind: SiteKind::Frontmatter,
			former: false,
		});
	}
	let lockfile = match claim.mode {
		Mode::LocalLockfile => Some(claim.declared_in.clone()),
		Mode::OnFile | Mode::RemoteLockfile { .. } => inventory
			.lockfile_for(path)
			.map(|lockfile| lockfile.path.clone()),
	};
	if let Some(lockfile) = lockfile {
		sites.push(local_lockfile_site(
			crate::config::project_of(&inventory.projects, &lockfile),
			lockfile,
		));
	}
	add_former_sites(&claim.document, inventory, &mut sites);
	sites
}

/// The site of the local lockfile at `path`.
pub(in crate::evaluate::run) fn local_lockfile_site(
	project: RepoPath,
	path: RepoPath,
) -> Site {
	let directory = path.parent().unwrap_or(RepoPath::ROOT);
	Site {
		project,
		path,
		kind: SiteKind::LocalLockfile { directory },
		former: false,
	}
}

/// Adds to `sites` the files that may have declared `document` before a
/// move, and are not already among them: for a local document, its own
/// frontmatter and the lockfile of every directory above it, whether they
/// can declare it now or not. A remote document has none here: its former
/// owner lockfiles are listed during the walk, commit by commit.
pub(in crate::evaluate::run) fn add_former_sites(
	document: &DocumentId,
	inventory: &Inventory,
	sites: &mut Vec<Site>,
) {
	let mut add = |site: Site| {
		if !sites.iter().any(|known| known.path == site.path) {
			sites.push(site);
		}
	};
	match document {
		DocumentId::Local(path) => {
			// Its own frontmatter, whatever adapter reads it now: an on-file
			// declaration may have moved out when the adapter changed.
			add(Site {
				project: crate::config::project_of(&inventory.projects, path),
				path: path.clone(),
				kind: SiteKind::Frontmatter,
				former: true,
			});
			let mut directory = path.parent();
			while let Some(current) = directory {
				if let Ok(lockfile) = current.join(LOCKFILE_NAME) {
					add(Site {
						former: true,
						..local_lockfile_site(
							crate::config::project_of(&inventory.projects, &lockfile),
							lockfile,
						)
					});
				}
				directory = current.parent();
			}
		}
		DocumentId::Remote(_) => {}
	}
}
