//! `attest`: record that a document was reviewed against its sources.

use std::fmt::Write as _;

use source_sentry_core::model::{DocumentId, RepoPath, SourceGlob};
use source_sentry_core::mutate::{
	AttestRequest, AttestSummary, Expectation, Planned, attest,
};
use source_sentry_core::ports::{BackendError, Canonical, Snapshot};

use super::apply::{
	apply_checked, confirm_and_apply_with, recheck_completion, recheck_load,
	recheck_mutation, same_plan,
};
use crate::cli::AttestArgs;
use crate::commands::load;
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

#[cfg(test)]
mod tests;

/// Runs `attest` on the working tree. Without `--expect`, the current state
/// is recorded, and the summary reports what was bound. The
/// review is dated when `attest` runs, and cannot be backdated.
///
/// # Errors
///
/// The refusals of the planner and of confirmation; see
/// [`crate::exit`].
pub(super) fn run(
	workspace: &Workspace,
	args: &AttestArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (configs, inventory) = load(workspace, &snapshot)?;
	let document = workspace.document(&args.document)?;
	let request = AttestRequest {
		selection: workspace.selection(&inventory, &document, &args.sources)?,
		document,
		expectations: if args.expectations.is_empty() {
			None
		} else {
			Some(
				args
					.expectations
					.iter()
					.map(|argument| workspace.expectation(argument))
					.collect::<Result<_, _>>()?,
			)
		},
		reviewer: super::person(workspace, args.reviewer.as_deref())?,
		at: super::now(),
		reread: args.reread,
	};
	let planned = attest(&snapshot, &inventory, &request)
		.map_err(|error| Failure::mutate(workspace, &error))?;
	let summary = summary(
		workspace,
		&planned.summary,
		!args.expectations.is_empty(),
		&configs.time_zone().value,
	);
	confirm_and_apply_with(
		workspace,
		&planned.plan,
		&summary,
		args.confirm,
		printer,
		|| apply_approved(workspace, &inventory.project, &request, &planned),
	)
}

/// Rechecks the approved selection and living-series completion before
/// applying the original write plan.
fn apply_approved(
	workspace: &Workspace,
	project: &RepoPath,
	request: &AttestRequest,
	planned: &Planned<AttestSummary>,
) -> Result<(), Failure> {
	if !planned.summary.sources.is_empty()
		|| planned.summary.completion_check.is_some()
	{
		let snapshot = workspace
			.repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		if !planned.summary.sources.is_empty()
			&& !sources_still_match(&snapshot, project, &planned.summary)
				.map_err(|error| Failure::backend_in(workspace, &error))?
		{
			return Err(Failure::new(
				exit::REFUSED,
				"A selected source changed after the plan was shown. Nothing was \
				 written. Run `attest` again for a fresh preview",
			));
		}
		if let Some(check) = &planned.summary.completion_check {
			recheck_completion(workspace, &snapshot, check, "attest")?;
		}
	}
	apply_checked(workspace, &planned.plan, |fresh| {
		let (_, inventory) = load(workspace, fresh).map_err(recheck_load)?;
		let fresh = attest(fresh, &inventory, request)
			.map_err(|error| recheck_mutation(workspace, &error))?;
		same_plan(planned, &fresh, || {
			let document = workspace.display_document(&request.document);
			if let Some(source) = planned
				.summary
				.sources
				.iter()
				.find(|source| !fresh.summary.sources.contains(source))
			{
				format!("source `{}` of {document} changed", source.declared)
			} else if planned.summary.completion_check
				!= fresh.summary.completion_check
			{
				format!("the series completion inputs for {document} changed")
			} else {
				format!("the declaration or source selection for {document} changed")
			}
		})
	})
}

/// Checks the same patterns and OIDs the plan bound against a fresh
/// snapshot. Membership is compared per pattern, including empty ones.
fn sources_still_match(
	snapshot: &impl Snapshot,
	project: &RepoPath,
	summary: &AttestSummary,
) -> Result<bool, BackendError> {
	let tracked = snapshot.paths()?;
	let document = match &summary.document {
		DocumentId::Local(path) => Some(path),
		DocumentId::Remote(_) => None,
	};
	for source in summary.sources.iter().filter(|source| source.pattern) {
		let Ok(glob) =
			SourceGlob::compile_project(project, document, &source.declared)
		else {
			return Ok(false);
		};
		let members = source
			.entries
			.iter()
			.filter(|entry| entry.recorded.is_some())
			.map(|entry| &entry.path);
		if !tracked
			.iter()
			.filter(|path| glob.is_match(path))
			.eq(members)
		{
			return Ok(false);
		}
	}

	// A former member's absence is about its pattern, above. Hash each
	// present file once even when it belongs to several selected sources.
	let (paths, expected): (Vec<_>, Vec<_>) = summary
		.expectations
		.iter()
		.filter_map(|expectation| match expectation {
			Expectation::Present { path, oid } => {
				Some((path.clone(), Canonical::Oid(oid.clone())))
			}
			Expectation::Absent { .. } => None,
		})
		.unzip();
	if paths
		.iter()
		.any(|path| tracked.binary_search(path).is_err())
	{
		return Ok(false);
	}
	Ok(paths.is_empty() || snapshot.canonical_oids(&paths)? == expected)
}

/// What the attestation records.
fn summary(
	workspace: &Workspace,
	summary: &AttestSummary,
	expected: bool,
	zone: &str,
) -> String {
	let mut text = format!(
		"Attest {} ({})\n",
		output::bold(&workspace.display_document(&summary.document)),
		crate::workspace::location(workspace, &summary.declared_in)
	);
	for source in &summary.sources {
		let kind = if source.pattern { " (pattern)" } else { "" };
		let _ = writeln!(text, "  `{}`{kind}", source.declared);
		for entry in &source.entries {
			let previous = entry
				.previous
				.as_ref()
				.map_or("never attested", describe::short);
			let recorded = entry
				.recorded
				.as_ref()
				.map_or("dropped from the pattern", describe::short);
			let _ = writeln!(
				text,
				"    {}  {previous} → {recorded}",
				workspace.display_path(&entry.path)
			);
		}
	}
	let reviewer = summary
		.review
		.by
		.as_deref()
		.unwrap_or("an unknown reviewer");
	let _ = writeln!(
		text,
		"Reviewed by {reviewer} at {}",
		describe::review_instant(summary.review.at, zone)
	);
	if summary.reread {
		text.push_str("The whole document was reread.\n");
	}
	if summary.completed.is_some() {
		text.push_str("This completes the series entry.\n");
	}
	let verb = if expected {
		"Matches the expectations"
	} else {
		"Binds the current state"
	};
	let _ = writeln!(text, "{verb}:");
	for expectation in &summary.expectations {
		let _ = writeln!(text, "  {}", workspace.display_expectation(expectation));
	}
	text
}
