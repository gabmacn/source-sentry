//! Locates the frontmatter and the `source-sentry` block inside it, by line,
//! without parsing anything else.
//!
//! Frontmatter is a block delimited by `---` lines at the very start of the
//! file, after an optional UTF-8 byte order mark. It closes at the next `---`
//! or `...` line, which YAML itself reads as the end of a document. Both
//! delimiters may carry trailing spaces or tabs. Without a closing line there
//! is no frontmatter.
//!
//! The `source-sentry` block is the key's line plus every following line that
//! cannot start another top-level entry: blank lines, indented lines,
//! comments and `- ` sequence entries. After its last line of content, a
//! comment at column 0 reads as belonging to what follows, and so does
//! everything after it, indented comments included. Trailing blank lines
//! stay with the block when they contribute to a YAML scalar value.
//!
//! A merge conflict marker does not show where the block ends, since the
//! lines after it may belong to the block. Neither does a line that starts no
//! entry when indented lines or `- ` entries come after it, before any other
//! key that they could belong to. Unless a YAML parse shows otherwise, a block
//! that ends at such a line is therefore refused. Elsewhere in the
//! frontmatter, such a line is another tool's business.
//!
//! A line that continues a quoted scalar or a flow collection opened above
//! is part of that value, even at column 0, so it never starts an entry.
//! Each value is judged on its own: one that is never closed is a mistake,
//! which the scan reads past as written, from the line after the one that
//! opened it, and it changes nothing about the values around it. A value
//! also counts as never closed when the quote or bracket that would close
//! it is followed by text YAML does not allow there, such as the rest of
//! `owners: ["docs"]` after its first quote: such a line cannot continue
//! the value. A value that does close may still be such a mistake, when a
//! later line only happens to end with the quote or bracket. Unless a YAML
//! parse shows otherwise, a value that takes in the key along with lines that
//! read as entries is therefore refused.
//!
//! A double-quoted key is compared after its escapes are resolved, as YAML
//! reads it.
//!
//! The scan works on bytes, so other keys need not be valid UTF-8.

use std::ops::Range;

use super::{FrontmatterError, whole};

/// A UTF-8 byte order mark.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The key this module looks for.
const KEY: &[u8] = b"source-sentry";

/// A line ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Eol {
	/// `\n`.
	Lf,
	/// `\r\n`.
	CrLf,
}

impl Eol {
	/// The line ending's bytes.
	pub(super) fn as_str(self) -> &'static str {
		match self {
			Self::Lf => "\n",
			Self::CrLf => "\r\n",
		}
	}
}

/// Where a document's declaration is, or would go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Located {
	/// The file has no frontmatter. A new one would start at `insert_at`,
	/// which is after any byte order mark.
	NoFrontmatter {
		/// Where new frontmatter would start.
		insert_at: usize,
		/// The file's first line ending, or LF when it has none.
		eol: Eol,
		/// Whether the file starts with a `+++` line, which marks TOML
		/// frontmatter that YAML frontmatter must not be put in front of.
		toml: bool,
	},
	/// The frontmatter is not a YAML block mapping at column 0, so it cannot
	/// take a key, and it does not mention `source-sentry`.
	NotAMapping {
		/// The first line with content.
		line: usize,
	},
	/// The frontmatter is a block mapping without the key. A new block would
	/// go at `insert_at`, the start of the closing delimiter.
	Absent {
		/// Where a new block would go.
		insert_at: usize,
		/// The opening delimiter's line ending.
		eol: Eol,
	},
	/// The key is present.
	Present {
		/// The block's bytes, from the start of the key's line to the end of
		/// its last line, including that line's ending.
		block: Range<usize>,
		/// The key's line.
		line: usize,
		/// The opening delimiter's line ending.
		eol: Eol,
	},
}

/// One line of the file.
#[derive(Clone, Copy, Debug)]
struct Line {
	/// The first byte.
	start: usize,
	/// The end of the content, before any `\r\n` or `\n`.
	content_end: usize,
	/// The end of the line, after its ending.
	end: usize,
}

impl Line {
	fn content(self, bytes: &[u8]) -> &[u8] {
		&bytes[self.start..self.content_end]
	}
}

/// The lines of `bytes`, starting at `start`.
fn lines(bytes: &[u8], start: usize) -> impl Iterator<Item = Line> + '_ {
	let mut next = start;
	std::iter::from_fn(move || {
		if next >= bytes.len() {
			return None;
		}
		let start = next;
		let end = bytes[start..]
			.iter()
			.position(|&byte| byte == b'\n')
			.map_or(bytes.len(), |offset| start + offset + 1);
		let mut content_end = end;
		if bytes[start..content_end].ends_with(b"\n") {
			content_end -= 1;
		}
		if bytes[start..content_end].ends_with(b"\r") {
			content_end -= 1;
		}
		next = end;
		Some(Line {
			start,
			content_end,
			end,
		})
	})
}

