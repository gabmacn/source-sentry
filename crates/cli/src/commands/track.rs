//! `track`: register a document as unattested, or move documents between
//! placements with `--from` and `--to`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use source_sentry_core::claims::case_variants;
use source_sentry_core::config::{project_of, project_roots};

use source_sentry_core::model::{
	Cadence, CadenceSetting, ClassName, Declaration, RepoPath, Schedule,
	SourceDecl, parse_date,
};
use source_sentry_core::mutate::{
	CarriedTombstone, DroppedSettings, PatternMatches, Placement, Registered,
	ScheduleRequest, Target, TrackFromRequest, TrackFromSummary, TrackRequest,
	TrackSummary, track, track_from,
};

use source_sentry_core::ports::Snapshot;

use super::apply::{
	confirm_checked, recheck_load, recheck_mutation, same_plan, stale_decision,
};
use crate::cli::{DocumentArg, PlacementArg, TrackArgs};
use crate::commands::{load, load_project};
use crate::describe;
use crate::exit::{Failure, spelling_advice};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Resolves an owner placement's project, refusing a directory inside a project.
fn remote_project(
	workspace: &Workspace,
	projects: &BTreeSet<RepoPath>,
	directory: Option<&std::path::Path>,
) -> Result<RepoPath, Failure> {
	let path = directory.map_or_else(
		|| Ok(project_of(projects, &workspace.scope)),
		|directory| workspace.repo_path(directory),
	)?;
	if !projects.contains(&path) {
		let advice = spelling_advice(workspace, &case_variants(&path, projects));
		return Err(Failure::new(
			crate::exit::REFUSED,
			format!(
				"`{}` is not a project root{}",
				workspace.display_path(&path),
				advice.map_or_else(
					|| {
						let nearest = project_of(projects, &path);
						format!(
							"; the nearest project root is `{}`",
							workspace.display_path(&nearest)
						)
					},
					|advice| format!(". {advice}"),
				)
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
	if let (Some(from), Some(to)) = (&args.from, &args.to) {
		return move_documents(workspace, &snapshot, args, from, to, printer);
	}

	let (configs, inventory) = load(workspace, &snapshot)?;
	let request = register_request(workspace, configs.project(), args)?;
	let planned = track(&snapshot, &configs, &inventory, &request)
		.map_err(|error| Failure::mutate(workspace, &error))?;
	confirm_checked(
		workspace,
		&planned.plan,
		&registered_summary(workspace, &planned.summary),
		args.confirm,
		printer,
		|fresh| {
			let (configs, inventory) =
				load(workspace, fresh).map_err(recheck_load)?;
			let request = register_request(workspace, configs.project(), args)
				.map_err(|error| stale_decision(error.message))?;
			let fresh = track(fresh, &configs, &inventory, &request)
				.map_err(|error| recheck_mutation(workspace, &error))?;
			same_plan(&planned, &fresh, || {
				let registered = &planned.summary.registered;
				let document = workspace.display_document(&registered.document);
				if let Some(pattern) = registered
					.matches
					.iter()
					.find(|pattern| !fresh.summary.registered.matches.contains(pattern))
				{
					format!(
						"membership of pattern `{}` for {document} changed",
						pattern.pattern
					)
				} else {
					format!("the registration or its inputs for {document} changed")
				}
			})
		},
	)
}

/// Plans and confirms a move between existing placements.
fn move_documents(
	workspace: &Workspace,
	snapshot: &source_sentry_git::WorkingTreeSnapshot<'_>,
	args: &TrackArgs,
	from: &PlacementArg,
	to: &PlacementArg,
	printer: Printer,
) -> Result<u8, Failure> {
	let inputs = |snapshot: &source_sentry_git::WorkingTreeSnapshot<'_>,
	              projects: &BTreeSet<RepoPath>| {
		let request = TrackFromRequest {
			documents: args
				.documents
				.iter()
				.map(|document| workspace.document(document))
				.collect::<Result<_, _>>()?,
			from: placement(workspace, projects, from)?,
			to: target(workspace, projects, to)?,
		};
		let source = match &request.from {
			Placement::Remote { project, .. } => project.clone(),
			Placement::Lockfile { directory } => project_of(projects, directory),
			Placement::OnFile => workspace.scope.clone(),
		};
		let (configs, inventory) = load_project(workspace, snapshot, &source)?;
		Ok::<_, Failure>((request, configs, inventory))
	};

	let (request, configs, inventory) = inputs(snapshot, &workspace.projects)?;
	let planned = track_from(snapshot, &configs, &inventory, &request)
		.map_err(|error| Failure::mutate(workspace, &error))?;
	confirm_checked(
		workspace,
		&planned.plan,
		&moved_summary(workspace, &planned.summary),
		args.confirm,
		printer,
		|fresh| {
			let paths = fresh
				.paths()
				.map_err(|error| Failure::backend_in(workspace, &error))?;
			let (request, configs, inventory) = inputs(fresh, &project_roots(&paths))
				.map_err(|error| {
					if error.code == crate::exit::OPERATIONAL {
						error
					} else {
						stale_decision(error.message)
					}
				})?;
			let mut fresh = track_from(fresh, &configs, &inventory, &request)
				.map_err(|error| recheck_mutation(workspace, &error))?;
			for (approved, actual) in
				planned.summary.moved.iter().zip(&mut fresh.summary.moved)
			{
				if super::moved::same_settings_changes(
					&approved.settings,
					&actual.settings,
				) {
					actual.settings.clone_from(&approved.settings);
				}
			}
			same_plan(&planned, &fresh, || {
				let documents = planned
					.summary
					.moved
					.iter()
					.map(|entry| workspace.display_document(&entry.document))
					.collect::<Vec<_>>()
					.join(", ");
				format!("the placements or effective settings for {documents} changed")
			})
		},
	)
}

/// The request to register one document.
fn register_request(
	workspace: &Workspace,
	project: &RepoPath,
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
			project: project.clone(),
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
		.map(|source| workspace.source_spec(project, &document, source))
		.collect::<Result<_, _>>()?;
	Ok(TrackRequest {
		document,
		target,
		sources,
		classes: args.classes.clone(),
		owners: args.owners.clone(),
		schedule: schedule(args)?.map(|schedule| ScheduleRequest {
			schedule,
			at: super::now(),
		}),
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
	projects: &BTreeSet<RepoPath>,
	placement: &PlacementArg,
) -> Result<Placement, Failure> {
	Ok(match placement {
		PlacementArg::OnFile => Placement::OnFile,
		PlacementArg::Lockfile(directory) => Placement::Lockfile {
			directory: workspace.repo_path(directory)?,
		},
		PlacementArg::Remote { owner, project } => Placement::Remote {
			project: remote_project(workspace, projects, project.as_deref())?,
			owner: owner.clone(),
		},
	})
}

/// Where `--to` moves documents.
fn target(
	workspace: &Workspace,
	projects: &BTreeSet<RepoPath>,
	placement: &PlacementArg,
) -> Result<Target, Failure> {
	Ok(match placement {
		PlacementArg::OnFile => Target::OnFile,
		PlacementArg::Lockfile(directory) => Target::Lockfile {
			directory: Some(workspace.repo_path(directory)?),
		},
		PlacementArg::Remote { owner, project } => Target::Remote {
			project: remote_project(workspace, projects, project.as_deref())?,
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
	let created = if registered.creates_root {
		", a new lockfile whose directory becomes a root"
	} else if registered.created {
		", a new lockfile"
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
	dropped_settings(text, &registered.dropped);
}

/// The inherited classes and owners that a declaration replaces, each on a
/// line that names the option that keeps them.
fn dropped_settings(text: &mut String, dropped: &DroppedSettings) {
	let mut line = |singular, plural, names: String, count, option| {
		let (kind, pronoun) = if count == 1 {
			(singular, "it")
		} else {
			(plural, "them")
		};
		let _ = writeln!(
			text,
			"  drops    {kind} {names}, inherited from the configuration; repeat \
			 {pronoun} with `{option}` to keep {pronoun}",
		);
	};

	if !dropped.classes.is_empty() {
		let classes: Vec<&str> =
			dropped.classes.iter().map(ClassName::as_str).collect();
		line(
			"class",
			"classes",
			classes.join(", "),
			classes.len(),
			"--class",
		);
	}
	if !dropped.owners.is_empty() {
		line(
			"owner",
			"owners",
			describe::names(&dropped.owners),
			dropped.owners.len(),
			"--owner",
		);
	}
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
		let _ =
			writeln!(text, "  owners   {}", describe::names(&declaration.owners));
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
		let _ = writeln!(text, "  url      {}", describe::name(url));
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

#[cfg(test)]
mod tests {
	use std::fs;

	use super::*;
	use crate::cli::{Cli, Command};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};
	use crate::exit;

	fn run_track(repo: &Repo, args: &[&str]) -> Result<u8, Failure> {
		let matches = Cli::definition()
			.try_get_matches_from(
				["source-sentry", "track"]
					.into_iter()
					.chain(args.iter().copied()),
			)
			.unwrap();
		let cli = Cli::from_matches(&matches).unwrap();
		let Command::Track(args) = cli.command else {
			panic!("expected track")
		};
		run(&repo.workspace(), &args, Printer::new(true))
	}

	#[test]
	fn registration_refuses_a_pattern_whose_members_changed() {
		let repo = Repo::new();
		repo.write("guide.md", "# Guide\n");
		repo.write("src/a.txt", "one\n");
		repo.write("src/b.txt", "two\n");
		repo.git(&["add", "--all"]);
		let added = repo.path("src/b.txt");
		let parked = repo.path("parked.txt");
		fs::rename(&added, &parked).unwrap();
		save_before_commit_check(move || fs::rename(parked, added).unwrap());

		let error =
			run_track(&repo, &["guide.md", "--pattern", "src/*.txt", "--yes"])
				.unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(error.message.contains("src/*.txt"), "{}", error.message);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert!(!repo.path("source-sentry.lock").exists());
	}

	#[test]
	fn registration_does_not_bind_the_bytes_of_an_unattested_source() {
		let repo = Repo::new();
		repo.write("guide.md", "# Guide\n");
		repo.write("source.txt", "original\n");
		repo.git(&["add", "--all"]);
		let source = repo.path("source.txt");
		save_before_commit_check(move || fs::write(source, "edited\n").unwrap());

		assert_eq!(
			run_track(&repo, &["guide.md", "--source", "source.txt", "--yes"])
				.unwrap(),
			exit::SUCCESS
		);
		assert!(repo.path("source-sentry.lock").is_file());
	}

	#[test]
	fn a_new_pattern_citation_refuses_a_move_on_file() {
		let repo = Repo::new();
		let original = r#"{"schema":1,"documents":{"guide.md":{}},"retired":{}}"#;
		repo.write("guide.md", "# Guide\n");
		repo.write("citations.md", "# Citations\n");
		repo.write("source-sentry.lock", original);
		repo.git(&["add", "--all"]);
		let citations = repo.path("citations.md");
		save_before_commit_check(move || {
			fs::write(citations, "---\nsource-sentry:\n  sources:\n    - pattern: guide.*\n---\n# Citations\n").unwrap();
		});

		let error = run_track(
			&repo,
			&[
				"guide.md",
				"--from",
				"lockfile:.",
				"--to",
				"on-file",
				"--yes",
			],
		)
		.unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(error.message.contains("citations.md"), "{}", error.message);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert_eq!(
			fs::read_to_string(repo.path("guide.md")).unwrap(),
			"# Guide\n"
		);
		assert_eq!(
			fs::read_to_string(repo.path("source-sentry.lock")).unwrap(),
			original
		);
	}
}
