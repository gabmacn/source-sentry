//! Effective documentation obligations at two snapshots.
//!
//! Resolve the same settings and scoped rules as `check`, then ask how each
//! relevant fact would be judged. No history, source hashes, review metadata
//! or evaluation instant enter the comparison. A change of origin alone is
//! immaterial, as is the order of owners, classes or source selectors.
//!
//! The target must be free of errors. A base may have them, so that a change
//! that repairs it can be compared: [`Policy::resolve_base`] keeps its errors,
//! and [`Policy::not_compared_with`] names what they leave unknown.

use std::collections::{BTreeMap, BTreeSet};

use super::scopes::{self, Scopes};
use super::series;
use crate::LOCKFILE_NAME;
use crate::claims::{
	Claim, Diagnostic, DiagnosticKind, Inventory, LockfileInfo, LockfileKind,
	Mode, ResolvedSource, nearest_lockfile,
};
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
	/// The errors of a base, sorted by location. A target has none.
	pub errors: Vec<Diagnostic>,
	unread: Unread,
	subjects: BTreeMap<Subject, Fields>,
}

/// What the errors of a snapshot leave unknown about its policy.
#[derive(Debug, Default)]
struct Unread {
	/// Every lockfile that may govern a document of the project, including
	/// those that could not be read.
	lockfiles: Vec<LockfileInfo>,
	/// The documents whose declaration could not be read, was read only in
	/// part, or is one of several.
	documents: BTreeSet<DocumentId>,
}

