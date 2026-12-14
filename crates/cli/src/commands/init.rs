//! `init`: adoption. Without paths it
//! only previews roots, claims and candidates; with paths, or `--all`, it
//! registers candidates as unattested.

use std::fmt::Write as _;

use source_sentry_core::claims::Inventory;
use source_sentry_core::config::ConfigSet;
use source_sentry_core::model::{DocumentId, RepoPath};
use source_sentry_core::mutate::{
	Candidates, InitPreview, InitRequest, InitSummary, MutateError, Placement,
	init, init_preview, recheck_init,
};
use source_sentry_core::ports::Snapshot;

use super::apply::{
	apply_checked, confirm_and_apply_with, recheck_load, recheck_mutation,
	same_plan,
};
use crate::cli::InitArgs;
use crate::commands::load;
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// Runs `init` on the working tree.
///
/// # Errors
///
/// The refusals of the planner and of confirmation; see [`crate::exit`].
pub(super) fn run(
	workspace: &Workspace,
	args: &InitArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (configs, inventory) = load(workspace, &snapshot)?;
	if args.paths.is_empty() && !args.all {
		let text = preview(workspace, &snapshot, &configs, &inventory)?;
		if args.confirm.dry_run {
			output::data(&text);
		} else {
			printer.print(&text);
		}
		return Ok(exit::SUCCESS);
	}
	let candidates = if args.all {
		Candidates::All
	} else {
		Candidates::Only(
			args
				.paths
				.iter()
				.map(|path| workspace.repo_path(path))
				.collect::<Result<_, _>>()?,
		)
	};
	let mut request = InitRequest {
		candidates,
		classes: args.classes.clone(),
		owners: args.owners.clone(),
	};
	let planned =
		init(&snapshot, &configs, &inventory, &request).map_err(|error| {
			let mut failure = Failure::mutate(workspace, &error);
			if matches!(error, MutateError::NotACandidate { .. })
				&& configs.roots().is_empty()
			{
				let _ = write!(
					failure.message,
					". No documentation root yet. Run `{} init` to see how to start one.",
					workspace.command_prefix()
				);
			}
			failure
		})?;
	if args.all {
		request.candidates = Candidates::Only(
			inventory
				.unclaimed
				.iter()
				.map(|candidate| candidate.path.clone())
				.collect(),
		);
	}
	let text = if args.all && configs.roots().is_empty() {
		preview(workspace, &snapshot, &configs, &inventory)?
	} else {
		summary(workspace, &planned.summary)
	};
	confirm_and_apply_with(
		workspace,
		&planned.plan,
		&text,
		args.confirm,
		printer,
		|| {
			let snapshot = workspace
				.repository
				.working_tree_snapshot()
				.map_err(|error| Failure::backend_in(workspace, &error))?;
			let (_, inventory) = load(workspace, &snapshot)?;
			recheck_init(&snapshot, &inventory, &planned)
				.map_err(|error| Failure::mutate_in(workspace, &inventory, &error))?;

			apply_checked(workspace, &planned.plan, |fresh| {
				let (configs, inventory) =
					load(workspace, fresh).map_err(recheck_load)?;
				let fresh = init(fresh, &configs, &inventory, &request)
					.map_err(|error| recheck_mutation(workspace, &error))?;
				same_plan(&planned, &fresh, || {
					let documents = planned
						.summary
						.registered
						.iter()
						.filter(|approved| !fresh.summary.registered.contains(approved))
						.map(|entry| workspace.display_document(&entry.document))
						.collect::<Vec<_>>();
					if documents.is_empty() {
						"the lockfile writes or tombstones for the selected candidates changed".to_owned()
					} else {
						format!("registration inputs for {} changed", documents.join(", "))
					}
				})
			})
		},
	)
}

/// Refuse a misleading candidate list when a lockfile could hide claims.
fn preview(
	workspace: &Workspace,
	snapshot: &impl Snapshot,
	configs: &ConfigSet,
	inventory: &Inventory,
) -> Result<String, Failure> {
	for candidate in &inventory.unclaimed {
		if let Some(diagnostic) =
			inventory.unreadable_local_lockfile(&candidate.path)
		{
			return Err(Failure::mutate(
				workspace,
				&MutateError::DocumentHasErrors {
					document: DocumentId::Local(candidate.path.clone()),
					diagnostics: vec![diagnostic.clone()],
				},
			));
		}
	}
	let state = init_preview(configs, inventory);
	let mut text = render_preview(workspace, &state);
	if state.roots.is_empty() {
		text.push_str(&getting_started(workspace, snapshot, configs, inventory)?);
	}
	Ok(text)
}

/// Suggest one real starting point without changing the scope of `init`.
/// Prefer a tracked file and, within each set, the effective directory.
fn getting_started(
	workspace: &Workspace,
	snapshot: &impl Snapshot,
	configs: &ConfigSet,
	inventory: &Inventory,
) -> Result<String, Failure> {
	let example = |paths: Vec<RepoPath>| {
		let local = |path: &&RepoPath| path.starts_with(&workspace.scope);
		let ordered = paths
			.iter()
			.filter(local)
			.chain(paths.iter().filter(|path| !local(path)));
		inventory.first_root_document(configs, ordered).cloned()
	};
	let mut text = String::from(
		"\n`init` looks for unclaimed documents only within documentation roots.\n",
	);
	let tracked = snapshot
		.paths()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let first = if let Some(path) = example(tracked) {
		Some(path)
	} else {
		let untracked = workspace
			.repository
			.untracked_files()
			.map_err(|error| Failure::backend_in(workspace, &error))?;
		let path = example(untracked);
		if let Some(file) = &path {
			let _ = writeln!(
				text,
				"First add the document to Git with `{}`.",
				workspace.git_command(&["--literal-pathspecs", "add"], &[file])
			);
		}
		path
	};
	let command = workspace.command_prefix();
	if let Some(path) = first {
		let directory = path.parent().unwrap_or(RepoPath::ROOT);
		let _ = writeln!(
			text,
			"To make `{}` a root, run `{command} track {}`.\n\
			 This creates a lockfile without recording a review. Add `--source <path>` \
			 for each file the document describes.\n\
			 Run `{command} init` again to see the other eligible documents under that root.",
			workspace.display_path(&directory),
			crate::quote::shell_word(&workspace.document_argument(&path))
		);
	} else {
		let _ = writeln!(
			text,
			"Use `{command} track <document>` for a document already in Git."
		);
	}
	text.push_str(
		"To choose a root directly, set `root: true` in that directory's \
		 `source-sentry.yaml` and add it to Git.",
	);
	Ok(text)
}

