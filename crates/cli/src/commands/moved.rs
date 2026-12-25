//! What moving a document changes, as `rename` and `track --from` show it
//! before confirmation.

use std::fmt::Write as _;

use source_sentry_core::model::{Cadence, ClassName};
use source_sentry_core::mutate::{RenameSourceKind, Setting, SettingsPreview};

use crate::describe;
use crate::workspace::Workspace;

/// Class names separated by commas, or `none`.
fn class_names(classes: &[ClassName]) -> String {
	describe::names(&classes.iter().map(ClassName::as_str).collect::<Vec<_>>())
}

/// A cadence or a reread schedule, or `none`.
fn cadence(cadence: Option<&Cadence>) -> String {
	cadence.map_or_else(
		|| "none".to_owned(),
		|cadence| format!("{} from {}", cadence.rrule, cadence.dtstart),
	)
}

/// Prints every effective setting whose value changes in a move.
pub(super) fn settings_preview(text: &mut String, preview: &SettingsPreview) {
	if preview.changed.is_empty() && preview.configuration.is_empty() {
		text.push_str("  its effective settings stay the same\n");
	}
	for setting in &preview.changed {
		let (name, before, after) = match setting {
			Setting::Classes => (
				"classes",
				class_names(&preview.before.classes.value),
				class_names(&preview.after.classes.value),
			),
			Setting::Owners => (
				"owners",
				describe::names(&preview.before.owners.value),
				describe::names(&preview.after.owners.value),
			),
			Setting::Grace => (
				"grace",
				describe::count(preview.before.grace.value as usize, "day", "days"),
				describe::count(preview.after.grace.value as usize, "day", "days"),
			),
			Setting::Cadence => (
				"cadence",
				cadence(preview.before.cadence.value.as_ref()),
				cadence(preview.after.cadence.value.as_ref()),
			),
			Setting::Reread => (
				"reread",
				cadence(preview.before.reread.value.as_ref()),
				cadence(preview.after.reread.value.as_ref()),
			),
		};
		let _ = writeln!(text, "  {name} changes: {before} → {after}");
	}
	for change in &preview.configuration {
		let _ = writeln!(
			text,
			"  {} changes: {} -> {}",
			change.setting, change.before, change.after
		);
	}
}

/// Tests whether a fresh plan shows the same setting changes. Origins and
/// effective values shared by both placements do not affect the decision.
pub(super) fn same_settings_changes(
	approved: &SettingsPreview,
	fresh: &SettingsPreview,
) -> bool {
	approved.configuration == fresh.configuration
		&& approved.changed == fresh.changed
		&& approved.changed.iter().all(|setting| match setting {
			Setting::Classes => {
				approved.before.classes.value == fresh.before.classes.value
					&& approved.after.classes.value == fresh.after.classes.value
			}
			Setting::Owners => {
				approved.before.owners.value == fresh.before.owners.value
					&& approved.after.owners.value == fresh.after.owners.value
			}
			Setting::Grace => {
				approved.before.grace.value == fresh.before.grace.value
					&& approved.after.grace.value == fresh.after.grace.value
			}
			Setting::Cadence => {
				approved.before.cadence.value == fresh.before.cadence.value
					&& approved.after.cadence.value == fresh.after.cadence.value
			}
			Setting::Reread => {
				approved.before.reread.value == fresh.before.reread.value
					&& approved.after.reread.value == fresh.after.reread.value
			}
		})
}

