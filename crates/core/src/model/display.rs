//! How a message displays the repository paths it names.
//!
//! An error that names a [`RepoPath`] writes it through a [`PathDisplay`],
//! so that a caller can show paths from where the reader stands instead of
//! from the repository root. `Display` uses [`RecordedPaths`].
//!
//! A path never holds a control character, but other text that a message
//! quotes from a file can, and passes through [`escape_controls`].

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

/// `text` with its control characters escaped, such as `\n` for a line
/// break. A message that quotes a file then keeps to its line, and sends no
/// escape sequence to the terminal.
#[must_use]
pub fn escape_controls(text: &str) -> String {
	let mut clean = String::with_capacity(text.len());
	for character in text.chars() {
		if character.is_control() {
			clean.extend(character.escape_debug());
		} else {
			clean.push(character);
		}
	}
	clean
}
