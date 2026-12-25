//! The context, the time zone, and each scope's settings, rules and schedule.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::model::AppliedContext;
use crate::claims::{Claim, Diagnostic, DiagnosticKind, Location};
use crate::config::{
	ConfigSet, ContextDefinition, DirectorySettings, DocumentDefaults, Origin,
	RemoteSettings, Resolved, Series,
};
use crate::evaluate::schedule::{
	EffectiveSchedule, Recurrence, ScheduleError, TimeZone,
};
use crate::evaluate::settings::{
	DefaultsOf, Effective, EffectiveSettings, SettingOrigin,
};
use crate::model::{ClassName, Context, Position, RepoPath, Rule};
use crate::policy::{PolicyError, select_context, validate_context};
use crate::{CONFIG_NAME, DIR_NAME};

/// The repository config's path, where [`config_location`] and a built-in
/// schedule locate a value that has no config file of its own.
pub(super) fn repository_config() -> RepoPath {
	#[expect(
		clippy::expect_used,
		reason = "`.source-sentry/source-sentry.yaml` is a constant, canonical \
		          repository path"
	)]
	RepoPath::new(&format!("{DIR_NAME}/{CONFIG_NAME}"))
		.expect("the root project config's path is valid")
}

/// The path of the config at the root of `configs`' project, which
/// diagnostics about the project's contexts and settings point at.
fn project_config(configs: &ConfigSet) -> RepoPath {
	#[expect(
		clippy::expect_used,
		reason = "a project root is a canonical repository path, and the config \
		          name below it is a constant, canonical relative path"
	)]
	configs
		.project()
		.join(&format!("{DIR_NAME}/{CONFIG_NAME}"))
		.expect("a project's config path is valid")
}

/// Where a config origin points, at `field`, for an origin that always has
/// a file of its own, such as a series'. A value without one would be
/// located at the repository config; [`project_location`] locates it at the
/// evaluated project's config instead.
pub(super) fn config_location(origin: &Origin, field: &str) -> Location {
	located(origin, field, repository_config)
}

/// Where a config origin of `configs`' project points, at `field`. A value
/// with no file of its own, such as the built-in time zone, is located at
/// the project's own config, never at an enclosing repository's.
pub(super) fn project_location(
	configs: &ConfigSet,
	origin: &Origin,
	field: &str,
) -> Location {
	located(origin, field, || project_config(configs))
}

/// Where `origin` points, at `field`, or at the config `fallback` names when
/// the value has no file of its own.
fn located(
	origin: &Origin,
	field: &str,
	fallback: impl FnOnce() -> RepoPath,
) -> Location {
	let file = origin.file().cloned().unwrap_or_else(fallback);
	Location::field(file, field).at(
		origin.position().map(|position| position.line),
		origin.position().map(|position| position.column),
	)
}

/// The configuration errors in the contexts of `configs`' project: every
/// context it declares, and every one that a preset defines without being
/// imported, is validated against the classes declared beside it.
///
/// [`check`](super::check) reports these errors among the diagnostics of
/// the project it evaluates, and never for a project whose documents it
/// only cites. A command that does not evaluate a project, but works in it,
/// calls this to refuse as `check` would.
#[must_use]
pub fn context_errors(configs: &ConfigSet) -> Vec<Diagnostic> {
	let mut diagnostics = Vec::new();
	validate_contexts(configs, &mut diagnostics);
	diagnostics
}

/// Selects the context, and validates every declared one, and every one
/// that a preset defines without being imported. Every problem is a
/// configuration error. Returns `None` when no context can be selected.
pub(super) fn context(
	configs: &ConfigSet,
	requested: Option<&str>,
	diagnostics: &mut Vec<Diagnostic>,
) -> Option<AppliedContext> {
	validate_contexts(configs, diagnostics);
	let declared: BTreeMap<String, Context> = configs
		.contexts()
		.iter()
		.map(|(name, definition)| (name.clone(), definition.context.clone()))
		.collect();
	let version = configs.version();
	match select_context(requested, &declared, version.value) {
		Ok(selected) => {
			let declared = configs.contexts().get(&selected.name);
			Some(AppliedContext {
				selected,
				definition: declared.map(|definition| definition.origin.clone()),
				rule_definitions: declared
					.map(|definition| definition.rule_origins.clone())
					.unwrap_or_default(),
			})
		}
		Err(error) => {
			let location = match &error {
				PolicyError::UnknownContext { .. } => {
					Location::field(project_config(configs), "define.contexts")
				}
				PolicyError::UnsupportedDefaultsVersion { .. }
				| PolicyError::BrokenDefaults { .. }
				| PolicyError::InvalidContext { .. } => {
					project_location(configs, &version.origin, "version")
				}
			};
			diagnostics.push(policy_diagnostic(&error, location));
			None
		}
	}
}

