//! Changes made between an attestation preview and its approved write.

use std::fs;
use std::path::Path;
use std::process::Command;

use source_sentry_core::model::{DocumentId, RepoPath};
use source_sentry_core::mutate::{
	AttestMode, AttestRequest, Selection, attest,
};
use source_sentry_core::ports::{Canonical, Snapshot};

use super::apply_approved;
use crate::commands::load;
use crate::exit;
use crate::workspace::Workspace;

const SOURCE: &str = "fn a() {}\n";

fn git(directory: &Path, global: &Path, args: &[&str]) {
	let output = Command::new("git")
		.args(args)
		.current_dir(directory)
		.env("GIT_CONFIG_NOSYSTEM", "1")
		.env("GIT_CONFIG_GLOBAL", global)
		.output()
		.unwrap();
	assert!(
		output.status.success(),
		"git {args:?}: {}",
		String::from_utf8_lossy(&output.stderr)
	);
}

/// Refusing a changed selection leaves the declaration as it was at preview.
/// The same approved plan can be applied with the source state restored.
#[test]
fn an_approved_plan_refuses_changed_oids_and_membership() {
	let global = tempfile::NamedTempFile::new().unwrap();
	for (declaration, explicit, change) in [
		(r#""path":"/a.rs""#, false, "edit"),
		(r#""path":"/a.rs""#, true, "edit"),
		(r#""path":"/a.rs""#, false, "remove"),
		(r#""pattern":"/*.rs""#, true, "add"),
		(r#""pattern":"/*.rs""#, false, "remove"),
	] {
		let repo = tempfile::tempdir().unwrap();
		let directory = repo.path();
		let git = |args: &[&str]| git(directory, global.path(), args);
		git(&["init", "--quiet"]);
		git(&["config", "core.autocrlf", "false"]);
		fs::write(directory.join("guide.md"), "# Guide\n").unwrap();
		fs::write(directory.join("a.rs"), SOURCE).unwrap();
		let declaration = format!(
			r#"{{"schema":1,"documents":{{"guide.md":{{"sources":[{{{declaration}}}]}}}},"retired":{{}}}}"#
		);
		let lockfile = directory.join("source-sentry.lock");
		fs::write(&lockfile, &declaration).unwrap();
		git(&["add", "--all"]);

		let workspace = Workspace::open(Some(directory)).unwrap();
		let snapshot = workspace.repository.working_tree_snapshot().unwrap();
		let (_, inventory) = load(&workspace, &snapshot).unwrap();
		let source = RepoPath::new("a.rs").unwrap();
		let expectations = explicit.then(|| {
			let values = snapshot
				.canonical_oids(std::slice::from_ref(&source))
				.unwrap();
			let [Canonical::Oid(oid)] = values.as_slice() else {
				panic!("expected the source's OID, got {values:?}");
			};
			vec![source_sentry_core::mutate::Expectation::Present {
				path: source,
				oid: oid.clone(),
			}]
		});
		let request = AttestRequest {
			document: DocumentId::Local(RepoPath::new("guide.md").unwrap()),
			selection: Selection::All,
			expectations,
			reviewer: None,
			at: "2026-10-02T10:00:00Z".parse().unwrap(),
			reread: false,
		};
		let planned = attest(&snapshot, &inventory, &request).unwrap();

		match change {
			"edit" => fs::write(directory.join("a.rs"), "fn changed() {}\n").unwrap(),
			"add" => {
				fs::write(directory.join("b.rs"), "fn b() {}\n").unwrap();
				git(&["add", "b.rs"]);
			}
			"remove" => git(&["update-index", "--force-remove", "a.rs"]),
			_ => panic!("unknown fixture change"),
		}
		let error = apply_approved(
			&workspace,
			&inventory.project,
			&request,
			AttestMode::Changes,
			&planned,
		)
		.unwrap_err();
		assert_eq!(error.code, exit::REFUSED);
		assert!(error.message.contains("fresh preview"), "{}", error.message);
		assert_eq!(fs::read_to_string(&lockfile).unwrap(), declaration);

		match change {
			"edit" => fs::write(directory.join("a.rs"), SOURCE).unwrap(),
			"add" => git(&["update-index", "--force-remove", "b.rs"]),
			"remove" => git(&["add", "a.rs"]),
			_ => panic!("unknown fixture change"),
		}
		apply_approved(
			&workspace,
			&inventory.project,
			&request,
			AttestMode::Changes,
			&planned,
		)
		.unwrap();
		assert_ne!(fs::read_to_string(&lockfile).unwrap(), declaration);
	}
}

#[test]
fn a_save_after_the_selection_recheck_refuses_the_attestation() {
	use clap::Parser as _;

	use crate::cli::{Cli, Command as CliCommand};
	use crate::commands::apply::tests::{Repo, save_before_commit_check};
	use crate::output::Printer;

	let repo = Repo::new();
	let lock = r#"{"schema":1,"documents":{"guide.md":{"sources":[{"path":"source.txt"}]}},"retired":{}}"#;
	repo.write("guide.md", "# Guide\n");
	repo.write("source.txt", "original\n");
	repo.write("source-sentry.lock", lock);
	repo.git(&["add", "--all"]);
	let source = repo.path("source.txt");
	save_before_commit_check(move || fs::write(source, "edited\n").unwrap());

	let cli = Cli::parse_from(["source-sentry", "attest", "guide.md", "--yes"]);
	let CliCommand::Attest(args) = cli.command else {
		panic!("expected attest")
	};
	let error =
		super::run(&repo.workspace(), &args, Printer::new(true)).unwrap_err();

	assert_eq!(error.code, exit::OPERATIONAL);
	assert!(error.message.contains("source.txt"), "{}", error.message);
	assert!(error.message.contains("fresh preview"), "{}", error.message);
	assert_eq!(
		fs::read_to_string(repo.path("source-sentry.lock")).unwrap(),
		lock
	);
}
