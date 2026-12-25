//! The repository a command works on, and the conversion of command-line
//! paths into repository paths.

use std::fmt::Write as _;
use std::io;
use std::path::{Component, Path, PathBuf};

use source_sentry_core::claims::Location;
use source_sentry_core::config::{project_of, project_roots};
use source_sentry_core::model::{DocumentId, RepoPath, escape_controls};
use source_sentry_core::ports::Snapshot;
use source_sentry_git::GitRepository;

use crate::cli::DocumentArg;
use crate::exit::Failure;

mod sources;

/// An open repository, with the directories that command-line paths are
/// resolved against.
pub(crate) struct Workspace {
	/// The path selecting the command project.
	pub(crate) scope: RepoPath,
	/// Tracked working-tree project markers.
	pub(crate) projects: std::collections::BTreeSet<RepoPath>,
	/// The repository.
	pub(crate) repository: GitRepository,
	/// The working tree, canonicalized.
	root: PathBuf,
	/// The working tree as git reports it, for messages: on Windows,
	/// without the `\\?\` prefix that canonicalizing adds.
	root_shown: PathBuf,
	/// The effective directory, below `root`: where git places the start
	/// directory in the working tree, or the root itself when the start
	/// lies outside it, which `GIT_WORK_TREE` allows. Relative command-line
	/// paths start there, and displayed paths are relative to it, as git
	/// takes them.
	current: PathBuf,
	/// The written `-C` options, repeated in order in suggested commands.
	repo_arguments: Vec<PathBuf>,
}

impl Workspace {
	/// Opens the repository from the CLI's effective directory, searching
	/// upward as git does. Keeps the directory options for suggestions.
	///
	/// # Errors
	///
	/// Exit 4 when no repository is found, it is bare, a directory cannot be
	/// resolved, or the repository cannot be read.
	pub(crate) fn open_current(
		repo_arguments: &[PathBuf],
	) -> Result<Self, Failure> {
		Self::open_at(&current_directory()?, repo_arguments)
	}

	/// Opens a test workspace without changing the test process's directory.
	#[cfg(test)]
	pub(crate) fn open(repo: Option<&Path>) -> Result<Self, Failure> {
		let Some(path) = repo else {
			return Self::open_current(&[]);
		};
		Self::open_at(&current_directory()?.join(path), &[path.to_path_buf()])
	}

	fn open_at(
		start: &Path,
		repo_arguments: &[PathBuf],
	) -> Result<Self, Failure> {
		// Git finds the repository, from the start directory and git's
		// environment, so that the commands printed for the user's shell
		// reach the same one.
		let repository = GitRepository::open_from_env(start)
			.map_err(|error| Failure::backend(&error))?;
		let root_shown = repository
			.work_dir()
			.ok_or_else(|| {
				Failure::new(
					crate::exit::OPERATIONAL,
					format!(
						"{} is a bare repository; Source Sentry needs a working tree",
						start.display()
					),
				)
			})?
			.to_path_buf();
		let root = root_shown
			.canonicalize()
			.map_err(|error| io_failure("cannot resolve the working tree", &error))?;
		let snapshot = repository
			.working_tree_snapshot()
			.map_err(|error| Failure::backend(&error))?;
		let projects = project_roots(
			&snapshot.paths().map_err(|error| Failure::backend(&error))?,
		);
		// The project is selected from where git places the start directory,
		// and from the root when it lies outside the working tree, where git
		// also takes relative paths from the root.
		let scope = repository.prefix().cloned().unwrap_or_default();
		let mut current = root.clone();
		current.extend(scope.components());
		Ok(Self {
			scope,
			projects,
			repository,
			root,
			root_shown,
			current,
			repo_arguments: repo_arguments.to_vec(),
		})
	}

	/// The repository path of a filesystem path, relative to the current
	/// directory or absolute in the platform's native form. The path need
	/// not exist, so that a deleted document can still be named.
	///
	/// # Errors
	///
	/// Exit 64 when the path lies outside the working tree or cannot be a
	/// repository path.
	pub(crate) fn repo_path(&self, argument: &Path) -> Result<RepoPath, Failure> {
		self.repo_path_from(&self.current, argument)
	}

