//! Editor and pager selection, and synchronous shell-command launching.

#[cfg(windows)]
use std::borrow::Cow;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
#[cfg(any(windows, test))]
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(any(windows, test))]
use std::str::Chars;

use source_sentry_core::model::{DocumentId, RepoPath};
use source_sentry_core::mutate::DocumentDiff;

use crate::exit::{self, Failure};
use crate::output;
use crate::workspace::Workspace;

/// The measure of the full diff's file, which no terminal bounds.
const FULL_DIFF_WIDTH: usize = 100;

/// Opens the complete diff with the configured editor, then pager, falling
/// back to plain output when neither is configured.
pub(super) fn full_diff(
	workspace: &Workspace,
	compared: &DocumentDiff,
) -> Result<(), Failure> {
	// The file is opened by an editor or a pager, so it carries no styles.
	let text = super::render::changes(
		workspace,
		compared,
		None,
		super::render::Paint::Plain,
		FULL_DIFF_WIDTH,
		None,
	);
	let viewer = match editor(workspace)? {
		Some(editor) => Some(editor),
		None => pager(workspace)?,
	};
	let Some(viewer) = viewer else {
		output::data(&text);
		return Ok(());
	};
	let file = tempfile::Builder::new()
		.prefix("source-sentry-review-")
		.suffix(".diff")
		.tempfile()
		.map_err(|error| failed("cannot create a temporary diff", &error))?;
	// Close the handle before an editor opens it, including on Windows.
	let path = file.into_temp_path();
	fs::write(&path, text)
		.map_err(|error| failed("cannot write the temporary diff", &error))?;
	launch(&viewer, &path)
}

/// Edits a local document, without allowing a pager to stand in for an editor.
pub(super) fn edit(
	workspace: &Workspace,
	document: &DocumentId,
) -> Result<(), Failure> {
	let DocumentId::Local(path) = document else {
		return Err(Failure::new(
			exit::REFUSED,
			"a remote document cannot be opened in a local editor; open it in its source application",
		));
	};
	let editor = editor(workspace)?.ok_or_else(|| {
		Failure::new(
			exit::REFUSED,
			"no editor is configured; set VISUAL, EDITOR or git's core.editor",
		)
	})?;
	launch(&editor, &edit_target(workspace, path))
}

/// The file an editor opens for `path`: absolute, because the editor runs in
/// the process's own directory, not the effective one that `-C` names, and
/// never read as an option, even when its name begins with `-`.
fn edit_target(workspace: &Workspace, path: &RepoPath) -> PathBuf {
	workspace.file(path)
}

/// The editor chain: VISUAL, EDITOR, then git's effective core.editor.
fn editor(workspace: &Workspace) -> Result<Option<String>, Failure> {
	configured(workspace, &["VISUAL", "EDITOR"], "core.editor", |name| {
		env::var_os(name)
	})
}

/// The pager chain: `GIT_PAGER`, PAGER, then git's effective core.pager.
fn pager(workspace: &Workspace) -> Result<Option<String>, Failure> {
	configured(workspace, &["GIT_PAGER", "PAGER"], "core.pager", |name| {
		env::var_os(name)
	})
}