/// A part of the base whose policy is unknown, so that nothing can be said
/// about how the target changes it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NotCompared<'a> {
	/// A lockfile that could not be read. A document that only it declared
	/// is not known by name.
	Lockfile(&'a RepoPath),
	/// A document whose declaration is unknown.
	Document(&'a DocumentId),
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
	/// Resolve the target's `inventory` with the project configs of the same
	/// snapshot.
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
		let policy = Self::resolve_base(configs, inventory, context)?;
		if policy.errors.is_empty() {
			Ok(policy)
		} else {
			Err(policy.errors)
		}
	}

	/// Resolve the base's `inventory` as [`Self::resolve`] does, keeping its
	/// errors in [`Self::errors`] instead of failing for them. The policy then
	/// holds what the errors leave certain, and [`Self::not_compared_with`]
	/// names the rest.
	///
	/// # Errors
	///
	/// Returns every fatal diagnostic when the context cannot be selected or
	/// is itself invalid, since no outcome of the base is then defined.
	pub fn resolve_base(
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
			.filter(|_| scopes::is_valid_context(configs, context))
		else {
			return Err(errors);
		};
		let selected = &applied.selected.context;
		let mut unread = Unread::new(configs, inventory);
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
		errors.sort_by(|left, right| left.sort_key().cmp(&right.sort_key()));

		// An entry that an enclosing project's lockfile still holds is an error
		// too, but it says what the base asked of this project's document.
		for claim in inventory
			.claims
			.iter()
			.filter(|claim| is_own_document(configs, &claim.document))
			.filter(|claim| !unread.documents.contains(&claim.document))
		{
			let awaiting = matches!(&claim.document, DocumentId::Local(path) if records.contains(path));
			let (settings, rules) = scopes.of_claim(claim);
			let fields = document_fields(claim, awaiting, settings, selected, rules);
			subjects.insert(Subject::Document(claim.document.clone()), fields);
		}
		for file in &inventory.unclaimed {
			let document = DocumentId::Local(file.path.clone());
			if unread.may_hide(&document) {
				unread.documents.insert(document);
				continue;
			}
			let (defaults, rules) = scopes.of_file(&file.path);
			let settings = EffectiveSettings::new(&defaults, None);
			let mut fields =
				Fields::from([("tracking", Value::Text("unclaimed".into()))]);
			outcomes(&mut fields, selected, rules, &settings, [Fact::Unclaimed]);
			names(&mut fields, settings);
			subjects.insert(Subject::Document(document), fields);
		}
		Ok(Self {
			project: configs.project().clone(),
			projects: configs.projects().clone(),
			revision: inventory.revision.clone(),
			context: context.to_owned(),
			errors,
			unread,
			subjects,
		})
	}

	/// The parts of `base` that its errors leave unknown: its unreadable
	/// lockfiles, then each document of either side whose declaration in the
	/// base is unknown. [`Self::changes_from`] leaves these documents out.
	#[must_use]
	pub fn not_compared_with<'a>(
		&'a self,
		base: &'a Self,
	) -> Vec<NotCompared<'a>> {
		let lockfiles = base
			.unread
			.lockfiles
			.iter()
			.filter(|lockfile| !lockfile.parsed)
			.map(|lockfile| NotCompared::Lockfile(&lockfile.path));
		let hidden = self.subjects.keys().filter_map(|subject| match subject {
			Subject::Document(document) if base.is_unread(subject) => Some(document),
			_ => None,
		});
		let documents: BTreeSet<_> =
			base.unread.documents.iter().chain(hidden).collect();

		lockfiles
			.chain(documents.into_iter().map(NotCompared::Document))
			.collect()
	}

	/// Whether this snapshot's errors leave its policy for `subject` unknown.
	fn is_unread(&self, subject: &Subject) -> bool {
		let Subject::Document(document) = subject else {
			return false;
		};
		self.unread.documents.contains(document)
			|| (!self.subjects.contains_key(subject)
				&& self.unread.may_hide(document))
	}

	/// Changes from `base` to this snapshot, sorted by subject. The caller
	/// selects the same project and context for each side. A subject whose
	/// policy in the base is unknown is left out, since either a change or its
	/// absence would be a guess.
	#[must_use]
	pub fn changes_from<'a>(&'a self, base: &'a Self) -> Vec<Change<'a>> {
		let subjects: BTreeSet<_> =
			base.subjects.keys().chain(self.subjects.keys()).collect();
		subjects
			.into_iter()
			.filter(|subject| !base.is_unread(subject))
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

impl Unread {
	/// What the errors of `inventory` leave unknown about the documents of
	/// `configs`' project.
	fn new(configs: &ConfigSet, inventory: &Inventory) -> Self {
		let hides_declarations = |diagnostic: &&Diagnostic| {
			matches!(
				diagnostic.kind,
				DiagnosticKind::InvalidLockfile
					| DiagnosticKind::InvalidDeclaration
					| DiagnosticKind::InvalidSchedule
			)
		};
		let mut lockfiles = inventory.lockfiles.clone();
		let mut documents = BTreeSet::new();
		for diagnostic in inventory.diagnostics.iter().filter(hides_declarations) {
			let file = &diagnostic.location.file;
			match &diagnostic.document {
				// The inventory leaves out an enclosing project's lockfile that
				// could not be read, although it may hold a declaration of this
				// project's documents.
				None
					if file.file_name() == Some(LOCKFILE_NAME)
						&& !lockfiles.iter().any(|lockfile| &lockfile.path == file) =>
				{
					lockfiles.push(LockfileInfo {
						path: file.clone(),
						kind: LockfileKind::Local {
							directory: file.parent().unwrap_or(RepoPath::ROOT),
						},
						parsed: false,
					});
				}
				// An invalid schedule in a declaration that was read belongs to
				// its claim.
				Some(document @ DocumentId::Local(path))
					if path == file
						&& !inventory
							.claims_of(document)
							.any(|claim| &claim.declared_in == path) =>
				{
					documents.insert(document.clone());
				}
				_ => {}
			}
		}

		// Of several declarations none is known to count. One with a source
		// that does not resolve does not say all that it asks for.
		for claims in inventory
			.claims
			.chunk_by(|left, right| left.document == right.document)
		{
			let [claim, rest @ ..] = claims else {
				continue;
			};
			let is_partial = !claim.is_sealed()
				&& claim.sources.len() < claim.declaration.sources.len();
			if is_own_document(configs, &claim.document)
				&& (is_partial || !rest.is_empty())
			{
				documents.insert(claim.document.clone());
			}
		}
		Self {
			lockfiles,
			documents,
		}
	}

	/// Whether an unreadable lockfile may declare `document`, for which no
	/// declaration was found: the local lockfile whose authority covers it, or
	/// any owner lockfile for a remote document.
	fn may_hide(&self, document: &DocumentId) -> bool {
		match document {
			DocumentId::Local(path) => nearest_lockfile(&self.lockfiles, path)
				.is_some_and(|lockfile| !lockfile.parsed),
			DocumentId::Remote(_) => self.lockfiles.iter().any(|lockfile| {
				!lockfile.parsed && matches!(lockfile.kind, LockfileKind::Remote { .. })
			}),
		}
	}
}

/// Whether `document` belongs to `configs`' project. A remote document
/// belongs to the project that declares it, the only one whose owner
/// lockfiles an inventory reads.
fn is_own_document(configs: &ConfigSet, document: &DocumentId) -> bool {
	match document {
		DocumentId::Local(path) => configs.owns(path),
		DocumentId::Remote(_) => true,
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
