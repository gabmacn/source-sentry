//! The MD/UTF8 adapter: a document's own declaration, under the `source-sentry`
//! key of its YAML frontmatter.
//!
//! Source Sentry owns only that key. Other tools' keys are never validated,
//! so no invalid value in them can make reading fail, and writing changes
//! nothing but the key's own lines: other keys, comments, the body, the byte
//! order mark and the line endings stay exactly as they were.
//!
//! When the whole frontmatter parses as a YAML mapping (`whole`), that parse
//! says on which line the key is, and the line scan must find a key it can
//! locate there, or the document is refused rather than misread. A line that
//! only looks like the key, inside another value, is then ignored. Without
//! that parse, the scan alone decides, and refuses any line that names the
//! key in a form it cannot locate, or that may be the declaration taken in
//! by an unclosed value above it, and a declaration that may go on after the
//! line that ends it, such as a merge conflict marker. A write must leave
//! frontmatter that parses parseable, with every other key's value unchanged
//! once aliases are resolved; otherwise it is refused. When the whole frontmatter does not
//! parse, a write that changes or removes a declaration defining an anchor
//! is refused, since nothing can show that no other key uses the anchor.
//!
//! The declaration is read on its own, so that no other key can affect it:
//! an alias inside it can refer only to an anchor inside it.
//!
//! The key's value is parsed strictly: YAML 1.1 booleans, unknown tags, merge
//! keys and duplicate keys are rejected, so `*.md` fails as an unknown alias
//! and `!draft x` fails as a tag instead of reading as `x`. `scan` documents
//! how the frontmatter and the key are located.

mod emit;
mod scan;
mod whole;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use serde::Deserialize;
use serde_saphyr::{MessageFormatter as _, UserMessageFormatter};

use super::{
	DeclarationError,
	declaration::{FieldPath, RawDeclaration, Scope, validate},
};
use crate::model::{Declaration, Position, RepoPath, escape_controls};
use scan::Located;

/// Why a document's frontmatter could not be read or written. Line numbers
/// count from 1, with the opening `---` on line 1.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrontmatterError {
	/// The frontmatter has the `source-sentry` key more than once.
	#[error(
		"the frontmatter has `source-sentry` on lines {first} and {second}; a \
		 document has one declaration"
	)]
	DuplicateKey {
		/// The first key's line.
		first: usize,
		/// The second key's line.
		second: usize,
	},
	/// A line mentions `source-sentry` in a form that cannot be located by
	/// line, such as a flow mapping, an explicit `? ` key, or frontmatter
	/// that is not a block mapping at column 0.
	#[error(
		"line {line} mentions `source-sentry`, but not as a key Source Sentry \
		 can locate; write `source-sentry:` at the start of a line"
	)]
	Unlocatable {
		/// The line.
		line: usize,
	},
	/// A YAML parse of the whole frontmatter finds the `source-sentry` key
	/// where the line scan cannot locate it: spelled with escapes, written as
	/// an explicit `?` entry, or in frontmatter that is not a block mapping.
	#[error("{}", ambiguous(*.line))]
	Ambiguous {
		/// The line the scan took for the key, if any.
		line: Option<usize>,
	},
	/// The frontmatter is not valid YAML, and a quoted or flow value that
	/// spans lines takes in the `source-sentry` key along with lines that read
	/// as entries. An unclosed quote or bracket that a later line happens to
	/// close looks like this, so the key may be the declaration.
	#[error(
		"the value that starts on line {opened} and ends on line {closed} takes \
		 in `source-sentry` on line {line}, so Source Sentry cannot tell whether \
		 that is the declaration; if line {opened} lacks a closing quote or \
		 bracket, add it, and otherwise indent the lines of the value"
	)]
	InsideValue {
		/// The key's line.
		line: usize,
		/// The line that opens the value.
		opened: usize,
		/// The line that closes the value.
		closed: usize,
	},
	/// The frontmatter is not valid YAML, and the declaration ends at a merge
	/// conflict marker, or at a line that starts no key and has indented lines
	/// or `- ` entries after it that belong to no other key. The lines after it
	/// may belong to the declaration.
	#[error(
		"line {line} ends the declaration that starts on line {key} without \
		 starting another key, so Source Sentry cannot tell whether the lines \
		 after it belong to the declaration; if it is a merge conflict marker, \
		 resolve the conflict, and otherwise correct the line or move it away \
		 from the declaration"
	)]
	UnclearEnd {
		/// The line that ends the declaration.
		line: usize,
		/// The key's line.
		key: usize,
	},
	/// Writing the declaration would make the frontmatter stop parsing as
	/// YAML, or change another key's value, for example because another key
	/// uses an anchor defined in it.
	#[error(
		"changing the declaration on line {line} would leave the frontmatter \
		 invalid YAML or change another key's value, for example because \
		 another key uses an anchor defined in it; remove the anchor or alias, \
		 then try again"
	)]
	BreaksYaml {
		/// The key's line, or 1 when the key is new.
		line: usize,
	},
	/// A declaration cannot be added to this document.
	#[error("cannot add a declaration (line {line}): {reason}")]
	CannotInsert {
		/// The line that prevents it.
		line: usize,
		/// Why.
		reason: &'static str,
	},
	/// The `source-sentry` block is not valid UTF-8.
	#[error("the `source-sentry` block on line {line} is not valid UTF-8")]
	NotUtf8 {
		/// The key's line.
		line: usize,
	},
	/// `source-sentry` is present, but empty or `null`.
	#[error(
		"`source-sentry` on line {line} has no value; give it a mapping, or \
		 remove the key"
	)]
	NoValue {
		/// The key's line.
		line: usize,
	},
	/// The block is not valid YAML, breaks the strict parser options, or does
	/// not match the declaration's fields.
	#[error("{}{message}", prefix(.position.as_ref(), .at))]
	Yaml {
		/// Where the problem is, when the parser knows.
		position: Option<Position>,
		/// The field, such as `source-sentry.sources[0].oid`, or empty when
		/// the problem is not inside one.
		at: String,
		/// What is wrong.
		message: String,
	},
	/// The declaration parsed, but breaks a rule of the record.
	#[error(transparent)]
	Declaration(#[from] DeclarationError),
}

