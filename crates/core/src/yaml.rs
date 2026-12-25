//! The strict YAML options shared by every parser of frontmatter, configs and
//! presets, and the strictly typed values they share.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::granit_parser::{Event, Parser, StructureStyle, options};
use serde_saphyr::{DuplicateKeyPolicy, MergeKeyPolicy, Spanned};

use crate::model::{CadenceSetting, Position, Schedule};

/// The strict parser options: merge keys, duplicate keys, unsupported tags and
/// YAML 1.1 booleans are rejected. Callers use the single-document entry
/// points, which reject a second document. Error snippets are off, because
/// every caller renders its own diagnostics.
pub(crate) fn strict_options() -> serde_saphyr::Options {
	serde_saphyr::options! {
		strict_booleans: true,
		reject_unsupported_tags: true,
		merge_keys: MergeKeyPolicy::Error,
		duplicate_keys: DuplicateKeyPolicy::Error,
		with_snippet: false,
	}
}

/// Strict options that also refuse numbers and booleans in text fields.
pub(crate) fn strict_scalar_options() -> serde_saphyr::Options {
	let mut options = strict_options();
	options.no_schema = true;
	options
}

/// Options for a second type check when the text may contain a legacy Boolean.
/// In strict mode the reader treats those spellings as strings in text fields.
/// Run this check only after a strict decode succeeds, and keep the strict
/// decode's result. The reader distinguishes plain scalars from quoted text,
/// comments and larger values.
pub(crate) fn legacy_boolean_check(
	text: &str,
) -> Option<serde_saphyr::Options> {
	text
		.split(|character: char| !character.is_ascii_alphabetic())
		.any(|token| {
			["y", "n", "yes", "no", "on", "off"]
				.iter()
				.any(|name| token.eq_ignore_ascii_case(name))
		})
		.then(|| {
			let mut options = strict_scalar_options();
			options.strict_booleans = false;
			options
		})
}

/// The diagnostic for an explicit null tag with an invalid value.
pub(crate) const INVALID_NULL: &str = "invalid value for `!!null`. Use `null`, `Null`, `NULL`, `~`, or an empty value";

/// The field and position of an invalid explicit null scalar.
#[derive(Debug)]
pub(crate) struct InvalidNull {
	/// The parsed path to the tagged scalar.
	pub(crate) field: String,
	/// The start of the tag in the source.
	pub(crate) position: Position,
}

/// Checks tagged scalars in YAML that already passed strict deserialization.
/// The event reader retains the decoded text that Serde treats as null.
///
/// # Errors
///
/// Returns the first invalid explicit null, with its field and position.
pub(crate) fn check_explicit_nulls(text: &str) -> Result<(), InvalidNull> {
	if !text.contains('!') {
		return Ok(());
	}

	let mut path = Vec::new();
	let mut scalar_anchors = HashMap::new();
	let parser =
		Parser::new_from_str_with_options(text, options! { emit_comments: false });
	for event in parser {
		let Ok((event, span)) = event else {
			// The strict decoder handles YAML syntax and alias errors.
			break;
		};
		let key = match event {
			Event::Scalar(value, _, anchor, tag) => {
				if !matches!(value.as_ref(), "null" | "Null" | "NULL" | "~" | "")
					&& tag.as_ref().is_some_and(|tag| {
						tag.core_suffix() == Some("null")
							|| matches!(
								tag.to_string().as_str(),
								"!!null" | "!null" | "tag:yaml.org,2002:!null"
							)
					}) {
					let marker = span.tag_start.unwrap_or(span.start);
					return Err(InvalidNull {
						field: render_event_path(&path),
						position: Position {
							line: marker.line() as u64,
							column: marker.col() as u64 + 1,
						},
					});
				}
				if anchor != 0 {
					scalar_anchors.insert(anchor, value.clone());
				}
				Some(value)
			}
			Event::Alias(anchor) => scalar_anchors.get(&anchor).cloned(),
			Event::MappingStart(..) => {
				path.push(EventPath::Mapping(None));
				continue;
			}
			Event::SequenceStart(..) => {
				path.push(EventPath::Sequence(0));
				continue;
			}
			Event::MappingEnd | Event::SequenceEnd => {
				path.pop();
				None
			}
			_ => continue,
		};
		if let Some(parent) = path.last_mut() {
			match parent {
				EventPath::Mapping(next) => {
					*next = if next.is_some() {
						None
					} else {
						Some(key.unwrap_or(Cow::Borrowed("?")))
					};
				}
				EventPath::Sequence(index) => *index += 1,
			}
		}
	}
	Ok(())
}

