//! Effective documentation obligations at two snapshots.
//!
//! Resolve the same settings and scoped rules as `check`, then ask how each
//! relevant fact would be judged. No history, source hashes, review metadata
//! or evaluation instant enter the comparison. A change of origin alone is
//! immaterial, as is the order of owners, classes or source selectors.

use std::collections::{BTreeMap, BTreeSet};

use super::scopes::{self, Scopes};
use super::series;
use crate::claims::{Claim, Diagnostic, Inventory, Mode, ResolvedSource};
use crate::config::{ConfigSet, Resolved, Scope};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::{
	Cadence, Context, DocumentId, Fact, Lifecycle, Outcome, RepoPath, Rule,
	VersionKind,
};
use crate::policy::judge;
use crate::ports::Revision;

#[cfg(test)]
mod tests;

/// A stable subject across revisions. A file changing between unclaimed
/// and tracked remains one subject. A different path is a different subject.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
	/// Settings shared by the entire project.
	Project,
	/// A local or remote document, including an unclaimed local file.
	Document(DocumentId),
	/// A series identified by its defining scope and name.
	Series(Scope, String),
}

/// A resolved value. The key of an outcome is the name of its fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
	/// A tracking state, a time zone or a series setting.
	Text(String),
	/// Classes or owners, in lexical order.
	Names(BTreeSet<String>),
	/// Whole days of grace.
	Grace(u32),
	/// Change cadence or whole-document reread schedule.
	Cadence(Cadence),
	/// Canonical repository paths, including explicit path sources.
	Paths(BTreeSet<RepoPath>),
	/// Resolved repository-rooted source patterns, without their matches.
	Patterns(BTreeSet<String>),
	/// The outcome if this fact were present, regardless of current drift.
	Outcome(Outcome),
}

type Fields = BTreeMap<&'static str, Value>;

/// The obligations of one project under a selected context.
#[derive(Debug)]
pub struct Policy {
	/// The project root in the repository.
	pub project: RepoPath,
	/// All project roots in this snapshot, for project-relative reporting.
	pub projects: BTreeSet<RepoPath>,
	/// The snapshot whose declarations were resolved.
	pub revision: Revision,
	/// The selected context.
	pub context: String,
	subjects: BTreeMap<Subject, Fields>,
}

/// A difference for one subject.
#[derive(Debug)]
pub struct Change<'a> {
	/// Which subject changed.
	pub subject: &'a Subject,
	/// Whether it was added, removed or modified.
	pub kind: Kind,
	/// Only differing fields. Rule outcomes appear for facts common to
	/// both sides, so tracking a new document does not list every rule.
	pub fields: BTreeMap<&'static str, Difference<'a>>,
}

/// How the set of subjects changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	/// Present only in the target.
	Added,
	/// Present only in the base.
	Removed,
	/// Present on both sides with a different policy.
	Changed,
}

impl Kind {
	/// The label in human and JSON output.
	#[must_use]
	pub fn name(self) -> &'static str {
		match self {
			Self::Added => "added",
			Self::Removed => "removed",
			Self::Changed => "changed",
		}
	}
}

/// One changed field. Absent settings have no value.
#[derive(Debug)]
pub struct Difference<'a> {
	/// The value at the base.
	pub before: Option<&'a Value>,
	/// The value at the target.
	pub after: Option<&'a Value>,
}

