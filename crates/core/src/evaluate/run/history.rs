//! When new obligations and completions were introduced: predicates that read
//! historical declarations.
//!
//! Each [`Query`] names a document, the files that may declare it, and a
//! [`Condition`]. [`starts`] turns every query into a predicate for
//! [`introduced_at`], so all of them share one first-parent walk. A
//! predicate reads the declaring files' blobs at each commit through
//! [`History::blob`] and parses them, and the parses are cached by blob oid,
//! so a lockfile that many documents share, or a file that does not change
//! between commits, is parsed once.
//!
//! # Declaring files
//!
//! A local document's declaration is looked for in its own frontmatter, when
//! its adapter can carry one, and in the local lockfile whose authority
//! covers it. Both are read whatever the document's current mode, so a
//! declaration moved between frontmatter and a lockfile in one commit keeps
//! its history. A remote document's declaration is read
//! from its owner lockfile.
//!
//! Former sites are read too, so that a move between lockfiles also keeps
//! its history: for a local document, the lockfile of every directory above
//! it; for a remote document, every other owner's lockfile, in its own
//! project and in every other, since it may move between projects. That
//! includes a project that has since lost its marker, at the commits that
//! still hold the marker. A remote document's current owner lockfile is read
//! first, and the owner lockfiles of a commit are listed, once per commit,
//! only when that lockfile does not settle the commit, so the walk reads no
//! history older than its clocks need. The former projects of a commit are
//! looked for last, when no current project settles it either, and a
//! directory that did not change since the last search is not read again.
//!
//! # Renames
//!
//! A query follows its document's renames to the earlier paths, up to the
//! commit that introduced each rename. [`drifts`] applies the same rule to
//! a renamed document that another document cites as a source, so its
//! drift is read at the path it had at each commit.
//!
//! # Projects
//!
//! A `/` spelling starts at the root of its declaration's project, so adding
//! or removing a project marker changes what the same text names. A local
//! declaration that holds such a spelling is therefore resolved against the
//! project markers of the commit it is read from, not those of the evaluated
//! snapshot. The markers are looked up only for such a declaration, or for a
//! file that does not parse, and only below the repository root, which is
//! always a project.
//!
//! # Files that cannot be read
//!
//! A declaring file that fails to parse at a commit never helps the document:
//! an obligation is taken to exist there, so its clock starts no later, and a
//! seal or a completion is taken to be absent, so it counts no earlier.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use jiff::Timestamp;

use crate::adapters::frontmatter;
use crate::adapters::lockfile::{LocalLockfile, RemoteLockfile};
use crate::evaluate::clock::{
	ClockError, Drift, ObligationStart, RunPredicate, SourceQuery,
	drift_sources_along, introduced_at,
};
use crate::model::{
	Attestation, Declaration, DocumentId, PatternSource, Retired, Review, Seal,
	SourceDecl, SourceGlob, resolve_project_source,
};
use crate::ports::{
	BackendError, BackendErrorKind, Commit, CommitId, History, ObjectId,
	RepoPath, Revision,
};
use crate::{CONFIG_NAME, DIR_NAME, REMOTES_DIR_NAME};

mod provenance;

use provenance::{Evidence, Provenance};

/// A file that may hold a document's declaration.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Site {
	/// The project that owns the declaring file in the evaluated snapshot.
	/// A commit whose project markers differ is read with its own.
	pub(super) project: RepoPath,
	/// The file.
	pub(super) path: RepoPath,
	/// How to read it.
	pub(super) kind: SiteKind,
	/// Whether this is only a lockfile that may have held the declaration
	/// before a move: one above a local document that is not the current
	/// one, or another owner's lockfile for a remote document. Such a file
	/// counts only where it parses and has the document; when it cannot be
	/// read, it is ignored, because it may never have concerned the
	/// document.
	pub(super) former: bool,
}

/// How a declaring file is read.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum SiteKind {
	/// The document's own frontmatter.
	Frontmatter,
	/// A local lockfile in this directory.
	LocalLockfile {
		/// The lockfile's directory, which its keys are relative to.
		directory: RepoPath,
	},
	/// A remote owner lockfile.
	RemoteLockfile,
}

/// What a predicate asks of a document's declaration at each commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Condition {
	/// A declaration of the document exists: "the addition of an
	/// unattested declaration".
	Declared,
	/// The declaration has a path source that resolves to this path.
	PathSource {
		/// The source's current repository path.
		path: RepoPath,
		/// Declaration history of a source that follows a rename.
		lineage: Option<Box<Query>>,
	},
	/// The declaration has a pattern source that resolves to this pattern,
	/// whether or not it matches a file.
	PatternSource {
		/// The pattern resolved against the repository root.
		pattern: String,
	},
	/// A pattern member's obligation, including a review retained after
	/// the member stopped matching.
	Pattern {
		/// The pattern as declared.
		pattern: String,
		/// The matching file.
		member: RepoPath,
		/// Declaration history of a member that follows a rename.
		lineage: Option<Box<Query>>,
		/// The evidence linking the member to its historical source.
		membership: PatternMembership,
	},
	/// A seal is recorded for the document, in its lockfile entry or its
	/// tombstones, matching this seal exactly.
	Sealed {
		/// The marker to match, including its oid and author.
		seal: Seal,
		/// The number of identical markers that must have been recorded.
		occurrence: usize,
	},
	/// This completion is recorded in the declaration or a tombstone.
	Completed {
		/// The marker to match, including its author.
		completed: Review,
		/// The number of identical markers that must have been recorded.
		occurrence: usize,
	},
}

/// What links a pattern member to its historical obligation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PatternMembership {
	/// An unattested member must have existed and matched the glob, or an
	/// earlier glob that had not recorded it either. The set holds every glob
	/// the declaration still has, resolved as [`Condition::Pattern::pattern`]
	/// is: such a glob is a source of its own, not an earlier spelling of
	/// this one.
	New(BTreeSet<String>),
	/// A reviewed member still matches the glob, or was deleted. Its review
	/// links it to the globs that carried it earlier.
	Recorded(Attestation),
	/// The glob now excludes the member, but still carries its review.
	Excluded(Attestation),
}

