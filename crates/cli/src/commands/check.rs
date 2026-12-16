//! `check`: evaluate a snapshot and exit with the gate's code.

use std::fmt::Write as _;

use source_sentry_core::claims::{
	Diagnostic, DiagnosticKind, Outside, discover,
	outside_the_index_with_declarations,
};
use source_sentry_core::config::{ConfigSet, LoadError};
use source_sentry_core::evaluate::{
	DocumentState, Evaluation, SubjectKind, Timing, check, unloadable,
};
use source_sentry_core::model::{DocumentId, Outcome, RepoPath};
use source_sentry_core::policy::{ErrorKind, Threshold};
use source_sentry_core::ports::{BackendErrorKind, Snapshot};
use source_sentry_core::report::{CheckReport, to_project_json};

use crate::cli::{CheckArgs, EvaluationArgs, Format};
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Runs `check`. The exit code is the evaluation's under `--fail-on`.
/// `--no-cache` changes nothing yet, because no cache exists.
///
/// # Errors
///
/// Exit 3 when the configs cannot load, and 4 when the repository cannot be
/// read or the evaluation cannot run.
pub(super) fn run(
	workspace: &Workspace,
	args: &CheckArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	// A JSON report is written even when the configs cannot load.
	let invalid = if args.format == Format::Json {
		InvalidConfig::JsonReport
	} else {
		InvalidConfig::HumanReport
	};
	let (evaluation, configs) =
		evaluate_with_configs(workspace, &args.evaluation, invalid)?;
	let threshold = Threshold::from(args.fail_on);
	match args.format {
		Format::Json => {
			let report = CheckReport::new(&evaluation, threshold);
			let json =
				to_project_json(&report, &evaluation.project, &evaluation.projects)
					.map_err(|error| {
						Failure::new(
							exit::OPERATIONAL,
							format!("cannot write the report: {error}"),
						)
					})?;
			output::data(&json);
		}
		Format::Human if printer.is_quiet() => {
			let fatal = evaluation
				.diagnostics
				.iter()
				.filter(|diagnostic| diagnostic.severity().is_fatal());
			for line in diagnostic_lines(workspace, fatal) {
				output::write_err(&line);
			}
		}
		Format::Human => {
			// Only the working tree has files outside the index.
			let outside = match &configs {
				Some(configs) if args.evaluation.rev.is_none() => {
					let untracked = workspace
						.repository
						.untracked_files()
						.map_err(|error| Failure::backend_in(workspace, &error))?;
					outside_the_index_with_declarations(&untracked, configs, |path| {
						workspace.repository.read_working_file(path).ok().flatten()
					})
				}
				_ => Vec::new(),
			};
			printer.print(&render(workspace, &evaluation, threshold, &outside));
			if let Some(configs) = &configs {
				if args.evaluation.rev.is_none()
					&& evaluation.subjects.is_empty()
					&& evaluation.diagnostics.is_empty()
					&& configs.roots().is_empty()
				{
					printer.print(&format!(
						"note  No tracked documents or documentation roots in this project. \
						 Run `{} init` to see how to start tracking documents.",
						workspace.command_prefix()
					));
				}
				let nested: Vec<_> = configs
					.projects()
					.iter()
					.filter(|root| {
						*root != configs.project() && root.starts_with(configs.project())
					})
					.map(|root| workspace.display_path(root))
					.collect();
				if !nested.is_empty() {
					printer.print(&format!(
						"note  Nested projects not checked: {}. Check each separately.",
						nested.join(", ")
					));
				}
			}
		}
	}
	Ok(evaluation.exit_code(threshold).code())
}

/// How the command presents configuration errors.
#[derive(Clone, Copy)]
enum InvalidConfig {
	/// Include load errors in the JSON report.
	JsonReport,
	/// Print load errors directly. Evaluate what can be reported independently
	/// of an invalid time zone.
	HumanReport,
}

/// Evaluates the snapshot that `args` selects, also returning any configs
/// it loaded.
fn evaluate_with_configs(
	workspace: &Workspace,
	args: &EvaluationArgs,
	invalid: InvalidConfig,
) -> Result<(Evaluation, Option<ConfigSet>), Failure> {
	let at = args.at.unwrap_or_else(super::now);
	let repository = &workspace.repository;
	if let Some(revision) = &args.rev {
		let snapshot = repository
			.commit_snapshot(revision)
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		evaluate_snapshot(workspace, &snapshot, at, &args.context, invalid)
	} else {
		let snapshot = repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		evaluate_snapshot(workspace, &snapshot, at, &args.context, invalid)
	}
}

