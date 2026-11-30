//! How a refusal shows the paths, locations and commands it names.
//!
//! Every refusal is written once, against a [`RenderContext`]. Its
//! `Display` uses [`RecordedPaths`], which writes repository paths and
//! commands as they run from the repository root; a caller that knows where
//! the reader stands supplies its own context.

use crate::claims::{Diagnostic, Location};
use crate::model::{DocumentId, PathDisplay, RecordedPaths, RepoPath};

/// What a refusal needs to know about its reader, beyond how to show a
/// path: how to name a file in a directory, which project the command runs
/// in, how to show a location or a diagnostic, and how to spell a command.
pub trait RenderContext: PathDisplay {
	/// The file `name` in `directory`, as a refusal names it.
	fn file_in(&self, directory: &RepoPath, name: &str) -> String;

	/// The project the command runs in, whose config declares its classes.
	fn project(&self) -> RepoPath;

	/// `location`, as a list of declarations shows it.
	fn location(&self, location: &Location) -> String;

	/// `diagnostic`, as one item of a list of errors.
	fn diagnostic(&self, diagnostic: &Diagnostic) -> String;

	/// The command that does what `suggestion` asks.
	fn command(&self, suggestion: &Suggestion<'_>) -> String;
}

/// A command that a refusal tells the reader to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suggestion<'a> {
	/// Renormalize a file in git's index.
	Renormalize(&'a RepoPath),
	/// Move a document's on-file declaration into a lockfile.
	TrackInLockfile(&'a DocumentId),
}

/// The repository's own view: a file at the root is named alone, the
/// project is the repository's, a location and a diagnostic are shown in
/// full, and a command is spelled as it runs from the root without naming
/// its arguments.
impl RenderContext for RecordedPaths {
	fn file_in(&self, directory: &RepoPath, name: &str) -> String {
		if directory.is_root() {
			name.to_owned()
		} else {
			format!("{directory}/{name}")
		}
	}

	fn project(&self) -> RepoPath {
		RepoPath::ROOT
	}

	fn location(&self, location: &Location) -> String {
		location.to_string()
	}

	fn diagnostic(&self, diagnostic: &Diagnostic) -> String {
		diagnostic.to_string()
	}

	fn command(&self, suggestion: &Suggestion<'_>) -> String {
		match suggestion {
			Suggestion::Renormalize(_) => "git add --renormalize .",
			Suggestion::TrackInLockfile(_) => "track --from on-file",
		}
		.to_owned()
	}
}