impl Condition {
	/// Whether a pattern edit excludes a still-recorded member.
	pub(super) fn is_excluded_member(&self) -> bool {
		matches!(
			self,
			Self::Pattern {
				membership: PatternMembership::Excluded(_),
				..
			}
		)
	}

	/// Whether a match requires the path to exist at the commit.
	fn requires_member(&self) -> bool {
		matches!(
			self,
			Self::Pattern {
				membership: PatternMembership::New(_),
				..
			}
		)
	}

	/// The cited document's rename history, when the source follows it.
	pub(super) fn lineage(&self) -> Option<&Query> {
		match self {
			Self::PathSource { lineage, .. } | Self::Pattern { lineage, .. } => {
				lineage.as_deref()
			}
			_ => None,
		}
	}

	/// Whether the condition marks a new obligation, whose clock a file that
	/// cannot be read must never delay, rather than a completion, which such
	/// a file must never advance.
	fn is_obligation(&self) -> bool {
		match self {
			Self::Declared
			| Self::PathSource { .. }
			| Self::PatternSource { .. }
			| Self::Pattern { .. } => true,
			Self::Sealed { .. } | Self::Completed { .. } => false,
		}
	}

	/// How many matching markers must exist across all declaring sites.
	fn required_occurrences(&self) -> usize {
		match self {
			Self::Sealed { occurrence, .. } | Self::Completed { occurrence, .. } => {
				*occurrence
			}
			Self::Declared
			| Self::PathSource { .. }
			| Self::PatternSource { .. }
			| Self::Pattern { .. } => 1,
		}
	}
}

/// One question for [`starts`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Query {
	/// The declaration's current project and all known project boundaries.
	pub(super) project: RepoPath,
	/// Project roots used to resolve former declarations.
	pub(super) projects: BTreeSet<RepoPath>,
	/// The explicit rename chain carried by the current declaration or tombstone.
	pub(super) renamed: Vec<crate::model::Rename>,
	/// Which historical tombstones can keep that rename chain in effect.
	pub(super) tombstone: TombstoneLineage,
	/// The document whose declaration is read.
	pub(super) document: DocumentId,
	/// The files that may declare it.
	pub(super) sites: Vec<Site>,
	/// What must hold.
	pub(super) condition: Condition,
}

/// Which tombstone can establish that the active rename chain was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TombstoneLineage {
	/// Only live declarations supply rename evidence.
	None,
	/// For source drift, the retired path has one unambiguous stored chain.
	Chain,
	/// For series credit, use the tombstone of the completion being dated.
	Retirement(Review),
}

/// When each query's condition started to hold without interruption up to
/// the evaluated revision, with one walk for all of them.
///
/// The result has one entry per query, in the order given, as
/// [`introduced_at`] describes.
///
/// # Errors
///
/// Fails when the backend fails, including when a declaring file's blob is
/// missing from the object database, so a required object is missing.
pub(super) fn starts<'q, H: History>(
	history: &H,
	revision: &Revision,
	at: Timestamp,
	queries: impl Iterator<Item = (&'q Query, Option<&'q CommitId>)>,
) -> Result<Vec<Result<ObligationStart, ClockError>>, BackendError> {
	let reader = Reader::new(history);
	let mut predicates: Vec<Predicate<'_, '_, H>> = queries
		.map(|(query, cutoff)| Predicate::new(query, &reader, cutoff))
		.collect::<Result<_, _>>()?;
	introduced_at(history, revision, at, &mut predicates)
}

/// The extension of a remote owner lockfile, `<owner>.lock`.
const LOCKFILE_EXTENSION: &str = ".lock";

/// A declaring file, parsed.
enum Parsed {
	/// Frontmatter, with its declaration if it has one, boxed because a
	/// declaration is much larger than the other variants.
	Frontmatter(Option<Box<Declaration>>),
	/// A local lockfile.
	Local(LocalLockfile),
	/// A remote owner lockfile.
	Remote(RemoteLockfile),
	/// The file does not parse.
	Unreadable,
}

/// What a declaring file says about one document.
enum Entry<'p> {
	/// The file does not parse.
	Unreadable,
	/// The document's declaration and tombstones, which may be absent.
	Found {
		declaration: Option<&'p Declaration>,
		retired: &'p [Retired],
	},
}

impl Entry<'_> {
	/// Whether what the file says can depend on its project: it holds a `/`
	/// spelling, or it does not parse, which a source that is invalid only in
	/// another project can cause.
	fn depends_on_project(&self) -> bool {
		let Self::Found {
			declaration,
			retired,
		} = self
		else {
			return true;
		};
		let rooted = |spelling: &str| spelling.starts_with('/');

		let mut sources = declaration.iter().flat_map(|found| &found.sources);
		let live = declaration.iter().flat_map(|found| &found.renamed);
		let earlier = retired.iter().flat_map(|found| &found.renamed).flatten();
		sources.any(|source| match source {
			SourceDecl::Path(source) => rooted(&source.path),
			SourceDecl::Pattern(source) => {
				rooted(&source.pattern)
					|| source.members.iter().any(|member| rooted(&member.path))
			}
		}) || live.chain(earlier).any(|rename| rooted(&rename.from))
	}
}

impl Parsed {
	/// What the file says about `document`.
	fn entry(&self, document: &DocumentId) -> Entry<'_> {
		match (self, document) {
			(Self::Unreadable, _) => Entry::Unreadable,
			(Self::Frontmatter(declaration), _) => Entry::Found {
				declaration: declaration.as_deref(),
				retired: &[],
			},
			(Self::Local(lockfile), DocumentId::Local(path)) => Entry::Found {
				declaration: lockfile.documents.get(path),
				retired: lockfile.retired.get(path).map_or(&[], Vec::as_slice),
			},
			(Self::Remote(lockfile), DocumentId::Remote(identity)) => Entry::Found {
				declaration: lockfile.documents.get(identity),
				retired: lockfile.retired.get(identity).map_or(&[], Vec::as_slice),
			},
			(Self::Local(_), DocumentId::Remote(_))
			| (Self::Remote(_), DocumentId::Local(_)) => Entry::Found {
				declaration: None,
				retired: &[],
			},
		}
	}
}

