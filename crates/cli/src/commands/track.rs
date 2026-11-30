//! `track`: register a document as unattested, or move documents between
//! placements with `--from` and `--to`.

use std::fmt::Write as _;

use source_sentry_core::model::{
	Cadence, CadenceSetting, ClassName, Declaration, Schedule, SourceDecl,
	parse_date,
};
use source_sentry_core::mutate::{
	CarriedTombstone, PatternMatches, Placement, Registered, Target,
	TrackFromRequest, TrackFromSummary, TrackRequest, TrackSummary, track,
	track_from,
};

use crate::cli::{DocumentArg, PlacementArg, TrackArgs};
use crate::commands::load;
use crate::describe;
use crate::exit::Failure;
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Resolves an owner placement's project, refusing a directory inside a project.
fn remote_project(
	workspace: &Workspace,
	directory: Option<&std::path::Path>,
) -> Result<source_sentry_core::model::RepoPath, Failure> {
	let path = directory.map_or_else(
		|| {
			Ok(source_sentry_core::config::project_of(
				&workspace.projects,
				&workspace.scope,
			))
		},
		|directory| workspace.repo_path(directory),
	)?;
	if !workspace.projects.contains(&path) {
		let nearest =
			source_sentry_core::config::project_of(&workspace.projects, &path);
		return Err(Failure::new(
			crate::exit::REFUSED,
			format!(
				"`{}` is not a project root; the nearest project root is `{}`",
				workspace.display_path(&path),
				workspace.display_path(&nearest)
			),
		));
	}
	Ok(path)
}

/// Runs `track` on the working tree.
///
/// # Errors
///
/// Exit 64 for a combination of options that `docs/cli.md` does not allow,
/// and the refusals of the planner and of confirmation; see
/// [`crate::exit`].
pub(super) fn run(
	workspace: &Workspace,
	args: &TrackArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (plan, summary) = if let (Some(from), Some(to)) = (&args.from, &args.to) {
		let request = TrackFromRequest {
			documents: args
				.documents
				.iter()
				.map(|document| workspace.document(document))
				.collect::<Result<_, _>>()?,
			from: placement(workspace, from)?,
			to: target(workspace, to)?,
		};
		let source = match &request.from {
			Placement::Remote { project, .. } => project.clone(),
			Placement::Lockfile { directory } => {
				source_sentry_core::config::project_of(&workspace.projects, directory)
			}
			Placement::OnFile => workspace.scope.clone(),
		};
		let (configs, inventory) =
			crate::commands::load_project(workspace, &snapshot, &source)?;
		let planned = track_from(&snapshot, &configs, &inventory, &request)
			.map_err(|error| Failure::mutate(workspace, &error))?;
		(planned.plan, moved_summary(workspace, &planned.summary))
	} else {
		let (configs, inventory) = load(workspace, &snapshot)?;
		let request = register_request(workspace, args)?;
		let planned = track(&snapshot, &configs, &inventory, &request)
			.map_err(|error| Failure::mutate(workspace, &error))?;
		(
			planned.plan,
			registered_summary(workspace, &planned.summary),
		)
	};
	super::apply::confirm_and_apply(
		workspace,
		&plan,
		&summary,
		args.confirm,
		printer,
	)
}

/// The request to register one document.
fn register_request(
	workspace: &Workspace,
	args: &TrackArgs,
) -> Result<TrackRequest, Failure> {
	let [document] = args.documents.as_slice() else {
		return Err(Failure::usage(
			"`track` registers one document; to move several, give `--from` and \
			 `--to`",
		));
	};
	let target = if args.on_file {
		Some(Target::OnFile)
	} else if let Some(directory) = &args.lockfile {
		Some(Target::Lockfile {
			directory: directory
				.as_deref()
				.map(|directory| workspace.repo_path(directory))
				.transpose()?,
		})
	} else if let Some(owner) = &args.remote {
		Some(Target::Remote {
			project: source_sentry_core::config::project_of(
				&workspace.projects,
				&workspace.scope,
			),
			owner: owner.clone(),
		})
	} else if let DocumentArg::Remote(identity) = document {
		return Err(Failure::usage(format!(
			"`{identity}` is a remote document: name its owner with --remote <owner>"
		)));
	} else {
		// The nearest lockfile, or a new one in the document's directory.
		None
	};
	let document = workspace.document(document)?;
	let sources = args
		.ordered
		.iter()
		.map(|source| workspace.source_spec(&document, source))
		.collect::<Result<_, _>>()?;
	Ok(TrackRequest {
		document,
		target,
		sources,
		classes: args.classes.clone(),
		owners: args.owners.clone(),
		schedule: schedule(args)?,
		url: args.url.clone(),
	})
}