/// Whether `content` is `marker` followed only by spaces and tabs.
fn is_delimiter(content: &[u8], marker: &[u8]) -> bool {
	content
		.strip_prefix(marker)
		.is_some_and(|rest| rest.iter().all(|&byte| byte == b' ' || byte == b'\t'))
}

/// The line ending of `line`, or `None` when it is the last line and has
/// none.
fn eol_of(bytes: &[u8], line: Line) -> Option<Eol> {
	match &bytes[line.content_end..line.end] {
		b"\r\n" => Some(Eol::CrLf),
		b"\n" => Some(Eol::Lf),
		_ => None,
	}
}

/// What a line of the frontmatter can be, as far as top-level structure is
/// concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
	/// Empty, or only spaces and tabs.
	Blank,
	/// Starts with a space or tab: part of the entry above.
	Indented,
	/// A comment at column 0.
	Comment,
	/// A `- ` sequence entry at column 0, which continues the key above.
	Entry,
	/// A simple key at column 0. `true` when the key is `source-sentry`.
	Key(bool),
	/// A `? key` or `: value` line at column 0: part of an explicit entry of
	/// a block mapping, which is never the `source-sentry` block.
	Explicit,
	/// Anything else at column 0, such as `? key` or a flow collection.
	Other,
}

fn classify(content: &[u8]) -> Kind {
	match content {
		[] => Kind::Blank,
		[b' ' | b'\t', ..] => {
			if content.iter().all(|&byte| byte == b' ' || byte == b'\t') {
				Kind::Blank
			} else {
				Kind::Indented
			}
		}
		[b'#', ..] => Kind::Comment,
		[b'-'] | [b'-', b' ' | b'\t', ..] => Kind::Entry,
		[b'?' | b':'] | [b'?' | b':', b' ' | b'\t', ..] => Kind::Explicit,
		_ => key_of(content).map_or(Kind::Other, |(key, _)| Kind::Key(key == KEY)),
	}
}

/// The key of a line that starts a simple top-level mapping entry, such as
/// `title: x`, `'source-sentry':` or `"a b": c`, with quoting and escapes
/// resolved, and where its value starts. Sibling keys may have YAML anchors
/// or tags. The declaration itself must start with its key.
fn key_of(content: &[u8]) -> Option<(Vec<u8>, usize)> {
	let start = after_properties(content);
	let (key, value) = scalar_key(&content[start..])?;
	(start == 0 || key != KEY).then_some((key, start + value))
}

/// The scalar key and value offset after any leading node properties.
fn scalar_key(content: &[u8]) -> Option<(Vec<u8>, usize)> {
	let (key, rest) = match content.first()? {
		b'\'' => single_quoted(&content[1..])?,
		b'"' => double_quoted(&content[1..])?,
		_ => return plain_key(content),
	};
	let rest = rest.trim_ascii_start();
	let after = rest.strip_prefix(b":")?;
	matches!(after.first(), None | Some(b' ' | b'\t'))
		.then(|| (key, content.len() - after.len()))
}

/// A single-quoted scalar's value and the bytes after its closing quote.
fn single_quoted(content: &[u8]) -> Option<(Vec<u8>, &[u8])> {
	let mut key = Vec::new();
	let mut index = 0;
	loop {
		let quote = index + content[index..].iter().position(|&b| b == b'\'')?;
		key.extend_from_slice(&content[index..quote]);
		if content.get(quote + 1) == Some(&b'\'') {
			key.push(b'\'');
			index = quote + 2;
		} else {
			return Some((key, &content[quote + 1..]));
		}
	}
}

/// A double-quoted scalar's value, with its escapes resolved, and the bytes
/// after its closing quote. A key spelled with escapes, such as
/// `"source-sentry"`, is therefore the key it decodes to, as YAML reads
/// it. `None` when the scalar does not close on the line, or an escape is
/// invalid.
fn double_quoted(content: &[u8]) -> Option<(Vec<u8>, &[u8])> {
	let mut value = Vec::new();
	let mut index = 0;
	while index < content.len() {
		match content[index] {
			b'\\' => {
				let (decoded, used) = escape(&content[index + 1..])?;
				let mut buffer = [0; 4];
				value.extend_from_slice(decoded.encode_utf8(&mut buffer).as_bytes());
				index += 1 + used;
			}
			b'"' => return Some((value, &content[index + 1..])),
			byte => {
				value.push(byte);
				index += 1;
			}
		}
	}
	None
}