fn evaluate_snapshot<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	at: jiff::Timestamp,
	context: &str,
	invalid: InvalidConfig,
) -> Result<(Evaluation, Option<ConfigSet>), Failure> {
	let loaded = ConfigSet::load_for_check(snapshot, &workspace.scope);
	let configs = match loaded {
		Ok(configs) => configs,
		Err(LoadError::Invalid(errors))
			if matches!(invalid, InvalidConfig::JsonReport) =>
		{
			let mut evaluation = unloadable(snapshot.revision(), at, &errors);
			evaluation.projects = source_sentry_core::config::project_roots(
				&snapshot
					.paths()
					.map_err(|error| Failure::backend_in(workspace, &error))?,
			);
			evaluation.project = source_sentry_core::config::project_of(
				&evaluation.projects,
				&workspace.scope,
			);
			return Ok((evaluation, None));
		}
		Err(error) => return Err(Failure::load(workspace, &error)),
	};
	let evaluation = evaluate_loaded(workspace, snapshot, &configs, at, context)?;
	Ok((evaluation, Some(configs)))
}

/// Evaluates the loaded project under `context`, with discovery hints for
/// the CLI. The caller decides how to present configuration errors.
///
/// # Errors
///
/// Exit 4 when the inventory or evaluation cannot be read.
pub(super) fn evaluate_loaded<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	configs: &ConfigSet,
	at: jiff::Timestamp,
	context: &str,
) -> Result<Evaluation, Failure> {
	let inventory = discover(snapshot, configs)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let mut evaluation = check(
		snapshot,
		&workspace.repository,
		configs,
		&inventory,
		at,
		Some(context),
	)
	.map_err(|error| {
		let mut failure = Failure::backend_in(workspace, &error);
		if error.kind == BackendErrorKind::MissingObject {
			failure.message.push_str(concat!(
				". Fetch the full history with `git fetch --unshallow` in a ",
				"shallow clone, set `fetch-depth: 0` in CI, or make a fresh ",
				"full clone; `check` never fetches",
			));
		}
		failure
	})?;
	add_hints(workspace, configs, &mut evaluation);
	Ok(evaluation)
}

