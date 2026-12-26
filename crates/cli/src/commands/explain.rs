//! `explain`: one subject in full: its effective
//! settings and where each comes from, its facts, the rules that matched,
//! the timing evidence and its next deadline.

use std::fmt::Write as _;

use source_sentry_core::claims::{
	Diagnostic, DiagnosticKind, MemberState, Mode, Severity, case_variants,
};
use source_sentry_core::config::{
	ConfigSet, LoadError, project_of, project_roots,
};
use source_sentry_core::evaluate::schedule::TimeZone;
use source_sentry_core::evaluate::{
	CompletionState, DocumentState, DocumentSubject, Evaluation, LiveDocument,
	RecordCheck, RecordState, RereadBase, RereadClock, SeriesSubject,
	SourceState, Subject, SubjectKind, Timing,
};
use source_sentry_core::model::{
	Cadence, ClassName, DocumentId, Lifecycle, ObjectId, VersionKind,
};
use source_sentry_core::policy::Basis;

use source_sentry_core::impact::Impact;
use source_sentry_core::model::RepoPath;
use source_sentry_core::ports::Snapshot;

use super::impact::Search;
use crate::cli::{ExplainArgs, parse_document};
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// How many cadence windows to list, newest last.
const WINDOWS_SHOWN: usize = 12;

/// Runs `explain`. Every subject the argument names is explained: one
/// normally, one per claim for a document claimed twice, and one per scope
/// for a series name that several scopes define.
///
/// # Errors
///
/// Exit 2 when nothing evaluated, no error and no citation matches the
/// argument, and the evaluation's failures otherwise.
///
/// The documents that cite a file are searched from `origin`, where the
/// command runs, and the projects nested in it, whatever the file's own
/// project: a file that only they cite is explained as a source. A file's
/// readable citations can still be listed when its own project fails to load.
pub(super) fn run(
	workspace: &Workspace,
	origin: &RepoPath,
	args: &ExplainArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let repository = &workspace.repository;
	if let Some(revision) = &args.evaluation.rev {
		let snapshot = repository
			.commit_snapshot(revision)
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		run_in(workspace, &snapshot, origin, args, printer)
	} else {
		let snapshot = repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		run_in(workspace, &snapshot, origin, args, printer)
	}
}

/// [`run`] in `snapshot`, the one that `--rev` selects, which the
/// evaluation and every search for citing documents read.
fn run_in<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	origin: &RepoPath,
	args: &ExplainArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let at = args.evaluation.at.unwrap_or_else(super::now);
	let configs = match ConfigSet::load_project(snapshot, &workspace.scope) {
		Ok(configs) => configs,
		Err(error) => {
			if matches!(error, LoadError::Invalid(_))
				&& !printer.is_quiet()
				&& let Err(failure) =
					partial_citations(workspace, snapshot, origin, args, printer)
			{
				output::error(&failure.message);
			}
			return Err(Failure::load(workspace, &error));
		}
	};
	let evaluation = super::check::evaluate_loaded(
		workspace,
		snapshot,
		&configs,
		at,
		&args.evaluation.context,
	)?;
	super::valid_contexts(workspace, &configs)?;

	let rev = args.evaluation.rev.as_deref();
	let subjects = match find(workspace, &evaluation, &args.subject) {
		Ok(subjects) => subjects,
		Err(failure) if failure.code == exit::REFUSED => {
			return explain_source(
				workspace,
				snapshot,
				origin,
				args,
				&evaluation,
				failure,
				printer,
			);
		}
		Err(failure) => return Err(failure),
	};
	let mut code = exit::SUCCESS;
	let mut explanations = Vec::new();
	// Under `--quiet`, the errors alone, which set the exit code.
	let mut errors = Vec::new();
	for subject in subjects {
		let own = own_diagnostics(&evaluation, subject);
		code = code.max(errors_code(own.iter().copied()));
		errors.extend(super::check::diagnostic_lines(
			workspace,
			own
				.iter()
				.copied()
				.filter(|diagnostic| diagnostic.severity().is_fatal()),
		));

		let mut text = explain(workspace, &evaluation, subject);
		if let Some(path) = subject_path(subject) {
			let (answer, search) =
				super::impact::citations_in(workspace, snapshot, origin, path)?;
			code = code.max(search.code());
			errors.extend(search.error_lines(workspace));
			heading(&mut text, "Cited by");
			text.push_str(&super::impact::cited_by(
				workspace, path, rev, &answer, &search,
			));
		}
		append_diagnostics(
			&mut text,
			super::check::diagnostic_lines(workspace, own),
		);
		explanations.push(text);
	}
	if printer.is_quiet() {
		write_errors(errors);
	} else {
		printer.print(&explanations.join("\n"));
	}
	Ok(code)
}