/// Reads and parses declaring files' blobs, caching each parse by blob oid
/// and the way it was read.
struct Reader<'h, H> {
	history: &'h H,
	/// Frontmatter parses also depend on the document, whose path relative
	/// sources are validated against, so its path is part of the key.
	cache: RefCell<HashMap<ParseKey, Rc<Parsed>>>,
	/// The owner lockfiles of each project at the commit the walk last
	/// listed them for. Every predicate is asked about one commit before the
	/// walk moves to its parent, so one commit's listings are all it keeps.
	owners: RefCell<Owners>,
	/// The project markers of the commit the walk last looked them up for.
	markers: RefCell<Markers>,
	/// The project roots at and below each directory, as last searched, with
	/// the ID of the directory's tree at that time. The same tree at another
	/// commit holds the same project roots.
	searched: RefCell<HashMap<RepoPath, FoundRoots>>,
}

/// A directory's tree and the project roots found at and below it.
type FoundRoots = (ObjectId, Rc<[RepoPath]>);

/// The project markers of one commit, for the directories asked about.
#[derive(Default)]
struct Markers {
	/// The commit read.
	commit: Option<CommitId>,
	/// Every directory asked about during the walk. A new commit is asked
	/// about all of them at once, because the walk asks again about most.
	directories: BTreeSet<RepoPath>,
	/// Those of them that are project roots at the commit.
	roots: BTreeSet<RepoPath>,
}

/// The owner lockfiles of one commit, by project.
#[derive(Default)]
struct Owners {
	/// The commit listed.
	commit: Option<CommitId>,
	/// Each project's owner lockfiles at that commit, with their blobs.
	projects: HashMap<RepoPath, Rc<[(Site, ObjectId)]>>,
	/// Every project below the repository root at that commit, once they
	/// have been looked for.
	nested: Option<Rc<[RepoPath]>>,
}

impl Owners {
	/// Forgets the listings of any commit other than `commit`.
	fn enter(&mut self, commit: &CommitId) {
		if self.commit.as_ref() != Some(commit) {
			*self = Self {
				commit: Some(commit.clone()),
				..Self::default()
			};
		}
	}
}

/// A parse depends on the blob, adapter, document directory and project root.
type ParseKey = (ObjectId, SiteKind, RepoPath, RepoPath);

impl<'h, H: History> Reader<'h, H> {
	/// A reader with empty caches.
	fn new(history: &'h H) -> Self {
		Self {
			history,
			cache: RefCell::new(HashMap::new()),
			owners: RefCell::new(Owners::default()),
			markers: RefCell::new(Markers::default()),
			searched: RefCell::new(HashMap::new()),
		}
	}

	/// The project that `path` belongs to at `commit`, by the project markers
	/// in that commit's tree. The repository root, a project with or without
	/// a marker, is never looked up.
	///
	/// # Errors
	///
	/// Fails when the backend cannot read the commit or its tree.
	fn project_at(
		&self,
		commit: &CommitId,
		path: &RepoPath,
	) -> Result<RepoPath, BackendError> {
		let mut markers = self.markers.borrow_mut();
		let mut unread = BTreeSet::new();
		if markers.commit.as_ref() != Some(commit) {
			markers.commit = Some(commit.clone());
			markers.roots.clear();
			unread = std::mem::take(&mut markers.directories);
		}
		let mut directory = path.parent();
		while let Some(current) = directory.filter(|current| !current.is_root()) {
			directory = current.parent();
			if !markers.directories.contains(&current) {
				unread.insert(current);
			}
		}

		if !unread.is_empty() {
			let paths = unread
				.iter()
				.map(|directory| directory.join(&format!("{DIR_NAME}/{CONFIG_NAME}")))
				.collect::<Result<Vec<_>, _>>()
				.map_err(|error| {
					BackendError::new(BackendErrorKind::Io, error.to_string())
				})?;
			let blobs = self.history.blobs_at(commit, &paths)?;
			if blobs.len() != paths.len() {
				return Err(missing_blob());
			}
			for (directory, blob) in unread.into_iter().zip(blobs) {
				if blob.is_some() {
					markers.roots.insert(directory.clone());
				}
				markers.directories.insert(directory);
			}
		}
		Ok(crate::config::project_of(&markers.roots, path))
	}

	/// The blob `oid` of `site` at `commit`, parsed, with the project its `/`
	/// spellings start at, which for a local declaration of `document` is the
	/// one that commit's markers give. An owner lockfile lies in its project's
	/// own directory, so its project is the site's.
	///
	/// # Errors
	///
	/// Fails as [`Reader::parse`] and [`Reader::project_at`] do.
	fn parse_at(
		&self,
		commit: &CommitId,
		oid: &ObjectId,
		site: &Site,
		document: &DocumentId,
	) -> Result<(Rc<Parsed>, RepoPath), BackendError> {
		let parsed = self.parse(oid, site)?;
		if site.kind == SiteKind::RemoteLockfile
			|| !parsed.entry(document).depends_on_project()
		{
			return Ok((parsed, site.project.clone()));
		}

		let project = self.project_at(commit, &site.path)?;
		if project == site.project {
			return Ok((parsed, project));
		}
		let then = Site {
			project,
			..site.clone()
		};
		Ok((self.parse(oid, &then)?, then.project))
	}

	/// Every owner lockfile of `project` in `commit`'s tree, as a former
	/// site, with its blob, sorted by path. Each commit and project is
	/// listed once.
	///
	/// # Errors
	///
	/// Fails when the backend cannot read the commit, its tree or a tree on
	/// the way to the project's owner lockfiles.
	fn owner_lockfiles(
		&self,
		commit: &CommitId,
		project: &RepoPath,
	) -> Result<Rc<[(Site, ObjectId)]>, BackendError> {
		let mut owners = self.owners.borrow_mut();
		owners.enter(commit);
		if let Some(listed) = owners.projects.get(project) {
			return Ok(Rc::clone(listed));
		}
		let directory = project
			.join(&format!("{DIR_NAME}/{REMOTES_DIR_NAME}"))
			.map_err(|error| {
				BackendError::new(BackendErrorKind::Io, error.to_string())
			})?;
		let listed: Rc<[(Site, ObjectId)]> = self
			.history
			.blobs_in(commit, &directory)?
			.into_iter()
			.filter(|(path, _)| {
				path
					.file_name()
					.is_some_and(|name| name.ends_with(LOCKFILE_EXTENSION))
			})
			.map(|(path, oid)| {
				let site = Site {
					project: project.clone(),
					path,
					kind: SiteKind::RemoteLockfile,
					former: true,
				};
				(site, oid)
			})
			.collect();
		owners.projects.insert(project.clone(), Rc::clone(&listed));
		Ok(listed)
	}

