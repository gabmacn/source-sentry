//! Project-relative paths at the JSON serialization boundary.
//!
//! Report types hold canonical repository paths. Before a report is
//! written, [`Rebase`] re-expresses each path-bearing field relative to
//! its project and names the project. A combined check carries the root
//! of each entry so the individual reports can be rebased independently.
//!
//! Every report type implements [`Rebase`], even one that holds no path,
//! and every implementation destructures its type without `..`. A field
//! added to a report type does not compile until its implementation says
//! whether the field holds a path: it rebases the field, calls the field's
//! own implementation, or binds it to `_` when it is a number, a fixed name,
//! text that is not a path, or a model value such as a review or a cadence.

use std::collections::BTreeSet;

use serde::Serialize;

use super::{AllProjectsReport, ProjectCheckReport};
use super::{
	BaselineReport, CheckReport, ClockReport, ContextReport, CurrentReport,
	DeadlineReport, DiagnosticReport, DiffEntryReport, DiffReport,
	DiffSourceReport, DocumentReport, ErrorCounts, GatesReport,
	ImpactDocumentReport, ImpactInputReport, ImpactReport, JudgementReport,
	LocationReport, MatchReport, OriginReport, OutcomeCounts, ReachedReport,
	RecordReport, RevisionReport, RuleReport, SeriesRef, SeriesReport,
	SettingReport, SettingsReport, SourceReport, SubjectReport, SummaryReport,
	UnattestedPatternReport, UnclaimedReport, WindowReport,
};
use super::{
	ChangeReport, ChangeSubject, ChangesReport, FieldChange, FieldValue,
	NotComparedReport,
};
use crate::config::project_of;
use crate::model::{
	RemoteIdentity, RepoPath, directory, literal_glob, project_pattern,
	rebase_path,
};

/// Serializes a report with project-relative paths and explicit project identities.
/// Source declarations retain their written spellings; external paths use `../`.
/// The repository project is written `.`. Command arrays already carry the
/// caller's intended working directory and are preserved.
///
/// # Errors
///
/// Fails when the report cannot be represented as JSON.
pub fn to_project_json<T: Serialize + Rebase + Clone>(
	report: &T,
	project: &RepoPath,
	roots: &BTreeSet<RepoPath>,
) -> Result<String, serde_json::Error> {
	let mut report = report.clone();
	report.rebase(project, roots);
	super::to_json(&report)
}

/// A report, or a part of one, whose repository paths can be written
/// relative to a project.
pub trait Rebase {
	/// Re-expresses every repository path in `self` relative to `project`,
	/// and names `project` wherever the part names its project. `roots` are
	/// every project root, for a part that belongs to the project of its own
	/// file.
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>);
}

impl<T: Rebase> Rebase for Vec<T> {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		for part in self {
			part.rebase(project, roots);
		}
	}
}

impl<T: Rebase> Rebase for Option<T> {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		if let Some(part) = self {
			part.rebase(project, roots);
		}
	}
}

impl<T: Rebase> Rebase for Box<T> {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		T::rebase(self, project, roots);
	}
}

/// Re-expresses a canonical repository path relative to a project. A value
/// that is not a repository path is kept.
fn relative(value: &mut String, project: &RepoPath) {
	if let Ok(rebased) = rebase_path(value, &RepoPath::ROOT, project) {
		*value = rebased;
	}
}

/// [`relative`], for each of `values`.
fn relative_each(values: &mut [String], project: &RepoPath) {
	for value in values {
		relative(value, project);
	}
}

/// Names `project` as a repository path, with `.` for the repository.
fn name(value: &mut String, project: &RepoPath) {
	*value = directory(project);
}

/// Re-expresses a document, which holds either a local path or a remote
/// identity. A document subject says which through its `mode`. Without a
/// mode beside the document, only the spelling can tell an identity from a
/// path.
fn document(value: &mut String, mode: Option<&str>, project: &RepoPath) {
	let remote = match mode {
		Some(mode) => mode == "remote",
		None => value.parse::<RemoteIdentity>().is_ok(),
	};
	if !remote {
		relative(value, project);
	}
}

