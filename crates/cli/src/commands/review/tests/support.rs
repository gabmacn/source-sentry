//! Temporary repositories and a scripted human interaction boundary.

use std::collections::VecDeque;
use std::fs;
use std::io::Write as _;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use source_sentry_core::model::{DocumentId, RepoPath};
use source_sentry_core::mutate::{
	AttestRequest, DocumentDiff, Selection, attest,
};
use tempfile::TempDir;

use super::super::closing::{Closing, Part};
use super::super::opening::Opening;
use super::super::render::{self, Paint};
use super::super::{Answer, Batch, Bulk, Interface, View, session};
use crate::cli::{DocumentArg, ReviewArgs};
use crate::commands::load;
use crate::exit::Failure;
use crate::workspace::Workspace;

/// A tracked fixture repository, never the product repository.
pub(in crate::commands::review) struct Repo {
	/// Owns the directory until the session and its snapshots have closed.
	pub(in crate::commands::review) directory: TempDir,
	/// Empty global git configuration, outside the tracked fixture files.
	global: tempfile::NamedTempFile,
}

impl Repo {
	/// Creates local documents with the supplied lockfile declarations.
	pub(in crate::commands::review) fn new(entries: Value) -> Self {
		let repo = Self {
			directory: tempfile::tempdir().unwrap(),
			global: tempfile::NamedTempFile::new().unwrap(),
		};
		repo.git(&["init", "--quiet", "--initial-branch=main"]);
		for (key, value) in [
			("user.name", "Test Reviewer"),
			("user.email", "test@example.com"),
			("commit.gpgsign", "false"),
			("core.autocrlf", "false"),
			("core.safecrlf", "false"),
		] {
			repo.git(&["config", key, value]);
		}
		repo.write(".source-sentry/source-sentry.yaml", "version: 1\n");
		repo.write("src/a.rs", "old a\n");
		repo.write("src/b.rs", "old b\n");
		for (id, _) in entries.as_object().unwrap() {
			if !id.contains(':') {
				repo.write(id, "# Document\n");
			}
		}
		let mut lockfile = json!({"schema": 1, "retired": {}});
		lockfile["documents"] = entries;
		repo.write(
			"source-sentry.lock",
			&serde_json::to_string(&lockfile).unwrap(),
		);
		repo.commit();
		repo
	}

	/// Opens the fixture without changing the process's current directory.
	pub(in crate::commands::review) fn workspace(&self) -> Workspace {
		Workspace::open(Some(self.directory.path())).unwrap()
	}

	/// Replaces a working-tree file, creating its parent directories.
	pub(in crate::commands::review) fn write(&self, path: &str, text: &str) {
		let target = self.directory.path().join(path);
		fs::create_dir_all(target.parent().unwrap()).unwrap();
		fs::write(target, text).unwrap();
	}

	/// Reads a fixture file as text.
	pub(in crate::commands::review) fn read(&self, path: &str) -> String {
		fs::read_to_string(self.directory.path().join(path)).unwrap()
	}

	/// Reads a document's current declaration from the fixture's lockfile.
	pub(in crate::commands::review) fn entry(&self, document: &str) -> Value {
		serde_json::from_str::<Value>(&self.read("source-sentry.lock")).unwrap()["documents"][document].clone()
	}

