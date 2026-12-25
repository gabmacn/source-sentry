//! `changes` compares two independently resolved policies without a checkout.

use std::fmt::Write as _;

use source_sentry_core::claims::discover;
use source_sentry_core::config::ConfigSet;
use source_sentry_core::evaluate::changes::{
	Change, Difference, Kind, NotCompared, Policy, Subject, Value,
};
use source_sentry_core::model::{RepoPath, directory, project_pattern};
use source_sentry_core::ports::Snapshot;
use source_sentry_core::report::{ChangesReport, to_project_json};

use crate::cli::{ChangesArgs, Format};
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Which snapshot a policy is resolved from.
#[derive(Clone, Copy)]
enum Side {
	/// Its errors are reported, but do not stop the comparison that repairs
	/// them.
	Base,
	/// Its errors stop the comparison.
	Target,
}

impl Side {
	fn name(self) -> &'static str {
		match self {
			Self::Base => "base",
			Self::Target => "target",
		}
	}
}

/// Refuse a comparison across project boundaries. Otherwise adding a nested
/// project marker could make unrelated siblings appear to lose all tracking.
pub(super) fn run(
	workspace: &Workspace,
	args: &ChangesArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let base = read(workspace, Side::Base, Some(&args.base), &args.context)?;
	let target =
		read(workspace, Side::Target, args.rev.as_deref(), &args.context)?;
	if base.project != target.project {
		return Err(Failure::new(
			exit::CONFIGURATION,
			format!(
				"the starting directory selects different projects (base `{}`, target `{}`). \
			 Use -C to select the same project in both snapshots",
				directory(&base.project),
				directory(&target.project),
			),
		));
	}
	match args.format {
		Format::Json => {
			let report = ChangesReport::new(&base, &target);
			let json = to_project_json(&report, &target.project, &target.projects)
				.map_err(|error| {
					Failure::new(
						exit::OPERATIONAL,
						format!("cannot write the report: {error}"),
					)
				})?;
			output::data(&json);
		}
		Format::Human if !printer.is_quiet() => {
			let changes = target.changes_from(&base);
			printer.print(&render(workspace, &base, &target, &changes));
		}
		Format::Human => {
			for line in super::diagnostic_lines(workspace, &base.errors) {
				output::write_err(&format!("base snapshot: {line}"));
			}
		}
	}
	Ok(exit::SUCCESS)
}

fn read(
	workspace: &Workspace,
	side: Side,
	rev: Option<&str>,
	context: &str,
) -> Result<Policy, Failure> {
	let backend = |error| Failure::backend_in(workspace, &error);
	let repo = &workspace.repository;
	let policy = match rev {
		Some(rev) => repo
			.commit_snapshot(rev)
			.map_err(backend)
			.and_then(|snapshot| resolve(workspace, side, &snapshot, context)),
		None => repo
			.working_tree_snapshot()
			.map_err(backend)
			.and_then(|snapshot| resolve(workspace, side, &snapshot, context)),
	};

	policy.map_err(|mut error| {
		error
			.message
			.insert_str(0, &format!("{} snapshot: ", side.name()));
		error
	})
}

fn resolve(
	workspace: &Workspace,
	side: Side,
	snapshot: &impl Snapshot,
	context: &str,
) -> Result<Policy, Failure> {
	let configs = ConfigSet::load_project(snapshot, &workspace.scope)
		.map_err(|error| Failure::load(workspace, &error))?;
	let inventory = discover(snapshot, &configs)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let policy = match side {
		Side::Base => Policy::resolve_base(&configs, &inventory, context),
		Side::Target => Policy::resolve(&configs, &inventory, context),
	};
	policy.map_err(|errors| {
		let lines = super::diagnostic_lines(workspace, &errors);
		Failure::new(exit::CONFIGURATION, lines.join("\n  "))
	})
}