/// Prints direct citations when the named file's project could not load.
/// The caller reports the project's configuration errors.
fn partial_citations<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	origin: &RepoPath,
	args: &ExplainArgs,
	printer: Printer,
) -> Result<(), Failure> {
	let rev = args.evaluation.rev.as_deref();
	let Some((path, tracked)) =
		local_path(workspace, snapshot, rev.is_none(), &args.subject)?
	else {
		return Ok(());
	};

	let mut roots = project_roots(&tracked);
	let start = project_of(&roots, origin);
	let project = project_of(&roots, &path);
	// The failed project is skipped even if its config changes during lookup.
	roots.remove(&project);
	let search = Search::run(workspace, snapshot, &start, &roots)?;
	let answer = search.direct_citations(&path);
	if answer.documents.is_empty() && !tracked.contains(&path) {
		return Ok(());
	}

	let mut text = output::bold(&workspace.display_path(&path));
	text.push('\n');
	heading(&mut text, "Cited by");
	text.push_str(&super::impact::cited_by(
		workspace, &path, rev, &answer, &search,
	));
	let project = workspace.display_path(&project);
	let _ = writeln!(
		text,
		"  {}  The citation search was incomplete because the configs for \
		 project `{project}` could not be loaded.",
		output::severity("note", false)
	);
	printer.print(&text);
	Ok(())
}

/// Explains a name that has no subject of its own: by the errors about that
/// document, which kept it from being evaluated, such as a declaration that
/// lies outside the document's project, by the documents that cite it
/// directly, or by both. The selected context must still be valid in the
/// file's project.
fn explain_source<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	origin: &RepoPath,
	args: &ExplainArgs,
	evaluation: &Evaluation,
	mut failure: Failure,
	printer: Printer,
) -> Result<u8, Failure> {
	let named = parse_document(&args.subject)
		.ok()
		.and_then(|document| workspace.document(&document).ok());
	let is_about = |diagnostic: &Diagnostic| {
		named
			.as_ref()
			.is_some_and(|document| diagnostic.concerns(document))
	};
	let errors: Vec<&Diagnostic> = evaluation
		.diagnostics
		.iter()
		.filter(|diagnostic| diagnostic.severity().is_fatal())
		.filter(|diagnostic| {
			is_about(diagnostic)
				|| (evaluation.context.is_none() && stops_judgement(diagnostic))
		})
		.collect();
	let is_unevaluated = errors.iter().any(|diagnostic| is_about(diagnostic));
	let error_code = errors_code(errors.iter().copied());
	let error_lines = super::check::diagnostic_lines(workspace, errors);
	let refusing = |failure| {
		if error_lines.is_empty() {
			failure
		} else {
			Failure::new(error_code, error_lines.join("\n"))
		}
	};

	let Some(document) = &named else {
		return Err(refusing(failure));
	};
	let rev = args.evaluation.rev.as_deref();
	let citations =
		match local_path(workspace, snapshot, rev.is_none(), &args.subject)? {
			Some((path, tracked)) => {
				let (answer, search) =
					super::impact::citations_in(workspace, snapshot, origin, &path)?;
				if answer.documents.is_empty()
					&& let Some(advice) = spelling(workspace, evaluation, &path, &tracked)
				{
					failure.message =
						format!("nothing named `{}` was evaluated. {advice}", args.subject);
				}
				Some((path, answer, search))
			}
			None => None,
		};
	let warnings = warnings_about(workspace, evaluation, document);
	if !is_unevaluated {
		match &citations {
			None => return Err(refusing(failure)),
			Some((_, answer, search)) if answer.documents.is_empty() => {
				for warning in &warnings {
					let _ = write!(failure.message, "\n  {warning}");
				}
				return Err(refusing(unanswered(workspace, failure, search)));
			}
			Some(_) => {}
		}
	}

	let mut code = error_code;
	let mut search_lines = Vec::new();
	if let Some((_, _, search)) = &citations {
		code = code.max(search.code());
		search_lines = search.error_lines(workspace);
	}
	if printer.is_quiet() {
		write_errors(error_lines.into_iter().chain(search_lines));
		return Ok(code);
	}

	let mut text = without_subject(
		workspace,
		evaluation,
		document,
		rev,
		is_unevaluated,
		citations.as_ref(),
	);
	append_diagnostics(
		&mut text,
		error_lines.into_iter().chain(warnings).collect(),
	);
	printer.print(&text);
	Ok(code)
}