/// A container's current child as the parser reads its nodes in order.
enum EventPath<'a> {
	/// A key awaits its value, or `None` awaits the next key.
	Mapping(Option<Cow<'a, str>>),
	/// The index of the next node.
	Sequence(usize),
}

/// Renders the path of the node about to be read.
fn render_event_path(path: &[EventPath<'_>]) -> String {
	let mut field = String::new();
	for part in path {
		match part {
			EventPath::Mapping(Some(key)) => {
				if !field.is_empty() {
					field.push('.');
				}
				field.push_str(key);
			}
			EventPath::Mapping(None) => field.push_str("[?]"),
			EventPath::Sequence(index) => {
				let _ = write!(field, "[{index}]");
			}
		}
	}
	field
}

/// What the whole-number visitor expects. Diagnostics recognize its errors
/// by this text.
pub(crate) const WHOLE_NUMBER: &str = "a whole number, such as `1`";

/// A whole number resolved by YAML as an integer, including with `!!int`.
#[derive(Debug)]
pub(crate) struct WholeNumber(pub(crate) u32);

impl<'de> Deserialize<'de> for WholeNumber {
	fn deserialize<D: Deserializer<'de>>(
		deserializer: D,
	) -> Result<Self, D::Error> {
		struct WholeNumberVisitor;

		impl Visitor<'_> for WholeNumberVisitor {
			type Value = WholeNumber;

			fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
				formatter.write_str(WHOLE_NUMBER)
			}

			fn visit_u64<E: de::Error>(self, value: u64) -> Result<WholeNumber, E> {
				u32::try_from(value)
					.map(WholeNumber)
					.map_err(|_| E::invalid_value(de::Unexpected::Unsigned(value), &self))
			}

			fn visit_i64<E: de::Error>(self, value: i64) -> Result<WholeNumber, E> {
				u32::try_from(value)
					.map(WholeNumber)
					.map_err(|_| E::invalid_value(de::Unexpected::Signed(value), &self))
			}
		}

		deserializer.deserialize_any(WholeNumberVisitor)
	}
}

/// A schedule whose `grace` must resolve to a whole number in its input format.
#[derive(Debug)]
pub(crate) struct StrictSchedule(pub(crate) Schedule);

impl<'de> Deserialize<'de> for StrictSchedule {
	fn deserialize<D: Deserializer<'de>>(
		deserializer: D,
	) -> Result<Self, D::Error> {
		/// The fields of [`Schedule`], with a strict `grace`.
		#[derive(Deserialize)]
		#[serde(rename_all = "kebab-case", deny_unknown_fields)]
		struct Fields {
			#[serde(default)]
			cadence: CadenceSetting,
			#[serde(default, deserialize_with = "present_grace")]
			grace: Option<WholeNumber>,
			#[serde(default)]
			reread: CadenceSetting,
		}

		fn present_grace<'de, D: Deserializer<'de>>(
			deserializer: D,
		) -> Result<Option<WholeNumber>, D::Error> {
			WholeNumber::deserialize(deserializer).map(Some)
		}

		let fields = Fields::deserialize(deserializer)?;
		Ok(Self(Schedule {
			cadence: fields.cadence,
			grace: fields.grace.map(|grace| grace.0),
			reread: fields.reread,
		}))
	}
}

/// Where each field of the YAML document `text` starts, by its path: a
/// mapping key appends `.key`, and a sequence item `[index]`, so the paths
/// read like diagnostics' fields, such as `source-sentry.classes[1]` or
/// `schedule.cadence`. A key's line is the key's own, and an item's is the
/// item's. Keys that are not strings are left out, with what lies below
/// them. Each position is a line and a column, counted from 1. `None`
/// when `text` does not parse.
pub(crate) fn field_lines(text: &str) -> Option<BTreeMap<String, (u64, u64)>> {
	field_lines_with(text, |path, key| {
		if path.is_empty() {
			key.to_owned()
		} else {
			format!("{path}.{key}")
		}
	})
}