fn render(
	workspace: &Workspace,
	base: &Policy,
	target: &Policy,
	changes: &[Change<'_>],
) -> String {
	let mut text = format!(
		"Context {} · {} → {}\n",
		target.context,
		describe::revision(&base.revision),
		describe::revision(&target.revision),
	);
	let not_compared = target.not_compared_with(base);
	if changes.is_empty() {
		text.push_str(if not_compared.is_empty() {
			"No documentation policy changes."
		} else {
			"No documentation policy changes in what could be compared."
		});
		for section in base_problems(workspace, base, &not_compared) {
			let _ = write!(text, "\n\n{section}");
		}
		return text;
	}
	for change in changes {
		let name = match change.subject {
			Subject::Project => {
				format!("project {}", workspace.display_path(&target.project))
			}
			Subject::Document(document) => workspace.display_document(document),
			Subject::Series(scope, name) => {
				format!("series {} · {name}", describe::scope(workspace, scope))
			}
		};
		let _ = writeln!(text, "\n{:<7}  {name}", change.kind.name());
		for (&name, difference) in &change.fields {
			render_field(
				&mut text,
				workspace,
				&target.project,
				name,
				difference,
				change.kind,
			);
		}
	}
	for section in base_problems(workspace, base, &not_compared) {
		let _ = writeln!(text, "\n{section}");
	}
	let count =
		|kind| changes.iter().filter(|change| change.kind == kind).count();
	let _ = write!(
		text,
		"\n{} added · {} changed · {} removed",
		count(Kind::Added),
		count(Kind::Changed),
		count(Kind::Removed)
	);
	if !not_compared.is_empty() {
		let _ = write!(text, " · {} not compared", not_compared.len());
	}
	text
}

/// The sections that say what the comparison leaves out and list the errors
/// of the base that explain it, each when there is something to say.
fn base_problems(
	workspace: &Workspace,
	base: &Policy,
	not_compared: &[NotCompared<'_>],
) -> Vec<String> {
	let mut sections = Vec::new();
	if !not_compared.is_empty() {
		let mut text = String::from(
			"Not compared, because errors hide what the base asked for. Review \
			 these changes yourself:",
		);
		for part in not_compared {
			let _ = match part {
				NotCompared::Lockfile(path) => write!(
					text,
					"\n  {} and the documents that only it declared",
					workspace.display_path(path)
				),
				NotCompared::Document(document) => {
					write!(text, "\n  {}", workspace.display_document(document))
				}
			};
		}
		sections.push(text);
	}
	if !base.errors.is_empty() {
		let mut text =
			String::from("Errors in the base, which do not affect the exit code:");
		for line in super::diagnostic_lines(workspace, &base.errors) {
			let _ = write!(text, "\n  {line}");
		}
		sections.push(text);
	}
	sections
}

fn render_field(
	text: &mut String,
	workspace: &Workspace,
	project: &RepoPath,
	name: &str,
	difference: &Difference<'_>,
	kind: Kind,
) {
	let Difference { before, after } = *difference;
	// Compare sets before formatting paths. Adding one source to a long
	// list should require displaying just that source.
	let mut show = |sign: char, side: Option<&Value>, other: Option<&Value>| {
		match side? {
			Value::Paths(paths) => {
				let label = name.strip_suffix('s').unwrap_or(name);
				for path in paths {
					if !matches!(other, Some(Value::Paths(known)) if known.contains(path))
					{
						let path = workspace.display_path(path);
						let _ = writeln!(text, "  {sign} {label}  {path}");
					}
				}
				None
			}
			Value::Patterns(patterns) => {
				for pattern in patterns {
					if !matches!(other, Some(Value::Patterns(known)) if known.contains(pattern))
					{
						let pattern = source_pattern(project, pattern);
						let _ = writeln!(text, "  {sign} pattern  {pattern}");
					}
				}
				None
			}
			Value::Text(value) => Some(describe::name(value).into_owned()),
			Value::Names(names) => Some(
				names
					.iter()
					.map(|name| {
						if name == "none" || name.contains([',', '"']) {
							format!("{name:?}")
						} else {
							describe::name(name).into_owned()
						}
					})
					.collect::<Vec<_>>()
					.join(", "),
			),
			Value::Grace(days) => {
				Some(describe::count(*days as usize, "day", "days"))
			}
			Value::Cadence(cadence) => {
				Some(format!("{} from {}", cadence.rrule, cadence.dtstart))
			}
			Value::Outcome(outcome) => Some(outcome.to_string()),
		}
	};
	let old = show('-', before, after);
	let new = show('+', after, before);
	if old.is_none() && new.is_none() {
		return;
	}
	let prefix = if matches!(before.or(after), Some(Value::Outcome(_))) {
		"if "
	} else {
		""
	};
	let old = old.as_deref().unwrap_or("none");
	let new = new.as_deref().unwrap_or("none");
	let _ = write!(text, "  {prefix}{name}  ");
	match kind {
		Kind::Changed => {
			let _ = writeln!(text, "{old} → {new}");
		}
		Kind::Added => {
			let _ = writeln!(text, "{new}");
		}
		Kind::Removed => {
			let _ = writeln!(text, "{old}");
		}
	}
}

/// A source pattern rooted at the project, or at the repository if external.
fn source_pattern(project: &RepoPath, pattern: &str) -> String {
	project_pattern(project, pattern)
		.map_or_else(|| format!(":{pattern}"), str::to_owned)
}
