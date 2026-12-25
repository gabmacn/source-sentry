//! Owner identifiers, which label who looks after a document, and remote owner
//! names, which name an owner lockfile and its paired config.

/// Why a config, a declaration or a command refuses an owner identifier.
/// Any other text is accepted, such as `Legal, EMEA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnerProblem {
	/// It is empty or only whitespace.
	Blank,
	/// It contains a control character.
	ControlCharacter,
}

impl OwnerProblem {
	/// The problem with the owner identifier `owner`, if it has one.
	pub(crate) fn of(owner: &str) -> Option<Self> {
		if owner.trim().is_empty() {
			Some(Self::Blank)
		} else if owner.chars().any(char::is_control) {
			Some(Self::ControlCharacter)
		} else {
			None
		}
	}

	/// How to correct the owner identifier, worded as a sentence without its
	/// final period.
	pub(crate) const fn correction(self) -> &'static str {
		match self {
			Self::Blank => "Name an owner, such as 'legal'",
			Self::ControlCharacter => {
				"Remove its control characters, such as line breaks and tabs"
			}
		}
	}
}

/// What a remote owner name may hold, worded to follow "owner names" or to
/// stand after a semicolon in a message that refuses one. A name that keeps
/// to it can still be one that Windows reserves for a device, and messages
/// about such a name give that rule instead; see [`is_owner_name`].
pub const OWNER_NAME_RULE: &str =
	"use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`";

/// The rule against names that Windows reserves for a device, worded as
/// [`OWNER_NAME_RULE`] is.
const DEVICE_NAME_RULE: &str = "avoid the names Windows reserves for \
	 devices: `con`, `prn`, `aux`, `nul`, `com1` to `com9` and `lpt1` to \
	 `lpt9`, in any case, alone or before a `.`";

/// The rule that the invalid owner name `owner` breaks, worded as
/// [`OWNER_NAME_RULE`] is: the rule against Windows device names for such a
/// name, and [`OWNER_NAME_RULE`] for any other.
pub(crate) fn owner_name_rule(owner: &str) -> &'static str {
	if is_device_name(owner) {
		DEVICE_NAME_RULE
	} else {
		OWNER_NAME_RULE
	}
}

/// Explains an invalid owner stem in discovery and migration diagnostics.
pub(crate) fn invalid_owner_lockfile_name(owner: &str) -> String {
	let problem = if owner.is_empty() {
		"The owner lockfile has an empty owner name".to_owned()
	} else {
		format!("`{owner}` cannot name an owner lockfile")
	};
	format!(
		"{problem}. Rename the owner lockfile and its paired config; owner names \
		 {}",
		owner_name_rule(owner)
	)
}

/// Whether `owner` can name a remote owner: its lockfile
/// `.source-sentry/remotes/<owner>.lock` and its paired config
/// `.source-sentry/remotes/<owner>.yaml`.
///
/// A name is not empty, is made of ASCII letters, digits, `-`, `_` and `.`,
/// and does not start with `.`. Nor is it a name that Windows reserves for a
/// device, in any case, alone or before a `.`: `con`, `prn`, `aux`, `nul`,
/// `com1` to `com9` or `lpt1` to `lpt9`. Git for Windows refuses to check
/// out such a path, so `con.lock` could not be shared with Windows users.
#[must_use]
pub fn is_owner_name(owner: &str) -> bool {
	!owner.is_empty()
		&& !owner.starts_with('.')
		&& owner
			.bytes()
			.all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
		&& !is_device_name(owner)
}

/// Whether Windows reserves `owner` for a device: whether the part before
/// its first `.`, or all of it, is `con`, `prn`, `aux`, `nul`, `com1` to
/// `com9` or `lpt1` to `lpt9`, in any case. `com0`, `lpt0` and longer names
/// such as `com10` are not reserved.
fn is_device_name(owner: &str) -> bool {
	let stem = owner.split_once('.').map_or(owner, |(stem, _)| stem);
	let stem = stem.to_ascii_lowercase();

	match stem.as_bytes() {
		b"con" | b"prn" | b"aux" | b"nul" => true,
		[b'c', b'o', b'm', digit] | [b'l', b'p', b't', digit] => {
			(b'1'..=b'9').contains(digit)
		}
		_ => false,
	}
}
