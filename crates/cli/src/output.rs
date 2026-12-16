//! Where output goes, and how it is coloured.
//!
//! Text is styled with `owo-colors` and written through `anstream`, which
//! strips the styles when `--color never` is given, or under `--color auto`
//! when the stream is not a terminal or `NO_COLOR` is set.

use std::io::{self, Write as _};
use std::sync::Mutex;

use anstream::ColorChoice;
use owo_colors::OwoColorize as _;
use source_sentry_core::model::Outcome;
use unicode_width::UnicodeWidthStr;

use crate::cli::ColorWhen;
use crate::exit::{self, Failure};

/// Sets the colour choice for every stream.
pub(crate) fn set_color(when: ColorWhen) {
	match when {
		ColorWhen::Auto => ColorChoice::Auto,
		ColorWhen::Always => ColorChoice::Always,
		ColorWhen::Never => ColorChoice::Never,
	}
	.write_global();
}

/// Whether standard output shows 24-bit colour: colour is not turned off,
/// and the terminal takes all of it. Windows consoles have taken 24-bit
/// colour since Windows 10; elsewhere a terminal announces it in
/// `COLORTERM`. A terminal that does not know these colours may read their
/// numbers as other instructions, so they are never sent on a guess.
pub(crate) fn full_colour() -> bool {
	let on = !matches!(
		anstream::AutoStream::choice(&std::io::stdout()),
		ColorChoice::Never
	);
	on && (cfg!(windows)
		|| std::env::var("COLORTERM")
			.is_ok_and(|value| value == "truecolor" || value == "24bit"))
}

/// Writes a command's output, honouring `--quiet`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Printer {
	quiet: bool,
}

impl Printer {
	/// A printer that prints errors only when `quiet` is set.
	pub(crate) fn new(quiet: bool) -> Self {
		Self { quiet }
	}

	/// Whether `--quiet` was given.
	pub(crate) fn is_quiet(self) -> bool {
		self.quiet
	}

	/// Prints text for people on standard output, unless quiet.
	pub(crate) fn print(self, text: &str) {
		if !self.quiet {
			write_out(text);
		}
	}

	/// Prints a message for people on standard error, unless quiet.
	pub(crate) fn note(self, text: &str) {
		if !self.quiet {
			write_err(text);
		}
	}
}

/// Prints data that was asked for, such as JSON, on standard output, even
/// under `--quiet`: it is the command's result rather than a message.
pub(crate) fn data(text: &str) {
	write_out(text);
}

/// Prints an error on standard error, even under `--quiet`.
pub(crate) fn error(message: &str) {
	write_err(&format!("{} {message}", "error:".red().bold()));
}

/// The first write to standard output that failed, kept until the command
/// ends and [`finish`] reports it.
static FAILED_WRITE: Mutex<Option<io::Error>> = Mutex::new(None);

/// Writes `text` and a newline to standard output. A failed write, such as
/// a closed pipe, is kept for [`finish`], which ends the command with exit
/// 4.
fn write_out(text: &str) {
	if let Err(error) = writeln!(anstream::stdout(), "{text}") {
		keep_failure(error);
	}
}

/// Keeps `error` unless an earlier write already failed.
pub(crate) fn keep_failure(error: io::Error) {
	let mut failed = FAILED_WRITE
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	failed.get_or_insert(error);
}

/// Flushes standard output and returns the command's exit code: `code`, or
/// a failure with exit 4 when any output could not be written.
///
/// # Errors
///
/// Exit 4, with what could not be written and why, when a write to
/// standard output or its flush failed.
pub(crate) fn finish(code: u8) -> Result<u8, Failure> {
	flush_out()?;
	Ok(code)
}

/// Ensures output is written before proceeding, reporting the first failed
/// write to standard output or a failed flush.
///
/// # Errors
///
/// Exit 4 when standard output could not be written.
pub(crate) fn flush_out() -> Result<(), Failure> {
	if let Err(error) = io::stdout().flush() {
		keep_failure(error);
	}
	let failed = FAILED_WRITE
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.take();
	match failed {
		Some(error) => Err(write_failure(&error)),
		None => Ok(()),
	}
}

