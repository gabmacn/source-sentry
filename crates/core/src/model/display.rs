//! How a message displays the repository paths it names.
//!
//! An error that names a [`RepoPath`] writes it through a [`PathDisplay`],
//! so that a caller can show paths from where the reader stands instead of
//! from the repository root. `Display` uses [`RecordedPaths`].

use super::{DocumentId, RepoPath};

/// How a message displays repository paths and the documents they name.
pub trait PathDisplay {
	/// `path` as the reader should see it.
	fn path(&self, path: &RepoPath) -> String;

	/// `document` as the reader should see it: a local document by its
	/// path, a remote document by its identity.
	fn document(&self, document: &DocumentId) -> String {
		match document {
			DocumentId::Local(path) => self.path(path),
			DocumentId::Remote(identity) => identity.to_string(),
		}
	}
}

/// Paths as the repository records them, from its root, with `/` for the
/// root itself: what the errors' `Display` writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordedPaths;

impl PathDisplay for RecordedPaths {
	fn path(&self, path: &RepoPath) -> String {
		path.to_string()
	}
}