/// Like [`field_lines`], with mapping paths built by `key_path` from the
/// parent's path and the decoded key. Sequence items still append `[index]`.
/// This lets lockfiles quote entry keys without splitting paths that may
/// themselves contain dots, brackets or quotes. Parses `text` once.
pub(crate) fn field_lines_with(
	text: &str,
	key_path: impl Fn(&str, &str) -> String,
) -> Option<BTreeMap<String, (u64, u64)>> {
	let tree = serde_saphyr::from_str::<Tree>(text).ok()?;
	let mut lines = BTreeMap::new();
	tree.walk("", &key_path, &mut lines);
	Some(lines)
}

/// A YAML value with the position of every key and item below it.
enum Tree {
	/// A scalar, or anything without fields.
	Leaf,
	/// A sequence's items.
	Seq(Vec<Spanned<Tree>>),
	/// A mapping's entries, with string keys only.
	Map(Vec<(Spanned<Key>, Tree)>),
}

impl Tree {
	/// Adds the line of everything below `self`, whose path is `path`.
	fn walk(
		&self,
		path: &str,
		key_path: &impl Fn(&str, &str) -> String,
		lines: &mut BTreeMap<String, (u64, u64)>,
	) {
		match self {
			Self::Leaf => {}
			Self::Seq(items) => {
				for (index, item) in items.iter().enumerate() {
					let path = format!("{path}[{index}]");
					lines.insert(
						path.clone(),
						(item.referenced.line(), item.referenced.column()),
					);
					item.value.walk(&path, key_path, lines);
				}
			}
			Self::Map(entries) => {
				for (key, value) in entries {
					let Key(Some(name)) = &key.value else {
						continue;
					};
					let path = key_path(path, name);
					lines.insert(
						path.clone(),
						(key.referenced.line(), key.referenced.column()),
					);
					value.walk(&path, key_path, lines);
				}
			}
		}
	}
}

impl<'de> Deserialize<'de> for Tree {
	fn deserialize<D: de::Deserializer<'de>>(
		deserializer: D,
	) -> Result<Self, D::Error> {
		deserializer.deserialize_any(TreeVisitor)
	}
}

/// Builds a [`Tree`].
struct TreeVisitor;

impl<'de> Visitor<'de> for TreeVisitor {
	type Value = Tree;

	fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str("any YAML value")
	}

	fn visit_bool<E: de::Error>(self, _: bool) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_i64<E: de::Error>(self, _: i64) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_i128<E: de::Error>(self, _: i128) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_u64<E: de::Error>(self, _: u64) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_u128<E: de::Error>(self, _: u128) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_f64<E: de::Error>(self, _: f64) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_str<E: de::Error>(self, _: &str) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_unit<E: de::Error>(self) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_none<E: de::Error>(self) -> Result<Tree, E> {
		Ok(Tree::Leaf)
	}

	fn visit_some<D: de::Deserializer<'de>>(
		self,
		deserializer: D,
	) -> Result<Tree, D::Error> {
		Tree::deserialize(deserializer)
	}

	fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tree, A::Error> {
		let mut items = Vec::new();
		while let Some(item) = seq.next_element::<Spanned<Tree>>()? {
			items.push(item);
		}
		Ok(Tree::Seq(items))
	}

	fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Tree, A::Error> {
		let mut entries = Vec::new();
		while let Some(key) = map.next_key::<Spanned<Key>>()? {
			entries.push((key, map.next_value::<Tree>()?));
		}
		Ok(Tree::Map(entries))
	}
}

/// A mapping key, as text when it is a string.
struct Key(Option<String>);

impl<'de> Deserialize<'de> for Key {
	fn deserialize<D: de::Deserializer<'de>>(
		deserializer: D,
	) -> Result<Self, D::Error> {
		deserializer.deserialize_any(KeyVisitor)
	}
}

/// Reads a key: a string's text, and any other key consumed as nothing.
struct KeyVisitor;