/// Re-expresses a scope's directory, written `directory:<path>`. Other
/// scopes name no path.
fn scope(value: &mut String, project: &RepoPath) {
	if let Some(path) = value.strip_prefix("directory:") {
		let mut path = path.to_owned();
		relative(&mut path, project);
		*value = format!("directory:{path}");
	}
}

/// Re-expresses a pattern resolved against the repository root, written
/// with a leading `/`, from the project root with a leading `/`, or, when it
/// leaves the project, with the parents that [`relative`] gives the paths
/// beside it. Only the directories that it shares with the project are
/// removed: a pattern is not a path, and a `..` in one of its brace
/// alternatives belongs to that alternative. A pattern without a leading `/`
/// is kept.
fn pattern(value: &mut String, project: &RepoPath) {
	if let Some(local) = project_pattern(project, value) {
		*value = local.to_owned();
		return;
	}
	let Some(mut rest) = value.strip_prefix('/') else {
		return;
	};

	let mut parents = project.components().count();
	for name in project.components() {
		let Some(below) = rest
			.strip_prefix(&literal_glob(name))
			.and_then(|below| below.strip_prefix('/'))
		else {
			break;
		};
		rest = below;
		parents -= 1;
	}

	*value = format!("{}{rest}", "../".repeat(parents));
}

/// Re-expresses the path of an expectation, written `path@state`.
fn expectation(value: &mut String, project: &RepoPath) {
	if let Some((path, state)) = value.rsplit_once('@') {
		let mut path = path.to_owned();
		relative(&mut path, project);
		*value = format!("{path}@{state}");
	}
}

impl Rebase for ChangesReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			schema: _,
			project: own,
			base,
			base_errors,
			revision,
			context: _,
			changes,
			not_compared,
		} = self;
		name(own, project);
		base.rebase(project, roots);
		base_errors.rebase(project, roots);
		revision.rebase(project, roots);
		changes.rebase(project, roots);
		not_compared.rebase(project, roots);
	}
}

impl Rebase for NotComparedReport {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Lockfile { lockfile: path }
			| Self::Document {
				document: path,
				remote: false,
			} => relative(path, project),
			Self::Document {
				document: _,
				remote: true,
			} => {}
		}
	}
}

impl Rebase for ChangeReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			kind: _,
			subject,
			fields,
		} = self;
		subject.rebase(project, roots);
		for field in fields.values_mut() {
			field.rebase(project, roots);
		}
	}
}

impl Rebase for ChangeSubject {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Project
			| Self::Document {
				document: _,
				remote: true,
			} => {}
			Self::Document {
				document,
				remote: false,
			} => relative(document, project),
			Self::Series {
				scope: definer,
				name: _,
			} => scope(definer, project),
		}
	}
}

impl Rebase for FieldChange {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self { before, after } = self;
		before.rebase(project, roots);
		after.rebase(project, roots);
	}
}

impl Rebase for FieldValue {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Paths(paths) => relative_each(paths, project),
			Self::Patterns(patterns) => {
				for value in patterns {
					pattern(value, project);
				}
			}
			Self::Text(_)
			| Self::Names(_)
			| Self::Grace(_)
			| Self::Cadence(_)
			| Self::Outcome(_) => {}
		}
	}
}

impl Rebase for AllProjectsReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			at: _,
			exit_code: _,
			gates,
			project: own,
			projects,
			revision,
			schema: _,
			summary,
			threshold: _,
		} = self;
		name(own, project);
		projects.rebase(project, roots);
		gates.rebase(project, roots);
		revision.rebase(project, roots);
		summary.rebase(project, roots);
	}
}

impl Rebase for ProjectCheckReport {
	fn rebase(&mut self, _start: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self { project, report } = self;
		report.rebase(project, roots);
	}
}

impl Rebase for CheckReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			at: _,
			context,
			diagnostics,
			exit_code: _,
			gates,
			revision,
			schema: _,
			subjects,
			summary,
			threshold: _,
		} = self;
		context.rebase(project, roots);
		diagnostics.rebase(project, roots);
		gates.rebase(project, roots);
		revision.rebase(project, roots);
		subjects.rebase(project, roots);
		summary.rebase(project, roots);
	}
}