	/// [`Workspace::repo_path`], for a command line that starts in `start`.
	fn repo_path_from(
		&self,
		start: &Path,
		argument: &Path,
	) -> Result<RepoPath, Failure> {
		let absolute = normalize(&start.join(argument));
		let relative =
			repository_relative(&absolute, &self.root).ok_or_else(|| {
				Failure::usage(format!(
					"`{}` is outside the repository at {}",
					shown(argument),
					self.root_shown.display()
				))
			})?;
		let mut components = Vec::new();
		for component in relative.components() {
			let Component::Normal(name) = component else {
				return Err(Failure::usage(format!(
					"`{}` cannot be read as a repository path",
					shown(argument)
				)));
			};
			let name = name.to_str().ok_or_else(|| {
				Failure::usage(format!("`{}` is not valid UTF-8", shown(argument)))
			})?;
			components.push(name);
		}
		RepoPath::new(&components.join("/")).map_err(|error| {
			Failure::usage(format!("`{}`: {error}", shown(argument)))
		})
	}

	/// The repository path of a source spelling: relative to the current
	/// directory, to the project root after a leading `/`, or to the
	/// repository root after `:/`.
	///
	/// # Errors
	///
	/// Exit 64 when the spelling cannot resolve within the working tree.
	pub(crate) fn source_path(
		&self,
		argument: &Path,
	) -> Result<RepoPath, Failure> {
		self.source_path_from(&self.current, argument)
	}

	/// [`Workspace::source_path`], for a command line that starts in
	/// `start`.
	pub(crate) fn source_path_from(
		&self,
		start: &Path,
		argument: &Path,
	) -> Result<RepoPath, Failure> {
		let project = project_of(&self.projects, &self.scope);
		self.source_path_in(start, argument, &project)
	}

	/// Resolves a source spelling using the project of the snapshot being planned.
	fn source_path_in(
		&self,
		start: &Path,
		argument: &Path,
		project: &RepoPath,
	) -> Result<RepoPath, Failure> {
		let written = argument.to_string_lossy();
		let absolute = if written.starts_with('/') || written.starts_with(":/") {
			let path = source_sentry_core::model::resolve_project_source(
				project, None, &written,
			)
			.map_err(|error| Failure::usage(error.to_string()))?;
			self.root_shown.join(path.as_str())
		} else {
			start.join(argument)
		};
		self.repo_path_from(start, &absolute)
	}

	/// The directory that command lines typed for this invocation start in:
	/// the effective directory.
	pub(crate) fn start(&self) -> &Path {
		&self.current
	}

	/// The directory of `project` in the working tree, where a command line
	/// written to run from that project's root starts.
	pub(crate) fn project_directory(&self, project: &RepoPath) -> PathBuf {
		let mut directory = self.root.clone();
		directory.extend(project.components());
		directory
	}

	/// The identity of a document argument.
	///
	/// # Errors
	///
	/// Exit 64 when a path cannot be converted, or names the repository root.
	pub(crate) fn document(
		&self,
		argument: &DocumentArg,
	) -> Result<DocumentId, Failure> {
		match argument {
			DocumentArg::Remote(identity) => Ok(DocumentId::Remote(identity.clone())),
			DocumentArg::Path(path) => {
				let resolved = self.repo_path(path)?;
				if resolved.is_root() {
					return Err(Failure::usage(format!(
						"`{}` is the repository root, not a document",
						shown(path)
					)));
				}
				Ok(DocumentId::Local(resolved))
			}
		}
	}

	/// How to name `document` in a command printed for copying: a path
	/// relative to the current directory, with `/` separators, or the remote
	/// identity.
	pub(crate) fn display_document(&self, document: &DocumentId) -> String {
		match document {
			DocumentId::Remote(identity) => identity.to_string(),
			DocumentId::Local(path) => self.display_path(path),
		}
	}

	/// `path` relative to the effective directory, with `/` separators.
	pub(crate) fn display_path(&self, path: &RepoPath) -> String {
		relative_path(&self.root, &self.root_shown, &self.current, path)
	}