impl<'de> Visitor<'de> for KeyVisitor {
	type Value = Key;

	fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str("a mapping key")
	}

	fn visit_str<E: de::Error>(self, value: &str) -> Result<Key, E> {
		Ok(Key(Some(value.to_owned())))
	}

	fn visit_string<E: de::Error>(self, value: String) -> Result<Key, E> {
		Ok(Key(Some(value)))
	}

	fn visit_bool<E: de::Error>(self, _: bool) -> Result<Key, E> {
		Ok(Key(None))
	}

	fn visit_i64<E: de::Error>(self, _: i64) -> Result<Key, E> {
		Ok(Key(None))
	}

	fn visit_u64<E: de::Error>(self, _: u64) -> Result<Key, E> {
		Ok(Key(None))
	}

	fn visit_f64<E: de::Error>(self, _: f64) -> Result<Key, E> {
		Ok(Key(None))
	}

	fn visit_unit<E: de::Error>(self) -> Result<Key, E> {
		Ok(Key(None))
	}

	fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Key, A::Error> {
		while seq.next_element::<de::IgnoredAny>()?.is_some() {}
		Ok(Key(None))
	}

	fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Key, A::Error> {
		while map
			.next_entry::<de::IgnoredAny, de::IgnoredAny>()?
			.is_some()
		{}
		Ok(Key(None))
	}
}

/// Writes `value` as a single-quoted YAML scalar, the convention for globs and
/// regular expressions.
pub(crate) fn quote(value: &str) -> String {
	format!("'{}'", value.replace('\'', "''"))
}

/// The line that `position` is on, and its characters from the column on.
/// The parser skips byte order marks before the document's content without
/// counting them as columns, so the line is returned without them.
fn rest_of_line(text: &str, position: Position) -> Option<(&str, String)> {
	let line_index = usize::try_from(position.line).ok()?.checked_sub(1)?;
	let column = usize::try_from(position.column).ok()?.checked_sub(1)?;
	let line = text.lines().nth(line_index)?.trim_start_matches('\u{FEFF}');

	Some((line, line.chars().skip(column).collect()))
}

/// The plain scalar at `position`, as written. When `position` points at a
/// key, which serde reports for some type errors, the key's value is taken
/// instead.
pub(crate) fn scalar_at(text: &str, position: Position) -> Option<String> {
	let (_, rest) = rest_of_line(text, position)?;
	let rest = match rest.split_once(':') {
		Some((key, value))
			if !key.is_empty()
				&& key.chars().all(|character| {
					character.is_ascii_alphanumeric() || character == '-'
				}) =>
		{
			value.to_owned()
		}
		_ => rest,
	};
	let scalar = plain_scalar(&rest, in_flow(text, position));
	(!scalar.is_empty()).then_some(scalar)
}

/// The value that an unsupported tag was read from, starting at the tag: the
/// tag and the scalar that follows it on the same line.
pub(crate) fn tagged_scalar(
	text: &str,
	position: Position,
	tag: &str,
) -> Option<String> {
	let (line, _) = rest_of_line(text, position)?;
	let start = line.find(tag)?;
	let scalar = plain_scalar(&line[start..], in_flow(text, position));
	(!scalar.is_empty()).then_some(scalar)
}

/// Whether `position` is inside a flow collection, such as `[a, b]`, which may
/// have started on an earlier line. Text that cannot be parsed up to
/// `position` is judged by what comes before the error.
fn in_flow(text: &str, position: Position) -> bool {
	let mut depth = 0_usize;
	let parser =
		Parser::new_from_str_with_options(text, options! { emit_comments: false });
	for event in parser {
		let Ok((event, span)) = event else {
			break;
		};
		let start = (span.start.line() as u64, span.start.col() as u64 + 1);
		if start >= (position.line, position.column) {
			break;
		}

		match event {
			Event::SequenceStart(style, ..) | Event::MappingStart(style, ..)
				if depth > 0 || style == StructureStyle::Flow =>
			{
				depth += 1;
			}
			Event::SequenceEnd | Event::MappingEnd => {
				depth = depth.saturating_sub(1);
			}
			_ => {}
		}
	}
	depth > 0
}