/// The human report, as `docs/cli.md` sketches it: the header, every subject
/// that did not pass with its reasons, the diagnostics, and the summary.
///
/// A document's own diagnostics, such as a missing source, are shown under
/// it, and it is listed for them even when it passes, so that a passing
/// line never hides an error about the same document.
pub(super) fn render(
	workspace: &Workspace,
	evaluation: &Evaluation,
	threshold: Threshold,
	outside: &[(RepoPath, Outside)],
) -> String {
	let mut text = describe::header(evaluation);
	text.push('\n');

	let mut shown = vec![false; evaluation.diagnostics.len()];
	let mut listed = Vec::new();
	for subject in &evaluation.subjects {
		let outcome = subject.outcome();
		let mut own = Vec::new();
		if let SubjectKind::Document(document) = &subject.kind {
			for (index, diagnostic) in evaluation.diagnostics.iter().enumerate() {
				if !shown[index]
					&& diagnostic.document.as_ref() == Some(&document.document)
				{
					shown[index] = true;
					own.push(diagnostic);
				}
			}
		}
		let reread =
			outcome.and_then(|_| describe::reread_hint(workspace, subject));
		if !own.is_empty()
			|| (subject.document().is_some() && subject.facts.is_empty())
			|| outcome.is_some_and(|outcome| outcome != Outcome::Pass)
			|| reread.is_some()
			|| (outcome.is_some()
				&& matches!(&subject.kind, SubjectKind::Unclaimed(file) if file.inherit_from.is_some()))
		{
			listed.push((subject, outcome, own, reread));
		}
	}
	// The most severe first; the evaluation's order within each outcome.
	listed.sort_by_key(|(_, outcome, _, _)| std::cmp::Reverse(*outcome));
	let names: Vec<String> = listed
		.iter()
		.map(|(subject, _, _, _)| describe::subject_name(workspace, subject))
		.collect();
	let width = names
		.iter()
		.map(|name| output::columns(name))
		.max()
		.unwrap_or(0)
		.min(40);
	if !listed.is_empty() {
		text.push('\n');
	}
	let upstreams = describe::Upstreams::new(evaluation);
	let mut unknown = false;
	for ((subject, outcome, own, reread), name) in listed.iter().zip(&names) {
		// An unjudged document can have unknown clocks but no facts.
		unknown |= subject.document().is_some_and(|doc| {
			matches!(&doc.state, DocumentState::Live(live)
				if live.sources.iter().any(|source| source.timing == Timing::Unknown))
		});
		let label = outcome.map_or_else(String::new, |outcome| {
			format!("{}  ", output::outcome_label(outcome))
		});
		let _ = writeln!(
			text,
			"{label}{}  {}",
			output::pad(&output::bold(name), name, width),
			describe::facts(subject, evaluation.at)
		);
		let details = describe::changes(workspace, &upstreams, subject)
			.into_iter()
			.chain(describe::deciding_rules(workspace, evaluation, subject));
		for detail in details {
			let _ = writeln!(text, "      {}", output::dim(&detail));
		}
		let hints = describe::inheritance_hint(workspace, subject)
			.into_iter()
			.chain(reread.iter().cloned());
		for hint in hints {
			let _ = writeln!(text, "      {hint}");
		}
		for line in diagnostic_lines(workspace, own.iter().copied()) {
			let _ = writeln!(text, "      {line}");
		}
	}

	if unknown {
		let _ = writeln!(
			text,
			"\n{}  {}\n      `explain` lists every source and its versions.",
			output::severity("note", false),
			describe::UNKNOWN_TIMING
		);
	}

	remaining_diagnostics(workspace, &mut text, evaluation, &shown);
	if !outside.is_empty() {
		text.push('\n');
		text.push_str(&outside_note(workspace, outside));
	}

	text.push('\n');
	text.push_str(&summary(evaluation, threshold));
	text
}

/// Append diagnostics that did not appear under a document.
fn remaining_diagnostics(
	workspace: &Workspace,
	text: &mut String,
	evaluation: &Evaluation,
	shown: &[bool],
) {
	let rest = evaluation
		.diagnostics
		.iter()
		.zip(shown)
		.filter(|(_, shown)| !**shown)
		.map(|(diagnostic, _)| diagnostic);
	let lines = diagnostic_lines(workspace, rest);
	if !lines.is_empty() {
		text.push('\n');
		for line in lines {
			let _ = writeln!(text, "{line}");
		}
	}
}

/// The most files the note on files outside the index names.
const OUTSIDE_SHOWN: usize = 10;

/// The note on files that would count but that git does not track, which
/// `check` therefore leaves out. It never changes the exit code.
fn outside_note(
	workspace: &Workspace,
	outside: &[(RepoPath, Outside)],
) -> String {
	let mut text = format!(
		"{}  {} outside git's index, so this check leaves {} out; `git add` {} \
		 to include {}:\n",
		output::severity("note", false),
		describe::count(
			outside.len(),
			"file would count but is",
			"files would count but are"
		),
		if outside.len() == 1 { "it" } else { "them" },
		if outside.len() == 1 { "it" } else { "them" },
		if outside.len() == 1 { "it" } else { "them" },
	);
	for (path, kind) in outside.iter().take(OUTSIDE_SHOWN) {
		let what = match kind {
			Outside::Own => "Source Sentry's own file",
			Outside::Document => "a document",
		};
		let _ = writeln!(
			text,
			"      {}  {}",
			workspace.display_path(path),
			output::dim(what)
		);
	}
	if outside.len() > OUTSIDE_SHOWN {
		let _ = writeln!(text, "      and {} more", outside.len() - OUTSIDE_SHOWN);
	}
	text
}

/// The lines of `diagnostics`, each printed once: diagnostics that point at
/// the same place with the same message, such as two authority failures
/// that lead to the same advice, share one line. The summary still counts
/// each of them.
pub(crate) fn diagnostic_lines<'a>(
	workspace: &Workspace,
	diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
) -> Vec<String> {
	super::unique(
		diagnostics
			.into_iter()
			.map(|diagnostic| diagnostic_line(workspace, diagnostic)),
	)
}