/// The advice for a `path` that nothing evaluated has, when a tracked file or
/// an evaluated document differs from it only in letter case.
fn spelling(
	workspace: &Workspace,
	evaluation: &Evaluation,
	path: &RepoPath,
	tracked: &[RepoPath],
) -> Option<String> {
	let evaluated = evaluation.subjects.iter().filter_map(subject_path);

	exit::spelling_advice(
		workspace,
		&case_variants(path, tracked.iter().chain(evaluated)),
	)
}

/// The warnings about a document without a subject of its own, which say why
/// it has none.
fn warnings_about(
	workspace: &Workspace,
	evaluation: &Evaluation,
	document: &DocumentId,
) -> Vec<String> {
	let warnings = evaluation.diagnostics.iter().filter(|diagnostic| {
		diagnostic.severity() == Severity::Warning && diagnostic.concerns(document)
	});
	super::check::diagnostic_lines(workspace, warnings)
}

/// The exit code that `diagnostics` give the explanation they belong to, by
/// the rule of `check`.
fn errors_code<'a>(
	diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
) -> u8 {
	diagnostics
		.into_iter()
		.map(|diagnostic| match diagnostic.severity() {
			Severity::Warning => exit::SUCCESS,
			Severity::Configuration | Severity::Integrity => exit::CONFIGURATION,
			Severity::Operational => exit::OPERATIONAL,
		})
		.max()
		.unwrap_or(exit::SUCCESS)
}

/// Adds the explanation's diagnostics when any concern the subject.
fn append_diagnostics(text: &mut String, lines: Vec<String>) {
	if lines.is_empty() {
		return;
	}

	heading(text, "Diagnostics");
	for line in lines {
		let _ = writeln!(text, "  {line}");
	}
}

/// Writes each error line once on standard error: what `--quiet` keeps of
/// an explanation, as `check` and `impact` keep their errors.
fn write_errors(lines: impl IntoIterator<Item = String>) {
	for line in super::unique(lines) {
		output::write_err(&line);
	}
}

/// The refusal of a name that matches nothing (exit 2), naming the errors
/// that may hide a document citing it, when the search met any.
fn unanswered(
	workspace: &Workspace,
	failure: Failure,
	search: &Search,
) -> Failure {
	if search.hiding.is_empty() {
		return failure;
	}
	let mut message = failure.message;
	message.push_str(
		". The search for documents citing it met errors that may hide one:",
	);
	for line in search.error_lines(workspace) {
		let _ = write!(message, "\n  {line}");
	}
	Failure::new(failure.code, message)
}

/// The path of a subject that documents can cite: a local document or an
/// unclaimed file. A remote document has no path, and a series is not a
/// file.
fn subject_path(subject: &Subject) -> Option<&RepoPath> {
	match &subject.kind {
		SubjectKind::Document(DocumentSubject {
			document: DocumentId::Local(path),
			..
		}) => Some(path),
		SubjectKind::Unclaimed(file) => Some(&file.path),
		SubjectKind::Document(_) | SubjectKind::Series(_) => None,
	}
}

/// The local file named by `argument` and the tracked paths of its snapshot.
/// Uses the same directory rule as `impact`: git's view of the snapshot,
/// or, for the working tree, an untracked directory on disk.
///
/// # Errors
///
/// Exit 4 when the snapshot cannot list its tracked paths.
fn local_path<S: Snapshot>(
	workspace: &Workspace,
	snapshot: &S,
	working_tree: bool,
	argument: &str,
) -> Result<Option<(RepoPath, Vec<RepoPath>)>, Failure> {
	let Some(DocumentId::Local(path)) = parse_document(argument)
		.ok()
		.and_then(|document| workspace.document(&document).ok())
	else {
		return Ok(None);
	};

	let tracked = snapshot
		.paths()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let directory =
		super::impact::is_directory(workspace, &tracked, &path, working_tree);
	Ok((!directory).then_some((path, tracked)))
}

