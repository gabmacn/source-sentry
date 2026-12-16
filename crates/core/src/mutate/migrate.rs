//! Schema migration of lockfiles.
//!
//! Lockfile schema 1 is the only schema so far, so nothing migrates yet. The
//! framework is in place: `migrate` reads every lockfile's `schema` before
//! interpreting anything else, refuses a schema it does not know, validates
//! a current lockfile and its written schedules, reports every schema, and
//! plans nothing when every lockfile is current. When schema 2 exists, a
//! lockfile at schema 1 is rewritten in [`migrate`], and its result is
//! validated by the adapters like every other plan.

use serde_json::Value;

use super::{MutateError, Planned};
use crate::adapters::lockfile::{
	LocalLockfile, RemoteLockfile, SCHEMA, check_json, without_bom,
};
use crate::claims::{DiagnosticKind, Inventory, LockfileKind};
use crate::config::project_of;
use crate::model::{RepoPath, is_owner_name};
use crate::ports::{Snapshot, WritePlan};

/// Every lockfile's schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaReport {
	/// The schema this version of Source Sentry reads and writes.
	pub current: u32,
	/// Every lockfile, local and remote, sorted by path.
	pub lockfiles: Vec<LockfileSchema>,
}

/// One lockfile's schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockfileSchema {
	/// The lockfile.
	pub path: RepoPath,
	/// Its `schema`.
	pub schema: u64,
}

/// Reports the schema of every lockfile in `inventory` and plans their
/// migration to the current schema. A lockfile that failed to parse is
/// refused rather than reported current. Every lockfile is current today, so
/// the plan is empty. Discover `inventory` from `snapshot` so its written
/// schedule diagnostics apply to the same lockfiles.
///
/// # Errors
///
/// Refuses a lockfile that is not JSON or has no whole-number `schema`
/// ([`MutateError::UnreadableSchema`]), a schema that this version cannot
/// migrate ([`MutateError::UnknownSchema`]), a current lockfile that the
/// adapters refuse ([`MutateError::InvalidLockfile`]), and an owner lockfile
/// whose name is invalid ([`MutateError::InvalidOwnerLockfileName`]),
/// which discovery refuses too. A document's invalid written schedules
/// cause [`MutateError::DocumentHasErrors`]. Fails when the backend cannot
/// read a lockfile.
pub fn migrate<S: Snapshot>(
	snapshot: &S,
	inventory: &Inventory,
) -> Result<Planned<SchemaReport>, MutateError> {
	let mut lockfiles = Vec::with_capacity(inventory.lockfiles.len());
	for lockfile in &inventory.lockfiles {
		// Discovery refuses such an owner lockfile without reading it.
		if let LockfileKind::Remote { owner } = &lockfile.kind
			&& !is_owner_name(owner)
		{
			return Err(MutateError::InvalidOwnerLockfileName {
				path: lockfile.path.clone(),
				owner: owner.clone(),
			});
		}

		let bytes = snapshot.read(&lockfile.path)?;
		let schema = schema_of(&lockfile.path, &bytes)?;
		// Schema 1 is the first, so there is no older schema to migrate from,
		// and any other value is unknown. A migration to a later schema adds
		// a match arm for the schema it rewrites.
		if schema != u64::from(SCHEMA) {
			return Err(MutateError::UnknownSchema {
				path: lockfile.path.clone(),
				found: schema,
				current: SCHEMA,
			});
		}
		let project = project_of(&inventory.projects, &lockfile.path);
		let parsed = match &lockfile.kind {
			LockfileKind::Local { directory } => {
				LocalLockfile::parse_in_project(&project, directory, &bytes).map(drop)
			}
			LockfileKind::Remote { .. } => {
				RemoteLockfile::parse_in_project(&project, &bytes).map(drop)
			}
		};
		parsed.map_err(|error| MutateError::InvalidLockfile {
			path: lockfile.path.clone(),
			error,
		})?;

		let mut invalid_schedules =
			inventory.diagnostics.iter().filter(|diagnostic| {
				diagnostic.kind == DiagnosticKind::InvalidSchedule
					&& diagnostic.location.file == lockfile.path
			});
		if let Some(first) = invalid_schedules.next()
			&& let Some(document) = &first.document
		{
			let diagnostics =
				std::iter::once(first)
					.chain(invalid_schedules.filter(|diagnostic| {
						diagnostic.document.as_ref() == Some(document)
					}))
					.cloned()
					.collect();
			return Err(MutateError::DocumentHasErrors {
				document: document.clone(),
				diagnostics,
			});
		}

		lockfiles.push(LockfileSchema {
			path: lockfile.path.clone(),
			schema,
		});
	}
	Ok(Planned {
		plan: WritePlan::default(),
		summary: SchemaReport {
			current: SCHEMA,
			lockfiles,
		},
	})
}

/// The `schema` of a lockfile, read without interpreting anything else,
/// since another schema may lay its other fields out differently.
fn schema_of(path: &RepoPath, bytes: &[u8]) -> Result<u64, MutateError> {
	let unreadable = |reason: String| MutateError::UnreadableSchema {
		path: path.clone(),
		reason,
	};
	let value: Value = serde_json::from_slice(without_bom(bytes))
		.map_err(|error| unreadable(format!("it is not valid JSON ({error})")))?;
	let schema = value.get("schema").and_then(Value::as_u64);

	// A JSON map keeps the last value for a repeated key. On the path
	// that bypasses the current-schema parser, check for duplicates here.
	if schema != Some(u64::from(SCHEMA)) {
		check_json(bytes).map_err(|error| MutateError::InvalidLockfile {
			path: path.clone(),
			error,
		})?;
	}

	schema.ok_or_else(|| unreadable("it has no whole-number `schema`".to_owned()))
}