	/// Every project below the repository root at `commit`, by the project
	/// markers in that commit's tree. Each commit is searched once.
	///
	/// # Errors
	///
	/// Fails when the backend cannot read the commit or a tree in it.
	fn nested_projects(
		&self,
		commit: &CommitId,
	) -> Result<Rc<[RepoPath]>, BackendError> {
		let mut owners = self.owners.borrow_mut();
		owners.enter(commit);
		if let Some(nested) = &owners.nested {
			return Ok(Rc::clone(nested));
		}

		let mut roots = Vec::new();
		for (directory, tree) in self.history.trees_in(commit, &RepoPath::ROOT)? {
			roots.extend_from_slice(&self.projects_in(commit, &directory, &tree)?);
		}

		let nested: Rc<[RepoPath]> = roots.into();
		owners.nested = Some(Rc::clone(&nested));
		Ok(nested)
	}

	/// The project roots at and below `directory`, whose tree at `commit` is
	/// `tree`. A directory that still has the tree of its last search is not
	/// read again.
	///
	/// # Errors
	///
	/// Fails when the backend cannot read the commit or a tree in it.
	fn projects_in(
		&self,
		commit: &CommitId,
		directory: &RepoPath,
		tree: &ObjectId,
	) -> Result<Rc<[RepoPath]>, BackendError> {
		if let Some((searched, roots)) = self.searched.borrow().get(directory)
			&& searched == tree
		{
			return Ok(Rc::clone(roots));
		}

		let mut roots = Vec::new();
		for (inner, inner_tree) in self.history.trees_in(commit, directory)? {
			if inner.file_name() == Some(DIR_NAME) {
				let marker = inner.join(CONFIG_NAME).map_err(|error| {
					BackendError::new(BackendErrorKind::Io, error.to_string())
				})?;
				let blobs = self
					.history
					.blobs_at(commit, std::slice::from_ref(&marker))?;
				if blobs.first().ok_or_else(missing_blob)?.is_some() {
					roots.push(directory.clone());
				}
			}
			roots.extend_from_slice(&self.projects_in(
				commit,
				&inner,
				&inner_tree,
			)?);
		}

		let roots: Rc<[RepoPath]> = roots.into();
		self
			.searched
			.borrow_mut()
			.insert(directory.clone(), (tree.clone(), Rc::clone(&roots)));
		Ok(roots)
	}

	/// The blob `oid` of `site`, parsed.
	///
	/// # Errors
	///
	/// Fails when the backend fails, or when the object database lacks the
	/// blob.
	fn parse(
		&self,
		oid: &ObjectId,
		site: &Site,
	) -> Result<Rc<Parsed>, BackendError> {
		let key = (
			oid.clone(),
			site.kind.clone(),
			site.path.clone(),
			site.project.clone(),
		);
		if let Some(parsed) = self.cache.borrow().get(&key) {
			return Ok(Rc::clone(parsed));
		}
		let bytes = self.history.blob(oid)?.ok_or_else(|| {
			BackendError::new(
				BackendErrorKind::MissingObject,
				format!(
					"blob {oid} of {} is missing from the object database",
					site.path
				),
			)
		})?;
		let parsed = Rc::new(match &site.kind {
			SiteKind::Frontmatter => {
				frontmatter::read_in_project(&site.project, &site.path, &bytes)
					.map_or(Parsed::Unreadable, |declaration| {
						Parsed::Frontmatter(declaration.map(Box::new))
					})
			}
			SiteKind::LocalLockfile { directory } => {
				LocalLockfile::parse_in_project(&site.project, directory, &bytes)
					.map_or(Parsed::Unreadable, Parsed::Local)
			}
			SiteKind::RemoteLockfile => {
				RemoteLockfile::parse_in_project(&site.project, &bytes)
					.map_or(Parsed::Unreadable, Parsed::Remote)
			}
		});
		self.cache.borrow_mut().insert(key, Rc::clone(&parsed));
		Ok(parsed)
	}
}

/// A [`Query`] as a [`RunPredicate`].
struct Predicate<'q, 'r, H> {
	query: &'q Query,
	reader: &'r Reader<'r, H>,
	/// The sites' paths, in order, then the pattern member the condition
	/// itself reads, if any.
	paths: Vec<RepoPath>,
	/// The identity active at this point in the backwards walk.
	provenance: Provenance,
	/// The cited path's own lineage, when it follows a rename.
	source: Option<Provenance>,
	/// The oldest commit worth searching when drift predates its obligation.
	cutoff: Option<&'q CommitId>,
	/// In a narrowed member's drift walk, records the paths with drift.
	/// An obligation walk uses the same historical reads without recording.
	excluded_drift: Option<Vec<super::HistoricalSourcePath>>,
}

impl<'q, 'r, H> Predicate<'q, 'r, H> {
	fn new(
		query: &'q Query,
		reader: &'r Reader<'r, H>,
		cutoff: Option<&'q CommitId>,
	) -> Result<Self, BackendError> {
		let mut paths: Vec<RepoPath> =
			query.sites.iter().map(|site| site.path.clone()).collect();
		if let Condition::Pattern { member, .. } = &query.condition {
			paths.push(member.clone());
		}
		let source = query
			.condition
			.lineage()
			.map(|lineage| {
				paths.extend(lineage.sites.iter().map(|site| site.path.clone()));
				Provenance::new(lineage)
			})
			.transpose()?;
		Ok(Self {
			query,
			reader,
			paths,
			provenance: Provenance::new(query)?,
			source,
			cutoff,
			excluded_drift: None,
		})
	}