impl Rebase for ContextReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self { name: _, origin } = self;
		origin.rebase(project, roots);
	}
}

impl Rebase for OriginReport {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Config {
				file,
				import_chain,
				line: _,
				scope: consumer,
			} => {
				relative(file, project);
				relative_each(import_chain, project);
				scope(consumer, project);
			}
			Self::Declaration { field: _, file } => relative(file, project),
			Self::BuiltIn => {}
		}
	}
}

impl Rebase for DiagnosticReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			code: _,
			location,
			message: _,
			related,
			severity: _,
		} = self;
		location.rebase(project, roots);
		related.rebase(project, roots);
	}
}

/// A location belongs to the project of its file, whatever project the
/// report is written for. A file that is not a repository path keeps the
/// report's project.
impl Rebase for LocationReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			project: own,
			field: _,
			file,
			line: _,
		} = self;
		let owner = RepoPath::new(file.as_str())
			.ok()
			.map(|file| project_of(roots, &file));
		let project = owner.as_ref().unwrap_or(project);
		name(own, project);
		relative(file, project);
	}
}

impl Rebase for SubjectReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Document(document) => document.rebase(project, roots),
			Self::Unclaimed(unclaimed) => unclaimed.rebase(project, roots),
			Self::Series(series) => series.rebase(project, roots),
		}
	}
}

impl Rebase for DocumentReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			project: own,
			awaiting_seal,
			deadline,
			declared_in,
			document: subject,
			facts: _,
			field: _,
			judgement,
			mode,
			outcome: _,
			record,
			settings,
			sources,
			stale_upstreams,
			due_upstreams,
			unattested,
			unattested_patterns,
		} = self;
		name(own, project);
		awaiting_seal.rebase(project, roots);
		deadline.rebase(project, roots);
		relative(declared_in, project);
		document(subject, Some(mode), project);
		judgement.rebase(project, roots);
		record.rebase(project, roots);
		settings.rebase(project, roots);
		sources.rebase(project, roots);
		relative_each(stale_upstreams, project);
		relative_each(due_upstreams, project);
		unattested.rebase(project, roots);
		unattested_patterns.rebase(project, roots);
	}
}

impl Rebase for SeriesRef {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			name: _,
			scope: definer,
		} = self;
		scope(definer, project);
	}
}

impl Rebase for JudgementReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			fact: _,
			outcome: _,
			rule,
		} = self;
		rule.rebase(project, roots);
	}
}

impl Rebase for RuleReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			classes: _,
			facts: _,
			origin,
			outcome: _,
		} = self;
		origin.rebase(project, roots);
	}
}

impl Rebase for SettingsReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			cadence,
			classes,
			grace,
			owners,
			reread,
		} = self;
		cadence.rebase(project, roots);
		classes.rebase(project, roots);
		grace.rebase(project, roots);
		owners.rebase(project, roots);
		reread.rebase(project, roots);
	}
}

/// A setting's value is never a path: owner identifiers are kept as written.
impl<T> Rebase for SettingReport<T> {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self { origin, value: _ } = self;
		origin.rebase(project, roots);
	}
}

impl Rebase for SourceReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			attested: _,
			clock,
			current: _,
			path,
			pattern: resolved,
			state: _,
		} = self;
		clock.rebase(project, roots);
		relative(path, project);
		if let Some(resolved) = resolved {
			pattern(resolved, project);
		}
	}
}

impl Rebase for UnattestedPatternReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			clock,
			declared: _,
			pattern: resolved,
		} = self;
		clock.rebase(project, roots);
		pattern(resolved, project);
	}
}

impl Rebase for UnclaimedReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			project: own,
			inherit_from,
			facts: _,
			judgement,
			outcome: _,
			path,
			root,
		} = self;
		name(own, project);
		if let Some(inherit_from) = inherit_from {
			relative(inherit_from, project);
		}
		judgement.rebase(project, roots);
		relative(path, project);
		relative(root, project);
	}
}

impl Rebase for SeriesReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			project: own,
			facts: _,
			judgement,
			missed,
			name: _,
			outcome: _,
			scope: definer,
		} = self;
		name(own, project);
		judgement.rebase(project, roots);
		missed.rebase(project, roots);
		scope(definer, project);
	}
}

