//! The `source-sentry` command.
//!
//! Every command runs the same pipeline: open the repository, take a
//! snapshot (the working tree, or `--rev`), load the configs and discover the
//! inventory, evaluate or plan, render, and exit. The core decides; this
//! crate connects it to the git backend, renders its results, asks for
//! confirmation and sets the exit code.

mod cli;
mod commands;
mod describe;
mod exit;
mod mark;
mod output;
mod quote;
mod workspace;

use std::io::{self, IsTerminal as _};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::cli::{Cli, ColorWhen, Command};
use crate::exit::Failure;
use crate::output::Printer;

fn main() -> ExitCode {
	let code = match parse() {
		Ok(cli) => {
			let no_color =
				std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
			output::set_color(command_color(&cli, no_color));
			let result = change_directory(&cli.directory.paths)
				.and_then(|()| commands::run(&cli, Printer::new(cli.quiet)));
			if let Err(failure) = &result {
				output::error(&failure.message);
			}
			result.unwrap_or_else(|failure| failure.code)
		}
		Err(error) if error.use_stderr() => {
			// Clap uses exit 2 for invalid usage. Here it means a failure.
			let _ = error.print();
			return ExitCode::from(exit::USAGE);
		}
		Err(message) => {
			// Help and version are requested output, so a failed write
			// overrides the success code just as it does for commands.
			if let Err(error) = message.print() {
				output::keep_failure(error);
			}
			exit::SUCCESS
		}
	};
	match output::finish(code) {
		Ok(code) => ExitCode::from(code),
		Err(failure) => {
			output::error(&failure.message);
			ExitCode::from(failure.code)
		}
	}
}

/// Changes directory once per option, using the operating system's path
/// resolution as Git does. This runs before dispatch in the CLI process.
fn change_directory(paths: &[PathBuf]) -> Result<(), Failure> {
	for path in paths {
		std::env::set_current_dir(path).map_err(|error| {
			let reason =
				if error.kind() == io::ErrorKind::NotADirectory || path.is_file() {
					"it is not a directory".to_owned()
				} else {
					error.to_string()
				};
			Failure::new(
				exit::OPERATIONAL,
				format!("cannot change to `{}`: {reason}", path.display()),
			)
		})?;
	}
	Ok(())
}

/// Review uses line mode without colour when `NO_COLOR` is set, even if the
/// general output colour option would otherwise override it.
fn command_color(cli: &Cli, no_color: bool) -> ColorWhen {
	if no_color && matches!(cli.command, Command::Review(_)) {
		ColorWhen::Never
	} else {
		cli.color
	}
}

/// Parses the command line, without exiting.
fn parse() -> Result<Cli, clap::Error> {
	let plain = colour_refused();

	// On a terminal the top-level help opens with the mark, shaded where the
	// terminal shows 24-bit colour; redirected help stays plain text for
	// pagers and scripts.
	let mark = io::stdout()
		.is_terminal()
		.then(|| mark::dressed(!plain && output::full_colour()));
	let mut command = command(mark.as_deref());
	if plain {
		command = command.color(clap::ColorChoice::Never);
	}

	let matches = command.try_get_matches()?;
	Cli::from_matches(&matches)
}

/// Whether the command line turns colour off before an end-of-options marker.
/// Help and usage errors can be rendered before parsing returns any options.
fn colour_refused() -> bool {
	let arguments: Vec<_> = std::env::args_os()
		.skip(1)
		.take_while(|argument| argument != "--")
		.collect();
	arguments.iter().any(|argument| argument == "--color=never")
		|| arguments
			.windows(2)
			.any(|pair| pair[0] == "--color" && pair[1] == "never")
}

/// The command line's definition, with the mark that opens its top-level
/// help, if any.
fn command(mark: Option<&str>) -> clap::Command {
	let command = Cli::definition();
	match mark {
		Some(mark) => command.before_help(mark.to_owned()),
		None => command,
	}
}

#[cfg(test)]
mod tests {
	use super::{Cli, ColorWhen, command, command_color, mark};

	#[test]
	fn no_color_disables_forced_colour_in_review() {
		let parse = |name| {
			let matches = command(None)
				.try_get_matches_from(["source-sentry", "--color", "always", name])
				.unwrap();
			Cli::from_matches(&matches).unwrap()
		};
		let review = parse("review");
		assert_eq!(command_color(&review, true), ColorWhen::Never);
		assert_eq!(command_color(&review, false), ColorWhen::Always);
		assert_eq!(command_color(&parse("check"), true), ColorWhen::Always);
	}

	/// The mark opens the top-level help with its indentation intact, and is
	/// left out when the help is redirected.
	#[test]
	fn the_top_level_help_opens_with_the_mark_on_a_terminal_only() {
		let help = command(Some(mark::MARK)).render_help().to_string();
		assert!(help.starts_with(&format!("{}\n\n", mark::MARK)), "{help}");
		let long = command(Some(mark::MARK)).render_long_help().to_string();
		assert!(long.starts_with(&format!("{}\n\n", mark::MARK)), "{long}");
		let plain = command(None).render_help().to_string();
		assert!(!plain.contains('█'), "{plain}");
	}

	/// A shaded mark keeps its colours in help that is printed with colour,
	/// and is the plain mark, line for line, in help printed without.
	#[test]
	fn the_shaded_mark_survives_the_help_with_and_without_colour() {
		let shaded = mark::dressed(true);
		let help = command(Some(&shaded)).render_help();
		let coloured = help.ansi().to_string();
		assert!(
			coloured.starts_with(&format!("{shaded}\n\n")),
			"{coloured:?}"
		);
		let plain = help.to_string();
		assert!(plain.starts_with(&format!("{}\n\n", mark::MARK)), "{plain}");
	}

	/// A command's own help stays free of the mark.
	#[test]
	fn a_commands_help_does_not_carry_the_mark() {
		let mut root = command(Some(mark::MARK));
		root.build();
		for name in ["check", "review", "help"] {
			let help = root
				.find_subcommand_mut(name)
				.unwrap()
				.render_long_help()
				.to_string();
			assert!(!help.contains('█'), "{name}: {help}");
		}
	}
}