	/// Where `path` is in the filesystem, for reading a working-tree file.
	pub(crate) fn file(&self, path: &RepoPath) -> PathBuf {
		let mut file = self.root_shown.clone();
		file.extend(path.components());
		file
	}

	/// The `-C` options in their written order.
	pub(crate) fn repo_arguments(&self) -> &[PathBuf] {
		&self.repo_arguments
	}

	/// A git command for a hint, to be pasted into the shell the user
	/// started in: `git`, then `-C` as given when it was, then `arguments`,
	/// then `--` and `paths` when there are any. The paths are displayed from
	/// the effective directory, which is where `-C` makes git resolve them,
	/// and `--` keeps a path that begins with `-` from reading as an option.
	pub(crate) fn git_command(
		&self,
		arguments: &[&str],
		paths: &[&RepoPath],
	) -> String {
		git_command_line(
			self.repo_arguments(),
			arguments,
			paths.iter().map(|path| self.display_path(path)),
		)
	}

	/// The command that stages just `paths`. Git reads the paths of `add` as
	/// patterns, so a path that it could read as one takes
	/// `--literal-pathspecs`.
	pub(crate) fn git_add(&self, paths: &[&RepoPath]) -> String {
		self.git_literal(&["add"], paths)
	}

	/// The command that marks just `path` intent-to-add, spelled as
	/// [`Self::git_add`] spells its paths.
	pub(crate) fn git_intend_to_add(&self, path: &RepoPath) -> String {
		self.git_literal(&["add", "-N"], &[path])
	}

	/// The command that restores just `path` from git's index.
	pub(crate) fn git_restore(&self, path: &RepoPath) -> String {
		self.git_literal(&["restore"], &[path])
	}

	/// The command that stages the deletion of just `path`.
	pub(crate) fn git_stage_deletion(&self, path: &RepoPath) -> String {
		self.git_literal(&["rm", "--cached"], &[path])
	}

	/// The git command `arguments`, which reads its paths as patterns, made
	/// to name just `paths`.
	fn git_literal(&self, arguments: &[&str], paths: &[&RepoPath]) -> String {
		let pattern = paths.iter().any(|path| {
			let shown = self.display_path(path);
			// A leading `:` begins pathspec magic, such as `:/` or `:(glob)`.
			shown.starts_with(':') || shown.contains(['*', '?', '[', '\\'])
		});

		let literal: &[&str] = if pattern {
			&["--literal-pathspecs"]
		} else {
			&[]
		};
		self.git_command(&[literal, arguments].concat(), paths)
	}

	/// The command that stages the normalized bytes of just `path`.
	pub(crate) fn git_renormalize(&self, path: &RepoPath) -> String {
		self.git_command(&["--literal-pathspecs", "add", "--renormalize"], &[path])
	}

	/// The command that stages the resolution of the conflicts at `paths`.
	pub(crate) fn git_stage_resolution(&self, paths: &[&RepoPath]) -> String {
		self.git_command(&["--literal-pathspecs", "add"], paths)
	}

	/// The command that fetches the history a shallow clone lacks.
	pub(crate) fn git_unshallow(&self) -> String {
		self.git_command(&["fetch", "--unshallow"], &[])
	}

	/// A local document as a Source Sentry command argument, displayed from
	/// the effective directory, with `./` in front when it would otherwise
	/// read as an option or as a remote identity. Not yet quoted.
	pub(crate) fn document_argument(&self, path: &RepoPath) -> String {
		let shown = self.display_path(path);
		if shown.starts_with('-')
			|| matches!(
				crate::cli::parse_document(&shown),
				Ok(DocumentArg::Remote(_))
			) {
			format!("./{shown}")
		} else {
			shown
		}
	}

	/// The command prefix for a hint, including the directory options.
	pub(crate) fn command_prefix(&self) -> String {
		let mut prefix = source_sentry_core::SLUG.to_owned();
		for repo in self.repo_arguments() {
			let argument = repo.display().to_string();
			let separator = if argument.starts_with('-') { "=" } else { " " };
			let _ = write!(
				prefix,
				" -C{separator}{}",
				crate::quote::shell_word(&argument)
			);
		}
		prefix
	}
}