/// The character a YAML double-quoted escape stands for, from the bytes after
/// its backslash, and how many of them it uses. A numeric escape takes hex
/// digits only: YAML refuses a sign, such as the `+` of `\u+02d`.
fn escape(after: &[u8]) -> Option<(char, usize)> {
	let hex = |digits: usize| {
		let text = after.get(1..=digits)?;
		if !text.iter().all(u8::is_ascii_hexdigit) {
			return None;
		}

		let code = u32::from_str_radix(std::str::from_utf8(text).ok()?, 16).ok()?;
		Some((char::from_u32(code)?, 1 + digits))
	};
	let simple = |character: char| Some((character, 1));
	match after.first()? {
		b'x' => hex(2),
		b'u' => hex(4),
		b'U' => hex(8),
		b'0' => simple('\0'),
		b'a' => simple('\u{7}'),
		b'b' => simple('\u{8}'),
		b't' | b'\t' => simple('\t'),
		b'n' => simple('\n'),
		b'v' => simple('\u{b}'),
		b'f' => simple('\u{c}'),
		b'r' => simple('\r'),
		b'e' => simple('\u{1b}'),
		b' ' => simple(' '),
		b'"' => simple('"'),
		b'/' => simple('/'),
		b'\\' => simple('\\'),
		b'N' => simple('\u{85}'),
		b'_' => simple('\u{a0}'),
		b'L' => simple('\u{2028}'),
		b'P' => simple('\u{2029}'),
		_ => None,
	}
}

/// The key of a line that starts with a plain scalar followed by `: `, or
/// `None` when the line cannot start one.
fn plain_key(content: &[u8]) -> Option<(Vec<u8>, usize)> {
	let starts_plain = match content.first()? {
		b'[' | b']' | b'{' | b'}' | b',' | b'#' | b'&' | b'*' | b'!' | b'|'
		| b'>' | b'%' | b'@' | b'`' => false,
		b'?' | b':' | b'-' => !matches!(content.get(1), None | Some(b' ' | b'\t')),
		_ => true,
	};
	if !starts_plain {
		return None;
	}
	for (index, &byte) in content.iter().enumerate() {
		let after = content.get(index + 1);
		let before = index.checked_sub(1).map(|before| content[before]);
		if byte == b'#' && matches!(before, Some(b' ' | b'\t')) {
			return None;
		}
		if byte == b':' && matches!(after, None | Some(b' ' | b'\t')) {
			let key = content[..index].trim_ascii_end();
			return (!key.is_empty()).then(|| (key.to_vec(), index + 1));
		}
	}
	None
}

/// What a line leaves open: a quoted scalar or a flow collection that goes
/// on to the next line. YAML reads such a next line as part of the value,
/// even at column 0, so it can never start an entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Open {
	/// Nested `[` and `{` not yet closed.
	depth: usize,
	/// The quote of an unfinished quoted scalar, `"` or `'`.
	quote: Option<u8>,
}

impl Open {
	fn is_open(self) -> bool {
		self.depth > 0 || self.quote.is_some()
	}
}

/// Where a closing quote or bracket stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enclosure {
	/// In block context, outside any flow collection.
	Block,
	/// Inside a flow collection.
	Flow,
}

impl Enclosure {
	/// The enclosure of what `open` holds.
	fn of(open: Open) -> Self {
		if open.depth > 0 {
			Self::Flow
		} else {
			Self::Block
		}
	}
}

/// Whether `rest`, the bytes after a closing quote or bracket, can follow it
/// in YAML: nothing or a comment. Inside a flow collection, `,`, the
/// collection's end and the `:` that makes the value a key may follow too. In
/// block context a key never spans lines, so a `:` there cannot follow the
/// end of a value opened on an earlier line.
fn closes_cleanly(rest: &[u8], enclosure: Enclosure) -> bool {
	let trimmed = rest.trim_ascii_start();
	match trimmed.first() {
		None => true,
		Some(b'#') => trimmed.len() < rest.len(),
		Some(b':' | b',' | b']' | b'}') => enclosure == Enclosure::Flow,
		Some(_) => false,
	}
}

/// How a line's text relates to the value being scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
	/// The text is a value as it follows `key:`, `- `, `? ` or `: `, which
	/// opens a quote or a flow collection only with its first node token.
	Value,
	/// The text continues what is already open.
	Continuation,
}