/// Whether the context named `name` is valid, so that the outcomes it gives
/// are defined. The built-in one, which no config declares, always is.
pub(super) fn is_valid_context(configs: &ConfigSet, name: &str) -> bool {
	let declared: BTreeSet<ClassName> =
		configs.classes().keys().cloned().collect();

	configs.contexts().get(name).is_none_or(|definition| {
		validate_context(name, &definition.context, &declared).is_ok()
	})
}

/// Validates every context that `configs` declares, and every one that a
/// preset defines without being imported. Every problem is a configuration
/// error.
fn validate_contexts(configs: &ConfigSet, diagnostics: &mut Vec<Diagnostic>) {
	let declared_classes: BTreeSet<ClassName> =
		configs.classes().keys().cloned().collect();
	for (name, definition) in configs.contexts() {
		validate_definition(
			configs,
			name,
			definition,
			&declared_classes,
			diagnostics,
		);
	}
	for unimported in configs.unimported_definitions() {
		let declared: BTreeSet<ClassName> = declared_classes
			.iter()
			.chain(&unimported.classes)
			.cloned()
			.collect();
		for (name, definition) in &unimported.contexts {
			validate_definition(configs, name, definition, &declared, diagnostics);
		}
	}
}

/// Validates one defined context of `configs`' project against the
/// `declared` classes, and reports what is wrong with it at its first broken
/// rule.
fn validate_definition(
	configs: &ConfigSet,
	name: &str,
	definition: &ContextDefinition,
	declared: &BTreeSet<ClassName>,
	diagnostics: &mut Vec<Diagnostic>,
) {
	let Err(error) = validate_context(name, &definition.context, declared) else {
		return;
	};
	// The first broken rule's own line, when the config recorded it.
	let rule = match &error {
		PolicyError::InvalidContext { errors, .. } => {
			errors.first().and_then(|first| {
				Some((definition.rule_origins.get(first.index)?, first.index))
			})
		}
		_ => None,
	};
	let location = match rule {
		Some((origin, index)) => project_location(
			configs,
			origin,
			&format!("define.contexts.{name}.rules[{index}]"),
		),
		None => project_location(
			configs,
			&definition.origin,
			&format!("define.contexts.{name}"),
		),
	};
	diagnostics.push(policy_diagnostic(&error, location));
}

/// The diagnostic for a policy error at `location`.
fn policy_diagnostic(error: &PolicyError, location: Location) -> Diagnostic {
	let kind = match error {
		PolicyError::UnknownContext { .. } => DiagnosticKind::UnknownContext,
		PolicyError::InvalidContext { .. } => DiagnosticKind::InvalidContext,
		PolicyError::UnsupportedDefaultsVersion { .. } => {
			DiagnosticKind::UnsupportedDefaultsVersion
		}
		PolicyError::BrokenDefaults { .. } => DiagnosticKind::BrokenDefaults,
	};
	Diagnostic::new(kind, location, error.to_string())
}

/// The configured time zone, or `None` when it is not an IANA name, which is
/// a configuration error.
pub(super) fn time_zone(
	configs: &ConfigSet,
	diagnostics: &mut Vec<Diagnostic>,
) -> Option<TimeZone> {
	let configured = configs.time_zone();
	match TimeZone::new(&configured.value) {
		Ok(zone) => Some(zone),
		Err(error) => {
			diagnostics.push(Diagnostic::new(
				DiagnosticKind::InvalidTimeZone,
				project_location(configs, &configured.origin, "time-zone"),
				format!(
					"{error}. Until it is corrected, no deadline or cadence window can \
					 be computed"
				),
			));
			None
		}
	}
}

/// A cadence's identity, for the cache: its DTSTART and its rule.
type CadenceKey = (Date, String);

/// Each scope's settings and rules, and each distinct cadence's validation,
/// computed once per evaluation.
pub(super) struct Scopes<'c> {
	configs: &'c ConfigSet,
	/// The applied context's name, whose scoped rules are collected.
	context: Option<String>,
	directories: BTreeMap<RepoPath, DirectorySettings>,
	remotes: BTreeMap<String, RemoteSettings>,
	/// Each distinct cadence, validated once. Every schedule on a cadence
	/// shares its recurrence, and so the dates expanded from it, whatever
	/// the schedule's grace.
	cadences: BTreeMap<CadenceKey, Result<Recurrence, ScheduleError>>,
}

