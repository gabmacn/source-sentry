//! Printing a plan, confirming it and applying it.
//!
//! A command that changes files prints its plan first. On a terminal it then
//! asks; `--yes` skips the question, and `--dry-run` prints the plan only.
//! Without a terminal and without `--yes`, it refuses, so CI never changes
//! files silently.

use std::fmt::{Display, Write as _};
use std::io::{self, BufRead as _, IsTerminal as _};

use source_sentry_core::mutate::{CompletionCheck, MutateError, Planned};
use source_sentry_core::ports::{Precondition, RepoPath, Snapshot, WritePlan};
use source_sentry_git::{ApplyError, CheckedApplyError, WorkingTreeSnapshot};

use crate::cli::ConfirmArgs;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Prints `summary` and the files `plan` touches, confirms, and applies the
/// plan through the backend, all or nothing.
///
/// Returns 0 when the plan was applied, was empty, or `--dry-run` was
/// given, and 1 when the user declined. Under `--quiet`, an explicit
/// dry run still prints to stdout, and a plan with a question goes to stderr.
/// A plan with a question also goes to stderr when only stdout is redirected.
///
/// # Errors
///
/// Exit 1 without a terminal and without `--yes`, and 4 when the plan
/// cannot be applied, the plan or question cannot be shown, or the answer
/// cannot be read.
pub(super) fn confirm_and_apply(
	workspace: &Workspace,
	plan: &WritePlan,
	summary: &str,
	confirm: ConfirmArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	confirm_and_apply_with(workspace, plan, summary, confirm, printer, || {
		workspace
			.repository
			.apply(plan)
			.map_err(|error| Failure::apply(workspace, &error))
	})
}