/// What stays open after `text`, or `None` when `text` cannot continue the
/// value at all. In YAML a quote ends a quoted scalar unless it is escaped,
/// so a quote or bracket that would close the value or a scalar in it, but
/// is followed by text that cannot follow it, shows that the line is not
/// part of the value. `start` says whether `text` starts a value or
/// continues what `open` holds.
fn advance(open: Open, text: &[u8], start: Start) -> Option<Open> {
	let mut scan = Scan {
		open,
		index: 0,
		token_start: true,
	};
	if start == Start::Value {
		match text.first() {
			Some(&quote @ (b'"' | b'\'')) => scan.open.quote = Some(quote),
			Some(b'[' | b'{') => scan.open.depth = 1,
			_ => return Some(scan.open),
		}
		scan.index += 1;
	}

	while scan.index < text.len() {
		let byte = text[scan.index];
		// Whether this byte closes a quoted scalar, or the value as a whole.
		let closes = match scan.open.quote {
			Some(quote) => scan.closes_quote(text, quote, byte),
			None if scan.open.depth == 0 => break,
			None => match scan.in_flow(text, byte) {
				Some(closes) => closes,
				None => break,
			},
		};
		if closes {
			scan.open.quote = None;
			scan.token_start = false;
			if !closes_cleanly(&text[scan.index + 1..], Enclosure::of(scan.open)) {
				return None;
			}
		}
		scan.index += 1;
	}
	Some(scan.open)
}

/// The index of the first node token in `text`, after any leading
/// blanks and any anchors (`&name`) and tags (`!tag`) before it.
fn after_properties(text: &[u8]) -> usize {
	let mut index = 0;
	loop {
		while text
			.get(index)
			.is_some_and(|byte| matches!(byte, b' ' | b'\t'))
		{
			index += 1;
		}
		if !matches!(text.get(index), Some(b'&' | b'!')) {
			return index;
		}
		index += property_len(&text[index..]);
	}
}

/// The length of a property token beginning with `&` or `!`. Verbatim tags
/// may contain punctuation that otherwise separates flow tokens.
fn property_len(text: &[u8]) -> usize {
	if text.starts_with(b"!<") {
		return text
			.iter()
			.position(|&byte| byte == b'>')
			.map_or(text.len(), |end| end + 1);
	}
	text
		.iter()
		.position(|byte| {
			matches!(byte, b' ' | b'\t' | b',' | b'[' | b']' | b'{' | b'}')
		})
		.unwrap_or(text.len())
}

/// [`advance`]'s progress through one line.
struct Scan {
	/// What is open so far.
	open: Open,
	/// The byte being read.
	index: usize,
	/// Whether a quote here would start a scalar, as after `[`, `,` or `: `.
	token_start: bool,
}

impl Scan {
	/// Whether `byte`, read inside a scalar quoted with `quote`, closes it.
	/// An escaped character in a double-quoted scalar, and a doubled quote
	/// in a single-quoted one, are stepped over.
	fn closes_quote(&mut self, text: &[u8], quote: u8, byte: u8) -> bool {
		match (quote, byte) {
			(b'"', b'\\') => {
				self.index += 1;
				false
			}
			(b'"', b'"') => true,
			(b'"', _) => false,
			(_, b'\'') => {
				let doubled = text.get(self.index + 1) == Some(&b'\'');
				if doubled {
					self.index += 1;
				}
				!doubled
			}
			_ => false,
		}
	}

	/// Whether `byte`, read in a flow collection outside any quote, closes
	/// the value as a whole, or `None` when a comment starts at it.
	fn in_flow(&mut self, text: &[u8], byte: u8) -> Option<bool> {
		let closes = match byte {
			b'&' | b'!' if self.token_start => {
				self.index += property_len(&text[self.index..]) - 1;
				false
			}
			b'"' | b'\'' if self.token_start => {
				self.open.quote = Some(byte);
				false
			}
			b'[' | b'{' | b',' => {
				self.open.depth += usize::from(byte != b',');
				self.token_start = true;
				false
			}
			b']' | b'}' => {
				self.open.depth -= 1;
				self.token_start = false;
				self.open.depth == 0
			}
			b':' => {
				self.token_start = true;
				false
			}
			b'#'
				if self.index == 0 || matches!(text[self.index - 1], b' ' | b'\t') =>
			{
				return None;
			}
			b' ' | b'\t' => false,
			_ => {
				self.token_start = false;
				false
			}
		};
		Some(closes)
	}
}

/// The first token of a value and how many lines after its entry's line were
/// read to find it. With no value on the entry's line, only indented lines
/// can supply one, possibly after blank lines, comments, or node properties.
fn first_value<'a>(
	inline: &'a [u8],
	bytes: &'a [u8],
	rest: &[(Line, Kind)],
) -> Option<(&'a [u8], usize)> {
	let token = |text: &'a [u8]| {
		let text = &text[after_properties(text)..];
		(!matches!(text.first(), None | Some(b'#'))).then_some(text)
	};

	token(inline).map(|text| (text, 0)).or_else(|| {
		rest
			.iter()
			.take_while(|(_, kind)| {
				matches!(kind, Kind::Blank | Kind::Comment | Kind::Indented)
			})
			.enumerate()
			.find_map(|(offset, (line, _))| {
				token(line.content(bytes)).map(|text| (text, offset + 1))
			})
	})
}

