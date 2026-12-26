//! `include` patterns with a backslash that match nothing.

use std::collections::BTreeSet;

use super::{Diagnostic, DiagnosticKind, Location};
use crate::config::ConfigSet;
use crate::model::RepoPath;
use crate::yaml::quote;

/// Reports each `include` pattern in effect that holds a backslash and
/// matches no tracked file, since the files it was meant to select would be
/// left out in silence.
///
/// A backslash escapes the character after it, as in `.gitignore`, although
/// `docs\*.md` is how Windows spells `docs/*.md`. A pattern whose escapes
/// match something is therefore correct, and any other pattern that matches
/// nothing may simply await its first file.
///
/// A preset is written for every config that imports it, so its pattern is
/// judged once for all of them, and is reported only when `/` would make it
/// match.
pub(super) fn unmatched_escapes(
	tracked: &BTreeSet<RepoPath>,
	configs: &ConfigSet,
	diagnostics: &mut Vec<Diagnostic>,
) {
	for include in configs.escaped_includes() {
		if tracked.iter().any(|path| include.matches(path)) {
			continue;
		}
		let separated = include.separated();
		if include.is_preset
			&& !separated
				.iter()
				.any(|pattern| tracked.iter().any(|path| pattern.matches(path)))
		{
			continue;
		}

		let remedy = match separated.first() {
			Some(pattern) => format!(
				"If it was meant to separate directories, use {}; otherwise correct \
				 the pattern, or remove it",
				quote(pattern.as_str())
			),
			None => "Correct the pattern, or remove it".to_owned(),
		};
		let location = Location::field(
			include.file.clone(),
			format!("documents.include[{}]", include.index),
		)
		.at(Some(include.position.line), Some(include.position.column));
		diagnostics.push(Diagnostic::new(
			DiagnosticKind::EmptyPattern,
			location,
			format!(
				"`{}` matches no tracked file. A backslash escapes the character \
				 after it, as in .gitignore, and only `/` separates directories. \
				 {remedy}",
				include.pattern
			),
		));
	}
}
