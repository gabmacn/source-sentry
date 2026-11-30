//! Words quoted for the shell, as the commands that hints print for
//! copying need them.

/// `word` as one shell word that POSIX shells and PowerShell read alike:
///
/// - bare, when it is made only of characters that no common shell treats
///   specially, does not begin with PowerShell's `@` expression marker, and
///   is not a single `-` followed by anything but letters, digits and `-`,
///   which PowerShell splits at a `.` when passing it to a program;
/// - single-quoted, when it holds no single quotation mark. PowerShell also
///   reads the typographic marks `‘ ’ ‚ ‛` as one;
/// - double-quoted, when it holds one, but nothing that either shell expands
///   or ends a double-quoted word with: `$`, `` ` ``, `\`, `!`, or a double
///   quotation mark, typographic ones included;
/// - otherwise in the POSIX form `'it'\''s'`, which PowerShell cannot read.
pub(crate) fn shell_word(word: &str) -> String {
	const SINGLE: [char; 5] =
		['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];
	const IN_DOUBLE: [char; 8] =
		['$', '`', '\\', '!', '"', '\u{201C}', '\u{201D}', '\u{201E}'];
	let parameter_like = word.strip_prefix('-').is_some_and(|rest| {
		!rest.starts_with('-')
			&& !rest
				.chars()
				.all(|character| character.is_ascii_alphanumeric() || character == '-')
	});
	let bare = !word.is_empty()
		&& !word.starts_with('@')
		&& !parameter_like
		&& word.chars().all(|character| {
			character.is_ascii_alphanumeric() || "-_./:@%+=".contains(character)
		});
	if bare {
		word.to_owned()
	} else if !word.contains(SINGLE) {
		format!("'{word}'")
	} else if !word.contains(IN_DOUBLE) {
		format!("\"{word}\"")
	} else {
		format!("'{}'", word.replace('\'', r"'\''"))
	}
}

#[cfg(test)]
mod tests {
	use super::shell_word;

	/// PowerShell treats leading at signs as expression or splatting syntax.
	#[test]
	fn leading_at_signs_are_quoted() {
		for word in ["@doc.md", "@source.rs@sha1:9c1185a5", "@@doc.md"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
	}

	/// Leading comments and redirections must remain literal file names.
	#[test]
	fn leading_comment_and_redirection_characters_are_quoted() {
		for word in ["#doc.md", "<doc.md", ">doc.md"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
		for word in ["+doc.md", "=doc.md", "%doc.md", ":doc.md"] {
			assert_eq!(shell_word(word), word);
		}
	}

	/// PowerShell passes `-old.md` to a program as `-old` and `.md`; options
	/// and the end-of-options marker stay bare.
	#[test]
	fn single_dash_words_with_punctuation_are_quoted() {
		for word in ["-old.md", "-a/b.c", "-C=-my.repo"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
		for word in ["-C", "--", "--source", "--expect=-old.md@sha1:9c1185a5"] {
			assert_eq!(shell_word(word), word);
		}
	}

	/// PowerShell rejects initial, consecutive and trailing unquoted commas.
	#[test]
	fn commas_are_quoted() {
		for word in [",doc.md", "doc,,name.md", "doc.md,"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
	}

	#[test]
	fn words_are_quoted_only_when_needed() {
		assert_eq!(
			shell_word("db/schema.sql@sha1:9c1185a5"),
			"db/schema.sql@sha1:9c1185a5"
		);
		assert_eq!(shell_word("docs/a b.md"), "'docs/a b.md'");
		assert_eq!(shell_word("/db/*.sql"), "'/db/*.sql'");
		assert_eq!(shell_word("src/[id]/página.ts"), "'src/[id]/página.ts'");
		// A quotation mark that would end a single-quoted word, in either
		// shell, takes double quotes.
		assert_eq!(shell_word("it's"), "\"it's\"");
		assert_eq!(shell_word("guide’s notes.md"), "\"guide’s notes.md\"");
		// Only with something double quotes would expand as well, the POSIX
		// form remains.
		assert_eq!(shell_word("it's $5"), r"'it'\''s $5'");
	}
}
