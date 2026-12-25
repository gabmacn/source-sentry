//! Declarations, as written in frontmatter and in lockfiles.
//!
//! One set of types serves both formats, because a lockfile entry has exactly
//! the fields of an on-file declaration plus `seal`. Fields are
//! declared in alphabetical order, which is the order lockfiles serialize them
//! in. Which fields may appear where is validated by the adapters.

use std::collections::BTreeMap;

use jiff::{RoundMode, Timestamp, TimestampRound, Unit, civil::Date};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use super::{ClassName, ObjectId};

/// When something was reviewed, and by whom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Review {
	/// The moment, in UTC, to the second.
	pub at: Timestamp,
	/// The reviewer's name, or `None` when nobody could be identified. It is
	/// written as `null`, never omitted.
	#[serde(deserialize_with = "required")]
	pub by: Option<String>,
}

/// One explicit document rename. Entries retain command order, newest last;
/// informational timestamps do not determine historical introduction dates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Rename {
	/// When the rename was recorded, in UTC to the second.
	pub at: Timestamp,
	/// Who recorded it, or `None` when nobody could be identified. Written as
	/// `null`, never omitted.
	#[serde(deserialize_with = "required")]
	pub by: Option<String>,
	/// The former document path: `/` starts at the declaration's project
	/// root, and `:/` starts at the repository root.
	pub from: String,
}

/// Reads an optional value whose key must still be present: serde treats a
/// missing `Option` field as `None` unless it has its own deserializer, and a
/// `by` that is absent is malformed rather than unknown.
fn required<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
	D: serde::Deserializer<'de>,
	T: Deserialize<'de>,
{
	Option::deserialize(deserializer)
}

impl Review {
	/// A review at `at`, truncated to the second, by `by`.
	#[must_use]
	pub fn new(at: Timestamp, by: Option<String>) -> Self {
		Self {
			at: whole_second(at),
			by,
		}
	}
}

/// `at` without its fraction of a second: the start of the second it falls
/// in, also for instants before 1970.
#[must_use]
pub fn whole_second(at: Timestamp) -> Timestamp {
	let floor = TimestampRound::new()
		.smallest(Unit::Second)
		.mode(RoundMode::Floor);
	// Rounding down cannot leave the supported range, whose first instant is
	// a whole second, so `at` itself is never returned in practice.
	at.round(floor).unwrap_or(at)
}

/// A record's seal: its canonical blob oid, and who sealed it when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Seal {
	/// When the record was sealed.
	pub at: Timestamp,
	/// Who sealed it, or `None` when nobody could be identified. Written as
	/// `null`, never omitted.
	#[serde(deserialize_with = "required")]
	pub by: Option<String>,
	/// The record's canonical blob oid at sealing.
	pub oid: ObjectId,
}

/// A schedule: a grace period, an optional cadence and an optional reread
/// schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Schedule {
	/// The cadence that due dates fall on: inherited when absent, removed by
	/// `null`, or set.
	#[serde(default, skip_serializing_if = "CadenceSetting::is_inherit")]
	pub cadence: CadenceSetting,
	/// Whole days a document may lag behind a changed source. When absent, the
	/// inherited value applies.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub grace: Option<u32>,
	/// The dates on which the whole document is due to be reread: inherited
	/// when absent, removed by `null`, or set. It is written as a cadence is.
	#[serde(default, skip_serializing_if = "CadenceSetting::is_inherit")]
	pub reread: CadenceSetting,
}

/// What a schedule says about its cadence, or about its reread schedule,
/// which is written the same way.
///
/// Written as a missing key, `null` or a cadence. `null` is the one empty value
/// with a meaning: it removes a cadence that would otherwise be inherited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CadenceSetting {
	/// The key is absent, so an inherited cadence applies.
	#[default]
	Inherit,
	/// `cadence: null`: no cadence, even if one would be inherited.
	Remove,
	/// This cadence.
	Set(Cadence),
}

impl CadenceSetting {
	/// Whether the key is absent, so serialization omits it.
	#[must_use]
	pub fn is_inherit(&self) -> bool {
		matches!(self, Self::Inherit)
	}

	/// The cadence, when this setting sets one.
	#[must_use]
	pub fn as_set(&self) -> Option<&Cadence> {
		match self {
			Self::Set(cadence) => Some(cadence),
			Self::Inherit | Self::Remove => None,
		}
	}
}

