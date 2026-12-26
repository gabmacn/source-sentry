//! Effective settings before and after a declaration changes projects.

mod configuration;
pub use configuration::ConfigurationChange;
pub(super) use configuration::changes as configuration_changes;

use super::repo::{LockfileEntry, Placed};
use crate::claims::Location;
use crate::config::ConfigSet;
use crate::evaluate::settings::{DeclarationSite, EffectiveSettings};
use crate::model::{ClassName, Declaration, RepoPath};

/// A document's effective settings before and after a move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsPreview {
	/// Project policy, format, time-zone and directory values that also change.
	pub configuration: Vec<ConfigurationChange>,
	/// The settings where the declaration is now.
	pub before: EffectiveSettings,
	/// The settings where it moves to.
	pub after: EffectiveSettings,
	/// The settings whose values change, in this order: classes, owners,
	/// grace, cadence, reread. A change of origin alone is not listed.
	pub changed: Vec<Setting>,
}

/// One effective setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Setting {
	/// The document's classes.
	Classes,
	/// Its owners.
	Owners,
	/// Its grace period.
	Grace,
	/// Its cadence.
	Cadence,
	/// Its reread schedule.
	Reread,
}

/// Resolves a declaration's settings under its project and placement.
pub(super) fn effective(
	configs: &ConfigSet,
	placed: &Placed,
	declaration: &Declaration,
	location: &Location,
) -> EffectiveSettings {
	let defaults = match placed {
		Placed::OnFile(path)
		| Placed::Lockfile(LockfileEntry::Local { path, .. }) => {
			configs
				.settings(&path.parent().unwrap_or(RepoPath::ROOT))
				.defaults
		}
		Placed::Lockfile(LockfileEntry::Remote { owner, .. }) => {
			configs.remote_settings(owner).defaults
		}
	};
	EffectiveSettings::new(
		&defaults,
		Some((
			declaration,
			DeclarationSite {
				file: &location.file,
				field: location.field.as_deref().unwrap_or(""),
			},
		)),
	)
}

/// The classes that apply to a document under the declaration `before` and no
/// longer under `after`, in their configured order: the inherited classes
/// that declared ones replace.
pub(super) fn dropped_classes(
	configs: &ConfigSet,
	placed: &Placed,
	location: &Location,
	before: &Declaration,
	after: &Declaration,
) -> Vec<ClassName> {
	let classes = |declaration| {
		effective(configs, placed, declaration, location)
			.classes
			.value
	};
	let kept = classes(after);

	classes(before)
		.into_iter()
		.filter(|class| !kept.contains(class))
		.collect()
}

/// Lists each value that changes, while retaining all origins for review.
///
/// The settings are destructured without `..`, so a setting added to
/// [`EffectiveSettings`] does not compile until it is compared here.
pub(super) fn preview(
	before: EffectiveSettings,
	after: EffectiveSettings,
) -> SettingsPreview {
	let EffectiveSettings {
		classes,
		owners,
		grace,
		cadence,
		reread,
	} = &before;
	let changed = [
		(Setting::Classes, classes.value != after.classes.value),
		(Setting::Owners, owners.value != after.owners.value),
		(Setting::Grace, grace.value != after.grace.value),
		(Setting::Cadence, cadence.value != after.cadence.value),
		(Setting::Reread, reread.value != after.reread.value),
	]
	.into_iter()
	.filter_map(|(setting, changed)| changed.then_some(setting))
	.collect();
	SettingsPreview {
		configuration: Vec::new(),
		before,
		after,
		changed,
	}
}

/// Refuses a move whose explicit declaration uses a class absent at its destination.
pub(super) fn validate_classes(
	configs: &ConfigSet,
	declaration: &Declaration,
) -> Result<(), super::MutateError> {
	for class in &declaration.classes {
		if !configs.classes().contains_key(class) {
			return Err(super::MutateError::DestinationClass {
				class: class.clone(),
				project: configs.project().clone(),
			});
		}
	}
	Ok(())
}
