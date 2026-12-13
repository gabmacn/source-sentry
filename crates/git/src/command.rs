//! Runs the `git` executable against the repository that `git2` opened.

use std::{
	ffi::OsString,
	fs::File,
	io::{self, Write as _},
	path::{Path, PathBuf},
	process::{Command, ExitStatus, Stdio},
	thread,
};

use source_sentry_core::ports::{BackendError, BackendErrorKind};

use crate::error::{caused, failure};

/// Environment variables that would point git at another index or repository
/// layout than the one `git2` opened. They are removed from every child,
/// and given again, resolved, when git's environment was honoured.
const REDIRECTING_VARIABLES: [&str; 4] = [
	"GIT_INDEX_FILE",
	"GIT_COMMON_DIR",
	"GIT_OBJECT_DIRECTORY",
	"GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// Environment variables that change how git reads every pathspec. They are
/// a user's preference for the commands they type; Source Sentry's own
/// pathspecs are exact, and git refuses `--literal-pathspecs`, which it
/// passes, together with any of the others. They are removed from every
/// child.
const PATHSPEC_VARIABLES: [&str; 4] = [
	"GIT_ICASE_PATHSPECS",
	"GIT_GLOB_PATHSPECS",
	"GIT_NOGLOB_PATHSPECS",
	"GIT_LITERAL_PATHSPECS",
];

/// Configuration that turns the Git LFS filter driver into a no-op for one
/// command, so that git applies only its built-in conversions to a path with
/// `filter=lfs`. Git skips a driver whose commands are empty, and `required`
/// would otherwise make it fail instead (the LFS clean filter never
/// runs).
pub(crate) const LFS_DRIVER_DISABLED: [&str; 8] = [
	"-c",
	"filter.lfs.clean=",
	"-c",
	"filter.lfs.smudge=",
	"-c",
	"filter.lfs.process=",
	"-c",
	"filter.lfs.required=false",
];

/// What a finished `git` command printed.
pub(crate) struct Finished {
	/// The exit status.
	pub status: ExitStatus,
	/// Standard output.
	pub stdout: Vec<u8>,
	/// Standard error.
	pub stderr: Vec<u8>,
}

/// Builds `git` commands bound to one repository.
///
/// Every command gets `GIT_DIR` and, for a non-bare repository,
/// `GIT_WORK_TREE`, so that it reads exactly the repository `git2` opened,
/// and the index that `GIT_INDEX_FILE` named, resolved, when the repository
/// was opened from git's environment. Every other redirecting variable is
/// removed. Commands also get the safety settings of [`safe_command`].
#[derive(Clone, Debug)]
pub(crate) struct Git {
	/// The git directory.
	directory: PathBuf,
	work_dir: Option<PathBuf>,
	redirects: Vec<(&'static str, OsString)>,
	ignore_attribute_source: bool,
	attribute_file: Option<PathBuf>,
	filter_config: Option<PathBuf>,
}

impl Git {
	/// Binds commands to the repository at `git_dir`, with the working tree
	/// at `work_dir` when it has one.
	pub(crate) fn new(git_dir: &Path, work_dir: Option<&Path>) -> Self {
		Self {
			directory: git_dir.to_path_buf(),
			work_dir: work_dir.map(Path::to_path_buf),
			redirects: Vec::new(),
			ignore_attribute_source: false,
			attribute_file: None,
			filter_config: None,
		}
	}

	/// Binds a conversion probe to its scratch repository and its own
	/// attributes, even if the caller selected a tree of attributes.
	pub(crate) fn for_attribute_probe(git_dir: &Path, work_dir: &Path) -> Self {
		let mut git = Self::new(git_dir, Some(work_dir));
		git.ignore_attribute_source = true;
		git
	}

	/// Keeps the original git directory and configuration, but reads
	/// in-tree attributes from the scratch checkout. `attribute_file`
	/// preserves the configured global attribute file across the change.
	/// `filter_config` disables drivers during hashing in the checkout.
	pub(crate) fn with_attribute_checkout(
		&self,
		checkout: &Path,
		attribute_file: Option<&Path>,
		filter_config: PathBuf,
	) -> Self {
		let mut git = self.clone();
		git.work_dir = Some(checkout.to_path_buf());
		git.attribute_file = attribute_file.map(Path::to_path_buf);
		git.filter_config = Some(filter_config);
		git
	}

	/// Gives every command `variable`, one of the redirecting variables,
	/// with `value`, which must not depend on the command's directory.
	pub(crate) fn redirect(&mut self, variable: &'static str, value: OsString) {
		debug_assert!(REDIRECTING_VARIABLES.contains(&variable));
		self.redirects.push((variable, value));
	}

	/// Runs `git` with `args`, feeding `input` to its standard input, and
	/// returns its output whatever its exit status.
	///
	/// # Errors
	///
	/// Fails with [`BackendErrorKind::GitExecutable`] when `git` cannot be
	/// started, for example because it is not on the `PATH`, or when its
	/// standard input or output breaks.
	pub(crate) fn run(
		&self,
		args: &[&str],
		input: Option<&[u8]>,
	) -> Result<Finished, BackendError> {
		let mut command = self.command(args);
		command
			.stdin(if input.is_some() {
				Stdio::piped()
			} else {
				Stdio::null()
			})
			.stdout(Stdio::piped())
			.stderr(Stdio::piped());

		let mut child = command
			.spawn()
			.map_err(|error| spawn_failure(args, error))?;
		let stdin = child.stdin.take();
		// The input is written from a second thread while this one drains the
		// output, because git answers `--stdin-paths` line by line and would
		// block on a full output pipe while this side blocks on a full input
		// pipe.
		let (output, written) = thread::scope(|scope| {
			let writer = scope.spawn(move || -> io::Result<()> {
				if let (Some(mut pipe), Some(bytes)) = (stdin, input) {
					pipe.write_all(bytes)?;
				}
				Ok(())
			});
			let output = child.wait_with_output();
			let written = writer
				.join()
				.unwrap_or_else(|_| Err(io::Error::other("the input writer panicked")));
			(output, written)
		});
		let output = output.map_err(|error| {
			caused(
				BackendErrorKind::GitExecutable,
				format!("lost contact with `git {}`", args.join(" ")),
				error,
			)
		})?;
		// A failed command often stops reading early; its exit status and
		// message explain more than the broken pipe does.
		if output.status.success() {
			written.map_err(|error| {
				caused(
					BackendErrorKind::GitExecutable,
					format!("cannot send input to `git {}`", args.join(" ")),
					error,
				)
			})?;
		}
		Ok(Finished {
			status: output.status,
			stdout: output.stdout,
			stderr: output.stderr,
		})
	}

	/// A `git` command with `args`, bound to the repository, with the safety
	/// settings and without its standard streams set.
	fn command(&self, args: &[&str]) -> Command {
		let mut command = safe_command();
		if let Some(file) = &self.attribute_file {
			let mut setting = OsString::from("core.attributesFile=");
			setting.push(file);
			command.arg("-c").arg(setting);
		}
		if let Some(file) = &self.filter_config {
			let mut setting = OsString::from("include.path=");
			setting.push(file);
			command.arg("-c").arg(setting);
		}
		command.args(args).env("GIT_DIR", &self.directory);
		for variable in REDIRECTING_VARIABLES {
			command.env_remove(variable);
		}
		for (variable, value) in &self.redirects {
			command.env(variable, value);
		}
		if self.ignore_attribute_source {
			command.env_remove("GIT_ATTR_SOURCE");
		}

		match &self.work_dir {
			Some(work_dir) => {
				command.env("GIT_WORK_TREE", work_dir).current_dir(work_dir);
			}
			None => {
				command
					.env_remove("GIT_WORK_TREE")
					.current_dir(&self.directory);
			}
		}
		command
	}

	/// Runs `git` like [`Git::run`] and returns its standard output.
	///
	/// # Errors
	///
	/// Fails like [`Git::run`], and when `git` exits unsuccessfully.
	pub(crate) fn output(
		&self,
		args: &[&str],
		input: Option<&[u8]>,
	) -> Result<Vec<u8>, BackendError> {
		let finished = self.run(args, input)?;
		if finished.status.success() {
			Ok(finished.stdout)
		} else {
			Err(exit_failure(args, &finished))
		}
	}

	/// Runs Git with a file as its standard input. This lets an attribute
	/// checkout hash a working-tree file without loading it into memory.
	pub(crate) fn output_from_file(
		&self,
		args: &[&str],
		file: File,
	) -> Result<Vec<u8>, BackendError> {
		let output = self
			.command(args)
			.stdin(file)
			.output()
			.map_err(|error| spawn_failure(args, error))?;
		if output.status.success() {
			Ok(output.stdout)
		} else {
			Err(exit_failure(
				args,
				&Finished {
					status: output.status,
					stdout: output.stdout,
					stderr: output.stderr,
				},
			))
		}
	}
}

/// Runs `git -C <start>` with `args`, before any repository is bound: git
/// finds the repository itself, from `start` and the process's environment.
/// It gets the safety settings of every command, and no input.
///
/// It leaves out what binds a command to a repository, because that is
/// what git is asked to find: it sets neither `GIT_DIR` nor `GIT_WORK_TREE`,
/// keeps `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY` and
/// `GIT_ALTERNATE_OBJECT_DIRECTORIES` from the environment, and starts in
/// `start` through `-C` rather than in the working tree.
///
/// # Errors
///
/// Fails with [`BackendErrorKind::GitExecutable`] when `git` cannot be
/// started.
pub(crate) fn unbound(
	start: &Path,
	args: &[&str],
) -> Result<Finished, BackendError> {
	let output = unbound_command(start, args)
		.output()
		.map_err(|error| spawn_failure(args, error))?;
	Ok(Finished {
		status: output.status,
		stdout: output.stdout,
		stderr: output.stderr,
	})
}

/// The command [`unbound`] runs.
fn unbound_command(start: &Path, args: &[&str]) -> Command {
	let mut command = safe_command();
	command.arg("-C").arg(start).args(args).stdin(Stdio::null());
	command
}

/// A `git` command with the settings every command gets, bound or not:
/// `GIT_NO_LAZY_FETCH`, because a partial clone must never fetch during
/// `check`; `GIT_NO_REPLACE_OBJECTS`, so that git reads objects as stored,
/// as `git2` does, and ignores replacement refs; `GIT_OPTIONAL_LOCKS=0`, so
/// that no command refreshes the index; `GIT_TERMINAL_PROMPT=0`, so that git
/// never waits for an answer; and none of the global pathspec settings.
fn safe_command() -> Command {
	let mut command = Command::new("git");
	command
		.env("GIT_NO_LAZY_FETCH", "1")
		.env("GIT_NO_REPLACE_OBJECTS", "1")
		.env("GIT_OPTIONAL_LOCKS", "0")
		.env("GIT_TERMINAL_PROMPT", "0");
	for variable in PATHSPEC_VARIABLES {
		command.env_remove(variable);
	}
	command
}

/// Describes a `git` command that exited unsuccessfully.
pub(crate) fn exit_failure(args: &[&str], finished: &Finished) -> BackendError {
	let message = String::from_utf8_lossy(&finished.stderr);
	failure(
		BackendErrorKind::GitExecutable,
		format!(
			"`git {}` failed ({}): {}{}",
			args.join(" "),
			finished.status,
			message.trim(),
			hint(&message)
		),
	)
}

/// Advice for a failure whose remedy is a git setting.
fn hint(message: &str) -> &'static str {
	if message.contains("Filename too long") {
		". On Windows, `git config core.longpaths true` lets git read paths \
		 longer than 260 characters"
	} else {
		""
	}
}

/// Describes a `git` command that could not be started.
fn spawn_failure(args: &[&str], error: io::Error) -> BackendError {
	let message = if error.kind() == io::ErrorKind::NotFound {
		"the `git` executable was not found on the PATH; Source Sentry needs it \
		 to hash the working tree"
			.to_owned()
	} else {
		format!("cannot start `git {}`", args.join(" "))
	};
	caused(BackendErrorKind::GitExecutable, message, error)
}

#[cfg(test)]
mod tests {
	use std::collections::HashMap;

	use super::*;

	/// The variables `command` sets, as `Some`, or removes, as `None`.
	fn environment(command: &Command) -> HashMap<String, Option<String>> {
		command
			.get_envs()
			.map(|(name, value)| {
				let text = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
				(text(name), value.map(text))
			})
			.collect()
	}

	/// Checks the settings every command gets, bound or not.
	fn assert_safe(environment: &HashMap<String, Option<String>>) {
		for (name, value) in [
			("GIT_NO_LAZY_FETCH", "1"),
			("GIT_NO_REPLACE_OBJECTS", "1"),
			("GIT_OPTIONAL_LOCKS", "0"),
			("GIT_TERMINAL_PROMPT", "0"),
		] {
			assert_eq!(
				environment.get(name),
				Some(&Some(value.to_owned())),
				"{name}"
			);
		}
		for name in PATHSPEC_VARIABLES {
			assert_eq!(environment.get(name), Some(&None), "{name}");
		}
	}

	#[test]
	fn unbound_commands_let_git_find_the_repository_safely() {
		let environment =
			environment(&unbound_command(Path::new("start"), &["rev-parse"]));

		assert_safe(&environment);
		for name in REDIRECTING_VARIABLES
			.into_iter()
			.chain(["GIT_DIR", "GIT_WORK_TREE"])
		{
			assert!(!environment.contains_key(name), "{name}");
		}
	}

	#[test]
	fn bound_commands_read_only_the_bound_repository() {
		let mut git = Git::new(Path::new("repo/.git"), Some(Path::new("repo")));
		git.redirect("GIT_INDEX_FILE", OsString::from("other-index"));
		let environment = environment(&git.command(&["status"]));

		assert_safe(&environment);
		let set = |value: &str| Some(Some(value.to_owned()));
		assert_eq!(environment.get("GIT_DIR").cloned(), set("repo/.git"));
		assert_eq!(environment.get("GIT_WORK_TREE").cloned(), set("repo"));
		assert_eq!(
			environment.get("GIT_INDEX_FILE").cloned(),
			set("other-index")
		);
		for name in REDIRECTING_VARIABLES.into_iter().skip(1) {
			assert_eq!(environment.get(name), Some(&None), "{name}");
		}
	}
}