/// A name without a subject of its own: whether errors keep it from being
/// evaluated, and the documents that cite it directly, in the snapshot that
/// `rev` selects. A remote document has no path to cite, so no `citations`.
fn without_subject(
	workspace: &Workspace,
	evaluation: &Evaluation,
	document: &DocumentId,
	rev: Option<&str>,
	is_unevaluated: bool,
	citations: Option<&(RepoPath, Impact, Search)>,
) -> String {
	let mut text = output::bold(&workspace.display_document(document));
	text.push('\n');
	text.push_str(&output::dim(&describe::header(evaluation)));
	text.push_str("\n\n");

	let mut rows = Vec::new();
	if is_unevaluated {
		rows.push((
			"Document",
			"not evaluated, because of the errors below".to_owned(),
		));
	}
	if let Some((_, answer, _)) = citations
		&& !answer.documents.is_empty()
	{
		rows.push((
			"File",
			format!(
				"a source, cited directly by {}",
				describe::count(answer.documents.len(), "document", "documents")
			),
		));
	}
	table(&mut text, &rows);

	if let Some((path, answer, search)) = citations {
		heading(&mut text, "Cited by");
		text.push_str(&super::impact::cited_by(
			workspace, path, rev, answer, search,
		));
	}
	text
}

/// The diagnostics about `subject`, which `check` lists among all the
/// others: those that concern its document or unclaimed file, such as a
/// clock that could not be dated or a duplicate version, those about a file
/// that its declaration names as a source, such as one that cannot be
/// hashed, those that kept its deadline from being computed, wherever its
/// schedule is written, the errors of a series' own entries, and the errors
/// of its project that stop it being judged. They keep the order `check`
/// gives them.
fn own_diagnostics<'a>(
	evaluation: &'a Evaluation,
	subject: &Subject,
) -> Vec<&'a Diagnostic> {
	let document = subject.document();
	let identity = match &subject.kind {
		SubjectKind::Document(document) => Some(document.document.clone()),
		SubjectKind::Unclaimed(file) => Some(DocumentId::Local(file.path.clone())),
		SubjectKind::Series(_) => None,
	};
	let series = subject.series();
	let no_context = evaluation.context.is_none();

	evaluation
		.diagnostics
		.iter()
		.filter(|diagnostic| {
			identity
				.as_ref()
				.is_some_and(|identity| diagnostic.concerns(identity))
				|| document.is_some_and(|document| {
					names_declaration_or_source(diagnostic, document)
				}) || series.is_some_and(|series| {
				names_entries(diagnostic, series)
					|| names_completion_clock(diagnostic, series)
			}) || subject
				.deadline_errors
				.contains(&(diagnostic.kind, diagnostic.location.clone()))
				|| (no_context && stops_judgement(diagnostic))
		})
		.collect()
}

/// Whether `diagnostic` says that the newest entry of `series` is missing or
/// sealed, or that some of its entries have the same version. A file is an
/// entry of one series at most, so the entry that the error is about
/// identifies the series, even when several scopes define its name.
fn names_entries(diagnostic: &Diagnostic, series: &SeriesSubject) -> bool {
	let Some(DocumentId::Local(path)) = &diagnostic.document else {
		return false;
	};

	matches!(
		diagnostic.kind,
		DiagnosticKind::MissingHead
			| DiagnosticKind::SealedHead
			| DiagnosticKind::DuplicateVersion
	) && series.members.iter().any(|member| &member.path == path)
}

/// Completion clock errors point at the member's seal or completion marker,
/// including for a retired incarnation. Other errors on the member belong
/// to its own explanation.
fn names_completion_clock(
	diagnostic: &Diagnostic,
	series: &SeriesSubject,
) -> bool {
	if !matches!(
		diagnostic.kind,
		DiagnosticKind::FutureDated | DiagnosticKind::ShallowHistory
	) {
		return false;
	}
	let Some(DocumentId::Local(path)) = &diagnostic.document else {
		return false;
	};
	let marker = match series.series.lifecycle {
		Lifecycle::RecordsOnly => "seal",
		Lifecycle::Living => "completed",
	};

	diagnostic
		.location
		.field
		.as_deref()
		.and_then(|field| field.rsplit_once('.'))
		.is_some_and(|(_, field)| field == marker)
		&& series.cadence.as_ref().is_some_and(|cadence| {
			cadence.completions.iter().any(|completion| {
				&completion.member == path
					&& completion.state == CompletionState::Failed
			})
		})
}

/// Whether a related location identifies the subject's declaration or one
/// of its sources. A cycle names each participating declaration, and a
/// source error names the declaration's source field.
fn names_declaration_or_source(
	diagnostic: &Diagnostic,
	document: &DocumentSubject,
) -> bool {
	diagnostic.related.iter().any(|location| {
		location.file == document.declared_in
			&& location
				.field
				.as_deref()
				.and_then(|field| field.strip_prefix(&document.field))
				.is_some_and(|suffix| {
					suffix.is_empty() || suffix.starts_with(".sources[")
				})
	})
}