impl<'c> Scopes<'c> {
	pub(super) fn new(configs: &'c ConfigSet, context: Option<String>) -> Self {
		Self {
			configs,
			context,
			directories: BTreeMap::new(),
			remotes: BTreeMap::new(),
			cadences: BTreeMap::new(),
		}
	}

	/// How many cadences this evaluation has expanded: one for each distinct
	/// cadence, which every schedule on it shares.
	#[cfg(test)]
	pub(super) fn expansions(&self) -> usize {
		self.cadences.len()
	}

	/// The settings of `directory`.
	pub(super) fn directory(
		&mut self,
		directory: &RepoPath,
	) -> &DirectorySettings {
		let configs = self.configs;
		self
			.directories
			.entry(directory.clone())
			.or_insert_with_key(|directory| configs.settings(directory))
	}

	/// The defaults and the scoped rules of the directory that holds `file`.
	pub(super) fn of_file(
		&mut self,
		file: &RepoPath,
	) -> (DocumentDefaults, Vec<Resolved<Rule>>) {
		self.of_directory(&file.parent().unwrap_or(RepoPath::ROOT))
	}

	/// The defaults and the scoped rules of `directory`.
	pub(super) fn of_directory(
		&mut self,
		directory: &RepoPath,
	) -> (DocumentDefaults, Vec<Resolved<Rule>>) {
		let context = self.context.clone();
		let settings = self.directory(directory);
		(
			settings.defaults.clone(),
			scoped(&settings.rules, context.as_deref()),
		)
	}

	/// A series' defaults and rules with its own schedule applied field by
	/// field, and where its grace period and its cadence are written.
	pub(super) fn of_series(
		&mut self,
		series: &Series,
	) -> (EffectiveSettings, Vec<Resolved<Rule>>, DeadlineFields) {
		let (defaults, rules) = self.of_directory(&series.anchor);
		let mut settings = EffectiveSettings::new(&defaults, None);
		let mut fields = DeadlineFields::default();
		let Some(schedule) = &series.schedule else {
			return (settings, rules, fields);
		};
		let origin_at = |position: Option<Position>| {
			let mut origin = series.origin.clone();
			if let Origin::Config(config) = &mut origin {
				config.position = position.or(config.position);
			}
			SettingOrigin::Config(origin)
		};

		if let Some(grace) = schedule.grace {
			settings.grace = Effective {
				value: grace,
				origin: origin_at(self.configs.series_grace_position(series)),
			};
			fields.grace = format!("series.{}.{}", series.name, fields.grace);
		}
		if !schedule.cadence.is_inherit() {
			settings.cadence = Effective {
				value: schedule.cadence.as_set().cloned(),
				origin: origin_at(self.configs.series_cadence_position(series)),
			};
			fields.cadence = format!("series.{}.{}", series.name, fields.cadence);
		}

		(settings, rules, fields)
	}

	/// The effective settings and scoped rules of `claim`'s document: its
	/// declaration over the defaults of its directory, or of its remote owner.
	pub(super) fn of_claim(
		&mut self,
		claim: &Claim,
	) -> (EffectiveSettings, Vec<Resolved<Rule>>) {
		let (defaults, rules) = match DefaultsOf::of(claim) {
			DefaultsOf::Owner(owner) => {
				let configs = self.configs;
				let settings = self
					.remotes
					.entry(owner.to_owned())
					.or_insert_with_key(|owner| configs.remote_settings(owner));
				(
					settings.defaults.clone(),
					scoped(&settings.rules, self.context.as_deref()),
				)
			}
			DefaultsOf::Directory(directory) => self.of_directory(&directory),
		};
		(EffectiveSettings::of_claim(&defaults, claim), rules)
	}

	/// The effective schedule of `settings`, or `None` when its cadence is
	/// invalid. Config loading and discovery have already reported every
	/// invalid written cadence at its own location, so resolving a schedule
	/// does not report it again for each document or series that uses it.
	///
	/// Schedules on one cadence share its recurrence, whatever their grace,
	/// so the cadence is expanded once for all of them.
	pub(super) fn schedule(
		&mut self,
		settings: &EffectiveSettings,
	) -> Option<EffectiveSchedule> {
		let cadence = match &settings.cadence.value {
			Some(cadence) => Some(
				self
					.cadences
					.entry((cadence.dtstart, cadence.rrule.clone()))
					.or_insert_with(|| Recurrence::new(cadence))
					.as_ref()
					.ok()?
					.clone(),
			),
			None => None,
		};
		Some(EffectiveSchedule {
			grace: settings.grace.value,
			cadence,
		})
	}