/// The key Source Sentry owns.
const KEY: &str = "source-sentry";

/// The message of [`FrontmatterError::Ambiguous`].
fn ambiguous(line: Option<usize>) -> String {
	match line {
		Some(line) => format!(
			"line {line} holds the `source-sentry` key in a form Source Sentry \
			 cannot locate, for example spelled with escapes or as an explicit `?` \
			 entry; write it as `source-sentry:` at the start of the line"
		),
		None => "the frontmatter has a `source-sentry` key that Source Sentry \
		         cannot locate, for example one spelled with escapes; write it as \
		         `source-sentry:` at the start of a line"
			.to_owned(),
	}
}

/// `line N, column M: `field`: `, leaving out what is unknown.
fn prefix(position: Option<&Position>, at: &str) -> String {
	let mut prefix = position
		.map_or_else(String::new, |position| format!("{}: ", position.in_words()));
	if !at.is_empty() {
		prefix = format!("{prefix}`{at}`: ");
	}
	prefix
}

/// Reads the declaration in `document`'s frontmatter.
///
/// Returns `None` when there is no frontmatter, when it has no `source-sentry`
/// key, or when it is not a YAML block mapping and does not mention the key.
/// `document` is the document's own path, which relative source paths resolve
/// against.
///
/// # Errors
///
/// Fails when the key appears twice or cannot be located (see
/// [`FrontmatterError`]), when its value is empty, not valid UTF-8 or not a
/// valid declaration under the strict options, or when the declaration
/// breaks a rule: `seal` and `url` are not allowed, a path source has `oid`
/// and `reviewed` together or neither, and every source path must resolve.
pub fn read(
	document: &RepoPath,
	bytes: &[u8],
) -> Result<Option<Declaration>, FrontmatterError> {
	read_in_project(&RepoPath::ROOT, document, bytes)
}

/// Reads frontmatter using the document's project root for source validation.
///
/// # Errors
///
/// Fails under the same validation rules as [`read`].
pub fn read_in_project(
	project: &RepoPath,
	document: &RepoPath,
	bytes: &[u8],
) -> Result<Option<Declaration>, FrontmatterError> {
	match locate(bytes)?.0 {
		Located::Present { block, line, .. } => {
			parse(project, document, bytes, block, line)
				.map(|(declaration, _)| Some(declaration))
		}
		Located::NoFrontmatter { .. }
		| Located::NotAMapping { .. }
		| Located::Absent { .. } => Ok(None),
	}
}

