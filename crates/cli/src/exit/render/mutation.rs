//! Mutation refusals as this invocation shows them: paths from the
//! effective directory, locations as `describe` writes them, and commands
//! written to run where the user started. The messages themselves are the
//! core's.

use source_sentry_core::claims::{
	Diagnostic, Inventory, Location, LockfileKind,
};
use source_sentry_core::model::{DocumentId, PathDisplay, RepoPath};
use source_sentry_core::mutate::{MutateError, RenderContext, Suggestion};

use crate::workspace::Workspace;

/// Shows a refusal from the workspace, with the inventory the planner read
/// when there is one.
pub(super) struct WorkspaceContext<'a> {
	/// Where the user started, and how they named the repository.
	workspace: &'a Workspace,
	/// What the planner read, which names the lockfile a suggested `track`
	/// moves a document into.
	inventory: Option<&'a Inventory>,
}

impl<'a> WorkspaceContext<'a> {
	/// The context of `workspace`, knowing `inventory` when given.
	pub(super) fn new(
		workspace: &'a Workspace,
		inventory: Option<&'a Inventory>,
	) -> Self {
		Self {
			workspace,
			inventory,
		}
	}

	/// The `track` command that moves an on-file declaration into the
	/// lockfile that `track` would list the document in: the nearest local
	/// lockfile of its project that contains it, or else a new one in its
	/// own directory. Without the inventory that lockfile is unknown, and
	/// the command shows the placement to fill in.
	fn track_in_lockfile(&self, document: &DocumentId) -> String {
		let workspace = self.workspace;
		let unknown = "lockfile:<directory>";
		let DocumentId::Local(path) = document else {
			return format!(
				"{} track {} --from on-file --to {unknown}",
				workspace.command_prefix(),
				crate::quote::shell_word(&workspace.display_document(document))
			);
		};

		let to = self.inventory.map_or_else(
			|| unknown.to_owned(),
			|inventory| {
				let directory = inventory
					.lockfile_for(path)
					.and_then(|lockfile| match &lockfile.kind {
						LockfileKind::Local { directory } => Some(directory.clone()),
						LockfileKind::Remote { .. } => None,
					})
					.unwrap_or_else(|| path.parent().unwrap_or(RepoPath::ROOT));
				crate::quote::shell_word(&format!(
					"lockfile:{}",
					workspace.display_path(&directory)
				))
			},
		);
		format!(
			"{} track {} --from on-file --to {to}",
			workspace.command_prefix(),
			crate::quote::shell_word(&workspace.document_argument(path))
		)
	}
}

/// Paths relative to the effective directory.
impl PathDisplay for WorkspaceContext<'_> {
	fn path(&self, path: &RepoPath) -> String {
		self.workspace.display_path(path)
	}
}

/// A file in the effective directory is named alone, the project is the
/// one the user started in, locations and diagnostics are written as
/// `describe` writes them, and commands run where the user started.
impl RenderContext for WorkspaceContext<'_> {
	fn file_in(&self, directory: &RepoPath, name: &str) -> String {
		let directory = self.workspace.display_path(directory);
		if directory == "." {
			name.to_owned()
		} else {
			format!("{directory}/{name}")
		}
	}

	fn project(&self) -> RepoPath {
		source_sentry_core::config::project_of(
			&self.workspace.projects,
			&self.workspace.scope,
		)
	}

	fn location(&self, location: &Location) -> String {
		crate::workspace::location(self.workspace, location)
	}

	fn diagnostic(&self, diagnostic: &Diagnostic) -> String {
		let stranded = crate::describe::stranded_declaration(
			self.workspace,
			&self.workspace.projects,
			diagnostic,
		);

		format!(
			"{}: {}",
			crate::workspace::location(self.workspace, &diagnostic.location),
			stranded.as_deref().unwrap_or(&diagnostic.message)
		)
	}

	fn command(&self, suggestion: &Suggestion<'_>) -> String {
		match suggestion {
			Suggestion::CheckHead => {
				format!("{} check --rev HEAD", self.workspace.command_prefix())
			}
			Suggestion::Renormalize(path) => self.workspace.git_renormalize(path),
			Suggestion::StageResolution(paths) => self
				.workspace
				.git_stage_resolution(&paths.iter().collect::<Vec<_>>()),
			Suggestion::Restore(path) => self.workspace.git_restore(path),
			Suggestion::StageDeletion(path) => {
				self.workspace.git_stage_deletion(path)
			}
			Suggestion::ClearAssumeUnchanged(path) => self
				.workspace
				.git_command(&["update-index", "--no-assume-unchanged"], &[path]),
			Suggestion::TrackInLockfile(document) => self.track_in_lockfile(document),
		}
	}
}

/// A refusal as this invocation prints it. A backend or schedule error
/// names no path, and its chain of sources can add what its own message
/// lacks.
pub(super) fn render(
	workspace: &Workspace,
	inventory: Option<&Inventory>,
	error: &MutateError,
) -> String {
	match error {
		MutateError::Backend(_) | MutateError::InvalidSchedule(_) => {
			super::super::chain_in(workspace, error)
		}
		_ => error
			.display(&WorkspaceContext::new(workspace, inventory))
			.to_string(),
	}
}