	/// The cited path at the active commit.
	fn source_path<'a>(&'a self, current: &'a RepoPath) -> &'a RepoPath {
		self
			.source
			.as_ref()
			.and_then(|source| local_path(source.document()))
			.unwrap_or(current)
	}

	/// How many times `declaration` and `retired` match the condition, given
	/// whether the condition's own path exists.
	fn occurrences(
		&self,
		project: &RepoPath,
		document: &DocumentId,
		declaration: Option<&Declaration>,
		retired: &[Retired],
		own_path_exists: bool,
	) -> usize {
		match &self.query.condition {
			Condition::Declared => usize::from(declaration.is_some()),
			Condition::PathSource { path, .. } => {
				let path = self.source_path(path);
				usize::from(declaration.is_some_and(|declaration| {
					declaration.sources.iter().any(|source| match source {
						SourceDecl::Path(source) => {
							resolve_project_source(
								project,
								local_path(document),
								&source.path,
							)
							.ok()
							.as_ref() == Some(path)
						}
						SourceDecl::Pattern(_) => false,
					})
				}))
			}
			Condition::PatternSource { pattern } => {
				let local = local_path(document);
				usize::from(declares_pattern(declaration, project, local, pattern))
			}
			Condition::Pattern {
				pattern,
				member,
				membership,
				..
			} => {
				let member = self.source_path(member);
				let local = local_path(document);
				usize::from(declaration.is_some_and(|declaration| {
					if let PatternMembership::Excluded(review) = membership {
						return retained_member(
							declaration,
							project,
							local,
							member,
							review,
							self.excluded_drift.as_ref().map(|_| pattern.as_str()),
						);
					}

					if let PatternMembership::Recorded(review) = membership
						&& retained_member(
							declaration,
							project,
							local,
							member,
							review,
							None,
						) {
						return true;
					}

					declaration.sources.iter().any(|source| {
						let SourceDecl::Pattern(source) = source else {
							return false;
						};
						let Ok(glob) =
							SourceGlob::compile_project(project, local, &source.pattern)
						else {
							return false;
						};
						if !glob.is_match(member) {
							return false;
						}

						let current = glob.rooted() == *pattern;
						let recorded =
							|| records_member(source, project, local, member, None);
						match membership {
							PatternMembership::New(declared) => {
								own_path_exists
									&& (current
										|| (!declared.contains(&glob.rooted()) && !recorded()))
							}
							PatternMembership::Recorded(_) => {
								current && (own_path_exists || recorded())
							}
							PatternMembership::Excluded(_) => false,
						}
					})
				}))
			}
			Condition::Sealed { seal, .. } => {
				usize::from(
					declaration
						.is_some_and(|declaration| declaration.seal.as_ref() == Some(seal)),
				) + retired
					.iter()
					.filter(|retired| retired.seal.as_ref() == Some(seal))
					.count()
			}
			Condition::Completed { completed, .. } => {
				usize::from(declaration.is_some_and(|declaration| {
					declaration.completed.as_ref() == Some(completed)
				})) + retired
					.iter()
					.filter(|retired| retired.completed.as_ref() == Some(completed))
					.count()
			}
		}
	}
}

/// Whether there is a declaration with a pattern source that resolves to
/// `pattern`.
fn declares_pattern(
	declaration: Option<&Declaration>,
	project: &RepoPath,
	document: Option<&RepoPath>,
	pattern: &str,
) -> bool {
	let mut sources = declaration.iter().flat_map(|found| &found.sources);
	sources.any(|source| match source {
		SourceDecl::Pattern(source) => {
			SourceGlob::compile_project(project, document, &source.pattern)
				.is_ok_and(|glob| glob.rooted() == pattern)
		}
		SourceDecl::Path(_) => false,
	})
}

/// The retained review connects a reviewed member across glob edits.
/// The obligation check needs only the review. The drift check prefers the
/// current glob, or evidence of exclusion from every historical pattern
/// carrying that review if the current glob had yet to be written.
fn retained_member(
	declaration: &Declaration,
	project: &RepoPath,
	document: Option<&RepoPath>,
	member: &RepoPath,
	review: &Attestation,
	excluded_from: Option<&str>,
) -> bool {
	let mut excluded = false;
	let mut included = false;
	for source in &declaration.sources {
		let SourceDecl::Pattern(source) = source else {
			continue;
		};
		if !records_member(source, project, document, member, Some(review)) {
			continue;
		}
		let Ok(glob) =
			SourceGlob::compile_project(project, document, &source.pattern)
		else {
			continue;
		};
		let Some(current) = excluded_from else {
			return true;
		};
		let matches = glob.is_match(member);
		if glob.rooted() == current {
			return !matches;
		}
		included |= matches;
		excluded |= !matches;
	}
	excluded && !included
}

/// Whether the pattern still carries the member, with the same review
/// when one was supplied as evidence across glob edits.
fn records_member(
	source: &PatternSource,
	project: &RepoPath,
	document: Option<&RepoPath>,
	member: &RepoPath,
	review: Option<&Attestation>,
) -> bool {
	source.members.iter().any(|candidate| {
		review.is_none_or(|review| {
			candidate.oid == review.oid && candidate.reviewed == review.reviewed
		}) && resolve_project_source(project, document, &candidate.path)
			.is_ok_and(|path| &path == member)
	})
}

/// What [`Predicate`] reads of one commit's declaring files.
enum Reading {
	/// The answer, settled before every owner lockfile was read.
	Settled(bool),
	/// The evidence of every file read.
	Read(Evidence),
}

impl<H: History> Predicate<'_, '_, H> {
	/// The matches of the condition in one readable entry, in its live
	/// declaration and in all of it. Its tombstones count only while the
	/// walk is at the `original` identity.
	fn count(
		&self,
		original: bool,
		own_path_exists: bool,
		project: &RepoPath,
		document: &DocumentId,
		declaration: Option<&Declaration>,
		retired: &[Retired],
	) -> (usize, usize) {
		let live =
			self.occurrences(project, document, declaration, &[], own_path_exists);
		let earlier = self.occurrences(
			project,
			document,
			None,
			if original { retired } else { &[] },
			own_path_exists,
		);
		(live, live + earlier)
	}