/// The schedule that `--grace`, `--cadence`, `--no-cadence`, `--reread` and
/// `--no-reread` write, if any.
fn schedule(args: &TrackArgs) -> Result<Option<Schedule>, Failure> {
	let cadence = if args.no_cadence {
		CadenceSetting::Remove
	} else if let Some(values) = &args.cadence {
		CadenceSetting::Set(rule(values, "--cadence", "cadence")?)
	} else {
		CadenceSetting::Inherit
	};
	let reread = if args.no_reread {
		CadenceSetting::Remove
	} else if let Some(values) = &args.reread {
		CadenceSetting::Set(rule(values, "--reread", "reread schedule")?)
	} else {
		CadenceSetting::Inherit
	};

	if args.grace.is_none() && cadence.is_inherit() && reread.is_inherit() {
		return Ok(None);
	}
	Ok(Some(Schedule {
		cadence,
		grace: args.grace,
		reread,
	}))
}

/// The rule that `option`, such as `--cadence`, gives as its two `values`:
/// its first due date and its recurrence rule. `what` names the rule in an
/// error, such as `cadence`. The schedule module validates the rule.
fn rule(
	values: &[String],
	option: &str,
	what: &str,
) -> Result<Cadence, Failure> {
	let [dtstart, rrule] = values else {
		return Err(Failure::usage(format!(
			"{option} takes two values: <dtstart> <rrule>"
		)));
	};
	let dtstart = parse_date(dtstart).ok_or_else(|| {
		Failure::usage(format!(
			"the {what}'s start `{dtstart}` is not a date written YYYY-MM-DD, such as 2026-12-01"
		))
	})?;

	Ok(Cadence {
		dtstart,
		rrule: rrule.clone(),
	})
}

/// A placement, with its directory converted to a repository path.
fn placement(
	workspace: &Workspace,
	placement: &PlacementArg,
) -> Result<Placement, Failure> {
	Ok(match placement {
		PlacementArg::OnFile => Placement::OnFile,
		PlacementArg::Lockfile(directory) => Placement::Lockfile {
			directory: workspace.repo_path(directory)?,
		},
		PlacementArg::Remote { owner, project } => Placement::Remote {
			project: remote_project(workspace, project.as_deref())?,
			owner: owner.clone(),
		},
	})
}

/// Where `--to` moves documents.
fn target(
	workspace: &Workspace,
	placement: &PlacementArg,
) -> Result<Target, Failure> {
	Ok(match placement {
		PlacementArg::OnFile => Target::OnFile,
		PlacementArg::Lockfile(directory) => Target::Lockfile {
			directory: Some(workspace.repo_path(directory)?),
		},
		PlacementArg::Remote { owner, project } => Target::Remote {
			project: remote_project(workspace, project.as_deref())?,
			owner: owner.clone(),
		},
	})
}

/// What registering records.
fn registered_summary(workspace: &Workspace, summary: &TrackSummary) -> String {
	let mut text = String::new();
	registration(workspace, &mut text, &summary.registered);
	carried(workspace, &mut text, &summary.carried);
	text
}

/// One registration, as `track` and `init` print it.
pub(super) fn registration(
	workspace: &Workspace,
	text: &mut String,
	registered: &Registered,
) {
	let created = if registered.created {
		", a new lockfile whose directory becomes a root"
	} else {
		""
	};
	if registered.extended {
		let _ = writeln!(
			text,
			"Extend the declaration of {}, {} ({}). With new sources unattested, \
			 it will read:",
			output::bold(&workspace.display_document(&registered.document)),
			placement_name(workspace, &registered.placement),
			crate::workspace::location(workspace, &registered.declared_in)
		);
	} else {
		let _ = writeln!(
			text,
			"Track {} as unattested, {} ({}{created})",
			output::bold(&workspace.display_document(&registered.document)),
			placement_name(workspace, &registered.placement),
			crate::workspace::location(workspace, &registered.declared_in)
		);
	}
	if let Some(inherited) = &registered.inherited {
		let _ = writeln!(
			text,
			"  Inherit from {} without reviews, seal or completion:",
			workspace.display_path(&inherited.predecessor),
		);
		declaration_fields(text, &inherited.declaration, &registered.matches);
		text.push_str("  Result after command options:\n");
	}
	declaration_fields(text, &registered.declaration, &registered.matches);
}