/// Finds the first nonempty configured command. Git reads its own config so
/// includes and all configuration levels have their usual meaning.
fn configured(
	workspace: &Workspace,
	variables: &[&str],
	key: &str,
	environment: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<String>, Failure> {
	for variable in variables {
		if let Some(value) = environment(variable) {
			let value = value.into_string().map_err(|_| {
				Failure::new(
					exit::OPERATIONAL,
					format!("{variable} is not valid UTF-8"),
				)
			})?;
			if !value.trim().is_empty() {
				return Ok(Some(value));
			}
		}
	}
	let value = workspace
		.repository
		.config_value(key)
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	Ok(
		value
			.filter(|value| !value.trim().is_empty())
			.map(|value| value.trim().to_owned()),
	)
}

/// Runs an editor or pager shell command with the file as a separate argument
/// and waits for it to close. Unix uses the shell's positional argument;
/// Windows expands an environment variable with delayed expansion disabled.
fn launch(command: &str, path: &Path) -> Result<(), Failure> {
	let mut process = shell(command, path.as_os_str());
	let status = process
		.status()
		.map_err(|error| failed("cannot start the editor or pager", &error))?;
	if status.success() {
		Ok(())
	} else {
		Err(Failure::new(
			exit::OPERATIONAL,
			format!("the editor or pager exited with {status}"),
		))
	}
}

/// Builds the platform shell invocation without interpolating the file path.
#[cfg(windows)]
fn shell(command: &str, path: &OsStr) -> Command {
	use std::os::windows::process::CommandExt as _;

	let command = for_cmd(command).map_or(Cow::Borrowed(command), Cow::Owned);
	let mut process = Command::new("cmd");
	process
		.args(["/D", "/V:OFF", "/S", "/C"])
		.raw_arg(format!("\"{command} \"%SOURCE_SENTRY_REVIEW_FILE%\"\""))
		.env("SOURCE_SENTRY_REVIEW_FILE", path);
	process
}

/// Builds the platform shell invocation without interpolating the file path.
#[cfg(not(windows))]
fn shell(command: &str, path: &OsStr) -> Command {
	let mut process = Command::new("sh");
	process
		.args(["-c", &format!("{command} \"$1\""), "source-sentry-review"])
		.arg(path);
	process
}

/// `command` with the quoting that `cmd` reads, when its program is in single
/// quotation marks, or `None` when it runs as it is written.
///
/// Git reads `core.editor` with a POSIX shell, and its documentation puts a
/// program path with spaces in single quotation marks, which `cmd` takes for
/// part of the name. Every other command keeps the meaning `cmd` gives it,
/// backslashes and `%VARIABLES%` included.
///
/// Only quoting is translated: `cmd` receives expansions such as `$HOME` as
/// written. The result is also `None` when a quotation is not closed, or when
/// a quoted word holds a double quotation mark. `cmd` has no escape for one,
/// so it could leave the file path that follows outside quotation marks.
#[cfg(any(windows, test))]
fn for_cmd(command: &str) -> Option<String> {
	let command = command.trim();
	if !command.starts_with('\'') {
		return None;
	}

	let mut rest = command.chars().peekable();
	let mut words = Vec::new();
	while rest.peek().is_some() {
		words.push(cmd_word(&mut rest)?);
		while rest.next_if(char::is_ascii_whitespace).is_some() {}
	}

	Some(words.join(" "))
}

/// Takes one word of a POSIX shell command from `rest`, quoted for `cmd`.
#[cfg(any(windows, test))]
fn cmd_word(rest: &mut Peekable<Chars<'_>>) -> Option<String> {
	let mut text = String::new();
	let mut quoted = false;
	while let Some(character) =
		rest.next_if(|character| !character.is_ascii_whitespace())
	{
		match character {
			'\'' => {
				quoted = true;
				loop {
					match rest.next()? {
						'\'' => break,
						literal => text.push(literal),
					}
				}
			}
			'"' => {
				quoted = true;
				loop {
					match rest.next()? {
						'"' => break,
						'\\' => {
							let next = rest.next()?;
							if !matches!(next, '"' | '\\' | '$' | '`') {
								text.push('\\');
							}
							text.push(next);
						}
						literal => text.push(literal),
					}
				}
			}
			'\\' => {
				quoted = true;
				text.push(rest.next()?);
			}
			literal => text.push(literal),
		}
	}
	if !quoted {
		return Some(text);
	}
	if text.contains('"') {
		return None;
	}

	// A batch file found on the PATH by a quoted name does not learn its own
	// directory, so a plain name stays bare.
	let plain = !text.is_empty()
		&& text.chars().all(|character| {
			character.is_ascii_alphanumeric() || "-_.".contains(character)
		});
	if plain {
		return Some(text);
	}

	// Programs read a backslash before the closing mark as its escape.
	let unescaped = text.trim_end_matches('\\').len();
	let trailing = &text[unescaped..];
	Some(format!("\"{text}{trailing}\""))
}

/// An editor or pager I/O error, retaining its context.
fn failed(context: &str, error: &impl std::fmt::Display) -> Failure {
	Failure::new(exit::OPERATIONAL, format!("{context}: {error}"))
}

#[cfg(test)]
mod tests {
	use std::ffi::OsString;
	use std::fs;

	use serde_json::json;

	use super::{configured, for_cmd, launch};
	use crate::commands::review::tests::support::Repo;

	/// Environment commands precede git configuration, in the specified order.
	#[test]
	fn editor_and_pager_priorities_use_the_first_nonempty_command() {
		let repo = Repo::new(json!({}));
		repo.git(&["config", "core.editor", "configured-editor --wait"]);
		repo.git(&["config", "core.pager", "configured-pager"]);
		for (variables, key) in [
			(["VISUAL", "EDITOR"], "core.editor"),
			(["GIT_PAGER", "PAGER"], "core.pager"),
		] {
			let workspace = repo.workspace();
			let both = configured(&workspace, &variables, key, |name| {
				Some(OsString::from(if name == variables[0] {
					"first --wait"
				} else {
					"second"
				}))
			})
			.unwrap();
			assert_eq!(both.as_deref(), Some("first --wait"));
			let second = configured(&workspace, &variables, key, |name| {
				Some(OsString::from(if name == variables[0] {
					" "
				} else {
					"second"
				}))
			})
			.unwrap();
			assert_eq!(second.as_deref(), Some("second"));
			let git = configured(&workspace, &variables, key, |_| None).unwrap();
			assert_eq!(
				git.as_deref(),
				Some(if key == "core.editor" {
					"configured-editor --wait"
				} else {
					"configured-pager"
				})
			);
		}
	}

	/// A real editor script receives its arguments and the complete file path,
	/// edits the document, and has closed before control returns.
	#[test]
	fn editor_commands_wait_and_preserve_paths_with_spaces_and_shell_characters()
	{
		let directory = tempfile::tempdir().unwrap();
		let target = directory.path().join("a & b %PATH% ! file.md");
		fs::write(&target, "old\n").unwrap();
		#[cfg(windows)]
		let command = {
			let script = directory.path().join("editor with spaces.cmd");
			fs::write(&script, "@echo off\r\nif not \"%~1\"==\"--wait\" exit /b 9\r\n>\"%~2\" echo edited\r\n").unwrap();
			format!("\"{}\" --wait", script.display())
		};
		#[cfg(not(windows))]
		let command = {
			let script = directory.path().join("editor with spaces.sh");
			fs::write(
				&script,
				"[ \"$1\" = --wait ] || exit 9\nprintf 'edited\\n' > \"$2\"\n",
			)
			.unwrap();
			format!(
				"sh {} --wait",
				crate::quote::shell_word(&script.to_string_lossy())
			)
		};
		launch(&command, &target).unwrap();
		assert_eq!(fs::read_to_string(&target).unwrap().trim(), "edited");
	}

	/// Git's documented form for an editor whose path holds spaces, with the
	/// program in single quotation marks, starts on every platform, and the
	/// file path still arrives whole.
	#[test]
	fn an_editor_in_single_quotes_starts_with_its_arguments() {
		let directory = tempfile::tempdir().unwrap();
		let target = directory.path().join("a & b %PATH% ! it's.md");
		fs::write(&target, "old\n").unwrap();
		let script = directory.path().join(if cfg!(windows) {
			"editor with spaces.cmd"
		} else {
			"editor with spaces"
		});
		fs::write(
			&script,
			if cfg!(windows) {
				"@echo off\r\nif not \"%~1\"==\"two words\" exit /b 9\r\n>\"%~2\" echo edited\r\n"
			} else {
				"#!/bin/sh\n[ \"$1\" = 'two words' ] || exit 9\nprintf 'edited\\n' > \"$2\"\n"
			},
		)
		.unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt as _;

			fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
		}

		let program = script.to_string_lossy().replace('\\', "/");
		launch(&format!("'{program}' 'two words'"), &target).unwrap();

		assert_eq!(fs::read_to_string(&target).unwrap().trim(), "edited");
	}

	/// A command whose program is in single quotation marks gets the quoting
	/// of `cmd`, word by word as a POSIX shell reads it.
	#[test]
	fn single_quoted_commands_are_requoted_for_cmd() {
		for (command, expected) in [
			(
				"'C:/Program Files/Notepad++/notepad++.exe' -multiInst -nosession",
				r#""C:/Program Files/Notepad++/notepad++.exe" -multiInst -nosession"#,
			),
			(
				r"  'C:\Program Files\ed.exe'  --title='My review' ",
				r#""C:\Program Files\ed.exe" "--title=My review""#,
			),
			(
				r"'C:/Users/O'\''Brien/ed.exe' a\ b",
				r#""C:/Users/O'Brien/ed.exe" "a b""#,
			),
			(
				r#"'C:/a b/ed.exe' "C:\c d\e" "f\\g" 'h i\'"#,
				r#""C:/a b/ed.exe" "C:\c d\e" "f\g" "h i\\""#,
			),
			("'code' --wait ''", r#"code --wait """#),
		] {
			assert_eq!(for_cmd(command).as_deref(), Some(expected), "{command}");
		}
	}

	/// Commands that `cmd` already runs, and those whose quoting has no safe
	/// equivalent, are left as they are written.
	#[test]
	fn other_commands_reach_cmd_as_written() {
		for command in [
			"notepad",
			r"C:\Tools\ed.exe --wait",
			r"C:\Users\O'Brien\ed.exe",
			r#""C:\Program Files\ed.exe" --wait"#,
			r"%LOCALAPPDATA%\ed.exe",
			r"powershell -Command Start-Process -Wait 'C:\a b\ed.exe'",
			"'C:/a b/ed.exe",
			r#"'C:/a b/ed.exe' -c 'say "hi'"#,
		] {
			assert_eq!(for_cmd(command), None, "{command}");
		}
	}

	/// The editor is given the document's absolute path, because it runs in
	/// the process's own directory, which differs from the effective one
	/// when `-C` names another.
	#[test]
	fn the_editor_opens_the_document_wherever_review_started() {
		let repo = Repo::new(json!({"docs/a.md": {}}));
		let workspace = crate::workspace::Workspace::open(Some(
			&repo.directory.path().join("docs"),
		))
		.unwrap();
		let path = source_sentry_core::model::RepoPath::new("docs/a.md").unwrap();
		let target = super::edit_target(&workspace, &path);
		assert!(target.is_absolute(), "{}", target.display());
		assert_eq!(
			fs::read(&target).unwrap(),
			fs::read(repo.directory.path().join("docs/a.md")).unwrap()
		);
	}

	/// A failed editor reports the process status instead of recording a review.
	#[test]
	fn a_failed_editor_retains_the_operational_error() {
		let file = tempfile::NamedTempFile::new().unwrap();
		let error = launch(
			if cfg!(windows) {
				"cmd /C exit 7"
			} else {
				"sh -c 'exit 7'"
			},
			file.path(),
		)
		.unwrap_err();
		assert_eq!(error.code, 4);
		assert!(error.message.contains("exited"));
	}
}