impl Policy {
	/// Resolve `inventory` with the project configs of the same snapshot.
	///
	/// # Errors
	///
	/// Returns fatal diagnostics from discovery, context validation or series
	/// resolution. Comparing a partial inventory could invent removals.
	pub fn resolve(
		configs: &ConfigSet,
		inventory: &Inventory,
		context: &str,
	) -> Result<Self, Vec<Diagnostic>> {
		let mut errors: Vec<_> = inventory
			.diagnostics
			.iter()
			.filter(|d| d.severity().is_fatal())
			.cloned()
			.collect();
		let Some(applied) = scopes::context(configs, Some(context), &mut errors)
		else {
			return Err(errors);
		};
		let selected = &applied.selected.context;
		let mut scopes = Scopes::new(configs, Some(context.to_owned()));
		let mut subjects = BTreeMap::new();
		let mut project = Fields::from([(
			"time-zone",
			Value::Text(configs.time_zone().value.clone()),
		)]);
		paths(&mut project, "roots", configs.roots().into_iter().collect());
		subjects.insert(Subject::Project, project);

		let mut records = BTreeSet::new();
		for members in &inventory.series {
			let series = &members.series;
			let (head, required) = series::roles(members, inventory, &mut errors);
			records.extend(required);
			let (settings, rules, _) = scopes.of_series(series);
			let fields = series_fields(series, head, settings, selected, rules);
			subjects.insert(
				Subject::Series(series.scope.clone(), series.name.clone()),
				fields,
			);
		}
		if !errors.is_empty() {
			return Err(errors);
		}

		for claim in inventory
			.claims
			.iter()
			.filter(|claim| super::is_owned(configs, claim))
		{
			let awaiting = matches!(&claim.document, DocumentId::Local(path) if records.contains(path));
			let (settings, rules) = scopes.of_claim(claim);
			let fields = document_fields(claim, awaiting, settings, selected, rules);
			subjects.insert(Subject::Document(claim.document.clone()), fields);
		}
		for file in &inventory.unclaimed {
			let (defaults, rules) = scopes.of_file(&file.path);
			let settings = EffectiveSettings::new(&defaults, None);
			let mut fields =
				Fields::from([("tracking", Value::Text("unclaimed".into()))]);
			outcomes(&mut fields, selected, rules, &settings, [Fact::Unclaimed]);
			names(&mut fields, settings);
			subjects.insert(
				Subject::Document(DocumentId::Local(file.path.clone())),
				fields,
			);
		}
		Ok(Self {
			project: configs.project().clone(),
			projects: configs.projects().clone(),
			revision: inventory.revision.clone(),
			context: context.to_owned(),
			subjects,
		})
	}

	/// Changes from `base` to this snapshot, sorted by subject. The caller
	/// selects the same project and context for each side.
	#[must_use]
	pub fn changes_from<'a>(&'a self, base: &'a Self) -> Vec<Change<'a>> {
		let subjects: BTreeSet<_> =
			base.subjects.keys().chain(self.subjects.keys()).collect();
		subjects
			.into_iter()
			.filter_map(|subject| {
				let before = base.subjects.get(subject);
				let after = self.subjects.get(subject);
				if before == after {
					return None;
				}
				let kind = match (before, after) {
					(None, _) => Kind::Added,
					(_, None) => Kind::Removed,
					_ => Kind::Changed,
				};
				let fields = differences(before, after);
				(!fields.is_empty()).then_some(Change {
					subject,
					kind,
					fields,
				})
			})
			.collect()
	}
}

/// A policy lookup for a fact only makes sense on subjects where that fact
/// applies. Adding a schedule is already visible as a schedule change.
fn differences<'a>(
	before: Option<&'a Fields>,
	after: Option<&'a Fields>,
) -> BTreeMap<&'static str, Difference<'a>> {
	let keys: BTreeSet<_> = before
		.into_iter()
		.chain(after)
		.flat_map(Fields::keys)
		.copied()
		.collect();
	keys
		.into_iter()
		.filter_map(|key| {
			let before = before.and_then(|fields| fields.get(key));
			let after = after.and_then(|fields| fields.get(key));
			if before == after
				|| matches!(
					(before, after),
					(Some(Value::Outcome(_)), None) | (None, Some(Value::Outcome(_)))
				) {
				return None;
			}
			Some((key, Difference { before, after }))
		})
		.collect()
}