/// Marks as continuations the lines that continue a quoted scalar or a flow
/// collection left open by an entry above, so that none of them is taken
/// for a key.
///
/// Each value is judged on its own. A value that closes keeps its marks,
/// whatever happens to the values after it. A value that never closes before
/// the frontmatter ends, or that meets a line which cannot continue it, is a
/// mistake: it marks nothing, and the scan reads on from the line after the
/// one that opened it, as written, so that a typo in another key never
/// hides the declaration.
///
/// # Errors
///
/// Fails without a [`Yaml`] parse when a value that closes may be such a
/// mistake too, with the declaration inside it, as [`key_among_entries`]
/// tells.
fn mark_continuations(
	bytes: &[u8],
	body: &mut [(Line, Kind)],
	yaml: Yaml,
) -> Result<(), FrontmatterError> {
	let mut index = 0;
	while index < body.len() {
		let (line, kind) = body[index];
		index += 1;
		let content = line.content(bytes);
		let start = match kind {
			Kind::Key(_) => key_of(content).map(|(_, start)| start),
			Kind::Explicit | Kind::Entry => Some(1),
			_ => None,
		};
		let Some(start) = start else {
			continue;
		};
		let Some((value, offset)) =
			first_value(&content[start..], bytes, &body[index..])
		else {
			continue;
		};
		let next = index + offset;
		let mut open = advance(Open::default(), value, Start::Value);
		let mut end = next;
		while let Some(still) = open.filter(|open| open.is_open())
			&& end < body.len()
		{
			open = advance(still, body[end].0.content(bytes), Start::Continuation);
			end += 1;
		}
		if open.is_some_and(|open| !open.is_open()) {
			if yaml == Yaml::Unavailable
				&& let Some(key) = key_among_entries(bytes, &body[next..end])
			{
				return Err(FrontmatterError::InsideValue {
					line: line_number(next + key),
					opened: line_number(next - 1),
					closed: line_number(end - 1),
				});
			}

			for (_, kind) in &mut body[next..end] {
				*kind = Kind::Indented;
			}
			index = end;
		}
	}
	Ok(())
}

/// The index in `continuation`, the lines that continue a value, of a
/// `source-sentry` key that may be the declaration: one that ends the value,
/// or that is followed by a line which reads as an entry or a comment at any
/// indentation. A key followed only by other text, or by closing brackets, is
/// part of the value.
fn key_among_entries(
	bytes: &[u8],
	continuation: &[(Line, Kind)],
) -> Option<usize> {
	let key = continuation
		.iter()
		.position(|(_, kind)| *kind == Kind::Key(true))?;
	let after = &continuation[key + 1..];
	let reads_as_entry = |(line, _): &(Line, Kind)| {
		let content = line.content(bytes).trim_ascii_start();
		!matches!(classify(content), Kind::Blank | Kind::Other)
	};

	(after.is_empty() || after.iter().any(reads_as_entry)).then_some(key)
}

/// What a YAML parse of the whole frontmatter found, which the scan follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Yaml {
	/// No parse: the scan decides alone, and refuses any line that names the
	/// key in a form it cannot locate, or inside a value that may be a mistake,
	/// and a block whose end is in doubt.
	Unavailable,
	/// The frontmatter is a mapping without the key: lines that look like it
	/// belong to other values.
	NoKey,
	/// The mapping has the key on this file line, which must be a plain
	/// `source-sentry:` line for the scan to locate it.
	KeyAt(usize),
}

/// The 1-based line number of the frontmatter line at `index`, counting the
/// opening delimiter as line 1.
fn line_number(index: usize) -> usize {
	index + 2
}

/// Finds the frontmatter of `bytes` and the `source-sentry` block in it.
///
/// # Errors
///
/// Fails when the key appears twice, or when a line mentions
/// `source-sentry` in a form this scan cannot locate, such as a flow mapping
/// or an explicit `? source-sentry` key, or inside a value that an unclosed
/// quote or bracket may have opened by mistake. Failing is safer than reading
/// such a document as undeclared. Fails too when the line that ends the block
/// leaves open whether the declaration goes on after it.
///
/// With a [`Yaml`] parse, the scan takes the key's line from it: a line that
/// only looks like the key, inside a quoted or flow value, is ignored, and a
/// key the scan cannot locate is [`FrontmatterError::Ambiguous`].
pub(super) fn locate(
	bytes: &[u8],
	yaml: Yaml,
) -> Result<Located, FrontmatterError> {
	let start = if bytes.starts_with(BOM) { BOM.len() } else { 0 };
	let mut all = lines(bytes, start);
	let Some(open) = all.next() else {
		return Ok(no_frontmatter(bytes, start, None));
	};
	let Some(eol) =
		eol_of(bytes, open).filter(|_| is_delimiter(open.content(bytes), b"---"))
	else {
		return Ok(no_frontmatter(bytes, start, Some(open)));
	};
	let mut body = Vec::new();
	let mut close = None;
	for line in all {
		let content = line.content(bytes);
		if is_delimiter(content, b"---") || is_delimiter(content, b"...") {
			close = Some(line);
			break;
		}
		body.push((line, classify(content)));
	}
	let Some(close) = close else {
		return Ok(no_frontmatter(bytes, start, Some(open)));
	};
	mark_continuations(bytes, &mut body, yaml)?;
	locate_block(bytes, &body, close.start, eol, yaml)
}