	/// The validated reread schedule of `settings`, or `None` when it has
	/// none or it is invalid. As with [`Self::schedule`], an invalid written
	/// reread schedule has already been reported where it is written, and a
	/// reread schedule shares the expansion of a cadence with the same rule.
	pub(super) fn reread(
		&mut self,
		settings: &EffectiveSettings,
	) -> Option<Recurrence> {
		let reread = settings.reread.value.as_ref()?;

		self
			.cadences
			.entry((reread.dtstart, reread.rrule.clone()))
			.or_insert_with(|| Recurrence::new(reread))
			.as_ref()
			.ok()
			.cloned()
	}
}

/// The rules that `rules` add to `context`, or none without a context.
fn scoped(
	rules: &BTreeMap<String, Vec<Resolved<Rule>>>,
	context: Option<&str>,
) -> Vec<Resolved<Rule>> {
	context
		.and_then(|context| rules.get(context))
		.cloned()
		.unwrap_or_default()
}

/// The kind and location of each error among `diagnostics` that kept a
/// deadline or a cadence window from being computed.
pub(super) fn deadline_errors<'d>(
	diagnostics: impl IntoIterator<Item = &'d Diagnostic>,
) -> BTreeSet<(DiagnosticKind, Location)> {
	diagnostics
		.into_iter()
		.filter(|diagnostic| {
			matches!(
				diagnostic.kind,
				DiagnosticKind::InvalidSchedule | DiagnosticKind::DateOutOfRange
			)
		})
		.map(|diagnostic| (diagnostic.kind, diagnostic.location.clone()))
		.collect()
}

/// Where a config writes the settings that a change deadline or a cadence
/// window is computed from.
pub(super) struct DeadlineFields {
	grace: String,
	cadence: String,
}

impl Default for DeadlineFields {
	/// The fields of a config's own `schedule`.
	fn default() -> Self {
		Self {
			grace: "schedule.grace".to_owned(),
			cadence: "schedule.cadence".to_owned(),
		}
	}
}

/// The diagnostic for an error that kept a change deadline or a cadence
/// window of `settings` from being computed, at the setting that caused it.
///
/// `without_grace` repeats the calculation with a grace period of zero days.
/// The grace period caused a date outside the calendar when that calculation
/// stays inside it. The cadence caused every other error.
pub(super) fn deadline_diagnostic<T>(
	error: &ScheduleError,
	settings: &EffectiveSettings,
	fields: &DeadlineFields,
	claim: Option<&Claim>,
	zone: &TimeZone,
	without_grace: impl FnOnce() -> Result<T, ScheduleError>,
) -> Diagnostic {
	let from_grace = matches!(error, ScheduleError::OutOfRange)
		&& !matches!(without_grace(), Err(ScheduleError::OutOfRange));

	if from_grace {
		schedule_diagnostic(
			error,
			&settings.grace.origin,
			&fields.grace,
			claim,
			zone,
		)
	} else {
		schedule_diagnostic(
			error,
			&settings.cadence.origin,
			&fields.cadence,
			claim,
			zone,
		)
	}
}

/// The diagnostic for a schedule error, at the origin of the setting that
/// caused it. A config writes that setting under `field`, such as
/// `schedule.cadence`. A declaration's claim supplies its written line. A date
/// that the calculation reached is shown in `zone`.
pub(super) fn schedule_diagnostic(
	error: &ScheduleError,
	origin: &SettingOrigin,
	field: &str,
	claim: Option<&Claim>,
	zone: &TimeZone,
) -> Diagnostic {
	let (location, about) = match origin {
		SettingOrigin::Declaration {
			file,
			field: declared,
		} => {
			let location = claim.map_or_else(
				|| Location::field(file.clone(), declared.clone()),
				|claim| claim.location_of(declared.clone()),
			);
			(location, claim.map(|claim| &claim.document))
		}
		SettingOrigin::Config(origin) => (config_location(origin, field), None),
		SettingOrigin::BuiltIn => {
			(Location::field(repository_config(), field), None)
		}
	};
	let shown = error.computed(|date| zone.display_date(date));
	let diagnostic = Diagnostic::schedule_as(error, &shown, location);
	match about {
		Some(document) => diagnostic.about(document.clone()),
		None => diagnostic,
	}
}