/// The preview: roots, the candidates in full, and the documents already
/// tracked, counted by placement, because `init` only acts on candidates.
fn render_preview(workspace: &Workspace, preview: &InitPreview) -> String {
	let mut text = String::new();
	let roots: Vec<String> = preview
		.roots
		.iter()
		.map(|path| workspace.display_path(path))
		.collect();
	let _ = writeln!(
		text,
		"{}  {}",
		output::bold("Roots"),
		if roots.is_empty() {
			"none yet".to_owned()
		} else {
			roots.join(", ")
		}
	);
	let mut placements = std::collections::BTreeMap::<String, usize>::new();
	for claim in &preview.claims {
		let placement = match &claim.placement {
			Placement::OnFile => "on-file".to_owned(),
			Placement::Lockfile { directory } => {
				format!("lockfile:{}", workspace.display_path(directory))
			}
			Placement::Remote { owner, .. } => format!("remote:{owner}"),
		};
		*placements.entry(placement).or_default() += 1;
	}
	let tracked: Vec<String> = placements
		.iter()
		.map(|(placement, count)| format!("{count} {placement}"))
		.collect();
	let _ = writeln!(
		text,
		"{}  {}",
		output::bold("Tracked"),
		if tracked.is_empty() {
			"none yet".to_owned()
		} else {
			format!("{} ({})", preview.claims.len(), tracked.join(", "))
		}
	);
	let _ = writeln!(
		text,
		"\n{} ({})",
		output::bold("Candidates"),
		preview.candidates.len()
	);
	for candidate in &preview.candidates {
		let _ = writeln!(
			text,
			"  {}  in root {}",
			workspace.display_path(&candidate.path),
			workspace.display_path(&candidate.root)
		);
	}
	if !preview.candidates.is_empty() {
		let command = workspace.command_prefix();
		let _ = write!(
			text,
			"\nRegister candidates as unattested with `{command} init <path>...` or `{command} init --all`."
		);
	}
	text
}

/// What adoption registers.
fn summary(workspace: &Workspace, summary: &InitSummary) -> String {
	let mut text = format!(
		"Register {} as unattested\n",
		describe::count(summary.registered.len(), "document", "documents")
	);
	for registered in &summary.registered {
		super::track::registration(workspace, &mut text, registered);
	}
	super::track::carried(workspace, &mut text, &summary.carried);
	text
}

#[cfg(test)]
mod tests {
	use std::fs;

	use clap::Parser as _;

	use super::*;
	use crate::cli::{Cli, Command};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};

	fn adopt_all(repo: &Repo) -> Result<u8, Failure> {
		let cli = Cli::parse_from(["source-sentry", "init", "--all", "--yes"]);
		let Command::Init(args) = cli.command else {
			panic!("expected init")
		};
		run(&repo.workspace(), &args, Printer::new(true))
	}

	#[test]
	fn adoption_refuses_when_the_inherited_declaration_changes() {
		let repo = Repo::new();
		repo.write(".source-sentry/source-sentry.yaml", "version: 1\nseries:\n  audits:\n    pattern: 'docs/v(?P<version>\\d+)\\.md'\n    version-kind: integer\n    lifecycle: living\n");
		repo.write("docs/source-sentry.yaml", "root: true\n");
		repo.write(
			"docs/v1.md",
			"---\nsource-sentry:\n  owners: [original]\n---\n# Previous\n",
		);
		repo.write("docs/v2.md", "# Candidate\n");
		repo.git(&["add", "--all"]);
		let predecessor = repo.path("docs/v1.md");
		save_before_commit_check(move || {
			fs::write(
				predecessor,
				"---\nsource-sentry:\n  owners: [new]\n---\n# Previous\n",
			)
			.unwrap();
		});

		let error = adopt_all(&repo).unwrap_err();
		assert_eq!(error.code, exit::OPERATIONAL);
		assert!(error.message.contains("docs/v2.md"), "{}", error.message);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert!(!repo.path("docs/source-sentry.lock").exists());
	}

	#[test]
	fn adoption_keeps_the_approved_list_when_another_candidate_appears() {
		let repo = Repo::new();
		repo.write("docs/source-sentry.yaml", "root: true\n");
		repo.write("docs/first.md", "# First\n");
		repo.write("docs/second.md", "# Second\n");
		repo.git(&["add", "--all"]);
		let later = repo.path("docs/second.md");
		let parked = repo.path("parked.md");
		fs::rename(&later, &parked).unwrap();
		save_before_commit_check(move || fs::rename(parked, later).unwrap());

		assert_eq!(adopt_all(&repo).unwrap(), exit::SUCCESS);
		let lock =
			fs::read_to_string(repo.path("docs/source-sentry.lock")).unwrap();
		assert!(lock.contains("first.md"), "{lock}");
		assert!(!lock.contains("second.md"), "{lock}");
	}
}
