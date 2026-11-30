//! Positions in files.

/// A position in a file, such as where a config or a declaration goes wrong.
///
/// It has no `Display`, because callers print it in one of two forms:
/// [`Position::compact`] or [`Position::in_words`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
	/// The line, counted from 1.
	pub line: u64,
	/// The column, in characters, counted from 1.
	pub column: u64,
}

impl Position {
	/// The position as `line:column`, such as `3:7`, the form that follows a
	/// file name.
	#[must_use]
	pub fn compact(self) -> String {
		format!("{}:{}", self.line, self.column)
	}

	/// The position in words, such as `line 3, column 7`.
	#[must_use]
	pub fn in_words(self) -> String {
		format!("line {}, column {}", self.line, self.column)
	}
}
