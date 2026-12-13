//! Remote owner names, which name an owner lockfile and its paired config.

/// What a remote owner name may hold, worded to follow "owner names" or to
/// stand after a semicolon in a message that refuses one.
pub const OWNER_NAME_RULE: &str =
	"use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`";

/// Explains an invalid owner stem in discovery and migration diagnostics.
pub(crate) fn invalid_owner_lockfile_name(owner: &str) -> String {
	let problem = if owner.is_empty() {
		"The owner lockfile has an empty owner name".to_owned()
	} else {
		format!("`{owner}` cannot name an owner lockfile")
	};
	format!(
		"{problem}. Rename the owner lockfile and its paired config; owner names \
		 {OWNER_NAME_RULE}"
	)
}

/// Whether `owner` can name a remote owner: its lockfile
/// `.source-sentry/remotes/<owner>.lock` and its paired config
/// `.source-sentry/remotes/<owner>.yaml`.
///
/// A name is not empty, is made of ASCII letters, digits, `-`, `_` and `.`,
/// and does not start with `.`.
#[must_use]
pub fn is_owner_name(owner: &str) -> bool {
	!owner.is_empty()
		&& !owner.starts_with('.')
		&& owner
			.bytes()
			.all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}