/// Whether `bytes` are UTF-16 or UTF-32 text that holds a declaration, valid
/// or not. [`read_in_project`] finds none in them, because it reads UTF-8.
#[must_use]
pub fn holds_wide_declaration(
	project: &RepoPath,
	document: &RepoPath,
	bytes: &[u8],
) -> bool {
	scan::decoded_wide_text(bytes).is_some_and(|text| {
		!matches!(
			read_in_project(project, document, text.as_bytes()),
			Ok(None)
		)
	})
}

/// Where each field of `bytes`' declaration starts, by its path, such as
/// `source-sentry.classes[1]`, counting the opening `---` as line 1. Empty
/// when there is no declaration, or it cannot be read.
#[must_use]
pub fn field_lines(bytes: &[u8]) -> BTreeMap<String, u64> {
	let Ok((Located::Present { block, line, .. }, _)) = locate(bytes) else {
		return BTreeMap::new();
	};
	let Ok(text) = std::str::from_utf8(&bytes[block]) else {
		return BTreeMap::new();
	};
	// Blank lines in front of the block make the parser's line numbers the
	// file's, as in `parse`.
	let padded = format!("{}{text}", "\n".repeat(line.saturating_sub(1)));
	crate::yaml::field_lines(&padded)
		.unwrap_or_default()
		.into_iter()
		.map(|(field, (line, _))| (field, line))
		.collect()
}

/// Returns `bytes` with the `source-sentry` key set to `declaration`, or
/// removed when `declaration` is `None`.
///
/// Only the key's own lines change. A missing key is added at the end of the
/// frontmatter, and a document without frontmatter gets one at the start,
/// after any byte order mark. New lines use the line ending of the opening
/// `---`, or of the file's first line when there is no frontmatter yet.
/// Removing the last key leaves the empty `---` pair in place, because those
/// bytes are not the key's.
///
/// When the document already holds an equal declaration, `bytes` are
/// returned unchanged, comments in the block included. Otherwise the block is
/// rewritten in the house style of `structure/example.yaml`, and comments
/// inside it are lost. The result is deterministic, and [`read`] returns
/// `declaration` from it.
///
/// # Errors
///
/// Fails when `declaration` breaks a rule of [`read`]; when the existing
/// frontmatter cannot be read, because a declaration that cannot be read is
/// never overwritten; and when a declaration must be added to frontmatter
/// that is not a block mapping, or in front of TOML frontmatter or of UTF-16
/// or UTF-32 text.
pub fn write(
	document: &RepoPath,
	bytes: &[u8],
	declaration: Option<&Declaration>,
) -> Result<Vec<u8>, FrontmatterError> {
	write_in_projects(
		&RepoPath::ROOT,
		&RepoPath::ROOT,
		document,
		document,
		bytes,
		declaration,
	)
}

/// Rewrites a carried declaration after its document was renamed.
///
/// The existing declaration is validated relative to `old`, where its
/// spellings were written; the replacement is validated relative to `new`.
/// All other bytes are preserved with the same guarantees as [`write()`].
///
/// # Errors
///
/// Fails as [`write()`] does, using the appropriate directory for each parse.
pub fn write_renamed(
	old: &RepoPath,
	new: &RepoPath,
	bytes: &[u8],
	declaration: &Declaration,
) -> Result<Vec<u8>, FrontmatterError> {
	write_in_projects(
		&RepoPath::ROOT,
		&RepoPath::ROOT,
		old,
		new,
		bytes,
		Some(declaration),
	)
}

