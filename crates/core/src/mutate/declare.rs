//! The sources a declaration names: how a command spells a new source, and
//! the checks every new source passes, whether a person names it or a
//! series entry inherits it.

use std::collections::{BTreeMap, BTreeSet};

use super::MutateError;
use super::repo::Repo;
use crate::model::{
	DocumentId, PathError, PathSource, PatternSource, RepoPath, SourceDecl,
	SourceGlob, resolve_project_source,
};
use crate::ports::{Canonical, Refusal, Snapshot};

/// One source to declare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceSpec {
	/// A single file: `/` means the document project and `:/` the repository
	/// root. Other paths are relative to the document.
	Path(String),
	/// A glob, every match of which is a source.
	Pattern(String),
}

/// The pattern `declared` of a document in `project`, resolved from where it
/// is declared, as the declaration reader compares patterns: `src/*.rs` in
/// `docs/guide.md` and `/docs/src/*.rs` are the same pattern. A pattern that
/// does not compile is kept as written.
pub(super) fn resolved_pattern(
	project: &RepoPath,
	document: Option<&RepoPath>,
	declared: &str,
) -> Result<String, String> {
	SourceGlob::compile_project(project, document, declared)
		.map(|glob| glob.rooted())
		.map_err(|_| declared.to_owned())
}

/// The unattested sources that `specs` describe for `document`.
///
/// # Errors
///
/// Fails with [`MutateError::InvalidSource`] for a path that does not
/// resolve (relative to the document, or to the repository root with a
/// leading `/`), or a remote document's source that is not `/`-rooted; with
/// [`MutateError::MissingSource`] for a path that is not tracked; with
/// [`MutateError::SelfDependency`]; with [`MutateError::DuplicateSource`]; and
/// with [`MutateError::EmptyPattern`] for a pattern that matches no tracked
/// file; and with [`MutateError::SubmoduleSource`] for a path, or a new
/// pattern's match, that is a submodule. Refuses paths and patterns wholly
/// inside a submodule. A pattern that does not compile is left to
/// discovery, whose diagnostic names the problem.
pub(super) fn sources<S: Snapshot>(
	repo: &Repo<'_, S>,
	document: &DocumentId,
	specs: &[SourceSpec],
) -> Result<Vec<SourceDecl>, MutateError> {
	let local = match document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	};
	let invalid = |declared: &str, error| MutateError::InvalidSource {
		document: document.clone(),
		declared: declared.to_owned(),
		error,
	};
	let mut paths: BTreeMap<RepoPath, &str> = BTreeMap::new();
	let mut patterns: BTreeMap<Result<String, String>, &str> = BTreeMap::new();
	let mut declared = Vec::with_capacity(specs.len());
	// Every file a new source names, with the source as declared, so that a
	// submodule is refused here rather than reported by every later `check`.
	let mut named: Vec<(RepoPath, &str)> = Vec::new();
	for spec in specs {
		match spec {
			SourceSpec::Path(source) => {
				let path =
					resolve_project_source(&repo.inventory.project, local, source)
						.map_err(|error| invalid(source, error))?;
				check_path(repo, document, source, &path)?;
				named.push((path.clone(), source));
				if let Some(first) = paths.insert(path, source) {
					return Err(MutateError::DuplicateSource {
						document: document.clone(),
						first: first.to_owned(),
						declared: source.clone(),
						pattern: false,
					});
				}
				declared.push(SourceDecl::Path(PathSource {
					path: source.clone(),
					attestation: None,
				}));
			}
			SourceSpec::Pattern(pattern) => {
				if pattern.is_empty() {
					return Err(invalid(pattern, PathError::Empty));
				}
				if local.is_none()
					&& !pattern.starts_with('/')
					&& !pattern.starts_with(":/")
				{
					return Err(invalid(pattern, PathError::NotRooted(pattern.clone())));
				}
				if let Some(first) = patterns.insert(
					resolved_pattern(&repo.inventory.project, local, pattern),
					pattern,
				) {
					return Err(MutateError::DuplicateSource {
						document: document.clone(),
						first: first.to_owned(),
						declared: pattern.clone(),
						pattern: true,
					});
				}
				if let Ok(glob) =
					SourceGlob::compile_project(&repo.inventory.project, local, pattern)
				{
					let matches = expand_pattern(repo, document, pattern, &glob)?;
					named
						.extend(matches.into_iter().map(|path| (path, pattern.as_str())));
				}
				declared.push(SourceDecl::Pattern(PatternSource {
					members: Vec::new(),
					pattern: pattern.clone(),
					reviewed: None,
				}));
			}
		}
	}
	let files: Vec<RepoPath> =
		named.iter().map(|(path, _)| path.clone()).collect();
	let canonical = repo.canonical(&files)?;
	if let Some(((path, source), _)) = named
		.into_iter()
		.zip(canonical)
		.find(|(_, canonical)| *canonical == Canonical::Refused(Refusal::Submodule))
	{
		return Err(MutateError::SubmoduleSource {
			document: document.clone(),
			declared: source.to_owned(),
			path,
		});
	}
	Ok(declared)
}

/// Expands a new pattern and diagnoses empty matches, including a prefix
/// confined to a submodule in the parent index.
fn expand_pattern<S: Snapshot>(
	repo: &Repo<'_, S>,
	document: &DocumentId,
	pattern: &str,
	glob: &SourceGlob,
) -> Result<BTreeSet<RepoPath>, MutateError> {
	let matches = glob.expand(&repo.tracked);
	if !matches.is_empty() {
		return Ok(matches);
	}

	let Some(path) = repo.snapshot.containing_submodule(glob.literal_prefix())?
	else {
		return Err(MutateError::EmptyPattern {
			document: document.clone(),
			pattern: pattern.to_owned(),
		});
	};
	if glob.is_match(&path) {
		return Err(MutateError::SubmoduleSource {
			document: document.clone(),
			declared: pattern.to_owned(),
			path,
		});
	}
	Err(MutateError::PatternInsideSubmodule {
		document: document.clone(),
		pattern: pattern.to_owned(),
		path,
	})
}

/// Checks that an explicit source names a tracked file other than its
/// document or a Source Sentry lockfile.
fn check_path<S: Snapshot>(
	repo: &Repo<'_, S>,
	document: &DocumentId,
	declared: &str,
	path: &RepoPath,
) -> Result<(), MutateError> {
	if path.is_lockfile() {
		return Err(MutateError::LockfileSource {
			document: document.clone(),
			declared: declared.to_owned(),
		});
	}
	if document == &DocumentId::Local(path.clone()) {
		return Err(MutateError::SelfDependency {
			document: document.clone(),
			declared: declared.to_owned(),
		});
	}
	if !repo.tracked.contains(path) {
		if let Some(ancestor) = repo.snapshot.containing_submodule(path)? {
			if ancestor == *path {
				return Err(MutateError::SubmoduleSource {
					document: document.clone(),
					declared: declared.to_owned(),
					path: ancestor,
				});
			}
			return Err(MutateError::SourceInsideSubmodule {
				document: document.clone(),
				declared: declared.to_owned(),
				path: ancestor,
			});
		}
		return Err(MutateError::MissingSource {
			document: document.clone(),
			declared: declared.to_owned(),
			path: path.clone(),
			spellings: repo.spellings(path),
		});
	}
	Ok(())
}