impl Serialize for CadenceSetting {
	fn serialize<S: serde::Serializer>(
		&self,
		serializer: S,
	) -> Result<S::Ok, S::Error> {
		self.as_set().serialize(serializer)
	}
}

impl<'de> Deserialize<'de> for CadenceSetting {
	/// Only called when the key is present, so `null` means removal; an
	/// absent key falls back to [`CadenceSetting::Inherit`] through
	/// `#[serde(default)]`.
	fn deserialize<D: serde::Deserializer<'de>>(
		deserializer: D,
	) -> Result<Self, D::Error> {
		Ok(
			Option::<Cadence>::deserialize(deserializer)?
				.map_or(Self::Remove, Self::Set),
		)
	}
}

/// A calendar cadence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Cadence {
	/// The first due date. Required, and date-only: written exactly
	/// `YYYY-MM-DD`, as [`parse_date`] reads it.
	#[serde(deserialize_with = "date_only")]
	pub dtstart: Date,
	/// An RFC 5545 recurrence rule without time-of-day parts, `COUNT` or
	/// `UNTIL`.
	pub rrule: String,
}

/// Parses a date written exactly `YYYY-MM-DD`, such as `2026-12-01`.
///
/// Anything else is refused, including what a looser date parser would also
/// read: a time of day or a time zone, which a date-only value must not drop
/// silently, a sign, a year of more than four digits, single-digit months or
/// days, and the basic format `20261201`.
#[must_use]
pub fn parse_date(text: &str) -> Option<Date> {
	has_date_shape(text).then(|| text.parse().ok()).flatten()
}

/// Whether the text is written as `YYYY-MM-DD`, regardless of its date.
fn has_date_shape(text: &str) -> bool {
	let bytes = text.as_bytes();
	bytes.len() == 10
		&& bytes.iter().enumerate().all(|(index, byte)| {
			if index == 4 || index == 7 {
				*byte == b'-'
			} else {
				byte.is_ascii_digit()
			}
		})
}

/// Deserializes a date with [`parse_date`].
fn date_only<'de, D: Deserializer<'de>>(
	deserializer: D,
) -> Result<Date, D::Error> {
	let text = String::deserialize(deserializer)?;
	parse_date(&text).ok_or_else(|| {
		let message = if has_date_shape(&text) {
			format!("`{text}` is not a valid calendar date")
		} else {
			format!("`{text}` is not a date written YYYY-MM-DD, such as 2026-12-01")
		};
		D::Error::custom(message)
	})
}

/// One declared source: a single path, or a pattern.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SourceDecl {
	/// A single source path.
	Path(PathSource),
	/// A pattern whose every match is a source.
	Pattern(PatternSource),
}

impl SourceDecl {
	/// The path or pattern as declared, which lockfiles sort sources by.
	#[must_use]
	pub fn declared(&self) -> &str {
		match self {
			Self::Path(source) => &source.path,
			Self::Pattern(source) => &source.pattern,
		}
	}
}

/// What a source was attested at, and by whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attestation {
	/// The attested canonical blob oid.
	pub oid: ObjectId,
	/// Who reviewed it, and when.
	pub reviewed: Review,
}

/// A single source path, attested or not.
///
/// It is written as its `oid`, `path` and `reviewed` keys, in that order, with
/// `oid` and `reviewed` both present or both absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WrittenPathSource", into = "WrittenPathSource")]
pub struct PathSource {
	/// The path as declared, in the syntax of source paths.
	pub path: String,
	/// The oid the source was attested at, and who confirmed it when, or
	/// `None` when it is not attested.
	pub attestation: Option<Attestation>,
}

impl PathSource {
	/// A path source from its keys as written: attested when it has both
	/// `oid` and `reviewed`, unattested when it has neither.
	///
	/// # Errors
	///
	/// Fails with [`UnpairedAttestation`] when it has only one of them.
	pub fn from_written(
		path: String,
		oid: Option<ObjectId>,
		reviewed: Option<Review>,
	) -> Result<Self, UnpairedAttestation> {
		let attestation = match (oid, reviewed) {
			(Some(oid), Some(reviewed)) => Some(Attestation { oid, reviewed }),
			(None, None) => None,
			(Some(_), None) => {
				return Err(UnpairedAttestation {
					present: "oid",
					missing: "reviewed",
				});
			}
			(None, Some(_)) => {
				return Err(UnpairedAttestation {
					present: "reviewed",
					missing: "oid",
				});
			}
		};

		Ok(Self { path, attestation })
	}
}