/// Validates old and new spellings in their respective directories while
/// preserving other frontmatter keys and document bytes.
///
/// # Errors
///
/// Fails as [`write()`] does, validating both declarations in their projects.
pub fn write_in_projects(
	previous_project: &RepoPath,
	project: &RepoPath,
	previous: &RepoPath,
	document: &RepoPath,
	bytes: &[u8],
	declaration: Option<&Declaration>,
) -> Result<Vec<u8>, FrontmatterError> {
	if let Some(declaration) = declaration {
		validate(
			declaration,
			Scope::Frontmatter(project, document),
			&FieldPath::root(KEY),
		)?;
	}
	let (located, before) = locate(bytes)?;
	let key_line = match &located {
		Located::Present { line, .. } => *line,
		_ => 1,
	};
	let (range, replacement) = match (located, declaration) {
		(
			Located::NoFrontmatter { .. }
			| Located::NotAMapping { .. }
			| Located::Absent { .. },
			None,
		) => return Ok(bytes.to_vec()),
		(Located::NoFrontmatter { .. }, Some(_))
			if scan::starts_as_wide_text(bytes) =>
		{
			return Err(FrontmatterError::CannotInsert {
				line: 1,
				reason: "the document starts as UTF-16 or UTF-32 text does, and a \
				         declaration in it is written as UTF-8; save the document \
				         as UTF-8, or track it in a lockfile",
			});
		}
		(Located::NoFrontmatter { toml: true, .. }, Some(_)) => {
			return Err(FrontmatterError::CannotInsert {
				line: 1,
				reason: "the document starts with TOML frontmatter (`+++`)",
			});
		}
		(Located::NoFrontmatter { insert_at, eol, .. }, Some(declaration)) => {
			let eol_str = eol.as_str();
			let frontmatter =
				format!("---{eol_str}{}---{eol_str}", emit::block(declaration, eol));
			(insert_at..insert_at, frontmatter)
		}
		(Located::NotAMapping { line }, Some(_)) => {
			return Err(FrontmatterError::CannotInsert {
				line,
				reason: "the frontmatter is not a YAML block mapping",
			});
		}
		(Located::Absent { insert_at, eol }, Some(declaration)) => {
			(insert_at..insert_at, emit::block(declaration, eol))
		}
		(Located::Present { block, line, eol }, declaration) => {
			let (existing, anchors) =
				parse(previous_project, previous, bytes, block.clone(), line)?;
			if declaration == Some(&existing) {
				return Ok(bytes.to_vec());
			}
			// Without a parse of the whole frontmatter, nothing shows that no
			// other key uses an anchor that the declaration defines.
			if before.is_none() && anchors > 0 {
				return Err(FrontmatterError::BreaksYaml { line });
			}
			match declaration {
				Some(declaration) => (block, emit::block(declaration, eol)),
				None => (block, String::new()),
			}
		}
	};
	let mut written = Vec::with_capacity(bytes.len() + replacement.len());
	written.extend_from_slice(&bytes[..range.start]);
	written.extend_from_slice(replacement.as_bytes());
	written.extend_from_slice(&bytes[range.end..]);
	// Frontmatter that parsed as YAML must still parse, with the key exactly
	// where the declaration says, and every other key's value unchanged once
	// aliases are resolved.
	if let Some(before) = before {
		let kept = whole::parse(&written).is_some_and(|after| {
			after.keys.len() == usize::from(declaration.is_some())
				&& after.others == before.others
		});
		if !kept {
			return Err(FrontmatterError::BreaksYaml { line: key_line });
		}
	}
	Ok(written)
}

/// Locates the key, following a YAML parse of the whole frontmatter when
/// there is one, and returns that parse for writes to check against.
///
/// The parse is used only when the frontmatter is UTF-8 and a YAML mapping,
/// so that other keys' values still cannot make reading fail. It decides
/// where the key is: a line that only looks like the key, inside a quoted or
/// flow value, is ignored, and a key spelled in a way the line scan cannot
/// locate, such as with escapes, is refused.
fn locate(
	bytes: &[u8],
) -> Result<(Located, Option<whole::Whole>), FrontmatterError> {
	let parsed = whole::parse(bytes);
	let yaml = match parsed.as_ref().map(|parsed| parsed.keys.as_slice()) {
		None => scan::Yaml::Unavailable,
		Some([]) => scan::Yaml::NoKey,
		Some(&[line]) => scan::Yaml::KeyAt(line),
		Some(&[first, second, ..]) => {
			return Err(FrontmatterError::DuplicateKey { first, second });
		}
	};
	Ok((scan::locate(bytes, yaml)?, parsed))
}

