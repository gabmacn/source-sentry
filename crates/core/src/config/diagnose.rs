//! Strict YAML options, and the translation of serde-saphyr's errors into
//! configuration errors that name the setting and suggest a correction.

use std::fmt::Write as _;

use serde::de::DeserializeOwned;
use serde::de::value::StrDeserializer;
use serde_path_to_error::{Path, Segment};
use serde_saphyr::{Error, MessageFormatter, UserMessageFormatter};

use super::ConfigKind;
use super::error::{ConfigError, ConfigErrorKind};
use super::parse::{BOOLEAN, ENUM_NAME, position_of};
use crate::adapters::Adapter;
use crate::model::{Fact, Lifecycle, Outcome, Position, RepoPath, VersionKind};
use crate::yaml::{
	INVALID_NULL, WHOLE_NUMBER, check_explicit_nulls, legacy_boolean_check,
	quote, scalar_at, strict_scalar_options, tagged_scalar,
};

/// The key under which serde-saphyr's `Spanned` exposes the wrapped value.
const SPANNED_VALUE: &str = "value";

/// Deserializes `text`, the contents of `file`, strictly.
///
/// # Errors
///
/// Returns the first YAML or type error, with the setting it occurred in,
/// its position, and a correction where one is known. It is boxed because it
/// is large and rare.
pub(super) fn deserialize<T: DeserializeOwned>(
	file: &RepoPath,
	kind: ConfigKind,
	text: &str,
) -> Result<T, Box<ConfigError>> {
	let decoded = decode(file, kind, text, strict_scalar_options())?;
	check_explicit_nulls(text).map_err(|invalid| {
		Box::new(
			ConfigError::new(
				file,
				ConfigErrorKind::Yaml {
					message: INVALID_NULL.to_owned(),
				},
			)
			.at(Some(invalid.position))
			.in_setting(invalid.field),
		)
	})?;
	if let Some(options) = legacy_boolean_check(text) {
		decode::<T>(file, kind, text, options)?;
	}

	Ok(decoded)
}

/// Deserializes the given config and translates the first reader error.
fn decode<T: DeserializeOwned>(
	file: &RepoPath,
	kind: ConfigKind,
	text: &str,
	options: serde_saphyr::Options,
) -> Result<T, Box<ConfigError>> {
	let mut setting = None;
	let result = serde_saphyr::with_deserializer_from_str_with_options(
		text,
		options,
		|deserializer| {
			serde_path_to_error::deserialize(deserializer).map_err(|error| {
				setting = render_setting(error.path());
				error.into_inner()
			})
		},
	);
	result.map_err(|error| Box::new(diagnose(file, kind, text, &error, setting)))
}

/// Renders a path such as `documents.ignore[1]`.
///
/// serde-saphyr's `Spanned` reads its value through a mapping key named
/// `value`, which appears in the path after every spanned position. In the
/// raw config shapes, every position is spanned until a model type is
/// reached (see `parse`), so a segment is followed by that synthetic key
/// until the first segment that is not; from there on, the path is the model
/// type's own.
fn render_setting(path: &Path) -> Option<String> {
	let mut rendered = String::new();
	let mut segments = path.iter().peekable();
	let mut spanned = true;
	while let Some(segment) = segments.next() {
		match segment {
			Segment::Seq { index } => {
				// Writing to a `String` cannot fail.
				let _ = write!(rendered, "[{index}]");
			}
			Segment::Map { key } | Segment::Enum { variant: key } => {
				if !rendered.is_empty() {
					rendered.push('.');
				}
				rendered.push_str(key);
			}
			Segment::Unknown => continue,
		}
		if spanned {
			match segments.peek() {
				Some(Segment::Map { key }) if key == SPANNED_VALUE => {
					segments.next();
				}
				Some(_) => spanned = false,
				None => {}
			}
		}
	}
	(!rendered.is_empty()).then_some(rendered)
}

/// Translates a serde-saphyr error.
fn diagnose(
	file: &RepoPath,
	kind: ConfigKind,
	text: &str,
	error: &Error,
	setting: Option<String>,
) -> ConfigError {
	let position = error
		.location()
		.filter(|location| location.line() > 0)
		.map(|location| position_of(&location));
	let token = position.and_then(|position| scalar_at(text, position));
	let (error_kind, correction) = classify(
		error.without_snippet(),
		kind,
		text,
		position,
		token,
		setting.as_deref(),
	);
	let mut diagnosed = ConfigError::new(file, error_kind).at(position);
	diagnosed.setting = setting;
	diagnosed.correction = correction;
	diagnosed
}