/// One diagnostic: its severity, its code, where it points and its message.
fn diagnostic_line(workspace: &Workspace, diagnostic: &Diagnostic) -> String {
	format!(
		"{}  {}  {}",
		diagnostic_head(diagnostic),
		crate::workspace::location(workspace, &diagnostic.location),
		diagnostic.message
	)
}

/// The start of a diagnostic's line: its severity, then its code.
pub(super) fn diagnostic_head(diagnostic: &Diagnostic) -> String {
	let severity = diagnostic.severity();
	format!(
		"{}  {}",
		output::severity(severity.name(), severity.is_fatal()),
		diagnostic.kind.code()
	)
}

/// The last line: `1 failing · 1 warning · 1 notice · 9 passing · exit 2`.
fn summary(evaluation: &Evaluation, threshold: Threshold) -> String {
	let counts = &evaluation.summary;
	let mut parts = Vec::new();
	for (outcome, singular, plural) in [
		(Outcome::Fail, "failing", "failing"),
		(Outcome::Warn, "warning", "warnings"),
		(Outcome::Notice, "notice", "notices"),
	] {
		let count = counts.outcomes(outcome);
		if count > 0 {
			parts.push(describe::count(count, singular, plural));
		}
	}
	parts.push(describe::count(
		counts.outcomes(Outcome::Pass),
		"passing",
		"passing",
	));
	for (kind, singular, plural) in [
		(
			ErrorKind::Configuration,
			"configuration error",
			"configuration errors",
		),
		(ErrorKind::Integrity, "integrity error", "integrity errors"),
		(
			ErrorKind::Operational,
			"operational error",
			"operational errors",
		),
	] {
		let count = counts.errors(kind);
		if count > 0 {
			parts.push(describe::count(count, singular, plural));
		}
	}
	parts.push(format!("exit {}", evaluation.exit_code(threshold).code()));
	parts.join(" · ")
}

/// Makes recovery commands relative to the effective directory and preserves `-C`.
fn add_hints(
	workspace: &Workspace,
	configs: &ConfigSet,
	evaluation: &mut Evaluation,
) {
	for diagnostic in &mut evaluation.diagnostics {
		if matches!(
			diagnostic.kind,
			DiagnosticKind::CrlfInIndex | DiagnosticKind::CrlfInUnmergedIndex
		) {
			let path = &diagnostic.location.file;
			let stage = (diagnostic.kind == DiagnosticKind::CrlfInUnmergedIndex)
				.then(|| workspace.git_stage_resolution(path));
			diagnostic.message = Diagnostic::crlf_in_index_message(
				&workspace.display_path(path),
				stage.as_deref(),
				&workspace.git_renormalize(path),
			);
		}

		let Some(DocumentId::Local(path)) = &diagnostic.document else {
			continue;
		};
		let argument = workspace.document_argument(path);
		if diagnostic.kind == DiagnosticKind::MissingDocument {
			let _ = write!(
				diagnostic.message,
				". If it was renamed, run `{} rename {} <new>` after moving the file with `git mv`",
				workspace.command_prefix(),
				crate::quote::shell_word(&argument)
			);
		} else if diagnostic.kind == DiagnosticKind::OutsideAuthority
			&& diagnostic
				.location
				.field
				.as_deref()
				.is_some_and(|field| field.starts_with("documents["))
		{
			let project =
				source_sentry_core::config::project_of(configs.projects(), path);
			if source_sentry_core::config::project_of(
				configs.projects(),
				&diagnostic.location.file,
			) == project
			{
				continue;
			}
			let from = diagnostic.location.file.parent().unwrap_or(RepoPath::ROOT);
			// Both authority checks record the nearest lockfile when they find
			// one. A move across projects can only use one in the destination.
			let to = diagnostic
				.related
				.iter()
				.filter_map(|location| location.file.parent())
				.find(|directory| directory.starts_with(&project))
				.unwrap_or(project);

			diagnostic.message = format!(
				"`{}` is declared outside its project. Run `{} track {} --from {} --to {}` to move the declaration into its project",
				workspace.display_path(path),
				workspace.command_prefix(),
				crate::quote::shell_word(&argument),
				crate::quote::shell_word(&format!(
					"lockfile:{}",
					workspace.display_path(&from)
				)),
				crate::quote::shell_word(&format!(
					"lockfile:{}",
					workspace.display_path(&to)
				))
			);
		}
	}
}
