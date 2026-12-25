//! Command-line sources: re-expression for declarations and typed selection.

use std::path::Path;

use source_sentry_core::claims::{Claim, Inventory};
use source_sentry_core::model::{
	DocumentId, PatternProblem, RebaseError, RepoPath, SourceDecl, SourceGlob,
	escape_controls, project_pattern, rebase_path, rebase_pattern,
	resolve_project_source,
};
use source_sentry_core::mutate::{
	Expectation, MutateError, Selection, SourceSpec,
};

use super::Workspace;
use crate::cli::ExpectationArg;
use crate::exit::Failure;

impl Workspace {
	/// Re-expresses a source typed in the current directory for `document`.
	pub(crate) fn source_spec(
		&self,
		project: &RepoPath,
		document: &DocumentId,
		spec: &SourceSpec,
	) -> Result<SourceSpec, Failure> {
		self.source_spec_from(self.start(), project, document, spec)
	}

	/// [`Workspace::source_spec`], for a command line that starts in `start`.
	fn source_spec_from(
		&self,
		start: &Path,
		project: &RepoPath,
		document: &DocumentId,
		spec: &SourceSpec,
	) -> Result<SourceSpec, Failure> {
		let to = match document {
			DocumentId::Local(path) => path.parent().unwrap_or(RepoPath::ROOT),
			DocumentId::Remote(_) => RepoPath::ROOT,
		};
		let (declared, pattern) = match spec {
			SourceSpec::Path(path) => (path, false),
			SourceSpec::Pattern(pattern) => (pattern, true),
		};
		if declared.is_empty() {
			return Err(Failure::usage(if pattern {
				"the pattern is empty"
			} else {
				"the path is empty"
			}));
		}
		let rebased = if pattern {
			let first = declared
				.find(['*', '?', '[', ']', '{', '}'])
				.unwrap_or(declared.len());
			let split = declared[..first].rfind('/').map_or(0, |index| index + 1);
			let (prefix, suffix) = declared.split_at(split);
			let base = self.source_path_in(
				start,
				Path::new(if prefix.is_empty() { "." } else { prefix }),
				project,
			)?;
			if declared.starts_with('/') || declared.starts_with(":/") {
				return Ok(SourceSpec::Pattern(declared.clone()));
			}
			if declared.ends_with('/') {
				let error = PatternProblem::TrailingSlash;
				return Err(Failure::usage(format!(
					"cannot rebase pattern `{declared}`: {error}"
				)));
			}

			// These brace errors are independent of the document's directory.
			// Keep the spelling for declaration validation, since rebasing could
			// turn an empty body into a trailing slash or hide the authored error.
			if SourceGlob::has_trailing_slash(declared) {
				declared.clone()
			} else {
				let suffix = if suffix.is_empty() { "." } else { suffix };
				match rebase_pattern(suffix, &base, &to) {
					Ok(rebased) => rebased,
					Err(RebaseError::Glob(_))
						if matches!(
							SourceGlob::compile_relative(&base, suffix),
							Err(PatternProblem::Empty)
						) =>
					{
						declared.clone()
					}
					Err(error) => {
						return Err(Failure::usage(format!(
							"cannot rebase pattern `{}`: {error}",
							escape_controls(declared)
						)));
					}
				}
			}
		} else {
			let path = self.source_path_in(start, Path::new(declared), project)?;
			if declared.starts_with('/') || declared.starts_with(":/") {
				declared.clone()
			} else {
				rebase_path(path.as_str(), &RepoPath::ROOT, &to)
					.map_err(|error| Failure::usage(error.to_string()))?
			}
		};
		// A remote identity has no document directory for a relative spelling.
		let rebased = if matches!(document, DocumentId::Remote(_))
			&& !rebased.starts_with('/')
			&& !rebased.starts_with(":/")
		{
			format!("{}{rebased}", if project.is_root() { "/" } else { ":/" })
		} else {
			rebased
		};
		Ok(if pattern {
			SourceSpec::Pattern(rebased)
		} else {
			SourceSpec::Path(rebased)
		})
	}

	/// Resolves each selector before handing the core an exact, typed
	/// declaration. A spelling that names both kinds is invalid usage.
	pub(crate) fn selection(
		&self,
		inventory: &Inventory,
		document: &DocumentId,
		names: &[String],
	) -> Result<Selection, Failure> {
		self.selection_from(self.start(), inventory, document, names)
	}

