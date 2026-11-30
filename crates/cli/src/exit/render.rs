//! Human error locations, without changing declared spellings.

mod mutation;
#[cfg(test)]
mod tests;

use source_sentry_core::claims::Inventory;
use source_sentry_core::config::ConfigError;
use source_sentry_core::model::RepoPath;
use source_sentry_core::mutate::MutateError;
use source_sentry_core::ports::Refusal;
use source_sentry_git::AssumeUnchangedPlaceholder;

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
pub(super) fn canonical_problem(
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

/// One source of an error, with any git command it advises written to run
/// where the user started.
pub(super) fn cause(
	workspace: &Workspace,
	cause: &(dyn std::error::Error + 'static),
) -> String {
	match cause.downcast_ref::<AssumeUnchangedPlaceholder>() {
		Some(placeholder) => {
			placeholder.message(&WorkspaceContext::new(workspace, None))
		}
		None => cause.to_string(),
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
