//! `seal` and `retire`: records and tombstones.

use std::fmt::Write as _;

use source_sentry_core::evaluate::schedule::TimeZone;
use source_sentry_core::mutate::{
	self, MutateError, RetireRequest, RetireSummary, SealComparisonFailure,
	SealRequest, SealSummary,
};
use source_sentry_git::ApplyError;

use super::apply::{
	confirm_checked, recheck_load, recheck_mutation, same_plan,
};
use crate::cli::RecordArgs;
use crate::commands::load;
use crate::exit::{Failure, canonical_problem};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Runs `seal` on the working tree. `--by` defaults as `--reviewer` does.
///
/// # Errors
///
/// The refusals of the planner and of confirmation; see [`crate::exit`].
pub(super) fn seal(
	workspace: &Workspace,
	args: &RecordArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (configs, inventory) = load(workspace, &snapshot)?;
	let request = SealRequest {
		document: workspace.document(&args.document)?,
		by: super::person(workspace, args.by.as_deref())?,
		at: super::now(),
	};
	let planned = mutate::seal(&snapshot, &inventory, &request)
		.map_err(|error| Failure::mutate_in(workspace, &inventory, &error))?;
	confirm_checked(
		workspace,
		&planned.plan,
		&seal_summary(
			workspace,
			&planned.summary,
			&TimeZone::for_display(&configs.time_zone().value),
		),
		args.confirm,
		printer,
		|fresh| {
			let (_, inventory) = load(workspace, fresh).map_err(recheck_load)?;
			let fresh =
				mutate::seal(fresh, &inventory, &request).map_err(|error| {
					if let MutateError::NotCanonical { path, reason } = error {
						let mut failure = Failure::apply(
							workspace,
							&ApplyError::Unverifiable { path, reason },
						);
						failure
							.message
							.push_str(". Run the command again for a fresh preview");
						failure
					} else {
						recheck_mutation(workspace, &error)
					}
				})?;
			if planned.summary.seal.oid != fresh.summary.seal.oid {
				return Err(Failure::apply(
					workspace,
					&ApplyError::Stale {
						path: planned.summary.document.clone(),
						expected: Some(planned.summary.seal.oid.clone()),
						actual: Some(fresh.summary.seal.oid),
					},
				));
			}
			same_plan(&planned, &fresh, || {
				format!(
					"the record declaration for {} changed",
					workspace.display_path(&planned.summary.document)
				)
			})
		},
	)
}

/// Runs `retire` on the working tree. `--by` defaults as `--reviewer` does.
///
/// # Errors
///
/// The refusals of the planner and of confirmation; see [`crate::exit`].
pub(super) fn retire(
	workspace: &Workspace,
	args: &RecordArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (configs, inventory) = load(workspace, &snapshot)?;
	let request = RetireRequest {
		document: workspace.document(&args.document)?,
		by: super::person(workspace, args.by.as_deref())?,
		at: super::now(),
	};
	let planned = mutate::retire(&snapshot, &inventory, &request)
		.map_err(|error| Failure::mutate(workspace, &error))?;
	confirm_checked(
		workspace,
		&planned.plan,
		&retire_summary(
			workspace,
			&planned.summary,
			&TimeZone::for_display(&configs.time_zone().value),
		),
		args.confirm,
		printer,
		|fresh| {
			let (_, inventory) = load(workspace, fresh).map_err(recheck_load)?;
			let fresh = mutate::retire(fresh, &inventory, &request)
				.map_err(|error| recheck_mutation(workspace, &error))?;
			same_plan(&planned, &fresh, || {
				let document = workspace.display_document(&request.document);
				if planned.summary.broken_seal_oid != fresh.summary.broken_seal_oid
					|| planned.summary.seal_comparison_failure
						!= fresh.summary.seal_comparison_failure
				{
					format!("the seal comparison for {document} changed")
				} else {
					format!("the declaration or tombstones for {document} changed")
				}
			})
		},
	)
}

