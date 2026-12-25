//! `untrack`: remove declared sources from a document's declaration.

use std::fmt::Write as _;

use source_sentry_core::model::{DocumentId, SourceDecl};
use source_sentry_core::mutate::{self, UntrackRequest, UntrackSummary};

use super::apply::{
	apply_checked, confirm_and_apply_with, recheck_completion, recheck_load,
	recheck_mutation, same_plan,
};
use crate::cli::UntrackArgs;
use crate::commands::load;
use crate::describe;
use crate::exit::Failure;
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Runs `untrack` on the working tree.
///
/// # Errors
///
/// Exit 64 without a source, and the refusals of the planner and of
/// confirmation; see [`crate::exit`].
pub(super) fn run(
	workspace: &Workspace,
	args: &UntrackArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	if args.ordered.is_empty() {
		return Err(Failure::usage(
			"name the sources to remove with --source or --pattern. To stop tracking \
			 a lockfile document, use `retire`. For an on-file document, delete its \
			 `source-sentry` key",
		));
	}
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (_, inventory) = load(workspace, &snapshot)?;
	let document = workspace.document(&args.document)?;
	let request = UntrackRequest {
		sources: workspace.removals(&inventory, &document, &args.ordered)?,
		document,
		at: super::now(),
		recorder: super::person(workspace, None)?,
	};
	let planned = mutate::untrack(&snapshot, &inventory, &request)
		.map_err(|error| Failure::mutate(workspace, &error))?;
	confirm_and_apply_with(
		workspace,
		&planned.plan,
		&summary(workspace, &planned.summary),
		args.confirm,
		printer,
		|| {
			if let Some(check) = &planned.summary.completion_check {
				let snapshot = workspace
					.repository
					.working_tree_snapshot()
					.map_err(|error| Failure::backend_in(workspace, &error))?;
				recheck_completion(workspace, &snapshot, check, "untrack")?;
			}
			apply_checked(workspace, &planned.plan, |fresh| {
				let (_, inventory) = load(workspace, fresh).map_err(recheck_load)?;
				let fresh = mutate::untrack(fresh, &inventory, &request)
					.map_err(|error| recheck_mutation(workspace, &error))?;
				same_plan(&planned, &fresh, || {
					let document = workspace.display_document(&request.document);
					if planned.summary.completion_check == fresh.summary.completion_check
					{
						format!("the declaration or source removals for {document} changed")
					} else {
						format!("the series completion inputs for {document} changed")
					}
				})
			})
		},
	)
}

/// What `untrack` removes.
fn summary(workspace: &Workspace, summary: &UntrackSummary) -> String {
	let mut text = format!(
		"Remove sources from the declaration of {}, {} ({})\n",
		output::bold(&workspace.display_document(&summary.document)),
		super::track::placement_name(workspace, &summary.placement),
		crate::workspace::location(workspace, &summary.declared_in)
	);
	for source in &summary.removed {
		let _ = match source {
			SourceDecl::Path(path) => writeln!(text, "  source   `{}`", path.path),
			SourceDecl::Pattern(pattern) => writeln!(
				text,
				"  pattern  `{}`{}",
				pattern.pattern,
				resolved(workspace, &summary.document, &pattern.pattern)
			),
		};
	}
	let _ = writeln!(text, "{}", remaining(summary.declaration.sources.len()));
	if summary.completed {
		text.push_str("This completes the series entry.\n");
	}
	text
}

/// The rooted form of a relative pattern of `document`, in parentheses, so
/// that the plan shows which files it stands for whatever directory the
/// command runs in. Empty for a pattern that is rooted already or invalid.
fn resolved(
	workspace: &Workspace,
	document: &DocumentId,
	declared: &str,
) -> String {
	if declared.starts_with('/') || declared.starts_with(":/") {
		return String::new();
	}

	workspace
		.pattern_spellings(document, declared)
		.get(1)
		.map_or_else(String::new, |rooted| format!(" (`{rooted}`)"))
}

/// How many sources the declaration keeps, with the verb agreeing.
fn remaining(count: usize) -> String {
	let verb = if count == 1 { "remains" } else { "remain" };
	format!("{} {verb}", describe::count(count, "source", "sources"))
}

#[cfg(test)]
mod tests {
	use std::fs;

	use super::*;
	use crate::cli::{Cli, Command};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};
	use crate::exit;

	/// One remaining source takes the singular verb.
	#[test]
	fn one_source_remains() {
		assert_eq!(remaining(1), "1 source remains");
	}

	/// Several remaining sources, or none, take the plural verb.
	#[test]
	fn several_sources_remain() {
		assert_eq!(remaining(2), "2 sources remain");
		assert_eq!(remaining(0), "0 sources remain");
	}

	#[test]
	fn a_save_after_the_completion_recheck_refuses_source_removal() {
		let repo = Repo::new();
		let lock = r#"{"schema":1,"documents":{"v1.md":{"sources":[{"path":"a.txt"},{"path":"b.txt"}]}},"retired":{}}"#;
		repo.write("source-sentry.lock", lock);
		repo.write(".source-sentry/source-sentry.yaml", "version: 1\nseries:\n  drafts:\n    pattern: 'v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n");
		repo.write("v1.md", "# Draft\n");
		repo.write("a.txt", "one\n");
		repo.write("b.txt", "two\n");
		repo.git(&["add", "--all"]);
		let retained = repo.path("b.txt");
		save_before_commit_check(move || fs::write(retained, "new\n").unwrap());

		let matches = Cli::definition()
			.try_get_matches_from([
				"source-sentry",
				"untrack",
				"v1.md",
				"--source",
				"a.txt",
				"--yes",
			])
			.unwrap();
		let Command::Untrack(args) = Cli::from_matches(&matches).unwrap().command
		else {
			panic!("expected untrack")
		};
		let error = run(&repo.workspace(), &args, Printer::new(true)).unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(
			error.message.contains("series completion inputs for v1.md"),
			"{}",
			error.message
		);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert_eq!(
			fs::read_to_string(repo.path("source-sentry.lock")).unwrap(),
			lock
		);
	}
}