/// Whether `diagnostic` is an error that leaves the evaluated project
/// without a context, so that none of its subjects is judged. Only the
/// evaluated project selects a context: the projects whose documents it
/// cites never report one of these.
fn stops_judgement(diagnostic: &Diagnostic) -> bool {
	diagnostic.document.is_none()
		&& matches!(
			diagnostic.kind,
			DiagnosticKind::UnknownContext
				| DiagnosticKind::UnsupportedDefaultsVersion
				| DiagnosticKind::BrokenDefaults
		)
}

/// The subjects that `argument` names: a document by identity or path, an
/// unclaimed file by path, or else a series by name.
fn find<'a>(
	workspace: &Workspace,
	evaluation: &'a Evaluation,
	argument: &str,
) -> Result<Vec<&'a Subject>, Failure> {
	// A document or file, named as every command names documents; a parse
	// or path failure is kept, in case the argument names a series instead.
	let by_path = parse_document(argument)
		.map_err(Failure::usage)
		.and_then(|document| workspace.document(&document))
		.map(|document| {
			evaluation
				.subjects
				.iter()
				.filter(|subject| match &subject.kind {
					SubjectKind::Document(found) => found.document == document,
					SubjectKind::Unclaimed(file) => {
						document == DocumentId::Local(file.path.clone())
					}
					SubjectKind::Series(_) => false,
				})
				.collect::<Vec<_>>()
		});
	if let Ok(found) = &by_path
		&& !found.is_empty()
	{
		return by_path;
	}
	let series: Vec<&Subject> = evaluation
		.subjects
		.iter()
		.filter(|subject| {
			subject
				.series()
				.is_some_and(|series| series.series.name == argument)
		})
		.collect();
	if !series.is_empty() {
		return Ok(series);
	}
	by_path?;
	Err(Failure::new(
		exit::REFUSED,
		format!(
			"nothing named `{argument}` was evaluated: it is not a tracked \
			 document, an unclaimed file or a series, and no document cites it"
		),
	))
}

/// One subject in full.
fn explain(
	workspace: &Workspace,
	evaluation: &Evaluation,
	subject: &Subject,
) -> String {
	let zone = evaluation.display_zone();
	let mut text = output::bold(&describe::subject_name(workspace, subject));
	text.push('\n');
	text.push_str(&output::dim(&describe::header(evaluation)));
	text.push_str("\n\n");

	let mut rows: Vec<(&str, String)> = Vec::new();
	match &subject.kind {
		SubjectKind::Document(document) => {
			document_rows(workspace, document, &zone, &mut rows);
		}
		SubjectKind::Unclaimed(file) => rows.push((
			"File",
			format!(
				"unclaimed, found by the scan of root {}",
				workspace.display_path(&file.root)
			),
		)),
		SubjectKind::Series(series) => series_rows(workspace, series, &mut rows),
	}
	rows.push((
		"Outcome",
		subject.outcome().map_or_else(
			|| {
				"not judged: no context could be selected, or an error stands in"
					.to_owned()
			},
			output::outcome_label,
		),
	));
	rows.push(("Facts", describe::facts(subject, evaluation.at, &zone)));
	rows.push(("Deadline", next_deadline(subject, &zone)));
	table(&mut text, &rows);
	let hints = describe::inheritance_hint(workspace, subject)
		.into_iter()
		.chain(describe::reread_hint(workspace, subject));
	for hint in hints {
		let _ = writeln!(text, "\n{hint}");
	}

	heading(&mut text, "Settings");
	let settings = &subject.settings;
	let classes: Vec<&str> = settings
		.classes
		.value
		.iter()
		.map(ClassName::as_str)
		.collect();
	let rule = |rule: Option<&Cadence>| {
		rule.map_or_else(
			|| "none".to_owned(),
			|rule| format!("{} from {}", rule.rrule, rule.dtstart),
		)
	};
	let cadence = rule(settings.cadence.value.as_ref());
	let reread = rule(settings.reread.value.as_ref());
	let values = [
		(
			"classes",
			describe::names(&classes),
			&settings.classes.origin,
		),
		(
			"owners",
			describe::names(&settings.owners.value),
			&settings.owners.origin,
		),
		(
			"grace",
			describe::count(settings.grace.value as usize, "day", "days"),
			&settings.grace.origin,
		),
		("cadence", cadence, &settings.cadence.origin),
		("reread", reread, &settings.reread.origin),
	];
	let width = values
		.iter()
		.map(|(_, value, _)| output::columns(value))
		.max()
		.unwrap_or(0);
	for (name, value, origin) in values {
		let _ = writeln!(
			text,
			"  {name:<8} {}  {}",
			output::pad(&value, &value, width),
			output::dim(&describe::setting_origin(workspace, origin))
		);
	}

	match &subject.kind {
		SubjectKind::Document(DocumentSubject {
			state: DocumentState::Live(live),
			..
		}) => sources(workspace, &mut text, live, &zone),
		SubjectKind::Series(series) => {
			members(workspace, &mut text, series, &zone);
		}
		SubjectKind::Document(_) | SubjectKind::Unclaimed(_) => {}
	}
	judgement(workspace, &mut text, evaluation, subject);
	text
}