/// What sealing records, with its instant in `zone`.
fn seal_summary(
	workspace: &Workspace,
	summary: &SealSummary,
	zone: &TimeZone,
) -> String {
	let by = summary.seal.by.as_deref().unwrap_or("an unknown person");
	let mut text = format!(
		"Seal {} in {}\n",
		output::bold(&workspace.display_path(&summary.document)),
		workspace.display_path(&summary.lockfile)
	);
	let _ = writeln!(
		text,
		"  oid {}, by {by} at {}",
		summary.seal.oid,
		zone.display_instant(summary.seal.at)
	);
	text.push_str(
		"A sealed record must never change, and its sources are frozen.\n",
	);
	text
}

/// What retiring records, with its instant in `zone`.
fn retire_summary(
	workspace: &Workspace,
	summary: &RetireSummary,
	zone: &TimeZone,
) -> String {
	let review = &summary.tombstone.retired;
	let by = review.by.as_deref().unwrap_or("an unknown person");
	let mut text = format!(
		"Retire {}: its entry in {} becomes a tombstone\n",
		output::bold(&workspace.display_document(&summary.document)),
		workspace.display_path(&summary.lockfile)
	);
	let _ = writeln!(text, "  by {by} at {}", zone.display_instant(review.at));
	if let Some(seal) = &summary.tombstone.seal {
		if let Some(failure) = &summary.seal_comparison_failure {
			let reason = match failure {
				SealComparisonFailure::Missing => "the record is missing".to_owned(),
				SealComparisonFailure::Refused { path, reason } => {
					canonical_problem(workspace, path, reason)
				}
				SealComparisonFailure::Backend(reason) => reason.clone(),
			};
			let _ = writeln!(
				text,
				"  Could not compare the record with its seal {}: {reason}",
				seal.oid
			);
		} else {
			let _ = writeln!(text, "  keeps the seal {}", seal.oid);
			if let Some(actual) = &summary.broken_seal_oid {
				let _ = writeln!(
					text,
					"  Broken seal: sealed at {}, current oid is {actual}.",
					seal.oid
				);
			}
		}
	}
	text.push_str(
		"The document itself is not touched; deleting it is a separate change.\n",
	);
	text
}

#[cfg(test)]
mod tests {
	use std::fs;

	use clap::Parser as _;

	use super::*;
	use crate::cli::{Cli, Command};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};
	use crate::exit;

	fn run_record(repo: &Repo, command: &str) -> Result<u8, Failure> {
		let cli = Cli::parse_from(["source-sentry", command, "record.md", "--yes"]);
		let workspace = repo.workspace();
		let printer = Printer::new(true);
		match cli.command {
			Command::Seal(args) => seal(&workspace, &args, printer),
			Command::Retire(args) => retire(&workspace, &args, printer),
			_ => panic!("expected a record command"),
		}
	}

	#[test]
	fn sealing_refuses_a_new_competing_declaration() {
		let repo = Repo::new();
		let lock = r#"{"schema":1,"documents":{"record.md":{}},"retired":{}}"#;
		repo.write("record.md", "# Record\n");
		repo.write("source-sentry.lock", lock);
		repo.git(&["add", "--all"]);
		let record = repo.path("record.md");
		save_before_commit_check(move || {
			fs::write(record, "---\nsource-sentry: {}\n---\n# Record\n").unwrap();
		});

		let error = run_record(&repo, "seal").unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(error.message.contains("record.md"), "{}", error.message);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert_eq!(
			fs::read_to_string(repo.path("source-sentry.lock")).unwrap(),
			lock
		);
	}

	#[test]
	fn retiring_refuses_when_the_approved_seal_comparison_changes() {
		let repo = Repo::new();
		repo.write("record.md", "# Record\n");
		repo.write(
			"source-sentry.lock",
			r#"{"schema":1,"documents":{"record.md":{}},"retired":{}}"#,
		);
		repo.git(&["add", "--all"]);
		assert_eq!(run_record(&repo, "seal").unwrap(), exit::SUCCESS);
		let lock = fs::read_to_string(repo.path("source-sentry.lock")).unwrap();
		let record = repo.path("record.md");
		save_before_commit_check(move || {
			fs::write(record, "# A correction\n").unwrap();
		});

		let error = run_record(&repo, "retire").unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(
			error
				.message
				.contains("seal comparison for record.md changed"),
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