/// An unknown key and the settings allowed in the mapping that contains it.
fn unknown_setting(
	field: &str,
	expected: &[&str],
	kind: ConfigKind,
	setting: Option<&str>,
) -> (ConfigErrorKind, Option<String>) {
	let parent = setting
		.and_then(|setting| setting.strip_suffix(field))
		.map(|parent| parent.trim_end_matches('.'))
		.filter(|parent| !parent.is_empty());
	let correction = match parent {
		Some(parent) => format!("`{parent}` allows {}", list(expected)),
		None => format!("A {kind} allows {}", list(&kind.allowed_keys())),
	};
	(
		ConfigErrorKind::UnknownSetting {
			key: field.to_owned(),
		},
		Some(correction),
	)
}

/// The error's kind and correction.
fn classify(
	error: &Error,
	kind: ConfigKind,
	text: &str,
	position: Option<Position>,
	token: Option<String>,
	setting: Option<&str>,
) -> (ConfigErrorKind, Option<String>) {
	match error {
		Error::UnknownAnchor { .. } => {
			let token = token.unwrap_or_else(|| "*".to_owned());
			let correction = format!("Quote it: use {}", quote(&token));
			(ConfigErrorKind::UnquotedAlias { token }, Some(correction))
		}
		Error::UnsupportedTag { tag, .. } => {
			let scalar = position
				.and_then(|position| tagged_scalar(text, position, tag))
				.unwrap_or_else(|| tag.clone());
			(
				ConfigErrorKind::UnsupportedTag { tag: tag.clone() },
				Some(format!(
					"If the `!` belongs to the value, quote it: use {}",
					quote(&scalar)
				)),
			)
		}
		Error::DuplicateMappingKey { key, .. } => (
			ConfigErrorKind::DuplicateKey {
				key: key.clone().unwrap_or_default(),
			},
			Some("Keep only one of them".to_owned()),
		),
		Error::MergeKeyNotAllowed { .. } => (
			ConfigErrorKind::MergeKey,
			Some(
				"Write the settings out, or move shared settings into a preset and \
				 list it under `imports`"
					.to_owned(),
			),
		),
		Error::MultipleDocuments { .. } => (
			ConfigErrorKind::MultipleDocuments,
			Some(
				"Remove the `---` line and everything after it; a config holds one \
				 document"
					.to_owned(),
			),
		),
		Error::SerdeUnknownField {
			field, expected, ..
		} => unknown_setting(field, expected, kind, setting),
		Error::SerdeMissingField { field, .. } => (
			ConfigErrorKind::MissingSetting {
				key: (*field).to_owned(),
			},
			Some(format!("Add `{field}`")),
		),
		Error::SerdeUnknownVariant {
			variant, expected, ..
		} => (
			ConfigErrorKind::Yaml {
				message: format!("unknown value `{variant}`"),
			},
			Some(format!("Use {}", list(expected))),
		),
		_ => {
			if setting.is_some_and(crate::schedule::is_dtstart_field) {
				if let Error::QuotingRequired { value, .. } = error {
					return (
						ConfigErrorKind::InvalidSchedule {
							reason: format!(
								"`{value}` is not a date written YYYY-MM-DD, such as 2026-12-01"
							),
						},
						None,
					);
				}
				let message = UserMessageFormatter.format_message(error).into_owned();
				return (ConfigErrorKind::InvalidSchedule { reason: message }, None);
			}
			if let Some(diagnosis) = classify_scalar(error, token.as_deref(), setting)
			{
				return diagnosis;
			}

			let message = UserMessageFormatter.format_message(error).into_owned();
			let correction = (setting == Some("time-zone")).then(|| {
				"Use an IANA name in quotes, such as 'Europe/Madrid'".to_owned()
			});
			(ConfigErrorKind::Yaml { message }, correction)
		}
	}
}

/// Diagnoses a scalar whose spelling or explicit tag gives the wrong type.
fn classify_scalar(
	error: &Error,
	token: Option<&str>,
	setting: Option<&str>,
) -> Option<(ConfigErrorKind, Option<String>)> {
	Some(match error {
		Error::InvalidBooleanStrict { .. } | Error::InvalidScalar { .. }
			if let Some(value) = token
				&& let Some(correction) = enum_correction(setting, value) =>
		{
			(
				ConfigErrorKind::Yaml {
					message: format!("the YAML tag cannot decode `{value}`"),
				},
				Some(correction),
			)
		}
		Error::InvalidBooleanStrict { .. } => not_boolean(token),
		Error::SerdeInvalidType { expected, .. }
		| Error::SerdeInvalidValue { expected, .. }
			if expected == BOOLEAN =>
		{
			not_boolean(token)
		}
		Error::QuotingRequired { value, .. } => quoting_required(value, setting),
		Error::SerdeInvalidType { expected, .. } if expected == ENUM_NAME => {
			quoting_required(token?, setting)
		}
		Error::InvalidScalar { ty, .. } if is_integer_type(ty) => {
			not_whole_number(token, setting)
		}
		Error::SerdeInvalidType {
			unexpected,
			expected,
			..
		} if expected == WHOLE_NUMBER && unexpected == "unit value" => (
			ConfigErrorKind::EmptyValue,
			Some(
				"Remove the setting to inherit it, or use a whole number such as `7`"
					.to_owned(),
			),
		),
		Error::SerdeInvalidType { expected, .. }
		| Error::SerdeInvalidValue { expected, .. }
			if expected == WHOLE_NUMBER =>
		{
			not_whole_number(token, setting)
		}
		_ => return None,
	})
}