/// Declared sources and explicit settings, shared by inherited and final values.
fn declaration_fields(
	text: &mut String,
	declaration: &Declaration,
	patterns: &[PatternMatches],
) {
	for source in &declaration.sources {
		match source {
			SourceDecl::Path(path) => {
				let _ = writeln!(text, "  source   `{}`", path.path);
			}
			SourceDecl::Pattern(pattern) => {
				let matches = patterns
					.iter()
					.find(|found| found.pattern == pattern.pattern)
					.map_or(0, |found| found.matches.len());
				let _ = writeln!(
					text,
					"  pattern  `{}` ({})",
					pattern.pattern,
					describe::count(matches, "match", "matches")
				);
			}
		}
	}
	if !declaration.classes.is_empty() {
		let classes: Vec<&str> =
			declaration.classes.iter().map(ClassName::as_str).collect();
		let _ = writeln!(text, "  classes  {}", classes.join(", "));
	}
	if !declaration.owners.is_empty() {
		let _ = writeln!(text, "  owners   {}", declaration.owners.join(", "));
	}
	if let Some(schedule) = &declaration.schedule {
		if let Some(grace) = schedule.grace {
			let _ = writeln!(
				text,
				"  grace    {}",
				describe::count(grace as usize, "day", "days")
			);
		}
		match &schedule.cadence {
			CadenceSetting::Inherit => {}
			CadenceSetting::Remove => {
				text.push_str("  cadence  none, even if one is inherited\n");
			}
			CadenceSetting::Set(cadence) => {
				let _ = writeln!(
					text,
					"  cadence  {} from {}",
					cadence.rrule, cadence.dtstart
				);
			}
		}
		match &schedule.reread {
			CadenceSetting::Inherit => {}
			CadenceSetting::Remove => {
				text.push_str("  reread   none, even if one is inherited\n");
			}
			CadenceSetting::Set(reread) => {
				let _ =
					writeln!(text, "  reread   {} from {}", reread.rrule, reread.dtstart);
			}
		}
	}
	if let Some(url) = &declaration.url {
		let _ = writeln!(text, "  url      {url}");
	}
}

/// Where a placement is, briefly.
pub(super) fn placement_name(
	workspace: &Workspace,
	placement: &Placement,
) -> String {
	match placement {
		Placement::OnFile => "on-file".to_owned(),
		Placement::Lockfile { directory } => {
			format!("lockfile:{}", workspace.display_path(directory))
		}
		Placement::Remote { project, owner } => {
			format!("remote:{owner}@{}", workspace.display_path(project))
		}
	}
}

/// Tombstones that move with a lockfile change.
pub(super) fn carried(
	workspace: &Workspace,
	text: &mut String,
	carried: &[CarriedTombstone],
) {
	for tombstone in carried {
		let _ = writeln!(
			text,
			"  the tombstones of {} move from {} to {}",
			workspace.display_document(&tombstone.document),
			workspace.display_path(&tombstone.from),
			workspace.display_path(&tombstone.to)
		);
	}
}

/// What a move changes, with each document's settings before and after.
fn moved_summary(workspace: &Workspace, summary: &TrackFromSummary) -> String {
	let mut text = String::new();
	for moved in &summary.moved {
		let created = if moved.created {
			", a new lockfile"
		} else {
			""
		};
		let _ = writeln!(
			text,
			"Move {} from {} to {}{created}",
			output::bold(&workspace.display_document(&moved.document)),
			crate::workspace::location(workspace, &moved.from),
			crate::workspace::location(workspace, &moved.to)
		);
		let _ = writeln!(
			text,
			"  projects: {} -> {}",
			workspace.display_path(&moved.project_before),
			workspace.display_path(&moved.project_after)
		);
		super::moved::settings_preview(&mut text, &moved.settings);
		super::moved::source_changes(workspace, &mut text, &moved.sources);
	}
	carried(workspace, &mut text, &summary.carried);
	text
}