/// The bytes between the frontmatter's delimiters, or `None` when `bytes` has
/// no frontmatter.
pub(super) fn frontmatter(bytes: &[u8]) -> Option<Range<usize>> {
	let start = if bytes.starts_with(BOM) { BOM.len() } else { 0 };
	let mut all = lines(bytes, start);
	let open = all.next()?;
	eol_of(bytes, open).filter(|_| is_delimiter(open.content(bytes), b"---"))?;
	all
		.find(|line| {
			let content = line.content(bytes);
			is_delimiter(content, b"---") || is_delimiter(content, b"...")
		})
		.map(|close| open.end..close.start)
}

/// Whether `bytes` start as UTF-16 or UTF-32 text does: with a byte order
/// mark of either, or with a NUL byte among the first two bytes, which is how
/// text without a mark stores a first character up to U+00FF.
///
/// Such text without a mark whose first character is a later one is not
/// recognized. Every other file can take UTF-8 lines in front of it, whether
/// or not it is valid UTF-8 itself.
pub(super) fn starts_as_wide_text(bytes: &[u8]) -> bool {
	bytes.starts_with(b"\xFF\xFE")
		|| bytes.starts_with(b"\xFE\xFF")
		|| bytes.iter().take(2).any(|&byte| byte == 0)
}

/// `bytes` as UTF-8, when they are UTF-16 or UTF-32 text that opens with
/// frontmatter, or with a byte order mark of either. Text without a mark is
/// recognized by how each encoding stores the first characters of `---`.
/// A unit that encodes no character is replaced, so damaged text further down
/// does not hide the frontmatter.
pub(super) fn decoded_wide_text(bytes: &[u8]) -> Option<String> {
	// The UTF-32 mark comes first: as UTF-16, it is a mark and a NUL.
	let forms: [(&[u8], usize, Wide); 8] = [
		(b"\xFF\xFE\0\0", 4, Wide::Utf32(u32::from_le_bytes)),
		(b"\0\0\xFE\xFF", 4, Wide::Utf32(u32::from_be_bytes)),
		(b"\xFF\xFE", 2, Wide::Utf16(u16::from_le_bytes)),
		(b"\xFE\xFF", 2, Wide::Utf16(u16::from_be_bytes)),
		(b"-\0\0\0", 0, Wide::Utf32(u32::from_le_bytes)),
		(b"\0\0\0-", 0, Wide::Utf32(u32::from_be_bytes)),
		(b"-\0-\0", 0, Wide::Utf16(u16::from_le_bytes)),
		(b"\0-\0-", 0, Wide::Utf16(u16::from_be_bytes)),
	];
	let (_, mark, wide) = forms
		.into_iter()
		.find(|(start, _, _)| bytes.starts_with(start))?;
	let text = &bytes[mark..];

	Some(match wide {
		Wide::Utf16(unit) => {
			char::decode_utf16(text.as_chunks::<2>().0.iter().map(|&pair| unit(pair)))
				.map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
				.collect()
		}
		Wide::Utf32(unit) => text
			.as_chunks::<4>()
			.0
			.iter()
			.map(|&unit_bytes| {
				char::from_u32(unit(unit_bytes)).unwrap_or(char::REPLACEMENT_CHARACTER)
			})
			.collect(),
	})
}

/// How an encoding reads one unit from its bytes.
#[derive(Clone, Copy)]
enum Wide {
	/// UTF-16, whose units are two bytes long.
	Utf16(fn([u8; 2]) -> u16),
	/// UTF-32, whose units are four bytes long.
	Utf32(fn([u8; 4]) -> u32),
}

/// The [`Located::NoFrontmatter`] value for a file whose first line, after
/// the byte order mark at `start`, is `first`.
fn no_frontmatter(bytes: &[u8], start: usize, first: Option<Line>) -> Located {
	let eol = lines(bytes, start)
		.find_map(|line| eol_of(bytes, line))
		.unwrap_or(Eol::Lf);
	Located::NoFrontmatter {
		insert_at: start,
		eol,
		toml: first.is_some_and(|line| is_delimiter(line.content(bytes), b"+++")),
	}
}