	/// What the active identity's declaring files say at `commit`, given
	/// their blobs in `view`. A remote document at its `original` identity
	/// may have been declared by another owner too, so the other owner
	/// lockfiles are read until the answer is settled.
	fn read_commit(
		&self,
		commit: &Commit,
		view: &[Option<&ObjectId>],
		original: bool,
		required: usize,
		own_path_exists: bool,
	) -> Result<Reading, BackendError> {
		let mut count = |project: &RepoPath,
		                 document: &DocumentId,
		                 declaration: Option<&Declaration>,
		                 retired: &[Retired]| {
			self.count(
				original,
				own_path_exists,
				project,
				document,
				declaration,
				retired,
			)
		};
		let mut evidence = identity_evidence(
			self.reader,
			&self.provenance,
			commit,
			view,
			&mut count,
		)?;

		let remote = matches!(self.query.document, DocumentId::Remote(_));
		if !remote || !original {
			return Ok(Reading::Read(evidence));
		}
		if let Some(answer) = self.settled(&evidence, required, own_path_exists) {
			return Ok(Reading::Settled(answer));
		}

		self.read_other_owners(
			commit,
			required,
			own_path_exists,
			&mut count,
			&mut evidence,
		)?;
		Ok(Reading::Read(evidence))
	}

	/// Adds to `evidence` the owner lockfiles at `commit` that are not the
	/// active identity's sites, in this project, then in every other current
	/// one, and then in every former one, until the condition holds. Another
	/// owner may have declared the document at this commit, before a move to
	/// its current one. A former project counts only at a commit that holds
	/// its marker.
	fn read_other_owners(
		&self,
		commit: &Commit,
		required: usize,
		own_path_exists: bool,
		count: &mut impl FnMut(
			&RepoPath,
			&DocumentId,
			Option<&Declaration>,
			&[Retired],
		) -> (usize, usize),
		evidence: &mut Evidence,
	) -> Result<(), BackendError> {
		let projects = std::iter::once(&self.query.project).chain(
			self
				.query
				.projects
				.iter()
				.filter(|project| **project != self.query.project),
		);
		let mut holds_in = |project: &RepoPath| -> Result<bool, BackendError> {
			let lockfiles = self.reader.owner_lockfiles(&commit.id, project)?;
			for (site, oid) in lockfiles.iter() {
				if self.query.sites.iter().any(|known| known.path == site.path) {
					continue;
				}
				read_site(
					self.reader,
					&self.provenance,
					commit,
					(site, oid),
					false,
					count,
					evidence,
				)?;
				if self.settled(evidence, required, own_path_exists) == Some(true) {
					return Ok(true);
				}
			}
			Ok(false)
		};

		for project in projects {
			if holds_in(project)? {
				return Ok(());
			}
		}

		let nested = self.reader.nested_projects(&commit.id)?;
		let former = nested.iter().filter(|project| {
			**project != self.query.project && !self.query.projects.contains(*project)
		});
		for project in former {
			if holds_in(project)? {
				return Ok(());
			}
		}
		Ok(())
	}

	/// Whether `evidence` makes the condition hold.
	fn answer(
		&self,
		evidence: &Evidence,
		required: usize,
		own_path_exists: bool,
	) -> bool {
		let pattern_file =
			!self.query.condition.requires_member() || own_path_exists;
		evidence.occurrences >= required
			|| (evidence.unreadable
				&& self.query.condition.is_obligation()
				&& pattern_file)
	}

	/// The answer for a remote document at a commit, when `evidence` already
	/// gives it whatever the owner lockfiles not yet read say. Those are
	/// former sites: they can only add matches and are never authoritative,
	/// so a condition that holds keeps holding, and a pattern whose file is
	/// absent cannot hold at all. `None` when they must be read. An owner
	/// lockfile never carries a rename marker, so none of them can change
	/// where the walk goes.
	fn settled(
		&self,
		evidence: &Evidence,
		required: usize,
		own_path_exists: bool,
	) -> Option<bool> {
		if self.query.condition.requires_member() && !own_path_exists {
			return Some(false);
		}
		self
			.answer(evidence, required, own_path_exists)
			.then_some(true)
	}
}

impl<H: History> RunPredicate for Predicate<'_, '_, H> {
	fn paths(&self) -> &[RepoPath] {
		&self.paths
	}

	fn ends_at(&self, commit: &CommitId) -> bool {
		self.cutoff == Some(commit)
	}

	fn holds(
		&mut self,
		commit: &Commit,
		blobs: &[Option<&ObjectId>],
	) -> Result<bool, BackendError> {
		let member = matches!(self.query.condition, Condition::Pattern { .. });
		let source_start = self.query.sites.len() + usize::from(member);
		let mut own_blob = blobs
			.get(self.query.sites.len())
			.filter(|_| member)
			.copied()
			.flatten();
		let earlier_blob;
		let mut source_unreadable = false;
		if let Some(source) = &mut self.source {
			source_unreadable =
				follow_source(self.reader, source, commit, &blobs[source_start..])?;
			if member
				&& !source.original()
				&& let Some(path) = local_path(source.document())
			{
				earlier_blob = self
					.reader
					.history
					.blobs_at(&commit.id, std::slice::from_ref(path))?;
				own_blob = earlier_blob.first().and_then(Option::as_ref);
			}
		}
		let own_path_exists = own_blob.is_some();

		let holds = loop {
			let historical;
			let view = if self.provenance.original() {
				blobs[..self.query.sites.len()].to_vec()
			} else {
				historical = self
					.reader
					.history
					.blobs_at(&commit.id, &self.provenance.paths())?;
				historical.iter().map(Option::as_ref).collect()
			};
			let original = self.provenance.original();
			// Before a rename, the carried marker belonged to the old live
			// declaration, independently of older tombstones at either path.
			let required = if original {
				self.query.condition.required_occurrences()
			} else {
				1
			};

			let evidence = match self.read_commit(
				commit,
				&view,
				original,
				required,
				own_path_exists,
			)? {
				Reading::Settled(answer) => break answer,
				Reading::Read(evidence) => evidence,
			};

			if self.provenance.follow(
				&evidence,
				required,
				self.query.condition.is_obligation(),
			)? {
				continue;
			}
			break self.answer(&evidence, required, own_path_exists);
		};

		if self.excluded_drift.is_some()
			&& let Condition::Pattern {
				member,
				membership: PatternMembership::Excluded(review),
				..
			} = &self.query.condition
		{
			let drifted = holds || source_unreadable || own_blob != Some(&review.oid);
			if drifted {
				let path = self.source_path(member).clone();
				if let Some(history) = &mut self.excluded_drift {
					record_source_path(history, &path, &commit.id);
				}
			}
			return Ok(drifted);
		}
		Ok(holds)
	}
}

