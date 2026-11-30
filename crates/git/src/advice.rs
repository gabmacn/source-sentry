//! Failures whose messages advise a git command, held as data so that the
//! caller writes the command the way its user runs git.

use std::fmt;

use source_sentry_core::model::RecordedPaths;
use source_sentry_core::mutate::{RenderContext, Suggestion};
use source_sentry_core::ports::RepoPath;

/// An edited placeholder of a symbolic link that the index marks
/// `assume-unchanged`. Git does not compare it with the index, so what
/// `git add` would store for it cannot be computed.
///
/// A working-tree snapshot fails with it as the source of a
/// [`BackendError`](source_sentry_core::ports::BackendError). Its `Display`
/// writes the advised command to run from the working tree's root;
/// [`AssumeUnchangedPlaceholder::message`] writes it as a given reader runs
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssumeUnchangedPlaceholder {
	/// The placeholder.
	pub path: RepoPath,
}

impl AssumeUnchangedPlaceholder {
	/// The message, with the command that clears the mark written by
	/// `context`.
	pub fn message<C: RenderContext + ?Sized>(&self, context: &C) -> String {
		let path = &self.path;
		let clear = context.command(&Suggestion::ClearAssumeUnchanged(path));

		format!(
			"`{path}` is an edited placeholder of a symbolic link that is \
			 marked assume-unchanged, so git does not compare it with the \
			 index, and what `git add` would store for it cannot be computed; \
			 clear the mark with `{clear}` and check again"
		)
	}
}

/// Writes the message with the command as it runs from the working tree's
/// root.
impl fmt::Display for AssumeUnchangedPlaceholder {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str(&self.message(&RecordedPaths))
	}
}

impl std::error::Error for AssumeUnchangedPlaceholder {}