/// Confirms a plan and validates its command-specific inputs before commit.
pub(super) fn confirm_checked(
	workspace: &Workspace,
	plan: &WritePlan,
	summary: &str,
	confirm: ConfirmArgs,
	printer: Printer,
	check: impl FnOnce(&WorkingTreeSnapshot<'_>) -> Result<(), Failure>,
) -> Result<u8, Failure> {
	confirm_and_apply_with(workspace, plan, summary, confirm, printer, || {
		apply_checked(workspace, plan, check)
	})
}

/// Applies the approved plan, preserving the validator's failure.
pub(super) fn apply_checked(
	workspace: &Workspace,
	plan: &WritePlan,
	check: impl FnOnce(&WorkingTreeSnapshot<'_>) -> Result<(), Failure>,
) -> Result<(), Failure> {
	checked_write(workspace, plan, check).map_err(|error| match error {
		CheckedApplyError::Apply(error) => Failure::apply(workspace, &error),
		CheckedApplyError::Check(error) => error,
	})
}

/// Runs a checked write for a caller that handles stale input itself.
pub(super) fn checked_write<E>(
	workspace: &Workspace,
	plan: &WritePlan,
	check: impl FnOnce(&WorkingTreeSnapshot<'_>) -> Result<(), E>,
) -> Result<(), CheckedApplyError<E>> {
	workspace.repository.apply_checked(plan, |snapshot| {
		#[cfg(test)]
		tests::before_commit_check();
		check(snapshot)
	})
}

/// Reports the input that invalidated a plan after its context was shown.
pub(super) fn stale_decision(changed: impl Display) -> Failure {
	Failure::new(
		exit::OPERATIONAL,
		format!(
			"the approved plan is stale: {changed}\n\
			 Nothing was changed. Run the command again for a fresh preview"
		),
	)
}

/// A configuration failure during validation invalidates the preview.
pub(super) fn recheck_load(error: Failure) -> Failure {
	if error.code == exit::CONFIGURATION {
		stale_decision(error.message)
	} else {
		error
	}
}

/// A refusal on a fresh snapshot invalidates the preview. Preserve errors
/// from an unavailable backend, which may prevent making that comparison.
pub(super) fn recheck_mutation(
	workspace: &Workspace,
	error: &MutateError,
) -> Failure {
	let failure = Failure::mutate(workspace, error);
	if matches!(error, MutateError::Backend(_)) {
		failure
	} else {
		stale_decision(failure.message)
	}
}

/// Validates a replay that produced the same writes and preview decisions.
pub(super) fn same_plan<T: PartialEq>(
	approved: &Planned<T>,
	fresh: &Planned<T>,
	changed: impl FnOnce() -> String,
) -> Result<(), Failure> {
	if approved == fresh {
		Ok(())
	} else {
		Err(stale_decision(changed()))
	}
}

/// Shows the plan and calls `apply` only when a nonempty plan is approved.
///
/// # Errors
///
/// Returns failures from preview, confirmation or `apply`.
pub(super) fn confirm_and_apply_with(
	workspace: &Workspace,
	plan: &WritePlan,
	summary: &str,
	confirm: ConfirmArgs,
	printer: Printer,
	apply: impl FnOnce() -> Result<(), Failure>,
) -> Result<u8, Failure> {
	let mut text = summary.trim_end().to_owned();
	if plan.writes.is_empty() && plan.deletes.is_empty() {
		text.push_str("\n\nNothing to change.");
		if confirm.dry_run {
			output::data(&text);
		} else {
			printer.print(&text);
		}
		return Ok(exit::SUCCESS);
	}
	let marked = workspace
		.repository
		.files_to_mark(plan)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	text.push_str("\n\n");
	text.push_str(&files(workspace, plan, &marked, confirm.dry_run));
	if confirm.dry_run {
		preview_notes(workspace, plan, &mut text);
		text.push_str("\n\nDry run: nothing was written.");
		output::data(&text);
		return Ok(exit::SUCCESS);
	}
	if confirm.yes {
		printer.print(&text);
		output::flush_out()?;
	} else {
		if !io::stdin().is_terminal() {
			printer.print(&text);
			return Err(Failure::new(
				exit::NOT_CONFIRMED,
				"no terminal to confirm on, so nothing was changed; pass --yes to \
				 apply, or --dry-run to preview",
			));
		}
		// The question is never asked blind, so the plan is also shown on
		// standard error, with the question, when standard output does not
		// show it to the person who answers.
		printer.print(&text);
		output::flush_out()?;
		if plan_joins_question(
			printer,
			io::stdout().is_terminal(),
			io::stderr().is_terminal(),
		) {
			write_confirmation(anstream::stderr(), format_args!("{text}\n"))?;
		}
		if !ask("Apply these changes? [y/N] ")? {
			printer.note("Nothing was changed.");
			return Ok(exit::NOT_CONFIRMED);
		}
	}
	apply()?;
	printer.print(&applied(workspace, plan, &marked));
	Ok(exit::SUCCESS)
}

/// Whether the plan is shown on standard error with the question: always
/// under `--quiet`, which keeps it off standard output, and otherwise when
/// standard output is redirected and the question alone would appear on the
/// terminal. With both streams redirected, the plan stays where standard
/// output goes, so that a file or pipe that receives both holds it once.
fn plan_joins_question(
	printer: Printer,
	stdout_is_terminal: bool,
	stderr_is_terminal: bool,
) -> bool {
	printer.is_quiet() || (!stdout_is_terminal && stderr_is_terminal)
}

/// Checks whether the approved living-series completion decision still
/// holds, using the fresh snapshot's source membership and contents.
/// # Errors
/// Exit 2 asks for a new preview when completion or its inputs changed.
/// Loading or reading the repository can also fail.
pub(super) fn recheck_completion(
	workspace: &Workspace,
	snapshot: &impl Snapshot,
	check: &CompletionCheck,
	command: &str,
) -> Result<(), Failure> {
	let (_, inventory) = super::load(workspace, snapshot)?;
	if !check
		.still_matches(snapshot, &inventory)
		.map_err(|error| Failure::mutate(workspace, &error))?
	{
		return Err(Failure::new(
			exit::REFUSED,
			format!(
				"The inputs for series completion changed after the plan was shown. \
				 Nothing was written. Run `{command}` again for a fresh preview"
			),
		));
	}
	Ok(())
}

/// The files a plan writes, creates and deletes. `marked` holds the created
/// files that will be marked intent-to-add; a tracked file that was deleted
/// from the working tree is created again without a mark.
fn files(
	workspace: &Workspace,
	plan: &WritePlan,
	marked: &[RepoPath],
	preview: bool,
) -> String {
	let mut lines = Vec::new();
	for write in &plan.writes {
		let verb = match write.precondition {
			Precondition::Present { .. } => "write ",
			Precondition::Absent => "create",
		};
		lines.push(format!("  {verb}  {}", workspace.display_path(&write.path)));
	}
	for delete in &plan.deletes {
		lines.push(format!(
			"  delete  {}",
			workspace.display_path(&delete.path)
		));
	}
	let mut text = format!("Files:\n{}", lines.join("\n"));
	if !marked.is_empty() {
		let created = plan
			.writes
			.iter()
			.filter(|write| write.precondition == Precondition::Absent)
			.count();
		let subject = if marked.len() == created {
			"Created files"
		} else {
			"Created files that git does not track yet"
		};
		let verb = if preview { "would" } else { "will" };
		let _ = write!(text, "\n{subject} {verb} be marked intent-to-add");
		text.push_str(
			": git records their \
			 paths, and you stage their contents as usual.",
		);
	}
	text
}

/// Adds advisory findings about what Git could record at preview time.
fn preview_notes(workspace: &Workspace, plan: &WritePlan, text: &mut String) {
	let blockers = match workspace.repository.preview_blockers(plan) {
		Ok(blockers) => blockers,
		Err(error) => vec![error],
	};
	for blocker in blockers {
		match blocker {
			ApplyError::Unwritable { path, reason } => {
				let _ = write!(
					text,
					"\n\nPreview note: cannot currently change {}: {reason}.",
					workspace.display_path(&path)
				);
			}
			error => {
				let _ = write!(
					text,
					"\n\nPreview note: could not check Git blockers: {error}."
				);
			}
		}
	}
}

/// What was done. The files in `marked` are marked intent-to-add, so the
/// next snapshot sees them, but their contents are not staged.
fn applied(
	workspace: &Workspace,
	plan: &WritePlan,
	marked: &[RepoPath],
) -> String {
	let count = plan.writes.len() + plan.deletes.len();
	let mut text = format!(
		"Applied: {} changed.",
		crate::describe::count(count, "file", "files")
	);
	let created: Vec<_> = marked.iter().collect();
	if !created.is_empty() {
		let _ = write!(
			text,
			"\nThe new files are marked intent-to-add. Stage them with the rest \
			 of your change:\n  {}",
			workspace.git_add(&created)
		);
	}
	text
}

/// Asks `question` on standard error and reads the answer from standard
/// input: `y` or `yes`, in any case, confirms.
fn ask(question: &str) -> Result<bool, Failure> {
	write_confirmation(anstream::stderr(), format_args!("{question}"))?;

	let mut answer = String::new();
	io::stdin().lock().read_line(&mut answer).map_err(|error| {
		Failure::new(
			exit::OPERATIONAL,
			format!("cannot read the answer: {error}"),
		)
	})?;
	let answer = answer.trim();
	Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

/// Writes and flushes the plan or question sent to standard error before
/// reading an answer.
fn write_confirmation(
	mut stderr: impl io::Write,
	text: std::fmt::Arguments<'_>,
) -> Result<(), Failure> {
	stderr
		.write_fmt(text)
		.and_then(|()| stderr.flush())
		.map_err(|error| {
			Failure::new(
				exit::OPERATIONAL,
				format!("could not write the confirmation to standard error: {error}"),
			)
		})
}

#[cfg(test)]
pub(super) mod tests;