/// Walks a cited document across any rename boundaries at this commit
/// and reports whether its active declaration is unreadable.
fn follow_source<H: History>(
	reader: &Reader<'_, H>,
	source: &mut Provenance,
	commit: &Commit,
	blobs: &[Option<&ObjectId>],
) -> Result<bool, BackendError> {
	loop {
		let historical;
		let view = if source.original() {
			blobs.to_vec()
		} else {
			historical = reader.history.blobs_at(&commit.id, &source.paths())?;
			historical.iter().map(Option::as_ref).collect()
		};
		let evidence =
			identity_evidence(reader, source, commit, &view, &mut |_, _, _, _| {
				(0, 0)
			})?;
		if !source.follow(&evidence, 1, true)? {
			return Ok(evidence.unreadable);
		}
	}
}

/// What the declaring files of `provenance`'s active identity say at
/// `commit`, given their blobs in the order of its sites: the rename markers of
/// the readable declarations, whether an authoritative file cannot be read,
/// and, from `count`, how many markers match a condition.
///
/// `count` receives each readable entry's project, the active document, its
/// declaration and its tombstones, and returns the matches in the live
/// declaration and in all, in that order.
///
/// # Errors
///
/// Fails when the backend fails, a blob is missing, or a rename marker's
/// former path cannot be resolved.
fn identity_evidence<H: History>(
	reader: &Reader<'_, H>,
	provenance: &Provenance,
	commit: &Commit,
	view: &[Option<&ObjectId>],
	count: &mut impl FnMut(
		&RepoPath,
		&DocumentId,
		Option<&Declaration>,
		&[Retired],
	) -> (usize, usize),
) -> Result<Evidence, BackendError> {
	let mut evidence = Evidence::default();
	let mut nearest = false;
	for (site, oid) in provenance.sites().iter().zip(view) {
		let Some(oid) = oid else {
			continue;
		};
		let primary = !provenance.original()
			&& matches!(site.kind, SiteKind::LocalLockfile { .. })
			&& !std::mem::replace(&mut nearest, true);
		read_site(
			reader,
			provenance,
			commit,
			(site, oid),
			primary,
			count,
			&mut evidence,
		)?;
	}
	Ok(evidence)
}

/// Adds to `evidence` what the blob `oid` of `site` at `commit` says about the
/// active identity of `provenance`, as [`identity_evidence`] reads each site,
/// with `count` as it describes. A former site counts as unreadable, when it
/// does not parse, only if it is `primary`.
///
/// # Errors
///
/// Fails when the backend fails, the blob is missing, or a rename marker's
/// former path cannot be resolved.
fn read_site<H: History>(
	reader: &Reader<'_, H>,
	provenance: &Provenance,
	commit: &Commit,
	(site, oid): (&Site, &ObjectId),
	primary: bool,
	count: &mut impl FnMut(
		&RepoPath,
		&DocumentId,
		Option<&Declaration>,
		&[Retired],
	) -> (usize, usize),
	evidence: &mut Evidence,
) -> Result<(), BackendError> {
	let (parsed, project) =
		reader.parse_at(&commit.id, oid, site, provenance.document())?;
	match parsed.entry(provenance.document()) {
		Entry::Unreadable => evidence.unreadable |= !site.former || primary,
		Entry::Found {
			declaration,
			retired,
		} => {
			let (live, all) =
				count(&project, provenance.document(), declaration, retired);
			evidence.live_occurrences += live;
			evidence.occurrences += all;
			if let Some(declaration) = declaration {
				evidence.record(&project, declaration)?;
			}
			evidence.tombstone_keeps_chain = evidence.tombstone_keeps_chain
				|| provenance.tombstones_keep_chain(&project, retired)?;
		}
	}
	Ok(())
}

/// One source's clock and the path transitions its walk found.
#[derive(Debug)]
pub(super) struct SourceDrift {
	/// The clock's answer.
	pub(super) timing: Result<Drift, ClockError>,
	/// The paths it followed, newest first.
	pub(super) paths: Vec<super::HistoricalSourcePath>,
}

/// Each drift question's answer and the paths it followed, with one walk for
/// all questions. The clock of a renamed source reads it at each earlier
/// path, extending [`drift_sources`](crate::evaluate::clock::drift_sources).
///
/// `obligations` supplies the corresponding declaration query for each
/// source. A removed member now excluded by its glob counts exclusion as
/// drift as well as a differing blob. Other sources use only the blob
/// comparison. Both follow any supplied rename lineage across the same
/// boundaries as [`starts`], including a retired document's tombstones.
///
/// # Errors
///
/// Fails as [`drift_sources`](crate::evaluate::clock::drift_sources) does,
/// and when a declaring file's blob is missing from the object database.
pub(super) fn drifts<'q, H: History>(
	history: &H,
	revision: &Revision,
	at: Timestamp,
	queries: &'q [SourceQuery],
	obligations: impl Iterator<Item = Option<&'q Query>>,
) -> Result<Vec<SourceDrift>, BackendError> {
	let reader = Reader::new(history);
	let mut followed = queries
		.iter()
		.zip(obligations)
		.map(|(query, obligation)| {
			if let Some(obligation) = obligation
				.filter(|obligation| obligation.condition.is_excluded_member())
			{
				let mut predicate = Predicate::new(obligation, &reader, None)?;
				predicate.excluded_drift = Some(Vec::new());
				return Ok(Some(DriftPredicate::Excluded(Box::new(predicate))));
			}
			obligation
				.and_then(|obligation| obligation.condition.lineage())
				.map(|lineage| {
					Followed::new(lineage, query, &reader)
						.map(|predicate| DriftPredicate::Followed(Box::new(predicate)))
				})
				.transpose()
		})
		.collect::<Result<Vec<_>, _>>()?;
	let mut predicates: Vec<_> =
		followed.iter_mut().map(Option::as_mut).collect();
	let timing = drift_sources_along(history, revision, at, queries, |index| {
		predicates.get_mut(index)?.take()
	})?;
	Ok(
		timing
			.into_iter()
			.zip(followed)
			.map(|(timing, predicate)| SourceDrift {
				timing,
				paths: predicate.map_or_else(Vec::new, DriftPredicate::into_paths),
			})
			.collect(),
	)
}

