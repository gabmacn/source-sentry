//! Re-expressing source declarations between directories.

use std::fmt;

use globset::GlobBuilder;

use super::glob::{
	could_have_brace_parents, could_have_empty_arm, split_pattern_prefix,
};
use super::path::{GLOB_SYNTAX, Segment, has_glob, segments};
use super::{
	PathDisplay, PathError, PatternProblem, RecordedPaths, RepoPath, SourceGlob,
};

/// Why a source cannot be re-expressed safely.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RebaseError {
	/// A literal path is invalid or leaves the repository.
	#[error(transparent)]
	Path(#[from] PathError),
	/// A parent component follows a glob component.
	#[error("`..` follows a wildcard; write the directories out instead")]
	ParentAfterWildcard,
	/// A directory would introduce glob syntax into the resolved pattern.
	#[error("{}", self.display(&RecordedPaths))]
	PatternDirectory(RepoPath),
	/// The glob syntax is invalid.
	#[error("invalid glob syntax: {0}")]
	Glob(String),
}

impl RebaseError {
	/// This error with its paths shown by `paths`.
	pub fn display<'a, P: PathDisplay + ?Sized>(
		&'a self,
		paths: &'a P,
	) -> impl fmt::Display + 'a {
		fmt::from_fn(move |formatter| match self {
			Self::PatternDirectory(directory) => write!(
				formatter,
				"the directory `{}` contains glob metacharacters",
				paths.path(directory)
			),
			Self::Path(_) | Self::ParentAfterWildcard | Self::Glob(_) => {
				fmt::Display::fmt(self, formatter)
			}
		})
	}
}

/// Re-expresses `declared`, a source path written relative to the directory `from`, relative to the directory `to`. A `/`-rooted spelling is returned unchanged.
///
/// # Errors
///
/// Rejects empty relative paths, invalid path characters and paths that
/// climb above the repository root.
pub fn rebase_path(
	declared: &str,
	from: &RepoPath,
	to: &RepoPath,
) -> Result<String, RebaseError> {
	if declared.starts_with('/') || declared.starts_with(":/") {
		return Ok(declared.to_owned());
	}
	if declared.is_empty() {
		return Err(PathError::Empty.into());
	}
	Ok(relative(&from.join(declared)?, to))
}

/// The same for a source pattern, rebased by its literal prefix.
///
/// A `/`-rooted spelling is returned unchanged. The suffix beginning with
/// the first component containing `*`, `?`, `[`, `]`, `{` or `}` is kept.
/// The document's own directory is taken literally whatever its name, so
/// `from` and `to` may contain those characters as long as the new spelling
/// does not have to name such a directory: a pattern kept in the same
/// directory, or one that only climbs out of `to` with `..`, is safe.
///
/// # Errors
///
/// Rejects invalid paths or glob syntax, `..` after a glob component, and a
/// new spelling that would name a directory of `from` containing glob
/// metacharacters, which would be read as glob syntax.
pub fn rebase_pattern(
	declared: &str,
	from: &RepoPath,
	to: &RepoPath,
) -> Result<String, RebaseError> {
	if declared.starts_with('/') || declared.starts_with(":/") {
		return Ok(declared.to_owned());
	}
	if !declared.contains(GLOB_SYNTAX) {
		return literal(rebase_path(declared, from, to)?, from);
	}
	if SourceGlob::has_trailing_slash(declared) {
		return Err(RebaseError::Glob(PatternProblem::TrailingSlash.to_string()));
	}
	let (prefix, suffix) = split_pattern_prefix(declared);
	let reaches_root =
		if could_have_brace_parents(suffix) || could_have_empty_arm(suffix) {
			validate_brace_pattern(from, declared)?
		} else {
			validate_glob(from, declared, suffix)?;
			false
		};

	let prefix = relative(&from.join(prefix)?, to);
	if reaches_root && has_glob(&prefix) {
		return Ok(relative(&RepoPath::ROOT, to));
	}
	let prefix = literal(prefix, from)?;
	if prefix == "." {
		return Ok(protect_relative(suffix));
	}

	Ok(format!("{prefix}/{suffix}"))
}

/// Validate alternatives from the source directory and let the declaration
/// planner diagnose an arm that resolves to the repository root.
fn validate_brace_pattern(
	from: &RepoPath,
	declared: &str,
) -> Result<bool, RebaseError> {
	match SourceGlob::compile_relative(from, declared) {
		Ok(_) => Ok(false),
		Err(PatternProblem::Root) => Ok(true),
		Err(error) => Err(match error {
			PatternProblem::Backslash => {
				PathError::Backslash(declared.to_owned()).into()
			}
			PatternProblem::ControlCharacter => {
				PathError::ControlCharacter(declared.to_owned()).into()
			}
			PatternProblem::FilesystemAbsolute => {
				PathError::FilesystemAbsolute(declared.to_owned()).into()
			}
			PatternProblem::EscapesRepository => {
				PathError::EscapesRepository(declared.to_owned()).into()
			}
			PatternProblem::ParentAfterWildcard => RebaseError::ParentAfterWildcard,
			PatternProblem::Path(error) => error.into(),
			PatternProblem::Glob(reason) => RebaseError::Glob(reason),
			error => RebaseError::Glob(error.to_string()),
		}),
	}
}

/// Validate a pattern that needs no branching to resolve its parents.
fn validate_glob(
	from: &RepoPath,
	declared: &str,
	suffix: &str,
) -> Result<(), RebaseError> {
	// Validate characters before interpreting the glob components.
	from.join(declared)?;
	let mut components: Vec<&str> = Vec::new();
	for segment in segments(suffix) {
		match segment {
			Segment::Parent => {
				if components
					.last()
					.is_none_or(|component| has_glob(component))
				{
					return Err(RebaseError::ParentAfterWildcard);
				}
				components.pop();
			}
			Segment::Name(component) => components.push(component),
		}
	}
	GlobBuilder::new(declared)
		.literal_separator(true)
		.backslash_escape(false)
		.build()
		.map_err(|error| RebaseError::Glob(error.kind().to_string()))?;
	Ok(())
}

/// `spelled`, the literal part of a re-expressed pattern, unless it names a
/// directory of `from` whose glob metacharacters it would turn into glob
/// syntax. The declared text before the first glob component has none, so
/// any it spells come from `from`.
fn literal(spelled: String, from: &RepoPath) -> Result<String, RebaseError> {
	if has_glob(&spelled) {
		Err(RebaseError::PatternDirectory(from.clone()))
	} else {
		Ok(spelled)
	}
}

/// A canonical target relative to a canonical directory.
fn relative(target: &RepoPath, directory: &RepoPath) -> String {
	let target: Vec<_> = target.components().collect();
	let directory: Vec<_> = directory.components().collect();
	let common = target
		.iter()
		.zip(&directory)
		.take_while(|(left, right)| left == right)
		.count();
	let mut parts = vec![".."; directory.len() - common];
	parts.extend_from_slice(&target[common..]);
	if parts.is_empty() {
		".".to_owned()
	} else {
		protect_relative(&parts.join("/"))
	}
}

/// Prevents a relative first component from reading as a Windows drive.
fn protect_relative(path: &str) -> String {
	if path.as_bytes().get(1) == Some(&b':')
		&& path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
	{
		format!("./{path}")
	} else {
		path.to_owned()
	}
}

#[cfg(test)]
mod tests;
