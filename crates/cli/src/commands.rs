//! The commands of `docs/cli.md`.
//!
//! Each command returns its exit code, or a [`Failure`] that `main` prints.

mod apply;
mod attest;
mod changes;
mod check;
mod completions;
mod diff;
mod explain;
mod impact;
mod init;
mod migrate;
mod moved;
mod records;
mod rename;
mod review;
mod track;
mod untrack;

pub(crate) use check::diagnostic_lines;

use jiff::Timestamp;
use source_sentry_core::claims::{Inventory, discover};
use source_sentry_core::config::ConfigSet;
use source_sentry_core::evaluate::context_errors;
use source_sentry_core::model::{RepoPath, whole_second};
use source_sentry_core::ports::{BackendError, Snapshot};
use source_sentry_git::GitRepository;

use crate::cli::{Cli, Command};
use crate::exit::{self, Failure};
use crate::output::Printer;
use crate::workspace::Workspace;

/// Runs the command `cli` names.
///
/// # Errors
///
/// Returns the failure that ended the command, with its exit code.
pub(crate) fn run(cli: &Cli, printer: Printer) -> Result<u8, Failure> {
	if let Command::Completions(args) = &cli.command {
		return completions::run(args);
	}
	if matches!(&cli.command, Command::Review(_)) {
		review::require_terminal()?;
	}
	let mut workspace = Workspace::open_current(&cli.directory.paths)?;
	let argument = match &cli.command {
		Command::Diff(args) => Some(&args.document),
		Command::Attest(args) => Some(&args.document),
		Command::Seal(args) | Command::Retire(args) => Some(&args.document),
		Command::Untrack(args) => Some(&args.document),
		Command::Rename(args) => Some(&args.old),
		Command::Track(args) => args.documents.first(),
		_ => None,
	};
	if let Some(crate::cli::DocumentArg::Path(path)) = argument {
		workspace.scope = workspace.repo_path(path)?;
	}
	// `explain` searches for the documents citing its subject from where it
	// runs, as `impact` does, wherever the subject's own project is.
	let origin = workspace.scope.clone();
	if let Command::Explain(args) = &cli.command
		&& let Some(path) = explain_path(&workspace, args)?
	{
		workspace.scope = path;
	}
	match &cli.command {
		Command::Check(args) => check::run(&workspace, args, printer),
		Command::Changes(args) => changes::run(&workspace, args, printer),
		Command::Explain(args) => explain::run(&workspace, &origin, args, printer),
		Command::Impact(args) => impact::run(&workspace, args, printer),
		Command::Diff(args) => diff::run(&workspace, args, printer),
		Command::Attest(args) => attest::run(&workspace, args, printer),
		Command::Review(args) => review::run(&workspace, args, printer),
		Command::Seal(args) => records::seal(&workspace, args, printer),
		Command::Retire(args) => records::retire(&workspace, args, printer),
		Command::Track(args) => track::run(&workspace, args, printer),
		Command::Untrack(args) => untrack::run(&workspace, args, printer),
		Command::Rename(args) => rename::run(&workspace, args, printer),
		Command::Init(args) => init::run(&workspace, args, printer),
		Command::Migrate(args) => migrate::run(&workspace, args, printer),
		// Handled above, before a repository is required.
		Command::Completions(args) => completions::run(args),
	}
}

/// A document selects its project; a series name that also names a directory
/// stays in the starting project, including when inspecting a committed tree.
fn explain_path(
	workspace: &Workspace,
	args: &crate::cli::ExplainArgs,
) -> Result<Option<source_sentry_core::model::RepoPath>, Failure> {
	let Ok(crate::cli::DocumentArg::Path(path)) =
		crate::cli::parse_document(&args.subject)
	else {
		return Ok(None);
	};
	let Ok(path) = workspace.repo_path(&path) else {
		return Ok(None);
	};
	let paths = if let Some(revision) = &args.evaluation.rev {
		workspace
			.repository
			.commit_snapshot(revision)
			.map_err(|error| Failure::backend_in(workspace, &error))?
			.paths()
	} else {
		workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?
			.paths()
	}
	.map_err(|error| Failure::backend_in(workspace, &error))?;
	Ok(
		(!paths
			.iter()
			.any(|candidate| candidate != &path && candidate.starts_with(&path)))
		.then_some(path),
	)
}

