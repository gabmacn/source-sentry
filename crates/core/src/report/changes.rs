//! The JSON report for `changes`. Only fields with different effective
//! values are included. An absent value on either side is written as null.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{RevisionReport, SCHEMA, scope};
use crate::evaluate::changes::{Change, Policy, Subject, Value};
use crate::model::{Cadence, DocumentId, Outcome, directory};

/// A comparison of two snapshots of the same project and context. Use
/// [`super::to_project_json`] with the target project's root and projects.
#[derive(Clone, Debug, Serialize)]
pub struct ChangesReport {
	/// The format's version.
	pub schema: u32,
	/// The compared project.
	pub project: String,
	/// The base commit.
	pub base: RevisionReport,
	/// The target commit or working tree.
	pub revision: RevisionReport,
	/// The context used on both sides.
	pub context: String,
	/// One entry per changed subject, in subject order.
	pub changes: Vec<ChangeReport>,
}

/// A change to a project, document or series.
#[derive(Clone, Debug, Serialize)]
pub struct ChangeReport {
	/// The kind of change, `added`, `changed` or `removed`.
	pub kind: &'static str,
	/// The subject and its identity.
	#[serde(flatten)]
	pub subject: ChangeSubject,
	/// Settings and fact outcomes, keyed by name.
	pub fields: BTreeMap<&'static str, FieldChange>,
}

/// The identity of the changed subject.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "subject", rename_all = "kebab-case")]
pub enum ChangeSubject {
	/// Project-wide changes.
	Project,
	/// A document or unclaimed file.
	Document {
		/// The local path or remote identity.
		document: String,
		/// Distinguishes local files spelled like remote identities.
		remote: bool,
	},
	/// A versioned series.
	Series {
		/// The defining scope.
		scope: String,
		/// The series name in this scope.
		name: String,
	},
}

/// Both sides of a changed field, with complete lists for set-valued fields.
#[derive(Clone, Debug, Serialize)]
pub struct FieldChange {
	/// The value in the base.
	pub before: Option<FieldValue>,
	/// The value in the target.
	pub after: Option<FieldValue>,
}

/// The JSON value of a policy field.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum FieldValue {
	/// Tracking, time zone or a series definition field.
	Text(String),
	/// Owner or class names.
	Names(BTreeSet<String>),
	/// Grace in whole days.
	Grace(u32),
	/// A review or reread schedule.
	Cadence(Cadence),
	/// How a fact would be judged.
	Outcome(Outcome),
	/// Paths of roots, sources or a series head.
	Paths(Vec<String>),
	/// Resolved patterns.
	Patterns(Vec<String>),
}

impl ChangesReport {
	/// Compares policies for the same project under the same context.
	#[must_use]
	pub fn new(base: &Policy, target: &Policy) -> Self {
		Self {
			schema: SCHEMA,
			project: ".".to_owned(),
			base: RevisionReport::from(&base.revision),
			revision: RevisionReport::from(&target.revision),
			context: target.context.clone(),
			changes: target
				.changes_from(base)
				.into_iter()
				.map(ChangeReport::from)
				.collect(),
		}
	}
}

impl From<Change<'_>> for ChangeReport {
	fn from(change: Change<'_>) -> Self {
		let subject = match change.subject {
			Subject::Project => ChangeSubject::Project,
			Subject::Document(id) => ChangeSubject::Document {
				document: id.to_string(),
				remote: matches!(id, DocumentId::Remote(_)),
			},
			Subject::Series(definer, name) => ChangeSubject::Series {
				scope: scope(definer),
				name: name.clone(),
			},
		};
		let fields = change
			.fields
			.into_iter()
			.map(|(name, diff)| {
				(
					name,
					FieldChange {
						before: diff.before.map(FieldValue::from),
						after: diff.after.map(FieldValue::from),
					},
				)
			})
			.collect();
		Self {
			kind: change.kind.name(),
			subject,
			fields,
		}
	}
}

impl From<&Value> for FieldValue {
	fn from(value: &Value) -> Self {
		match value {
			Value::Text(text) => Self::Text(text.clone()),
			Value::Names(names) => Self::Names(names.clone()),
			Value::Grace(days) => Self::Grace(*days),
			Value::Cadence(cadence) => Self::Cadence(cadence.clone()),
			Value::Outcome(outcome) => Self::Outcome(*outcome),
			Value::Paths(paths) => Self::Paths(paths.iter().map(directory).collect()),
			Value::Patterns(patterns) => {
				Self::Patterns(patterns.iter().cloned().collect())
			}
		}
	}
}