/// A drift search that reads declaring files as well as source blobs.
enum DriftPredicate<'q, 'r, H> {
	/// A source whose blob comparison must follow its rename lineage.
	Followed(Box<Followed<'q, 'r, H>>),
	/// A member whose drift includes its exclusion by a narrowed glob.
	Excluded(Box<Predicate<'q, 'r, H>>),
}

impl<H> DriftPredicate<'_, '_, H> {
	/// Paths where this search encountered drift.
	fn into_paths(self) -> Vec<super::HistoricalSourcePath> {
		match self {
			Self::Followed(predicate) => predicate.history,
			Self::Excluded(predicate) => predicate.excluded_drift.unwrap_or_default(),
		}
	}
}

impl<H: History> RunPredicate for DriftPredicate<'_, '_, H> {
	fn paths(&self) -> &[RepoPath] {
		match self {
			Self::Followed(predicate) => predicate.paths(),
			Self::Excluded(predicate) => predicate.paths(),
		}
	}

	fn holds(
		&mut self,
		commit: &Commit,
		blobs: &[Option<&ObjectId>],
	) -> Result<bool, BackendError> {
		match self {
			Self::Followed(predicate) => predicate.holds(commit, blobs),
			Self::Excluded(predicate) => predicate.holds(commit, blobs),
		}
	}
}

/// Holds while a renamed document, cited as a source, differs from its
/// attested oid at the path it had at each commit, and wherever its
/// declaration cannot be read.
struct Followed<'q, 'r, H> {
	/// The oid the citing document attested.
	attested: &'q ObjectId,
	reader: &'r Reader<'r, H>,
	/// The sites' paths, in order, then the source's current path.
	paths: Vec<RepoPath>,
	/// The identity active at this point in the backwards walk.
	provenance: Provenance,
	/// The newest commit visited under each active path.
	history: Vec<super::HistoricalSourcePath>,
}

impl<'q, 'r, H> Followed<'q, 'r, H> {
	/// The predicate for `query`, whose source is the document `lineage`
	/// reads.
	///
	/// # Errors
	///
	/// Fails when a rename's former path cannot be resolved.
	fn new(
		lineage: &Query,
		query: &'q SourceQuery,
		reader: &'r Reader<'r, H>,
	) -> Result<Self, BackendError> {
		let mut paths: Vec<RepoPath> =
			lineage.sites.iter().map(|site| site.path.clone()).collect();
		paths.push(query.path.clone());
		Ok(Self {
			attested: &query.attested,
			reader,
			paths,
			provenance: Provenance::new(lineage)?,
			history: Vec::new(),
		})
	}
}

impl<H: History> RunPredicate for Followed<'_, '_, H> {
	fn paths(&self) -> &[RepoPath] {
		&self.paths
	}

	fn holds(
		&mut self,
		commit: &Commit,
		blobs: &[Option<&ObjectId>],
	) -> Result<bool, BackendError> {
		loop {
			let historical;
			let (view, source) = if self.provenance.original() {
				let (source, view) = blobs.split_last().ok_or_else(missing_blob)?;
				(view.to_vec(), *source)
			} else {
				let DocumentId::Local(path) = self.provenance.document() else {
					return Err(BackendError::new(
						BackendErrorKind::Git,
						"a renamed source's earlier identity is not a path",
					));
				};
				let mut paths = self.provenance.paths();
				paths.push(path.clone());
				historical = self.reader.history.blobs_at(&commit.id, &paths)?;
				if historical.len() != paths.len() {
					return Err(missing_blob());
				}
				let (source, view) =
					historical.split_last().ok_or_else(missing_blob)?;
				(view.iter().map(Option::as_ref).collect(), source.as_ref())
			};
			// No condition is counted: the walk only needs the markers that
			// decide which path the source had. Allow the walk to learn a
			// chain from a live declaration even without a condition match.
			let evidence = identity_evidence(
				self.reader,
				&self.provenance,
				commit,
				&view,
				&mut |_, _, _, _| (0, 0),
			)?;
			if self.provenance.follow(&evidence, 1, true)? {
				continue;
			}
			// Where the declaration cannot be read, the path the source had is
			// uncertain, and drift is taken to exist, as an obligation is, so
			// the clock starts no later.
			let drifted = evidence.unreadable || source != Some(self.attested);
			if drifted && let Some(path) = local_path(self.provenance.document()) {
				record_source_path(&mut self.history, path, &commit.id);
			}
			return Ok(drifted);
		}
	}
}

/// Records the newest commit reached at each source path during drift.
fn record_source_path(
	history: &mut Vec<super::HistoricalSourcePath>,
	path: &RepoPath,
	commit: &CommitId,
) {
	if history.last().is_none_or(|previous| &previous.path != path) {
		history.push(super::HistoricalSourcePath {
			path: path.clone(),
			tip: commit.clone(),
		});
	}
}

/// The error for a walk that read fewer blobs than it asked for.
fn missing_blob() -> BackendError {
	BackendError::new(
		BackendErrorKind::Git,
		"the backend returned fewer blobs than the paths asked for",
	)
}

/// The local path used to resolve a historical source, if it is local.
fn local_path(document: &DocumentId) -> Option<&RepoPath> {
	match document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	}
}
