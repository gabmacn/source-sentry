//! `changes` compares two independently resolved policies without a checkout.

use std::fmt::Write as _;

use source_sentry_core::claims::discover;
use source_sentry_core::config::ConfigSet;
use source_sentry_core::evaluate::changes::{
	Change, Difference, Kind, Policy, Subject, Value,
};
use source_sentry_core::model::{RepoPath, directory};
use source_sentry_core::ports::Snapshot;
use source_sentry_core::report::{ChangesReport, to_project_json};

use crate::cli::{ChangesArgs, Format};
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Refuse a comparison across project boundaries. Otherwise adding a nested
/// project marker could make unrelated siblings appear to lose all tracking.
pub(super) fn run(
	workspace: &Workspace,
	args: &ChangesArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let base = read(workspace, Some(&args.base), &args.context)
		.map_err(|error| side("base", error))?;
	let target = read(workspace, args.rev.as_deref(), &args.context)
		.map_err(|error| side("target", error))?;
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
		Format::Human => {}
	}
	Ok(exit::SUCCESS)
}

fn side(name: &str, mut error: Failure) -> Failure {
	error.message.insert_str(0, &format!("{name} snapshot: "));
	error
}

fn read(
	workspace: &Workspace,
	rev: Option<&str>,
	context: &str,
) -> Result<Policy, Failure> {
	let backend = |error| Failure::backend_in(workspace, &error);
	let repo = &workspace.repository;
	if let Some(rev) = rev {
		resolve(
			workspace,
			&repo.commit_snapshot(rev).map_err(backend)?,
			context,
		)
	} else {
		resolve(
			workspace,
			&repo.working_tree_snapshot().map_err(backend)?,
			context,
		)
	}
}

fn resolve(
	workspace: &Workspace,
	snapshot: &impl Snapshot,
	context: &str,
) -> Result<Policy, Failure> {
	let configs = ConfigSet::load_project(snapshot, &workspace.scope)
		.map_err(|error| Failure::load(workspace, &error))?;
	let inventory = discover(snapshot, &configs)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	Policy::resolve(&configs, &inventory, context).map_err(|errors| {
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
	if changes.is_empty() {
		text.push_str("No documentation policy changes.");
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
	let count =
		|kind| changes.iter().filter(|change| change.kind == kind).count();
	let _ = write!(
		text,
		"\n{} added · {} changed · {} removed",
		count(Kind::Added),
		count(Kind::Changed),
		count(Kind::Removed)
	);
	text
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
			Value::Text(value) => Some(value.clone()),
			Value::Names(names) => Some(
				names
					.iter()
					.map(|name| {
						if name == "none" || name.contains([',', '"']) {
							format!("{name:?}")
						} else {
							name.clone()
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
	if project.is_root() {
		return pattern.to_owned();
	}
	match pattern.strip_prefix(&format!("/{}", project.as_str())) {
		Some(rest) if rest.starts_with('/') => rest.to_owned(),
		_ => format!(":{pattern}"),
	}
}