/// Lists every rewritten source and reviewed member before confirmation.
pub(super) fn source_changes(
	workspace: &Workspace,
	text: &mut String,
	sources: &[source_sentry_core::mutate::RenamedSource],
) {
	for source in sources {
		let document = workspace.display_document(&source.document);
		match source.kind {
			RenameSourceKind::UnmatchedPattern => {
				let _ = writeln!(
					text,
					"  {document}: pattern `{}` no longer matches the renamed member; leave it unchanged for `check`",
					source.before
				);
			}
			RenameSourceKind::UnmatchedSealedPattern => {
				let _ = writeln!(
					text,
					"  {document}: pattern `{}` no longer matches the renamed member. Keep the sealed record's reviewed member as historical evidence",
					source.before
				);
			}
			kind => {
				let label = match kind {
					RenameSourceKind::Provenance => "provenance",
					RenameSourceKind::Path => "path",
					RenameSourceKind::Pattern
					| RenameSourceKind::UnmatchedPattern
					| RenameSourceKind::UnmatchedSealedPattern => "pattern",
					RenameSourceKind::Member => "reviewed member (keep review)",
				};
				let _ = writeln!(
					text,
					"  {document}: {label} `{}` -> `{}`",
					source.before, source.after
				);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use std::process::Command;

	use source_sentry_core::evaluate::settings::{
		Effective, EffectiveSettings, SettingOrigin,
	};
	use source_sentry_core::model::{DocumentId, RepoPath};
	use source_sentry_core::mutate::{
		RenameSourceKind, RenamedSource, Setting, SettingsPreview,
	};

	use super::{settings_preview, source_changes};
	use crate::workspace::Workspace;

	/// `value`, set by nothing.
	fn built_in<T>(value: T) -> Effective<T> {
		Effective {
			value,
			origin: SettingOrigin::BuiltIn,
		}
	}

	/// The built-in settings.
	fn settings() -> EffectiveSettings {
		EffectiveSettings {
			classes: built_in(Vec::new()),
			owners: built_in(Vec::new()),
			grace: built_in(0),
			cadence: built_in(None),
			reread: built_in(None),
		}
	}

	/// A move that changes no setting says so in one line.
	#[test]
	fn a_move_without_changes_says_its_settings_stay_the_same() {
		let mut text = String::new();
		let preview = SettingsPreview {
			configuration: Vec::new(),
			before: settings(),
			after: settings(),
			changed: Vec::new(),
		};

		settings_preview(&mut text, &preview);

		assert_eq!(text, "  its effective settings stay the same\n");
	}

	/// An owner's line break is escaped, so that it cannot pass for another
	/// line of the preview.
	#[test]
	fn owners_with_control_characters_are_shown_escaped() {
		let mut text = String::new();
		let mut after = settings();
		after.owners = built_in(vec!["ops\nforged".to_owned(), "qa".to_owned()]);
		let preview = SettingsPreview {
			configuration: Vec::new(),
			before: settings(),
			after,
			changed: vec![Setting::Owners],
		};

		settings_preview(&mut text, &preview);

		assert_eq!(text, "  owners changes: none → \"ops\\nforged\", qa\n");
	}

	/// Each rewritten source is named by its kind, and a pattern that no
	/// longer matches is left as it is.
	#[test]
	fn rewritten_sources_are_named_by_their_kind() {
		let directory = tempfile::tempdir().unwrap();
		let status = Command::new("git")
			.args(["init", "--quiet"])
			.current_dir(directory.path())
			.env_remove("GIT_DIR")
			.env_remove("GIT_WORK_TREE")
			.env_remove("GIT_INDEX_FILE")
			.status()
			.unwrap();
		assert!(status.success());
		let workspace = Workspace::open(Some(directory.path())).unwrap();

		let document = DocumentId::Local(RepoPath::new("docs/guide.md").unwrap());
		let source = |kind, before: &str, after: &str| RenamedSource {
			document: document.clone(),
			before: before.to_owned(),
			after: after.to_owned(),
			kind,
		};
		let sources = [
			source(RenameSourceKind::Provenance, "/old.md", "/new.md"),
			source(RenameSourceKind::Path, "old.md", "new.md"),
			source(RenameSourceKind::Pattern, "old*.md", "new*.md"),
			source(RenameSourceKind::Member, "old.md", "new.md"),
			source(RenameSourceKind::UnmatchedPattern, "o*.md", "o*.md"),
		];
		let mut text = String::new();

		source_changes(&workspace, &mut text, &sources);

		assert_eq!(
			text,
			concat!(
				"  docs/guide.md: provenance `/old.md` -> `/new.md`\n",
				"  docs/guide.md: path `old.md` -> `new.md`\n",
				"  docs/guide.md: pattern `old*.md` -> `new*.md`\n",
				"  docs/guide.md: reviewed member (keep review) `old.md` -> `new.md`\n",
				"  docs/guide.md: pattern `o*.md` no longer matches the renamed member; leave it unchanged for `check`\n",
			)
		);
	}
}