/// A plain scalar at the start of `text`: up to a comment, or, inside a flow
/// collection, up to the next `,`, `]` or `}`. Brackets that open and close
/// within the scalar, as in the glob `*.{md,txt}`, belong to it.
fn plain_scalar(text: &str, in_flow: bool) -> String {
	let mut end = text.len();
	for comment in [" #", "\t#"] {
		if let Some(comment) = text.find(comment) {
			end = end.min(comment);
		}
	}
	if in_flow {
		let mut depth = 0_usize;
		let flow = text.find(|character| match character {
			'[' | '{' => {
				depth += 1;
				false
			}
			']' | '}' if depth > 0 => {
				depth -= 1;
				false
			}
			',' => depth == 0,
			']' | '}' => true,
			_ => false,
		});
		end = end.min(flow.unwrap_or(end));
	}
	text[..end].trim().to_owned()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn explicit_null_tags_use_the_decoded_scalar() {
		for scalar in ["null", "Null", "NULL", "~", "", "''", "'null'"] {
			let yaml = format!("cadence: !!null {scalar}\n");
			check_explicit_nulls(&yaml).unwrap();
		}
		for yaml in [
			"cadence: !!null \"n\\u0075ll\"\n",
			"cadence: !!null |-\n  null\n",
			"cadence: null # !!null other\n",
			"cadence: '!!null other'\n",
			"cadence: !!str '!!null other'\n",
		] {
			check_explicit_nulls(yaml).unwrap();
		}
		for scalar in ["NuLl", "' null '", "other", "|\n  null"] {
			let yaml = format!("cadence: !!null {scalar}\n");
			let invalid = check_explicit_nulls(&yaml).unwrap_err();
			assert_eq!(invalid.field, "cadence");
			assert_eq!(
				invalid.position,
				Position {
					line: 1,
					column: 10
				}
			);
		}
	}

	#[test]
	fn resolved_null_tag_spellings_report_the_field_path() {
		for tag in ["!!null", "!y!null", "!<tag:yaml.org,2002:null>", "!null"] {
			let yaml = format!(
				"%TAG !y! tag:yaml.org,2002:\n---\nkey: &name by\n\
				 sources: [{{path: a}}, {{reviewed: {{*name : {tag} wrong}}}}]\n"
			);
			let invalid = check_explicit_nulls(&yaml).unwrap_err();
			assert_eq!(invalid.field, "sources[1].reviewed.by");
			assert_eq!(invalid.position.line, 4);
		}
	}

	#[test]
	fn fields_are_found_on_their_lines() {
		let lines = field_lines(
			"source-sentry:\n  classes:\n    - alpha\n    - missing\n  sources:\n    \
			 - path: /a.rs\n? [complex]\n: ignored\nschedule:\n  grace: 5\n  cadence:\n    \
			 dtstart: 2026-01-01\n",
		)
		.unwrap();
		assert_eq!(lines["source-sentry"], (1, 1));
		assert_eq!(lines["source-sentry.classes"], (2, 3));
		assert_eq!(lines["source-sentry.classes[1]"].0, 4);
		assert_eq!(lines["source-sentry.sources[0].path"].0, 6);
		assert_eq!(lines["schedule.cadence"], (11, 3));
		assert_eq!(lines["schedule.cadence.dtstart"].0, 12);
		assert!(!lines.keys().any(|key| key.contains("complex")));
	}

	#[test]
	fn json_keys_and_items_have_their_own_spans() {
		let lines = field_lines(
			r#"{
  "documents": {
    "docs/a.md": {
      "classes": [
        "alpha",
        "missing"
      ],
      "sources": [
        {
          "path": "/a.rs"
        }
      ]
    }
  }
}"#,
		)
		.unwrap();
		assert_eq!(lines["documents"], (2, 3));
		assert_eq!(lines["documents.docs/a.md"], (3, 5));
		assert_eq!(lines["documents.docs/a.md.classes[1]"], (6, 9));
		assert_eq!(lines["documents.docs/a.md.sources[0]"], (9, 9));
		assert_eq!(lines["documents.docs/a.md.sources[0].path"], (10, 11));
	}
}