/// Where a diagnostic points: `file:line:column`, or the file and field
/// when the line is unknown.
pub(crate) fn location(workspace: &Workspace, location: &Location) -> String {
	let mut text = workspace.display_path(&location.file);
	match (location.line, location.column) {
		(Some(line), Some(column)) => {
			let _ = write!(text, ":{line}:{column}");
		}
		(Some(line), None) => {
			let _ = write!(text, ":{line}");
		}
		(None, _) => {
			if let Some(field) = &location.field {
				let _ = write!(text, " `{field}`");
			}
		}
	}
	text
}

/// `path` relative to `current`, a directory below the working tree `root`,
/// with `/` separators; `root_shown` spells the root for an absolute path.
fn relative_path(
	root: &Path,
	root_shown: &Path,
	current: &Path,
	path: &RepoPath,
) -> String {
	let target: Vec<String> = root
		.components()
		.map(|component| component.as_os_str().to_string_lossy().into_owned())
		.chain(path.components().map(str::to_owned))
		.collect();
	let current: Vec<String> = current
		.components()
		.map(|component| component.as_os_str().to_string_lossy().into_owned())
		.collect();
	let common = target
		.iter()
		.zip(&current)
		.take_while(|(left, right)| left == right)
		.count();
	if common == 0 {
		return root_shown.join(path.as_str()).display().to_string();
	}
	let mut parts: Vec<&str> = vec![".."; current.len() - common];
	parts.extend(target[common..].iter().map(String::as_str));
	if parts.is_empty() {
		".".to_owned()
	} else {
		parts.join("/")
	}
}

/// A git command for a hint: `git`, then the `-C` options when
/// given, then `arguments`, then `--` and the displayed `paths` when there
/// are any, each word quoted for the shell.
fn git_command_line(
	repo_arguments: &[PathBuf],
	arguments: &[&str],
	paths: impl Iterator<Item = String>,
) -> String {
	let mut words = vec!["git".to_owned()];
	for repo in repo_arguments {
		words.push("-C".to_owned());
		words.push(repo.display().to_string());
	}
	words.extend(arguments.iter().map(|argument| (*argument).to_owned()));

	let mut paths = paths.peekable();
	if paths.peek().is_some() {
		words.push("--".to_owned());
		words.extend(paths);
	}

	words
		.iter()
		.map(|word| crate::quote::shell_word(word))
		.collect::<Vec<_>>()
		.join(" ")
}

/// Resolves `.` and `..` lexically, as git does for pathspecs.
fn normalize(path: &Path) -> PathBuf {
	let mut normalized = PathBuf::new();
	for component in path.components() {
		match component {
			Component::CurDir => {}
			Component::ParentDir => {
				normalized.pop();
			}
			Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
				normalized.push(component.as_os_str());
			}
		}
	}
	normalized
}

/// Finds the filesystem spelling of the repository root before resolving
/// anything inside it. Everything below that boundary stays lexical, so
/// git symlinks and case-only renames retain their exact identities.
fn repository_relative(path: &Path, root: &Path) -> Option<PathBuf> {
	let ancestors: Vec<_> = path.ancestors().collect();
	for ancestor in ancestors.into_iter().rev() {
		if ancestor
			.canonicalize()
			.is_ok_and(|canonical| canonical == root)
		{
			return path.strip_prefix(ancestor).ok().map(Path::to_path_buf);
		}
	}
	None
}

/// A path argument as a message quotes it.
fn shown(argument: &Path) -> String {
	escape_controls(&argument.to_string_lossy())
}

/// The process's current directory, as the operating system reports it.
fn current_directory() -> Result<PathBuf, Failure> {
	std::env::current_dir()
		.map_err(|error| io_failure("cannot read the current directory", &error))
}

/// An I/O failure while resolving directories: exit 4.
fn io_failure(context: &str, error: &io::Error) -> Failure {
	Failure::new(crate::exit::OPERATIONAL, format!("{context}: {error}"))
}