/// The next deadline of `subject`, or why it has none.
fn next_deadline(subject: &Subject, zone: &TimeZone) -> String {
	describe::subject_deadline(subject, zone).unwrap_or_else(|| {
		if lacks_deadline(subject) {
			"none: it could not be computed; see Diagnostics".to_owned()
		} else {
			"none: no clock runs".to_owned()
		}
	})
}

/// Whether a clock or a cadence of `subject` should give a deadline but does
/// not, because of an error that a diagnostic reports.
fn lacks_deadline(subject: &Subject) -> bool {
	match &subject.kind {
		SubjectKind::Document(DocumentSubject {
			state: DocumentState::Live(live),
			..
		}) => {
			live
				.unattested
				.iter()
				.chain(live.source_timings())
				.any(|timing| {
					timing.deadline().is_none()
						&& !matches!(timing, Timing::Idle | Timing::Unknown)
				}) || live
				.reread
				.as_ref()
				.is_some_and(|reread| reread.deadline.is_none())
		}
		SubjectKind::Series(series) => series
			.cadence
			.as_ref()
			.is_some_and(|cadence| cadence.status.is_none()),
		SubjectKind::Document(_) | SubjectKind::Unclaimed(_) => false,
	}
}

/// The rows that describe a document's claim and state.
fn document_rows(
	workspace: &Workspace,
	document: &DocumentSubject,
	zone: &TimeZone,
	rows: &mut Vec<(&str, String)>,
) {
	rows.push((
		"Document",
		format!(
			"tracked {} in {} `{}`",
			match document.mode {
				Mode::OnFile => "on-file",
				Mode::LocalLockfile => "by its lockfile",
				Mode::RemoteLockfile { .. } => "by its owner lockfile",
			},
			workspace.display_path(&document.declared_in),
			document.field
		),
	));
	match &document.state {
		DocumentState::Record(record) => {
			rows.push(("Record", record_state(record)));
		}
		DocumentState::Live(live) => {
			if let Some(timing) = &live.unattested {
				rows.push((
					"Unattested",
					format!("never reviewed; declared{}", clock(timing, zone)),
				));
			}
			if let Some(reread) = &live.reread {
				rows.push(("Reread", reread_state(reread, zone)));
			}
		}
	}
	if let Some(series) = &document.awaiting_seal {
		rows.push((
			"Awaiting",
			format!(
				"a seal: series {} ({}) has a newer entry",
				series.name,
				describe::scope(workspace, &series.scope)
			),
		));
	}
}

/// When a document was last reread whole, and when it is due to be reread
/// again: `last reread at 2026-08-05 10:00 UTC by QA; reread by
/// 2026-09-01 UTC: …`, or, for a document never reread, its declaration's clock.
fn reread_state(reread: &RereadClock, zone: &TimeZone) -> String {
	match &reread.base {
		RereadBase::Reread(review) => {
			let by = review
				.by
				.as_ref()
				.map_or_else(String::new, |by| format!(" by {}", describe::name(by)));
			let deadline = reread
				.deadline
				.as_ref()
				.map_or_else(String::new, |deadline| {
					format!("; {}", describe::deadline(deadline, zone))
				});
			format!(
				"last reread at {}{by}{deadline}",
				zone.display_instant(review.at)
			)
		}
		RereadBase::Declared(timing) => {
			format!(
				"never reread; counted from the declaration{}",
				clock(timing, zone)
			)
		}
	}
}

/// A record's check against its seal.
fn record_state(record: &RecordCheck) -> String {
	let seal = describe::short(&record.seal);
	match &record.state {
		RecordState::Intact => format!("sealed at {seal}, intact"),
		RecordState::Broken { actual } => format!(
			"sealed at {seal}, but it is now {}: the seal is broken",
			describe::short(actual)
		),
		RecordState::Missing => {
			format!("sealed at {seal}, but the file is missing")
		}
		RecordState::Unhashable => {
			format!("sealed at {seal}, but the file cannot be hashed")
		}
	}
}