/// Gives a correction when a plain scalar is ambiguous in a text field.
fn quoting_required(
	value: &str,
	setting: Option<&str>,
) -> (ConfigErrorKind, Option<String>) {
	let correction = enum_correction(setting, value)
		.unwrap_or_else(|| format!("Quote it: use {}", quote(value)));
	(
		ConfigErrorKind::NotText {
			value: value.to_owned(),
		},
		Some(correction),
	)
}

/// For enum fields, obtain the names from the model's deserializer so the
/// correction stays in sync with the schema. For free text, quoting suffices.
fn enum_correction(setting: Option<&str>, value: &str) -> Option<String> {
	let setting = setting?;
	let (_, field) = setting.rsplit_once('.')?;
	let policy =
		setting.starts_with("define.contexts.") || setting.starts_with("rules.");
	let result = match field {
		"fallback" | "outcome" if policy => enum_values::<Outcome>(value),
		field if policy && field.starts_with("facts[") => {
			enum_values::<Fact>(value).map(|names| {
				names
					.iter()
					.copied()
					.filter(|name| *name != "fresh")
					.collect()
			})
		}
		"adapter" if setting.starts_with("documents.adapters[") => {
			enum_values::<Adapter>(value)
		}
		"version-kind" if setting.starts_with("series.") => {
			enum_values::<VersionKind>(value)
		}
		"lifecycle" if setting.starts_with("series.") => {
			enum_values::<Lifecycle>(value)
		}
		_ => None,
	};
	result.map(|names| format!("Use {}", list(&names)))
}

/// Reads the variant names Serde reports when the scalar isn't a variant.
fn enum_values<T: DeserializeOwned>(value: &str) -> Option<Vec<&'static str>> {
	match T::deserialize(StrDeserializer::<Error>::new(value)) {
		Err(Error::SerdeUnknownVariant { expected, .. }) => Some(expected),
		_ => None,
	}
}

/// A boolean was written as something else, such as `yes` or `"true"`.
fn not_boolean(token: Option<&str>) -> (ConfigErrorKind, Option<String>) {
	let value = token.unwrap_or_default();
	let bare = value.trim_matches(['"', '\'']);
	let boolean = match bare.to_ascii_lowercase().as_str() {
		"yes" | "y" | "on" | "true" => "`true`",
		"no" | "n" | "off" | "false" => "`false`",
		_ => "`true` or `false`",
	};
	let correction = if bare == value {
		format!("Use {boolean}")
	} else {
		format!("Use {boolean}, without quotes")
	};
	(
		ConfigErrorKind::NonStrictBoolean {
			value: value.to_owned(),
		},
		Some(correction),
	)
}

/// Whether `ty`, a Rust type name from serde-saphyr, is an integer type.
fn is_integer_type(ty: &str) -> bool {
	ty.starts_with('u') || ty.starts_with('i')
}

/// A whole number was written as something else, such as `1.10`, which a float
/// would read as `1.1`.
fn not_whole_number(
	token: Option<&str>,
	setting: Option<&str>,
) -> (ConfigErrorKind, Option<String>) {
	let correction = if setting == Some("version") {
		"Version identifiers are integers, never floats or strings: use `version: 1`"
	} else {
		"Use a whole number, such as `7`, without quotes or decimals"
	};
	(
		ConfigErrorKind::NotWholeNumber {
			value: token.unwrap_or_default().to_owned(),
		},
		Some(correction.to_owned()),
	)
}

/// Lists names for a correction, such as "`a`, `b` or `c`".
fn list(names: &[&str]) -> String {
	let quoted: Vec<String> =
		names.iter().map(|name| format!("`{name}`")).collect();
	match quoted.split_last() {
		None => "nothing".to_owned(),
		Some((last, [])) => last.clone(),
		Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
	}
}