	/// [`Workspace::selection`], for a command line that starts in `start`.
	pub(crate) fn selection_from(
		&self,
		start: &Path,
		inventory: &Inventory,
		document: &DocumentId,
		names: &[String],
	) -> Result<Selection, Failure> {
		if names.is_empty() {
			return Ok(Selection::All);
		}
		let Some(claim) = inventory
			.claims
			.iter()
			.find(|claim| &claim.document == document)
		else {
			// Let the planner report untracked documents and malformed claims.
			return Ok(Selection::Sources(names.to_vec()));
		};
		let sources = names
			.iter()
			.map(|name| self.selected_source(start, claim, name))
			.collect::<Result<_, _>>()?;
		Ok(Selection::Declared(sources))
	}

	/// Selects one path by its resolved file or one pattern, as
	/// [`Workspace::selected_pattern`] reads it.
	///
	/// A name that resolves to a declared path is not also read as a pattern
	/// from `start`: only a pattern of exactly that declared or rooted spelling
	/// competes with the path. A path therefore stays selectable beside a
	/// pattern without glob characters that stands for the same file.
	fn selected_source(
		&self,
		start: &Path,
		claim: &Claim,
		name: &str,
	) -> Result<SourceSpec, Failure> {
		let project =
			source_sentry_core::config::project_of(&self.projects, &self.scope);
		let resolved = self.source_path_from(start, Path::new(name));
		let path = claim
			.declaration
			.sources
			.iter()
			.find(|source| match source {
				SourceDecl::Path(source) => resolved.as_ref().is_ok_and(|path| {
					declared_path(&project, &claim.document, &source.path).as_ref()
						== Some(path)
				}),
				SourceDecl::Pattern(_) => false,
			});
		let pattern = if path.is_some() {
			declared_pattern(&project, claim, name)
		} else {
			self.selected_pattern(start, &project, claim, name)
		};

		match (path, pattern) {
			(Some(path), Some(pattern)) => Err(Failure::usage(format!(
				"`{name}` selects both path `{}` and pattern `{pattern}`; use an unambiguous spelling",
				path.declared()
			))),
			(Some(source), None) => {
				Ok(SourceSpec::Path(source.declared().to_owned()))
			}
			(None, Some(pattern)) => Ok(SourceSpec::Pattern(pattern)),
			(None, None) => {
				resolved?;
				Err(Failure::mutate(
					self,
					&MutateError::UnknownSource {
						document: claim.document.clone(),
						selector: name.to_owned(),
						declared: claim
							.declaration
							.sources
							.iter()
							.map(|source| source.declared().to_owned())
							.collect(),
					},
				))
			}
		}
	}

	/// Every spelling that selects the declared pattern `declared` of
	/// `document`: as declared, then rooted at the project, then rooted at
	/// the repository.
	pub(crate) fn pattern_spellings(
		&self,
		document: &DocumentId,
		declared: &str,
	) -> Vec<String> {
		let project =
			source_sentry_core::config::project_of(&self.projects, &self.scope);
		std::iter::once(declared.to_owned())
			.chain(rooted_spellings(&project, document, declared))
			.collect()
	}

	/// The rooted form of the relative pattern `declared` of `document`, so
	/// that a plan shows which files the pattern stands for whatever directory
	/// the command runs in. None when it is rooted already or invalid.
	pub(crate) fn rooted_pattern(
		&self,
		document: &DocumentId,
		declared: &str,
	) -> Option<String> {
		if is_rooted(declared) {
			return None;
		}

		self
			.pattern_spellings(document, declared)
			.into_iter()
			.nth(1)
	}

	/// Converts typed removals without treating pattern spellings as paths.
	pub(crate) fn removals(
		&self,
		inventory: &Inventory,
		document: &DocumentId,
		specs: &[SourceSpec],
	) -> Result<Vec<SourceSpec>, Failure> {
		let claim = inventory
			.claims
			.iter()
			.find(|claim| &claim.document == document);

		specs
			.iter()
			.map(|spec| self.removal(&inventory.project, claim, spec))
			.collect()
	}

	/// One typed removal: a path as the repository-rooted file it names, and
	/// a pattern as `claim` declares it when a spelling of it selects one.
	fn removal(
		&self,
		project: &RepoPath,
		claim: Option<&Claim>,
		spec: &SourceSpec,
	) -> Result<SourceSpec, Failure> {
		match spec {
			SourceSpec::Path(path) => {
				let path = self.source_path(Path::new(path))?;
				Ok(SourceSpec::Path(format!(":/{}", path.as_str())))
			}
			SourceSpec::Pattern(pattern) => {
				let declared = claim
					.and_then(|claim| {
						self.selected_pattern(self.start(), project, claim, pattern)
					})
					.unwrap_or_else(|| pattern.clone());
				Ok(SourceSpec::Pattern(declared))
			}
		}
	}