/// A path source written with `oid` but no `reviewed`, or the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
	"a path source has `{present}` but no `{missing}`; an attested source \
	 carries both, and an unattested one neither"
)]
pub struct UnpairedAttestation {
	/// The key that is present.
	pub present: &'static str,
	/// The key that is missing.
	pub missing: &'static str,
}

/// A [`PathSource`] as written, with its keys in the order they are
/// serialized in.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct WrittenPathSource {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	oid: Option<ObjectId>,
	path: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	reviewed: Option<Review>,
}

impl TryFrom<WrittenPathSource> for PathSource {
	type Error = UnpairedAttestation;

	fn try_from(written: WrittenPathSource) -> Result<Self, Self::Error> {
		Self::from_written(written.path, written.oid, written.reviewed)
	}
}

impl From<PathSource> for WrittenPathSource {
	fn from(source: PathSource) -> Self {
		let (oid, reviewed) = match source.attestation {
			Some(Attestation { oid, reviewed }) => (Some(oid), Some(reviewed)),
			None => (None, None),
		};

		Self {
			oid,
			path: source.path,
			reviewed,
		}
	}
}

/// A pattern source and its attested members.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PatternSource {
	/// The members as last attested, sorted by path.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub members: Vec<Member>,
	/// The glob, as declared.
	pub pattern: String,
	/// Who last reviewed changes to this pattern or reconfirmed it, and when.
	/// Kept when its last member is removed. Member reviews remain independent
	/// evidence of their oids; this review never attests a new match's content.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reviewed: Option<Review>,
}

impl PatternSource {
	/// Whether the pattern was never reviewed: it has neither attested members
	/// nor a review of its own.
	#[must_use]
	pub fn is_unattested(&self) -> bool {
		self.members.is_empty() && self.reviewed.is_none()
	}
}

/// One attested member of a pattern source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Member {
	/// The attested canonical blob oid.
	pub oid: ObjectId,
	/// The member's path, in the syntax of source paths.
	pub path: String,
	/// Who confirmed this member, and when.
	pub reviewed: Review,
}

/// A document's declaration: the `source-sentry` key of its frontmatter, or
/// its entry in a lockfile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Declaration {
	/// Classes assigned to the document.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub classes: Vec<ClassName>,
	/// When a `living` series entry first became fully attested.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub completed: Option<Review>,
	/// Owner identifiers.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub owners: Vec<String>,
	/// Explicit former paths, oldest rename first. Absent before any rename.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub renamed: Vec<Rename>,
	/// The last review of the whole document.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reviewed: Option<Review>,
	/// A schedule that overrides the inherited one.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub schedule: Option<Schedule>,
	/// The record's seal. Lockfiles only.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub seal: Option<Seal>,
	/// The declared sources. Lockfiles sort them by their declared path or
	/// pattern; frontmatter keeps the author's order.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub sources: Vec<SourceDecl>,
	/// A link for people to follow. Remote documents only, and never part of
	/// the identity.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub url: Option<String>,
}

/// A tombstone left by `retire`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Retired {
	/// The completion, kept when the document was a `living` series entry
	/// that had completed, so that the window it credited stays credited.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub completed: Option<Review>,
	/// The local document's explicit rename chain, in command order.
	#[serde(
		default,
		skip_serializing_if = "Option::is_none",
		deserialize_with = "present_rename_list"
	)]
	pub renamed: Option<Vec<Rename>>,
	/// Who retired the document, and when.
	pub retired: Review,
	/// The seal, kept when the document was a record.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub seal: Option<Seal>,
}

/// An omitted tombstone chain is allowed, but a written chain must be a list.
fn present_rename_list<'de, D>(
	deserializer: D,
) -> Result<Option<Vec<Rename>>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	Vec::deserialize(deserializer).map(Some)
}

/// A whole lockfile, local or remote.
///
/// Keys are kept as written: paths relative to the lockfile's directory in a
/// local lockfile, identities in a remote one. The adapters parse and
/// validate them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Lockfile {
	/// The tracked documents.
	pub documents: BTreeMap<String, Declaration>,
	/// Non-empty lists of tombstones, oldest retirement first. Equal
	/// retirement instants retain their written order.
	pub retired: BTreeMap<String, Vec<Retired>>,
	/// The version of the lockfile format.
	pub schema: u32,
}
