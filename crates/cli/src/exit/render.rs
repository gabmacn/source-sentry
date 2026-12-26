//! Human error locations, without changing declared spellings.

mod mutation;
#[cfg(test)]
mod tests;

use std::io;

use source_sentry_core::claims::Inventory;
use source_sentry_core::config::ConfigError;
use source_sentry_core::model::RepoPath;
use source_sentry_core::mutate::MutateError;
use source_sentry_core::ports::Refusal;
use source_sentry_git::{ApplyError, AssumeUnchangedPlaceholder};

use self::mutation::WorkspaceContext;
use crate::workspace::Workspace;

/// A configuration error with its file and import chain displayed locally.
pub(super) fn config(workspace: &Workspace, error: &ConfigError) -> String {
	error
		.display(&WorkspaceContext::new(workspace, None))
		.to_string()
}

/// Why `path` has no canonical oid, and how to fix it, with any command
/// written to run where the user started.
pub(crate) fn canonical_problem(
	workspace: &Workspace,
	path: &RepoPath,
	reason: &Refusal,
) -> String {
	source_sentry_core::mutate::canonical_problem(
		&WorkspaceContext::new(workspace, None),
		path,
		reason,
	)
}

/// The advice for a path that differs only in letter case from the tracked
/// paths `spellings`, or none when there are none.
pub(crate) fn spelling_advice(
	workspace: &Workspace,
	spellings: &[RepoPath],
) -> Option<String> {
	source_sentry_core::mutate::spelling_advice(
		&WorkspaceContext::new(workspace, None),
		spellings,
	)
}

/// An error or one of its sources, with any git command it advises written
/// to run where the user started, and the files of a failed write plan
/// displayed from there.
pub(super) fn cause(
	workspace: &Workspace,
	cause: &(dyn std::error::Error + 'static),
) -> String {
	let context = WorkspaceContext::new(workspace, None);

	// The I/O error of a failed rollback can wrap the failure that caused the
	// rollback.
	let plan_failure = cause.downcast_ref::<ApplyError>().or_else(|| {
		cause
			.downcast_ref::<io::Error>()?
			.get_ref()?
			.downcast_ref::<ApplyError>()
	});

	if let Some(error) = plan_failure {
		error.message(&context)
	} else if let Some(placeholder) =
		cause.downcast_ref::<AssumeUnchangedPlaceholder>()
	{
		placeholder.message(&context)
	} else {
		cause.to_string()
	}
}

/// A planner refusal whose structured paths belong to this invocation.
/// With the inventory the planner read, a suggested command can name the
/// lockfile that would hold the document.
pub(super) fn mutation(
	workspace: &Workspace,
	inventory: Option<&Inventory>,
	error: &MutateError,
) -> String {
	mutation::render(workspace, inventory, error)
}