/// Parses and validates the block at `range`, whose key is on `line`, and
/// counts the anchors (`&name`) it defines.
fn parse(
	project: &RepoPath,
	document: &RepoPath,
	bytes: &[u8],
	range: Range<usize>,
	line: usize,
) -> Result<(Declaration, usize), FrontmatterError> {
	/// The block, which holds only the key.
	#[derive(Deserialize)]
	#[serde(deny_unknown_fields)]
	struct Block {
		#[serde(rename = "source-sentry")]
		declaration: Option<RawDeclaration>,
	}

	let text = std::str::from_utf8(&bytes[range])
		.map_err(|_| FrontmatterError::NotUtf8 { line })?;
	// Blank lines in front of the block make the parser's line numbers the
	// file's, and change nothing else.
	let padded = format!("{}{text}", "\n".repeat(line.saturating_sub(1)));
	let decode = |options| {
		let mut at = FieldPath::default();
		let block = serde_saphyr::with_deserializer_from_str_with_options(
			&padded,
			options,
			|deserializer| {
				serde_path_to_error::deserialize::<_, Block>(deserializer).map_err(
					|error| {
						at = FieldPath::from_serde(error.path());
						error.into_inner()
					},
				)
			},
		);
		block.map_err(|error| yaml_error(&error, &padded, at))
	};

	// The parser reports how many anchors it met once it is done.
	let anchors = Rc::new(Cell::new(0));
	let counted = Rc::clone(&anchors);
	let block = decode(
		crate::yaml::strict_scalar_options()
			.with_budget_report(move |report| counted.set(report.anchors)),
	)?;
	crate::yaml::check_explicit_nulls(&padded).map_err(|invalid| {
		FrontmatterError::Yaml {
			position: Some(invalid.position),
			at: invalid.field,
			message: crate::yaml::INVALID_NULL.to_owned(),
		}
	})?;
	if let Some(options) = crate::yaml::legacy_boolean_check(text) {
		decode(options)?;
	}

	let declaration = block
		.declaration
		.ok_or(FrontmatterError::NoValue { line })?
		.validate(Scope::Frontmatter(project, document), &FieldPath::root(KEY))?;
	Ok((declaration, anchors.get()))
}

/// Converts a parser error at the field `at` of `text`, adding the correction
/// for the hazards that quoting fixes, and for a number written as text.
fn yaml_error(
	error: &serde_saphyr::Error,
	text: &str,
	at: FieldPath,
) -> FrontmatterError {
	let error = error.without_snippet();
	let position =
		error
			.location()
			.filter(|location| location.line() > 0)
			.map(|location| Position {
				line: location.line(),
				column: location.column(),
			});
	let mut message =
		escape_controls(&UserMessageFormatter.format_message(error));
	let hint = match error {
		serde_saphyr::Error::UnknownAnchor { .. } => Some(
			"a value that starts with `*` is read as a YAML alias, and the \
			 declaration is read on its own, so an alias can refer only to an \
			 anchor inside it; quote the value, for example `'*.md'`, or write the \
			 aliased values out",
		),
		serde_saphyr::Error::UnsupportedTag { .. } => Some(
			"a value that starts with `!` is read as a YAML tag; quote it, for \
			 example `'!draft'`",
		),
		_ => None,
	};
	if let Some(hint) = hint {
		message = format!("{message}; {hint}");
	}
	match error {
		serde_saphyr::Error::QuotingRequired { value, .. } => {
			message = format!(
				"YAML reads `{value}` as a number or a boolean, not as text; quote \
				 it: use {}",
				crate::yaml::quote(value)
			);
		}
		serde_saphyr::Error::SerdeInvalidType { expected, .. }
		| serde_saphyr::Error::SerdeInvalidValue { expected, .. }
			if expected == crate::yaml::WHOLE_NUMBER =>
		{
			let written = position
				.and_then(|position| crate::yaml::scalar_at(text, position))
				.unwrap_or_default();
			message = format!(
				"`{written}` is not a whole number; use a whole number, such as \
				 `7`, without quotes or decimals"
			);
		}
		_ => {}
	}
	FrontmatterError::Yaml {
		position,
		at: at.into_string(),
		message,
	}
}

#[cfg(test)]
mod tests;
