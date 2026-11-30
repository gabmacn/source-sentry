//! The name recorded by default, from the names git's configuration gives.

use crate::mutate::default_reviewer;

/// `source-sentry.reviewer` comes before `user.name`, and `user.name` is
/// the name when the reviewer is unset.
#[test]
fn the_configured_reviewer_precedes_git_user_name() {
	assert_eq!(
		default_reviewer(Some("-A Name"), Some("Test Reviewer")).as_deref(),
		Some("-A Name")
	);
	assert_eq!(
		default_reviewer(None, Some("Test Reviewer")).as_deref(),
		Some("Test Reviewer")
	);
	assert_eq!(
		default_reviewer(Some("-A Name"), None).as_deref(),
		Some("-A Name")
	);
	assert_eq!(default_reviewer(None, None), None);
}

/// A blank value counts as unset: a blank reviewer falls back to
/// `user.name`, and a blank `user.name` leaves no name. A name keeps its
/// own spaces.
#[test]
fn a_blank_name_counts_as_unset() {
	for blank in ["", " ", "\t\n"] {
		assert_eq!(
			default_reviewer(Some(blank), Some("Test Author")).as_deref(),
			Some("Test Author"),
			"{blank:?}"
		);
		assert_eq!(default_reviewer(None, Some(blank)), None, "{blank:?}");
		assert_eq!(
			default_reviewer(Some(blank), Some(blank)),
			None,
			"{blank:?}"
		);
	}
	assert_eq!(
		default_reviewer(Some(" Ana "), None).as_deref(),
		Some(" Ana ")
	);
}
