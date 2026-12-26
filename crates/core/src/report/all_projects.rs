//! The combined gate and the independent reports of `check --all-projects`.

use jiff::Timestamp;
use serde::{Serialize, Serializer};

use super::common::instant;
use super::{CheckReport, GatesReport, RevisionReport, SCHEMA, SummaryReport};
use crate::evaluate::Evaluation;
use crate::model::{RepoPath, directory};
use crate::policy::{Summary, Threshold};
use crate::ports::Revision;

/// The checks of a starting project and its descendants at one instant.
/// Rebase with the snapshot's project roots before writing JSON, as for
/// [`CheckReport`]. Each check's paths are relative to its own project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AllProjectsReport {
	/// The shared evaluation instant.
	pub at: String,
	/// The highest project exit code for the requested threshold.
	pub exit_code: u8,
	/// Each gate passes only when every project passes it.
	pub gates: GatesReport,
	/// Starting project, relative to the repository.
	pub project: String,
	/// One entry per project, including empty and invalid projects.
	pub projects: Vec<ProjectCheckReport>,
	/// The shared snapshot.
	pub revision: RevisionReport,
	/// The combined report's format version.
	pub schema: u32,
	/// Sum of the individual reports' outcomes and errors.
	pub summary: SummaryReport,
	/// The threshold applied to every project.
	pub threshold: &'static str,
}

impl AllProjectsReport {
	/// Collects independent evaluations of `revision` at `at`, in the order
	/// given. The caller supplies each project once, starting at `start`.
	/// Each evaluation can be released once its report has been built.
	#[must_use]
	pub fn new(
		start: &RepoPath,
		revision: &Revision,
		at: Timestamp,
		threshold: Threshold,
		evaluations: impl IntoIterator<Item = Evaluation>,
	) -> Self {
		let mut summary = Summary::new();
		let projects = evaluations
			.into_iter()
			.map(|evaluation| {
				summary.include(&evaluation.summary);
				ProjectCheckReport {
					report: CheckReport::new(&evaluation, threshold),
					project: evaluation.project,
				}
			})
			.collect();
		Self {
			at: instant(at),
			exit_code: summary.exit_code(threshold).code(),
			gates: GatesReport::from(&summary),
			project: directory(start),
			projects,
			revision: RevisionReport::from(revision),
			schema: SCHEMA,
			summary: SummaryReport::from(&summary),
			threshold: threshold.name(),
		}
	}
}

/// A normal check report with its project named even when no subjects
/// could be judged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectCheckReport {
	/// Repository-relative project directory, written `.` at the root.
	#[serde(serialize_with = "project_name")]
	pub project: RepoPath,
	/// All fields of the individual check, at the same level as `project`.
	#[serde(flatten)]
	pub report: CheckReport,
}

fn project_name<S: Serializer>(
	project: &RepoPath,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	serializer.serialize_str(&directory(project))
}