	/// Runs git with isolated global configuration and asserts success.
	pub(in crate::commands::review) fn git(&self, args: &[&str]) -> String {
		let output = Command::new("git")
			.args(args)
			.current_dir(self.directory.path())
			.env("GIT_CONFIG_NOSYSTEM", "1")
			.env("GIT_CONFIG_GLOBAL", self.global.path())
			.env("GIT_AUTHOR_DATE", "2026-10-01T10:00:00Z")
			.env("GIT_COMMITTER_DATE", "2026-10-01T10:00:00Z")
			.output()
			.unwrap();
		assert!(
			output.status.success(),
			"git {args:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		String::from_utf8(output.stdout).unwrap().trim().to_owned()
	}

	/// Lists a committed file as unmerged in the index, as a merge conflict
	/// leaves it. The working tree is left alone.
	pub(super) fn conflict(&self, path: &str) {
		let blob = self.git(&["rev-parse", &format!("HEAD:{path}")]);
		self.git(&["rm", "--quiet", "--cached", path]);

		let mut child = Command::new("git")
			.args(["update-index", "--index-info"])
			.current_dir(self.directory.path())
			.stdin(Stdio::piped())
			.spawn()
			.unwrap();
		let mut stdin = child.stdin.take().unwrap();
		for stage in [2, 3] {
			writeln!(stdin, "100644 {blob} {stage}\t{path}").unwrap();
		}
		drop(stdin);
		assert!(child.wait().unwrap().success());
	}

	/// Commits the fixture, preserving source baselines in the object database.
	pub(super) fn commit(&self) {
		self.git(&["add", "--all"]);
		self.git(&["commit", "--quiet", "--allow-empty", "-m", "Fixture"]);
	}

	/// Prepares an already reviewed document through the ordinary planner.
	pub(in crate::commands::review) fn attest(&self, document: &str) {
		let workspace = self.workspace();
		let snapshot = workspace.repository.working_tree_snapshot().unwrap();
		let (_, inventory) = load(&workspace, &snapshot).unwrap();
		let planned = attest(
			&snapshot,
			&inventory,
			&AttestRequest {
				document: local(document),
				selection: Selection::All,
				expectations: None,
				reviewer: Some("Earlier Reviewer".to_owned()),
				at: "2026-10-02T10:00:00Z".parse().unwrap(),
				reread: true,
			},
		)
		.unwrap();
		workspace.repository.apply(&planned.plan).unwrap();
	}

	/// Runs a session over the whole repository with `--all`, which also
	/// asks about documents that are not due yet.
	pub(super) fn run_all(&self, script: &mut Script) -> Result<(), Failure> {
		let mut args = self.args(&[]);
		args.all = true;
		session::run(&self.workspace(), &args, script)
	}

	/// Runs a session with an optional explicit selection and reviewer.
	pub(super) fn run(
		&self,
		selected: &[&str],
		script: &mut Script,
	) -> Result<(), Failure> {
		let args = self.args(selected);
		session::run(&self.workspace(), &args, script)
	}

	/// The arguments for a fixture session; paths are absolute because tests
	/// share the process's current directory.
	pub(in crate::commands::review) fn args(
		&self,
		selected: &[&str],
	) -> ReviewArgs {
		ReviewArgs {
			documents: selected
				.iter()
				.map(|path| DocumentArg::Path(self.directory.path().join(path)))
				.collect(),
			context: "default".to_owned(),
			reviewer: None,
			plain: false,
			by_source: false,
			force: false,
			all: false,
		}
	}
}

/// A local document identity in a fixture.
pub(super) fn local(path: &str) -> DocumentId {
	DocumentId::Local(RepoPath::new(path).unwrap())
}

/// The measure of every scripted display.
const WIDTH: usize = 100;

/// One scripted interaction, including changes made while a prompt is open.
pub(super) enum Step {
	/// A submitted answer or end of input.
	Answer(Option<Answer>),
	/// A source changes after display and before this answer is submitted.
	Change(&'static str, String, Answer),
	/// Moves a working-tree file, then answers yes.
	Move(&'static str, &'static str),
	/// A response to the bulk confirmation, or end of input: `true` records
	/// the due documents.
	Confirm(Option<bool>),
	/// Moves a source once the bulk confirmation is open, then approves.
	MoveAtConfirmation(&'static str, &'static str),
	/// A response to the bulk confirmation that records the due documents,
	/// including those that can only be recorded by a reread.
	ConfirmRereads,
	/// A response to the bulk confirmation that records every document, not
	/// due yet or recorded only by a reread included.
	ConfirmEverythingAndRereads,
	/// An external source edit made immediately after a review is recorded.
	ChangeAfterReview(&'static str, String),
	/// The files an editor command changes before it closes.
	Edit(Vec<(&'static str, String)>),
}

/// A user who answers from a script and retains the session's evidence.
pub(super) struct Script {
	/// The fixture directory for changes performed at prompts.
	root: std::path::PathBuf,
	/// The remaining interactions.
	steps: VecDeque<Step>,
	/// Every opening presented; a session has one at most.
	pub(super) openings: Vec<Opening>,
	/// Every document shown, including retries.
	pub(super) shown: Vec<DocumentId>,
	/// Every bounded display, with paths rendered by the workspace.
	pub(super) displays: Vec<String>,
	/// Every comparison the user saw, with its exact expectations.
	pub(super) comparisons: Vec<DocumentDiff>,
	/// Session messages, including the final evaluation.
	pub(super) messages: Vec<String>,
	/// Bulk confirmation counts: remaining and unseen.
	pub(super) confirmations: Vec<(usize, usize)>,
	/// How many documents not due yet each bulk confirmation offered.
	pub(super) later: Vec<usize>,
	/// How many documents each bulk confirmation named as recorded only by
	/// a reread.
	pub(super) rereads: Vec<usize>,
	/// The listing of those documents that the line mode prints with each
	/// bulk confirmation, for the documents it chose.
	pub(super) listings: Vec<String>,
	/// Full diffs requested by the user.
	pub(super) diffs: Vec<String>,
}

impl Script {
	/// A scripted interaction sequence; exhaustion means end of input.
	pub(super) fn new(
		repo: &Repo,
		steps: impl IntoIterator<Item = Step>,
	) -> Self {
		Self::at(repo.directory.path(), steps)
	}

	/// Scripts a session whose fixture is owned by a parent test process.
	pub(super) fn at(
		root: &std::path::Path,
		steps: impl IntoIterator<Item = Step>,
	) -> Self {
		Self {
			root: root.to_path_buf(),
			steps: steps.into_iter().collect(),
			openings: Vec::new(),
			shown: Vec::new(),
			displays: Vec::new(),
			comparisons: Vec::new(),
			messages: Vec::new(),
			confirmations: Vec::new(),
			later: Vec::new(),
			rereads: Vec::new(),
			listings: Vec::new(),
			diffs: Vec::new(),
		}
	}

	/// A session consisting only of one-letter answers.
	pub(super) fn answers(repo: &Repo, answers: &[Answer]) -> Self {
		Self::new(
			repo,
			answers.iter().map(|answer| Step::Answer(Some(*answer))),
		)
	}

	/// The final evaluation message.
	pub(super) fn summary(&self) -> &str {
		self.messages.last().unwrap()
	}
}

impl Interface for Script {
	fn open(&mut self, opening: &Opening) {
		self.openings.push(opening.clone());
	}

	fn show(
		&mut self,
		workspace: &Workspace,
		view: &View,
		shared: Option<render::Shared<'_>>,
	) {
		self.shown.push(view.compared.diff.document.clone());
		self.displays.push(render::document(
			workspace,
			view,
			Paint::Plain,
			WIDTH,
			shared,
		));
		self.comparisons.push(view.compared.diff.clone());
	}

	fn answer(&mut self) -> Result<Option<Answer>, Failure> {
		match self.steps.pop_front() {
			None | Some(Step::Answer(None)) => Ok(None),
			Some(Step::Answer(answer)) => Ok(answer),
			Some(Step::Change(path, content, answer)) => {
				fs::write(self.root.join(path), content).unwrap();
				let status = Command::new("git")
					.args(["add", "--", path])
					.current_dir(&self.root)
					.status()
					.unwrap();
				assert!(status.success());
				Ok(Some(answer))
			}
			Some(Step::Move(from, to)) => {
				fs::rename(self.root.join(from), self.root.join(to)).unwrap();
				Ok(Some(Answer::Yes))
			}
			_ => panic!("expected an answer"),
		}
	}

	fn confirm_all(&mut self, batch: &Batch) -> Result<Option<Bulk>, Failure> {
		self.confirmations.push((batch.due.len(), batch.unseen));
		self.later.push(batch.later.len());
		self.rereads.push(batch.rereads.len());
		let record = |later, rereads| Bulk::Record { later, rereads };
		let answer = match self.steps.pop_front() {
			Some(Step::Confirm(answer)) => answer.map(|yes| {
				if yes {
					record(false, false)
				} else {
					Bulk::Leave
				}
			}),
			Some(Step::ConfirmRereads) => Some(record(false, true)),
			Some(Step::MoveAtConfirmation(from, to)) => {
				fs::rename(self.root.join(from), self.root.join(to)).unwrap();
				Some(record(false, false))
			}
			Some(Step::ConfirmEverythingAndRereads) => Some(record(true, true)),
			_ => panic!("expected a confirmation"),
		};
		// The listing the line mode prints before asking about rereads, for
		// the documents the answer chose.
		let later = matches!(answer, Some(Bulk::Record { later: true, .. }));
		self.listings.push(batch.rereads_listing(later));
		Ok(answer)
	}

	fn full_diff(
		&mut self,
		workspace: &Workspace,
		compared: &DocumentDiff,
	) -> Result<(), Failure> {
		self.diffs.push(render::changes(
			workspace,
			compared,
			None,
			Paint::Plain,
			WIDTH,
			None,
		));
		Ok(())
	}

	fn edit(
		&mut self,
		_workspace: &Workspace,
		_document: &DocumentId,
	) -> Result<(), Failure> {
		let Some(Step::Edit(files)) = self.steps.pop_front() else {
			panic!("expected an editor visit")
		};
		for (path, text) in files {
			fs::write(self.root.join(path), text).unwrap();
		}
		Ok(())
	}

	fn message(&mut self, text: &str) {
		self.messages.push(text.to_owned());
		if text.starts_with("Recorded ")
			&& let Some(Step::ChangeAfterReview(path, content)) = self.steps.front()
		{
			fs::write(self.root.join(path), content).unwrap();
			self.steps.pop_front();
		}
	}

	fn close(&mut self, closing: &Closing, part: Part) {
		// The parts are tested together; the final evaluation decides the
		// whole closing.
		if part == Part::Evaluated {
			self.messages.push(closing.plain());
		}
	}
}
