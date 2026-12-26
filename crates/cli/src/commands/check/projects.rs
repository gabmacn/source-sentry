//! Traverse the selected snapshot once, starting at the project that owns
//! the effective directory. A local error must not hide later projects.

use jiff::Timestamp;
use source_sentry_core::config::{project_of, project_roots};
use source_sentry_core::evaluate::unreadable_project;
use source_sentry_core::policy::{Summary, Threshold};
use source_sentry_core::ports::Snapshot;
use source_sentry_core::report::{AllProjectsReport, Rebase, to_json};

use crate::cli::{CheckArgs, Format};
use crate::describe;
use crate::exit::Failure;
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Evaluate each project with its own configuration, including the
/// implicit root when checking from the repository root. Only opening
/// or listing the snapshot and writing output can fail the whole run.
pub(super) fn run(
	workspace: &Workspace,
	snapshot: &impl Snapshot,
	args: &CheckArgs,
	at: Timestamp,
	printer: Printer,
) -> Result<u8, Failure> {
	let roots = project_roots(
		&snapshot
			.paths()
			.map_err(|error| Failure::backend_in(workspace, &error))?,
	);
	let start = project_of(&roots, &workspace.scope);
	let threshold = Threshold::from(args.fail_on);
	let projects =
		roots
			.iter()
			.filter(|root| root.starts_with(&start))
			.map(|root| {
				super::evaluate_project(workspace, snapshot, root, args, at)
					.unwrap_or_else(|error| {
						// Invalid configs already have a report. Only backend failures
						// reach here, including a missing object in this project's history.
						let evaluation = unreadable_project(
							snapshot.revision(),
							at,
							root,
							&roots,
							error.message,
						);
						(evaluation, None)
					})
			});

	if args.format == Format::Json {
		let mut report = AllProjectsReport::new(
			&start,
			snapshot.revision(),
			at,
			threshold,
			projects.map(|(evaluation, _)| evaluation),
		);
		// Rebase in place to avoid copying every project's subjects.
		report.rebase(&start, &roots);
		super::write_json(to_json(&report))?;
		return Ok(report.exit_code);
	}

	let untracked = super::untracked(workspace, args, printer)?;
	let mut total = Summary::new();
	let mut count = 0;
	for (evaluation, configs) in projects {
		total.include(&evaluation.summary);
		count += 1;
		if printer.is_quiet() {
			super::print_errors(workspace, &evaluation);
			continue;
		}
		let project = workspace.display_path(&evaluation.project);
		printer.print(&output::bold(&format!("Project {project}")));
		let outside = super::outside_files(workspace, configs.as_ref(), &untracked);
		printer.print(&super::render(workspace, &evaluation, threshold, &outside));
		printer.print("");
	}
	printer.print(&format!(
		"{} · {}",
		describe::count(count, "project", "projects"),
		super::summary(&total, threshold)
	));
	Ok(total.exit_code(threshold).code())
}
