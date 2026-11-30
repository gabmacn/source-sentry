//! Human error locations, without changing declared spellings.

mod mutation;
#[cfg(test)]
mod tests;

use source_sentry_core::claims::Inventory;
use source_sentry_core::config::ConfigError;
use source_sentry_core::model::RepoPath;
use source_sentry_core::mutate::MutateError;
use source_sentry_core::ports::Canonical;

use self::mutation::WorkspaceContext;
use crate::workspace::Workspace;

/// A configuration error with its file and import chain displayed locally.
pub(super) fn config(workspace: &Workspace, error: &ConfigError) -> String {
	error
		.display(&WorkspaceContext::new(workspace, None))
		.to_string()
}

/// What a non-oid canonical value of `path` means, and how to fix it, with
/// any command written to run where the user started.
pub(super) fn canonical_problem(
	workspace: &Workspace,
	path: &RepoPath,
	canonical: &Canonical,
) -> String {
	source_sentry_core::mutate::canonical_problem(
		&WorkspaceContext::new(workspace, None),
		path,
		canonical,
	)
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