fn document_fields(
	claim: &Claim,
	awaiting: bool,
	settings: EffectiveSettings,
	context: &Context,
	rules: Vec<Resolved<Rule>>,
) -> Fields {
	let mut fields = Fields::new();
	let tracking = if claim.is_sealed() {
		"sealed"
	} else if awaiting {
		"awaiting-seal"
	} else {
		"live"
	};
	fields.insert("tracking", Value::Text(tracking.into()));
	if let Mode::RemoteLockfile { owner } = &claim.mode {
		fields.insert("remote-owner", Value::Text(owner.clone()));
	}
	if !claim.is_sealed() {
		let mut sources = BTreeSet::new();
		let mut patterns = BTreeSet::new();
		for source in &claim.sources {
			match source {
				ResolvedSource::Path(source) => {
					sources.insert(source.path.clone());
				}
				ResolvedSource::Pattern(source) => {
					patterns.insert(source.glob.clone());
				}
			}
		}
		paths(&mut fields, "sources", sources);
		if !patterns.is_empty() {
			fields.insert("patterns", Value::Patterns(patterns));
		}
		let mut facts = vec![Fact::Due, Fact::Overdue, Fact::Unattested];
		if !claim.sources.is_empty() {
			facts.extend([
				Fact::Stale,
				Fact::TimingUnknown,
				Fact::UpstreamStale,
				Fact::UpstreamDue,
			]);
		}
		if awaiting {
			facts.push(Fact::AwaitingSeal);
		} else if let Some(reread) = &settings.reread.value {
			fields.insert("reread", Value::Cadence(reread.clone()));
			facts.extend([Fact::RereadDue, Fact::RereadOverdue]);
		}
		outcomes(&mut fields, context, rules, &settings, facts);
		schedule(&mut fields, &settings);
	}
	names(&mut fields, settings);
	fields
}

fn series_fields(
	series: &crate::config::Series,
	head: Option<RepoPath>,
	settings: EffectiveSettings,
	context: &Context,
	rules: Vec<Resolved<Rule>>,
) -> Fields {
	let lifecycle = match series.lifecycle {
		Lifecycle::Living => "living",
		Lifecycle::RecordsOnly => "records-only",
	};
	let version = match series.version_kind {
		VersionKind::Integer => "integer",
		VersionKind::Dotted => "dotted",
		VersionKind::Date => "date",
	};
	let mut fields = Fields::from([
		("pattern", Value::Text(series.pattern.as_str().into())),
		("lifecycle", Value::Text(lifecycle.into())),
		("version-kind", Value::Text(version.into())),
	]);
	paths(&mut fields, "head", head.into_iter().collect());
	if settings.cadence.value.is_some() {
		schedule(&mut fields, &settings);
		outcomes(
			&mut fields,
			context,
			rules,
			&settings,
			[Fact::Due, Fact::Overdue, Fact::Missed],
		);
	}
	names(&mut fields, settings);
	fields
}

/// Use the evaluator's maximum-severity and fallback rules, including
/// class filters, even for facts that have never arisen in this snapshot.
fn outcomes(
	fields: &mut Fields,
	context: &Context,
	rules: Vec<Resolved<Rule>>,
	settings: &EffectiveSettings,
	facts: impl IntoIterator<Item = Fact>,
) {
	let scoped: Vec<_> = rules.into_iter().map(|rule| rule.value).collect();
	for judgement in judge(context, &scoped, &settings.classes.value, facts).facts
	{
		fields.insert(judgement.fact.name(), Value::Outcome(judgement.outcome));
	}
}

fn schedule(fields: &mut Fields, settings: &EffectiveSettings) {
	fields.insert("grace", Value::Grace(settings.grace.value));
	if let Some(cadence) = &settings.cadence.value {
		fields.insert("cadence", Value::Cadence(cadence.clone()));
	}
}

fn names(fields: &mut Fields, settings: EffectiveSettings) {
	if !settings.owners.value.is_empty() {
		fields.insert(
			"owners",
			Value::Names(settings.owners.value.into_iter().collect()),
		);
	}
	if !settings.classes.value.is_empty() {
		fields.insert(
			"classes",
			Value::Names(
				settings
					.classes
					.value
					.into_iter()
					.map(String::from)
					.collect(),
			),
		);
	}
}

fn paths(fields: &mut Fields, key: &'static str, paths: BTreeSet<RepoPath>) {
	if !paths.is_empty() {
		fields.insert(key, Value::Paths(paths));
	}
}