/// The rows that describe a series.
fn series_rows(
	workspace: &Workspace,
	series: &SeriesSubject,
	rows: &mut Vec<(&str, String)>,
) {
	let definition = &series.series;
	rows.push((
		"Series",
		format!(
			"{}, {} versions, defined in {} (for {})",
			match definition.lifecycle {
				Lifecycle::Living => "living",
				Lifecycle::RecordsOnly => "records-only",
			},
			match definition.version_kind {
				VersionKind::Integer => "integer",
				VersionKind::Dotted => "dotted",
				VersionKind::Date => "date",
			},
			describe::config_origin(workspace, &definition.origin),
			describe::scope(workspace, &definition.scope)
		),
	));
	rows.push((
		"Pattern",
		describe::name(definition.pattern.as_str()).into_owned(),
	));
	if let Some(head) = &series.head {
		rows.push(("Head", workspace.display_path(head)));
	}
}

/// A clock's evidence, as a suffix: ` in 7d2e9b0 at 2026-10-20 10:00 UTC`.
fn clock(timing: &Timing, zone: &TimeZone) -> String {
	match timing {
		Timing::Started(clock) => format!(
			" in {}, counted from {}{}",
			describe::short_commit(&clock.start.commit),
			zone.display_instant(clock.start.timestamp),
			clock
				.deadline
				.as_ref()
				.map_or_else(String::new, |deadline| format!(
					"; {}",
					describe::deadline(deadline, zone)
				))
		),
		Timing::NotStarted(provisional) => format!(
			" in the working tree only, so no clock has started{}",
			provisional
				.as_ref()
				.map_or_else(String::new, |deadline| format!(
					"; {}",
					describe::deadline(deadline, zone)
				))
		),
		other => describe::timing_suffix(other, zone),
	}
}

/// Each source with its oids, state and clock.
fn sources(
	workspace: &Workspace,
	text: &mut String,
	live: &LiveDocument,
	zone: &TimeZone,
) {
	heading(text, "Sources");
	if live.sources.is_empty() && live.unattested_patterns.is_empty() {
		text.push_str("  no source files to show\n");
	}
	if live
		.sources
		.iter()
		.any(|source| source.timing == Timing::Unknown)
	{
		let _ = writeln!(text, "  {}", describe::UNKNOWN_TIMING);
	}

	for source in &live.sources {
		// The pattern as declared, as `diff` names it: its resolved form
		// starts at the repository root, which `/` does not name in a
		// nested project.
		let pattern = if source.pattern.is_some() {
			format!(", from {}", source.declared)
		} else {
			String::new()
		};
		let _ = writeln!(
			text,
			"  {}  {}{pattern}",
			output::bold(&workspace.display_path(&source.path)),
			state_name(source.state)
		);
		let oid = |oid: Option<&ObjectId>| {
			oid.map_or_else(|| "none".to_owned(), ToString::to_string)
		};
		let _ = writeln!(
			text,
			"      attested {}, now {}",
			oid(source.attested.as_ref()),
			oid(source.current.as_ref())
		);
		let evidence = clock(&source.timing, zone);
		if !evidence.is_empty() {
			let _ = writeln!(text, "      changed{evidence}");
		}
	}
	for source in &live.unattested_patterns {
		let _ = writeln!(
			text,
			"  {}  matches no file, never attested",
			output::bold(&source.declared)
		);
		let evidence = clock(&source.timing, zone);
		if !evidence.is_empty() {
			let _ = writeln!(text, "      declared{evidence}");
		}
	}
	for upstream in &live.stale_upstreams {
		let state = if live.due_upstreams.contains(upstream) {
			"is due, or waits on a document that is"
		} else {
			"is not up to date"
		};
		let _ = writeln!(
			text,
			"  source document {} {state}",
			workspace.display_path(upstream)
		);
	}
}

/// How a source compares with its attestation.
fn state_name(state: SourceState) -> &'static str {
	match state {
		SourceState::Fresh => "fresh",
		SourceState::Drifted => "drifted",
		SourceState::Unattested => "never attested",
		SourceState::Added => "added to its pattern",
		SourceState::Removed => "removed from its pattern",
		SourceState::Missing => "missing",
		SourceState::Unhashable => "cannot be hashed",
	}
}