/// The `attest` arguments already carry the caller's working directory, and
/// each source keeps its declared spelling.
impl Rebase for DiffReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			project: own,
			attest: _,
			document: subject,
			expectations,
			revision,
			schema: _,
			sources,
		} = self;
		name(own, project);
		document(subject, None, project);
		for value in expectations {
			expectation(value, project);
		}
		revision.rebase(project, roots);
		sources.rebase(project, roots);
	}
}

impl Rebase for DiffSourceReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			declared: _,
			entries,
			pattern: _,
			reviewed: _,
		} = self;
		entries.rebase(project, roots);
	}
}

impl Rebase for DiffEntryReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			baseline,
			changed: _,
			current,
			diff: _,
			path,
		} = self;
		baseline.rebase(project, roots);
		current.rebase(project, roots);
		relative(path, project);
	}
}

/// The inputs are written relative to `project`, the project the query ran
/// in, and each document relative to its own project. The projects that were
/// not searched stay repository paths.
impl Rebase for ImpactReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			diagnostics,
			documents,
			inputs,
			not_searched: _,
			project: own,
			revision,
			schema: _,
			start: _,
		} = self;
		diagnostics.rebase(project, roots);
		for impacted in documents {
			let root = impacted.root.clone();
			impacted.rebase(&root, roots);
		}
		inputs.rebase(project, roots);
		name(own, project);
		revision.rebase(project, roots);
	}
}

impl Rebase for ImpactInputReport {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			matched: _,
			path,
			searched: _,
		} = self;
		relative(path, project);
	}
}

/// The owner of a remote document is a name, not a path.
impl Rebase for ImpactDocumentReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self {
			declared_in,
			depth: _,
			document: subject,
			field: _,
			mode,
			owner: _,
			project: own,
			reached,
			sealed: _,
			settings,
			root: _,
		} = self;
		relative(declared_in, project);
		document(subject, Some(mode), project);
		name(own, project);
		reached.rebase(project, roots);
		settings.rebase(project, roots);
	}
}

impl Rebase for ReachedReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Direct { matches } => matches.rebase(project, roots),
			Self::Via { document: earlier } => document(earlier, None, project),
		}
	}
}

/// The source keeps its declared spelling.
impl Rebase for MatchReport {
	fn rebase(&mut self, project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self { path, source: _ } = self;
		relative(path, project);
	}
}

impl Rebase for GatesReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			proceed: _,
			report: _,
		} = self;
	}
}

impl Rebase for RevisionReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::WorkingTree { head: _ } | Self::Commit { commit: _ } => {}
		}
	}
}

impl Rebase for SummaryReport {
	fn rebase(&mut self, project: &RepoPath, roots: &BTreeSet<RepoPath>) {
		let Self { errors, outcomes } = self;
		errors.rebase(project, roots);
		outcomes.rebase(project, roots);
	}
}

impl Rebase for ErrorCounts {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			configuration: _,
			integrity: _,
			operational: _,
		} = self;
	}
}

impl Rebase for OutcomeCounts {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			fail: _,
			notice: _,
			pass: _,
			warn: _,
		} = self;
	}
}

impl Rebase for DeadlineReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			due: _,
			due_from: _,
			kind: _,
			overdue_from: _,
			provisional: _,
		} = self;
	}
}

impl Rebase for RecordReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			actual: _,
			seal: _,
			state: _,
		} = self;
	}
}

impl Rebase for ClockReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		match self {
			Self::Started {
				commit: _,
				since: _,
			}
			| Self::Idle
			| Self::NotStarted
			| Self::Unknown
			| Self::Failed => {}
		}
	}
}

impl Rebase for WindowReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self {
			after: _,
			due: _,
			last_day: _,
		} = self;
	}
}

impl Rebase for BaselineReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self { oid: _, state: _ } = self;
	}
}

impl Rebase for CurrentReport {
	fn rebase(&mut self, _project: &RepoPath, _roots: &BTreeSet<RepoPath>) {
		let Self { oid: _, state: _ } = self;
	}
}