/// Finds the block among the classified frontmatter lines.
fn locate_block(
	bytes: &[u8],
	body: &[(Line, Kind)],
	close: usize,
	eol: Eol,
	yaml: Yaml,
) -> Result<Located, FrontmatterError> {
	let verified = yaml != Yaml::Unavailable;
	let mentions = |line: Line| {
		line
			.content(bytes)
			.windows(KEY.len())
			.any(|window| window == KEY)
	};
	let first = body
		.iter()
		.position(|(_, kind)| !matches!(kind, Kind::Blank | Kind::Comment));
	if let Some(first) = first
		&& !matches!(body[first].1, Kind::Key(_) | Kind::Explicit)
	{
		let mention = body
			.iter()
			.position(|&(line, kind)| kind != Kind::Comment && mentions(line))
			.filter(|_| !verified);
		if let Some(index) = mention {
			return Err(FrontmatterError::Unlocatable {
				line: line_number(index),
			});
		}
		if let Yaml::KeyAt(line) = yaml {
			return Err(FrontmatterError::Ambiguous { line: Some(line) });
		}
		return Ok(Located::NotAMapping {
			line: line_number(first),
		});
	}
	let found = match yaml {
		Yaml::Unavailable => scan_for_key(bytes, body)?,
		Yaml::NoKey => None,
		Yaml::KeyAt(line) => {
			let index = line.checked_sub(2).filter(|&index| {
				body
					.get(index)
					.is_some_and(|(_, kind)| *kind == Kind::Key(true))
			});
			if index.is_none() {
				return Err(FrontmatterError::Ambiguous { line: Some(line) });
			}
			index
		}
	};
	let Some(key) = found else {
		return Ok(Located::Absent {
			insert_at: close,
			eol,
		});
	};
	let span = block_span(body, key);
	if !verified && end_is_unclear(bytes, &body[span..]) {
		return Err(FrontmatterError::UnclearEnd {
			line: line_number(span),
			key: line_number(key),
		});
	}

	let end = block_end(bytes, body, key, span);
	Ok(Located::Present {
		block: body[key].0.start..body[end - 1].0.end,
		line: line_number(key),
		eol,
	})
}

/// The index of the first line after `key` that cannot continue its entry, or
/// the length of `body` when every line can.
fn block_span(body: &[(Line, Kind)], key: usize) -> usize {
	let continues = |(_, kind): &(Line, Kind)| {
		matches!(
			kind,
			Kind::Blank | Kind::Indented | Kind::Comment | Kind::Entry
		)
	};

	body[key + 1..]
		.iter()
		.position(|line| !continues(line))
		.map_or(body.len(), |offset| key + 1 + offset)
}

/// Whether the block may go on in `after`, the lines from the first one that
/// cannot continue it.
///
/// It may when that line is a merge conflict marker, or when it starts no
/// entry and the next content is indented or a `- ` entry, which then belongs
/// to no other key.
fn end_is_unclear(bytes: &[u8], after: &[(Line, Kind)]) -> bool {
	let Some(&(line, kind)) = after.first() else {
		return false;
	};
	if is_conflict_marker(line.content(bytes)) {
		return true;
	}

	let next = after
		.iter()
		.find(|&&line| line.1 != Kind::Other && has_content(bytes, line));
	kind == Kind::Other && matches!(next, Some((_, Kind::Indented | Kind::Entry)))
}

/// Whether `content` is a line git writes around the sides of a merge
/// conflict: at least seven times the same marker character, alone or
/// followed by a space and a label.
fn is_conflict_marker(content: &[u8]) -> bool {
	let Some(&marker @ (b'<' | b'|' | b'=' | b'>')) = content.first() else {
		return false;
	};
	let length = content.iter().take_while(|&&byte| byte == marker).count();

	length >= 7 && matches!(content.get(length), None | Some(b' '))
}

/// Whether a line is neither blank nor a comment, at any indentation.
fn has_content(bytes: &[u8], (line, kind): (Line, Kind)) -> bool {
	match kind {
		Kind::Blank | Kind::Comment => false,
		Kind::Indented => !line.content(bytes).trim_ascii_start().starts_with(b"#"),
		_ => true,
	}
}