/// A series' members, of which the retired ones are marked, and its recent
/// cadence windows.
fn members(
	workspace: &Workspace,
	text: &mut String,
	series: &SeriesSubject,
	zone: &TimeZone,
) {
	heading(text, "Members");
	if series.members.is_empty() {
		text.push_str("  none yet\n");
	}
	let completions = series
		.cadence
		.as_ref()
		.map(|cadence| cadence.completions.as_slice())
		.unwrap_or_default();
	for member in &series.members {
		let completion = completions
			.iter()
			.filter(|completion| completion.member == member.path)
			.map(|completion| match &completion.state {
				CompletionState::Completed(start) => format!(
					", completed in {}, counted from {}",
					describe::short_commit(&start.commit),
					zone.display_date_at(start.timestamp)
				),
				CompletionState::Uncommitted => {
					", completed in the working tree only, which does not count yet"
						.to_owned()
				}
				CompletionState::Failed => {
					", completed at a time that could not be dated".to_owned()
				}
			})
			.collect::<String>();
		let retired = match member.state {
			MemberState::Retired => ", retired",
			MemberState::Present | MemberState::Missing => "",
		};
		let _ = writeln!(
			text,
			"  {}  version {}{retired}{completion}",
			workspace.display_path(&member.path),
			member.version
		);
	}
	let Some(status) = series
		.cadence
		.as_ref()
		.and_then(|cadence| cadence.status.as_ref())
	else {
		return;
	};
	heading(text, "Windows");
	let skipped = status.windows.len().saturating_sub(WINDOWS_SHOWN);
	if skipped > 0 {
		let _ = writeln!(
			text,
			"  … {} earlier",
			describe::count(skipped, "window", "windows")
		);
	}
	for (position, window) in status.windows.iter().enumerate().skip(skipped) {
		let state = if let Some(credit) = &window.credit {
			format!("credited to {}", workspace.display_path(&credit.entry))
		} else if status.missed.contains(&position) {
			"missed".to_owned()
		} else if window.closed {
			"closed without an entry: overdue".to_owned()
		} else {
			"open".to_owned()
		};
		let after = window.after.map_or_else(
			|| "from the start".to_owned(),
			|after| format!("after {}", zone.display_date(after)),
		);
		let _ = writeln!(
			text,
			"  {after}, cadence date {}, last day {}: {state}",
			zone.display_date(window.due),
			zone.display_date(window.last_day)
		);
	}
}

/// Each fact's outcome, with the rule that decided it and every other rule
/// that matched.
fn judgement(
	workspace: &Workspace,
	text: &mut String,
	evaluation: &Evaluation,
	subject: &Subject,
) {
	heading(text, "Judgement");
	let Some(judgement) = &subject.judgement else {
		text.push_str(
			"  not judged: no context could be selected, or an error stands in \
			 for the outcome\n",
		);
		return;
	};
	let context = evaluation
		.context
		.as_ref()
		.map_or("the context", |context| context.selected.name.as_str());
	let width = judgement
		.facts
		.iter()
		.map(|fact| fact.fact.name().len())
		.max()
		.unwrap_or(0);
	for fact in &judgement.facts {
		let basis = match fact.basis {
			Basis::Fresh => "fresh always passes".to_owned(),
			Basis::Fallback => {
				format!("no rule matches, so the fallback of {context} applies")
			}
			Basis::Rule(reference) => {
				evaluation.rule(subject, reference).map_or_else(
					|| "a rule that cannot be found".to_owned(),
					|applied| {
						format!(
							"{context}: {} ({})",
							describe::rule(&applied.rule),
							describe::rule_origin(workspace, &applied.origin)
						)
					},
				)
			}
		};
		let _ = writeln!(
			text,
			"  {:<width$}  {}  {basis}",
			fact.fact.name(),
			output::outcome_label(fact.outcome)
		);
		for reference in &fact.matching {
			if Basis::Rule(*reference) == fact.basis {
				continue;
			}
			if let Some(applied) = evaluation.rule(subject, *reference) {
				let _ = writeln!(
					text,
					"  {:<width$}        {}",
					"",
					output::dim(&format!(
						"also matches {} ({})",
						describe::rule(&applied.rule),
						describe::rule_origin(workspace, &applied.origin)
					))
				);
			}
		}
	}
}

/// A section's heading, after a blank line.
fn heading(text: &mut String, name: &str) {
	let _ = write!(text, "\n{}\n", output::bold(name));
}

/// Rows of `name  value`, aligned.
fn table(text: &mut String, rows: &[(&str, String)]) {
	let width = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
	for (name, value) in rows {
		let _ = writeln!(text, "{name:<width$}  {value}");
	}
}