/// The failure of output that could not be written: exit 4.
fn write_failure(error: &io::Error) -> Failure {
	Failure::new(
		exit::OPERATIONAL,
		format!("could not write the output to standard output: {error}"),
	)
}

/// Writes `text` and a newline to standard error, ignoring a failed write.
pub(crate) fn write_err(text: &str) {
	let _ = writeln!(anstream::stderr(), "{text}");
}

/// An outcome's label, four characters wide: `fail`, `warn`, `note` or
/// `pass`, coloured by severity.
pub(crate) fn outcome_label(outcome: Outcome) -> String {
	let name = outcome_name(outcome);
	match outcome {
		Outcome::Fail => name.red().bold().to_string(),
		Outcome::Warn => name.yellow().bold().to_string(),
		Outcome::Notice => name.cyan().bold().to_string(),
		Outcome::Pass => name.green().to_string(),
	}
}

/// An outcome's label without colour: `fail`, `warn`, `note` or `pass`.
pub(crate) fn outcome_name(outcome: Outcome) -> &'static str {
	match outcome {
		Outcome::Fail => "fail",
		Outcome::Warn => "warn",
		Outcome::Notice => "note",
		Outcome::Pass => "pass",
	}
}

/// Text for a good state, in the colour of a passing outcome.
pub(crate) fn good(text: &str) -> String {
	text.green().to_string()
}

/// Bold text.
pub(crate) fn bold(text: &str) -> String {
	text.bold().to_string()
}

/// Dimmed text, for secondary detail such as origins.
pub(crate) fn dim(text: &str) -> String {
	text.dimmed().to_string()
}

/// Text for an addition, as in a diff.
pub(crate) fn added(text: &str) -> String {
	text.green().to_string()
}

/// Text for a removal, as in a diff.
pub(crate) fn removed(text: &str) -> String {
	text.red().to_string()
}

/// Text for a diff's hunk header.
pub(crate) fn hunk(text: &str) -> String {
	text.cyan().to_string()
}

/// A diagnostic severity's name, coloured: errors red, warnings yellow.
pub(crate) fn severity(name: &str, fatal: bool) -> String {
	if fatal {
		name.red().bold().to_string()
	} else {
		name.yellow().bold().to_string()
	}
}

/// The terminal columns that unstyled `text` takes: two for a wide
/// character, such as a CJK ideograph, and one for most others.
pub(crate) fn columns(text: &str) -> usize {
	UnicodeWidthStr::width(text)
}

/// `plain` followed by spaces up to `width` terminal columns, as `styled`.
pub(crate) fn pad(styled: &str, plain: &str, width: usize) -> String {
	let padding = width.saturating_sub(columns(plain));
	format!("{styled}{}", " ".repeat(padding))
}

#[cfg(test)]
mod tests {
	use std::io;

	use super::{columns, finish, keep_failure, pad};

	/// A wide character takes two columns, so it is padded with one space
	/// fewer than a narrow one.
	#[test]
	fn padding_counts_terminal_columns() {
		assert_eq!(columns("guide.md"), 8);
		assert_eq!(columns("指南.md"), 7);
		assert_eq!(pad("指南.md", "指南.md", 8), "指南.md ");
		assert_eq!(pad("guide.md", "guide.md", 10), "guide.md  ");
		assert_eq!(pad("指南指南.md", "指南指南.md", 8), "指南指南.md");
	}

	/// A failed write ends the command with exit 4 in place of its own code,
	/// once; a command whose output was written keeps its code.
	#[test]
	fn a_failed_write_replaces_the_exit_code_with_4() {
		keep_failure(io::Error::from(io::ErrorKind::BrokenPipe));
		let failure = finish(1).unwrap_err();
		assert_eq!(failure.code, 4);
		assert!(
			failure
				.message
				.starts_with("could not write the output to standard output: "),
			"{}",
			failure.message
		);
		assert_eq!(finish(1).unwrap(), 1);
	}
}
