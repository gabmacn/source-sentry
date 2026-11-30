//! Value comparisons for project policy and effective directory configuration.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use super::super::MutateError;
use super::super::repo::{LockfileEntry, Placed};
use crate::config::{
	AdapterMapping, ClassDefinition, ConfigSet, ContextDefinition,
	DirectorySettings, Origin, PathPattern, ProjectSettings, RemoteSettings,
	Resolved, Series,
};
use crate::model::{RepoPath, Rule};
use crate::ports::{BackendError, BackendErrorKind};

/// One effective configuration value changed by a move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigurationChange {
	/// The setting's public name.
	pub setting: &'static str,
	/// Its former value, without origins.
	pub before: String,
	/// Its destination value, without origins.
	pub after: String,
}

/// Compares values that affect interpretation, eligibility, policy and series.
pub(in crate::mutate) fn changes(
	before: (&ConfigSet, &Placed),
	after: (&ConfigSet, &Placed),
) -> Result<Vec<ConfigurationChange>, MutateError> {
	let before = values(before.0, before.1)?;
	let after = values(after.0, after.1)?;
	Ok(
		before
			.into_iter()
			.filter_map(|(setting, before)| {
				let after = after.get(setting)?;
				(before != *after).then(|| ConfigurationChange {
					setting,
					before: display(&before),
					after: display(after),
				})
			})
			.collect(),
	)
}

/// Keeps scalar strings readable while retaining complete structured values.
fn display(value: &Value) -> String {
	value
		.as_str()
		.map_or_else(|| value.to_string(), str::to_owned)
}

/// Converts validated configuration shapes for value comparison.
fn json<T: Serialize>(value: &T) -> Result<Value, MutateError> {
	serde_json::to_value(value).map_err(|error| failure(&error))
}

/// Reports an inability to build a complete configuration preview.
fn failure(error: &dyn std::fmt::Display) -> MutateError {
	MutateError::Backend(BackendError::new(
		BackendErrorKind::Io,
		format!("cannot preview project settings: {error}"),
	))
}

/// A directory relative to its project, including built-in pattern anchors.
fn anchor(
	configs: &ConfigSet,
	pattern: &PathPattern,
	origin: &Origin,
) -> String {
	if *origin == Origin::BuiltIn {
		return ".".to_owned();
	}
	pattern
		.anchor()
		.strip_prefix(configs.project())
		.map_or_else(
			|| pattern.anchor().to_string(),
			|path| {
				if path.is_empty() {
					".".to_owned()
				} else {
					path.to_owned()
				}
			},
		)
}

/// Normalizes default policy and drops origins before comparing configuration.
///
/// Each settings type is destructured without `..`, so a setting added to
/// one does not compile until it is compared here or bound to `_`.
fn values(
	configs: &ConfigSet,
	placed: &Placed,
) -> Result<BTreeMap<&'static str, Value>, MutateError> {
	let ProjectSettings {
		version,
		time_zone,
		classes,
		contexts,
	} = configs.project_settings();
	let mut values = BTreeMap::from([
		("version", Value::from(version.value)),
		("time-zone", Value::from(time_zone.value.clone())),
	]);

	let classes: BTreeMap<_, _> = classes
		.iter()
		.map(|(name, class)| {
			let ClassDefinition {
				description,
				origin: _,
			} = class;
			(name.as_str(), description)
		})
		.collect();
	values.insert("defined classes", json(&classes)?);

	let mut contexts: BTreeMap<_, _> = contexts
		.iter()
		.map(|(name, definition)| {
			let ContextDefinition {
				context,
				origin: _,
				rule_origins: _,
			} = definition;
			(name.clone(), context.clone())
		})
		.collect();
	if !contexts.contains_key("default") {
		contexts.insert(
			"default".to_owned(),
			crate::policy::default_context(version.value)
				.map_err(|error| failure(&error))?,
		);
	}
	values.insert("contexts", json(&contexts)?);

	match placed {
		Placed::OnFile(path)
		| Placed::Lockfile(LockfileEntry::Local { path, .. }) => {
			directory_values(configs, path, &mut values)?;
		}
		Placed::Lockfile(LockfileEntry::Remote { owner, .. }) => {
			// The defaults are compared as effective settings by `preview`.
			let RemoteSettings {
				owner: _,
				defaults: _,
				rules,
			} = configs.remote_settings(owner);
			values.insert("rules", rules_value(&rules)?);
		}
	}
	Ok(values)
}

/// The rules added to each context, without their origins.
fn rules_value(
	rules: &BTreeMap<String, Vec<Resolved<Rule>>>,
) -> Result<Value, MutateError> {
	let rules: BTreeMap<_, _> = rules
		.iter()
		.map(|(name, rules)| {
			let values: Vec<_> = rules
				.iter()
				.map(|rule| {
					let Resolved { value, origin: _ } = rule;
					value
				})
				.collect();
			(name, values)
		})
		.collect();
	json(&rules)
}

/// Adds all effective directory values and the selected adapter and eligibility.
fn directory_values(
	configs: &ConfigSet,
	path: &RepoPath,
	values: &mut BTreeMap<&'static str, Value>,
) -> Result<(), MutateError> {
	let settings = configs.settings(&path.parent().unwrap_or(RepoPath::ROOT));
	// The defaults are compared as effective settings by `preview`.
	let DirectorySettings {
		directory: _,
		defaults: _,
		include,
		ignore,
		adapters,
		rules,
		series,
	} = &settings;

	let include: Vec<_> = include
		.value
		.iter()
		.map(|pattern| {
			(pattern.as_str(), anchor(configs, pattern, &include.origin))
		})
		.collect();
	values.insert("documents.include", json(&include)?);

	let ignore: Vec<_> = ignore
		.iter()
		.map(|pattern| {
			(
				pattern.value.as_str(),
				anchor(configs, &pattern.value, &pattern.origin),
			)
		})
		.collect();
	values.insert("documents.ignore", json(&ignore)?);

	let adapters: Vec<_> = adapters
		.iter()
		.map(|mapping| {
			let AdapterMapping { pattern, adapter } = &mapping.value;
			(
				pattern.as_str(),
				anchor(configs, pattern, &mapping.origin),
				adapter.name(),
			)
		})
		.collect();
	values.insert("documents.adapters", json(&adapters)?);

	values.insert("adapter", json(&configs.adapter(path))?);
	values.insert(
		"document eligibility",
		Value::Bool(settings.eligibility(path).is_eligible()),
	);
	values.insert("rules", rules_value(rules)?);

	// The anchor is compared, relative to the project, in place of the
	// scope, and the origin is left out.
	let series: Vec<_> = series
		.iter()
		.map(|series| {
			let Series {
				name,
				scope: _,
				anchor,
				pattern,
				version_kind,
				lifecycle,
				schedule,
				origin: _,
			} = series;
			(
				name,
				pattern.as_str(),
				anchor
					.strip_prefix(configs.project())
					.unwrap_or(anchor.as_str()),
				version_kind,
				lifecycle,
				schedule,
			)
		})
		.collect();
	values.insert("series", json(&series)?);
	Ok(())
}