/// Loads the configs of `snapshot` and discovers its inventory.
///
/// # Errors
///
/// Exit 3 for invalid configs, including an invalid context, and 4 when the
/// snapshot cannot be read.
pub(crate) fn load<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
) -> Result<(ConfigSet, Inventory), Failure> {
	load_project(workspace, snapshot, &workspace.scope)
}

/// Loads a particular project for a document or placement operation, and
/// refuses an invalid context of it as [`valid_contexts`] does.
///
/// # Errors
///
/// Exit 3 for invalid configs, including an invalid context, and 4 when the
/// snapshot cannot be read.
pub(crate) fn load_project<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	project: &RepoPath,
) -> Result<(ConfigSet, Inventory), Failure> {
	let configs = ConfigSet::load_project(snapshot, project)
		.map_err(|error| Failure::load(workspace, &error))?;
	valid_contexts(workspace, &configs)?;
	let inventory = discover(snapshot, &configs)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	Ok((configs, inventory))
}

/// Refuses `configs` when a context of its project is invalid: the command
/// stops, as for any other configuration error, with the diagnostics that
/// `check` prints for it. A command works in this project, so its contexts
/// are its own, unlike those of a project that a document only cites,
/// which are never validated for the citing project.
///
/// # Errors
///
/// Exit 3, listing every invalid context.
pub(crate) fn valid_contexts(
	workspace: &Workspace,
	configs: &ConfigSet,
) -> Result<(), Failure> {
	let invalid = context_errors(configs);
	if invalid.is_empty() {
		return Ok(());
	}
	let mut message = String::from("the configs are invalid:");
	for line in check::diagnostic_lines(workspace, &invalid) {
		message.push_str("\n  - ");
		message.push_str(&line);
	}
	Err(Failure::new(exit::CONFIGURATION, message))
}

/// The items of `items` in their order, each kept where it first appears.
/// Equality alone decides, as diagnostics have no hash or order, so the
/// cost grows with the square of the count: the lists kept here are short.
fn unique<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<T> {
	let mut kept = Vec::new();
	for item in items {
		if !kept.contains(&item) {
			kept.push(item);
		}
	}
	kept
}

/// The current instant, to the second: the evaluation instant of `check`
/// without `--at`, and the time of every review, seal and retirement.
fn now() -> Timestamp {
	whole_second(Timestamp::now())
}

/// Who reviews, seals, retires or renames: the name given, or else the one
/// git's
/// configuration remembers as `source-sentry.reviewer`, or else git's
/// `user.name`.
///
/// # Errors
///
/// Exit 4 when git's configuration cannot be read.
fn person(
	workspace: &Workspace,
	given: Option<&str>,
) -> Result<Option<String>, Failure> {
	match given {
		Some(name) => Ok(Some(name.to_owned())),
		None => default_reviewer(&workspace.repository)
			.map_err(|error| Failure::backend_in(workspace, &error)),
	}
}

/// The name recorded when none is given: the core's choice between the
/// names git's configuration gives in `repository`.
///
/// # Errors
///
/// Fails when git's configuration cannot be read.
pub(crate) fn default_reviewer(
	repository: &GitRepository,
) -> Result<Option<String>, BackendError> {
	let names = repository.reviewer_names()?;

	Ok(source_sentry_core::mutate::default_reviewer(
		names.reviewer.as_deref(),
		names.user_name.as_deref(),
	))
}

#[cfg(test)]
mod tests {
	use super::unique;

	/// Repeats are dropped where they recur, and the first occurrences keep
	/// their order.
	#[test]
	fn unique_keeps_first_occurrences_in_order() {
		assert_eq!(unique(["b", "a", "b", "c", "a"]), ["b", "a", "c"]);
		assert_eq!(unique(Vec::<u8>::new()), Vec::<u8>::new());
	}
}
