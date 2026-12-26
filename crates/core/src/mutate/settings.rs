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

/// What a document inherits from the configuration without a plan, and loses
/// because the values that the plan declares replace it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DroppedSettings {
	/// The classes, in their configured order.
	pub classes: Vec<ClassName>,
	/// The owners, in their configured order.
	pub owners: Vec<String>,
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

/// The classes and owners that apply to a document under the declaration
/// `before` and no longer under `after`: the inherited ones that declared ones
/// replace.
pub(super) fn dropped(
	configs: &ConfigSet,
	placed: &Placed,
	location: &Location,
	before: &Declaration,
	after: &Declaration,
) -> DroppedSettings {
	let before = effective(configs, placed, before, location);
	let after = effective(configs, placed, after, location);

	DroppedSettings {
		classes: missing(before.classes.value, &after.classes.value),
		owners: missing(before.owners.value, &after.owners.value),
	}
}

/// The values of `before` that `after` lacks, in order and once each, since a
/// configuration may repeat a value.
fn missing<T: PartialEq>(before: Vec<T>, after: &[T]) -> Vec<T> {
	let mut missing = Vec::new();
	for value in before {
		if !after.contains(&value) && !missing.contains(&value) {
			missing.push(value);
		}
	}
	missing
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