/// The index after the last line of the block whose key is at `key`, given
/// its [`block_span`].
///
/// The block holds the lines after the key that cannot start another entry,
/// up to its last line of content. Comments indented under it after that
/// line stay with it, until the first comment at column 0: that comment and
/// every line after it belong to what follows, whatever their indentation.
/// Blank lines at the block's end stay only when they change a scalar value.
/// A comment at column 0 that content of the block follows is inside it.
fn block_end(
	bytes: &[u8],
	body: &[(Line, Kind)],
	key: usize,
	span: usize,
) -> usize {
	let last = (key..span)
		.rev()
		.find(|&index| has_content(bytes, body[index]))
		.unwrap_or(key);
	// After the last content, only blank lines and indented comments remain,
	// up to the first comment at column 0.
	let mut end = last + 1;
	while end < span && matches!(body[end].1, Kind::Blank | Kind::Indented) {
		end += 1;
	}
	let untrimmed = end;
	while end > last + 1 && body[end - 1].1 == Kind::Blank {
		end -= 1;
	}

	if end < untrimmed {
		let start = body[key].0.start;
		let trimmed_end = body[end - 1].0.end;
		let full_end = body[untrimmed - 1].0.end;
		if whole::trailing_blanks_change_value(
			&bytes[start..full_end],
			trimmed_end - start,
		) {
			return untrimmed;
		}
	}
	end
}

/// The index of the one `source-sentry:` line, without a YAML parse to
/// confirm it.
///
/// # Errors
///
/// Fails when the key appears twice, or when another line names it in a
/// form the scan cannot locate.
fn scan_for_key(
	bytes: &[u8],
	body: &[(Line, Kind)],
) -> Result<Option<usize>, FrontmatterError> {
	let mentions = |line: Line| {
		line
			.content(bytes)
			.windows(KEY.len())
			.any(|window| window == KEY)
	};
	let mut found: Option<usize> = None;
	for (index, &(line, kind)) in body.iter().enumerate() {
		match kind {
			Kind::Key(true) => {
				if let Some(first) = found {
					return Err(FrontmatterError::DuplicateKey {
						first: line_number(first),
						second: line_number(index),
					});
				}
				found = Some(index);
			}
			Kind::Other | Kind::Explicit if mentions(line) => {
				return Err(FrontmatterError::Unlocatable {
					line: line_number(index),
				});
			}
			_ => {}
		}
	}
	Ok(found)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn keys_are_recognized_in_every_simple_spelling() {
		assert_eq!(classify(b"source-sentry:"), Kind::Key(true));
		assert_eq!(classify(b"source-sentry: {}"), Kind::Key(true));
		assert_eq!(classify(b"source-sentry :"), Kind::Key(true));
		assert_eq!(classify(b"'source-sentry':"), Kind::Key(true));
		assert_eq!(classify(b"\"source-sentry\": # c"), Kind::Key(true));
		assert_eq!(classify(b"source-sentry-x: 1"), Kind::Key(false));
		assert_eq!(classify(b"'it''s': 1"), Kind::Key(false));
		assert_eq!(classify(b"title: a: b"), Kind::Key(false));
		assert_eq!(classify(b"url: http://x"), Kind::Key(false));
		assert_eq!(classify(b"&a title: x"), Kind::Key(false));
		assert_eq!(classify(b"!!str 'title': x"), Kind::Key(false));
	}

	/// A numeric escape takes hex digits only, as YAML does: one with a
	/// sign is invalid, so its line starts no key.
	#[test]
	fn a_numeric_escape_with_a_sign_starts_no_key() {
		assert_eq!(classify(b"\"source\\u002dsentry\": {}"), Kind::Key(true));
		for line in [
			&b"\"source\\u+02dsentry\": {}"[..],
			b"\"source\\U+000002dsentry\": {}",
			b"\"source\\x+dsentry\": {}",
		] {
			assert_eq!(
				classify(line),
				Kind::Other,
				"{}",
				String::from_utf8_lossy(line)
			);
		}
	}

	#[test]
	fn other_lines_are_classified_by_their_first_byte() {
		assert_eq!(classify(b""), Kind::Blank);
		assert_eq!(classify(b" \t"), Kind::Blank);
		assert_eq!(classify(b"  a: 1"), Kind::Indented);
		assert_eq!(classify(b"# source-sentry:"), Kind::Comment);
		assert_eq!(classify(b"- a"), Kind::Entry);
		assert_eq!(classify(b"-"), Kind::Entry);
		assert_eq!(classify(b"? source-sentry"), Kind::Explicit);
		assert_eq!(classify(b": source-sentry"), Kind::Explicit);
		assert_eq!(classify(b"?"), Kind::Explicit);
		assert_eq!(classify(b"?x: 1"), Kind::Key(false));
		assert_eq!(classify(b"{source-sentry: {}}"), Kind::Other);
		assert_eq!(classify(b"&a source-sentry: {}"), Kind::Other);
		assert_eq!(classify(b"plain text"), Kind::Other);
		assert_eq!(classify(b"a #b: c"), Kind::Other);
		assert_eq!(classify(b"'unclosed: 1"), Kind::Other);
	}
}