	/// The pattern of `claim`, as declared, that `name` selects on a command
	/// line that starts in `start`: a relative one is read from there first,
	/// and by its declared spelling only if that names no declared pattern.
	fn selected_pattern(
		&self,
		start: &Path,
		project: &RepoPath,
		claim: &Claim,
		name: &str,
	) -> Option<String> {
		self
			.pattern_from(start, project, claim, name)
			.or_else(|| declared_pattern(project, claim, name))
	}

	/// The pattern of `claim`, as declared, that the relative pattern `name`
	/// means when it is read from `start`, as `track` reads it there. None
	/// when `name` is rooted, or `track` could not store it.
	fn pattern_from(
		&self,
		start: &Path,
		project: &RepoPath,
		claim: &Claim,
		name: &str,
	) -> Option<String> {
		if is_rooted(name) {
			return None;
		}

		let typed = SourceSpec::Pattern(name.to_owned());
		let Ok(SourceSpec::Pattern(stored)) =
			self.source_spec_from(start, project, &claim.document, &typed)
		else {
			return None;
		};
		let resolved = compiled(project, &claim.document, &stored)?.rooted();

		patterns(claim)
			.find(|declared| {
				compiled(project, &claim.document, declared)
					.is_some_and(|glob| glob.rooted() == resolved)
			})
			.map(str::to_owned)
	}

	/// Resolves an expectation's command-line path after opening the workspace.
	pub(crate) fn expectation(
		&self,
		argument: &ExpectationArg,
	) -> Result<Expectation, Failure> {
		let path = self.source_path(&argument.path)?;
		if path.is_root() {
			return Err(Failure::usage(
				"an expectation must name a file, not the repository root",
			));
		}
		Ok(match &argument.oid {
			Some(oid) => Expectation::Present {
				path,
				oid: oid.clone(),
			},
			None => Expectation::Absent { path },
		})
	}

	/// An expectation with its file relative to the current directory.
	pub(crate) fn display_expectation(
		&self,
		expectation: &Expectation,
	) -> String {
		let path = self.display_path(expectation.path());
		match expectation {
			Expectation::Present { oid, .. } => format!("{path}@{oid}"),
			Expectation::Absent { .. } => format!("{path}@absent"),
		}
	}
}

/// Whether a source spelling starts at the project or repository root.
fn is_rooted(spelling: &str) -> bool {
	spelling.starts_with('/') || spelling.starts_with(":/")
}

/// The patterns that `claim` declares, as written.
fn patterns(claim: &Claim) -> impl Iterator<Item = &str> {
	claim
		.declaration
		.sources
		.iter()
		.filter_map(|source| match source {
			SourceDecl::Pattern(source) => Some(source.pattern.as_str()),
			SourceDecl::Path(_) => None,
		})
}

/// The pattern of `claim`, as declared, that `name` selects by its declared
/// or rooted spelling.
fn declared_pattern(
	project: &RepoPath,
	claim: &Claim,
	name: &str,
) -> Option<String> {
	patterns(claim)
		.find(|declared| pattern_matches(project, &claim.document, declared, name))
		.map(str::to_owned)
}

/// The file named by a declared path, including missing sources.
fn declared_path(
	project: &RepoPath,
	document: &DocumentId,
	declared: &str,
) -> Option<RepoPath> {
	resolve_project_source(
		project,
		match document {
			DocumentId::Local(path) => Some(path),
			DocumentId::Remote(_) => None,
		},
		declared,
	)
	.ok()
}

/// A pattern's exact declaration or its normalized `/`-rooted form.
fn pattern_matches(
	project: &RepoPath,
	document: &DocumentId,
	declared: &str,
	name: &str,
) -> bool {
	declared == name
		|| (is_rooted(name)
			&& rooted_spellings(project, document, declared)
				.iter()
				.any(|spelling| spelling == name))
}

/// The rooted spellings of a declared pattern: from the project root with
/// `/`, when the pattern lies inside its project, and from the repository
/// root with `:/`.
fn rooted_spellings(
	project: &RepoPath,
	document: &DocumentId,
	declared: &str,
) -> Vec<String> {
	let Some(glob) = compiled(project, document, declared) else {
		return Vec::new();
	};
	let rooted = glob.rooted();
	let local = project_pattern(project, &rooted).map(str::to_owned);
	local.into_iter().chain([format!(":{rooted}")]).collect()
}

/// The declared pattern `declared` of `document`, or none when it is
/// invalid.
fn compiled(
	project: &RepoPath,
	document: &DocumentId,
	declared: &str,
) -> Option<SourceGlob> {
	SourceGlob::compile_project(
		project,
		match document {
			DocumentId::Local(path) => Some(path),
			DocumentId::Remote(_) => None,
		},
		declared,
	)
	.ok()
}
