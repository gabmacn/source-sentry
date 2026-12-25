//! `completions`: the shell completion script, from clap's description of the
//! command line. It needs no repository.

use std::io::{self, Write as _};

use clap::Command;
use clap_complete::{Shell, generator::utils::all_subcommands};

use crate::cli::{Cli, CompletionsArgs};
use crate::exit::{self, Failure};

/// Prints the completion script for the requested shell.
///
/// # Errors
///
/// Fails when standard output cannot be written.
pub(crate) fn run(args: &CompletionsArgs) -> Result<u8, Failure> {
	let script = script(args.shell);
	let mut stdout = io::stdout().lock();
	stdout
		.write_all(script.as_bytes())
		.and_then(|()| stdout.flush())
		.map_err(|error| {
			Failure::new(
				exit::OPERATIONAL,
				format!("could not write the completion script: {error}"),
			)
		})?;
	Ok(exit::SUCCESS)
}

/// The script, built in memory: `clap_complete` panics when its writer fails,
/// so it never writes to standard output itself.
fn script(shell: Shell) -> String {
	let mut command = Cli::definition();
	let mut script = Vec::new();
	clap_complete::generate(shell, &mut command, "source-sentry", &mut script);
	let script = String::from_utf8_lossy(&script);

	match shell {
		Shell::Bash => bash_file_values(&bash_dispatch(&script, &command)),
		Shell::PowerShell => powershell_dispatch(&script, &command),
		Shell::Elvish => elvish_dispatch(&script, &command),
		_ => script.into_owned(),
	}
}

/// Skips leading global option values in clap's scan and aligns the keys
/// it assigns with the generated option cases.
fn bash_dispatch(script: &str, command: &Command) -> String {
	let value_options = leading_value_options(command).join("|");
	let scan = format!(
		r#"    local skip_value=0
    for i in "${{COMP_WORDS[@]:0:COMP_CWORD}}"
    do
        if [[ $skip_value == 1 ]]; then
            skip_value=0
            continue
        fi
        if [[ $cmd == source__sentry ]]; then
            case "$i" in
                {value_options})
                    skip_value=1
                    continue
                    ;;
            esac
        fi
        case "${{cmd}},${{i}}" in"#
	);
	// Clap escapes the hyphen in the executable name differently in the
	// dispatch keys and the option labels.
	replace_dispatch(script, "    for i in ", "            \",$1\")", &scan)
		.replace(
			"\n        source__subcmd__sentry__subcmd__",
			"\n        source__sentry__subcmd__",
		)
}

/// Leaves the file names of option values to Bash. Clap's
/// `COMPREPLY=($(compgen -f ...))` splits names at blanks and expands the glob
/// characters in them. An empty reply makes Bash complete the name itself,
/// because the script is registered with `-o default`, and Bash also quotes it.
fn bash_file_values(script: &str) -> String {
	script.replace(r#"COMPREPLY=($(compgen -f "${cur}"))"#, "COMPREPLY=()")
}

/// Replaces clap's argument scan while retaining its completion cases and
/// their descriptions.
fn powershell_dispatch(script: &str, command: &Command) -> String {
	let value_options = leading_value_options(command).join(", ");
	let command_paths = command_paths(command).join(", ");
	let dispatch = format!(
		r#"    # Dispatch on command words. Global option values can have the same
    # spelling as a command, and document paths do not extend the command.
    $valueOptions = @({value_options})
    $commandPaths = @({command_paths})
    $command = 'source-sentry'
    $skipValue = $false

    foreach ($element in ($commandAst.CommandElements | Select-Object -Skip 1)) {{
        if ($element.Extent.EndOffset -gt $cursorPosition -or
            ($wordToComplete -ne '' -and $element.Extent.EndOffset -eq $cursorPosition)) {{
            break
        }}
        if ($skipValue) {{
            $skipValue = $false
            continue
        }}

        $word = $element.Extent.Text
        if ($element -is [StringConstantExpressionAst]) {{
            $word = $element.Value
        }}
        if ($command -ceq 'source-sentry' -and $word -cne '--' -and $word.StartsWith('-')) {{
            $skipValue = $word -cin $valueOptions
            continue
        }}

        $next = "$command;$word"
        if ($next -cnotin $commandPaths) {{ break }}
        $command = $next
    }}"#
	);
	replace_dispatch(
		script,
		"    $commandElements = ",
		"    $completions = ",
		&dispatch,
	)
}

/// Replaces clap's argument scan while retaining its candidate table.
fn elvish_dispatch(script: &str, command: &Command) -> String {
	let value_options = leading_value_options(command).join(" ");
	let command_paths = command_paths(command).join(" ");
	let dispatch = format!(
		r"    # Dispatch on command words, skipping values of leading global options.
    var value-options = [{value_options}]
    var command-paths = [{command_paths}]
    var command = 'source-sentry'
    var skip-value = $false
    for word $words[1..-1] {{
        if $skip-value {{
            set skip-value = $false
            continue
        }}
        if (and (eq $command 'source-sentry') (not-eq $word --) (str:has-prefix $word '-')) {{
            set skip-value = (has-value $value-options $word)
            continue
        }}

        var next = $command';'$word
        if (not (has-value $command-paths $next)) {{ break }}
        set command = $next
    }}"
	);
	replace_dispatch(
		script,
		"    var command = ",
		"    var completions = ",
		&dispatch,
	)
}

/// Options before the command that consume a following word unless a
/// value was attached. Each occurrence takes a single value.
fn leading_value_options(command: &Command) -> Vec<String> {
	command
		.get_opts()
		.flat_map(|arg| {
			let short = arg.get_short_and_visible_aliases().unwrap_or_default();
			let long = arg.get_long_and_visible_aliases().unwrap_or_default();
			short
				.into_iter()
				.map(|name| format!("'-{name}'"))
				.chain(long.into_iter().map(|name| format!("'--{name}'")))
		})
		.collect()
}

/// The command dispatch keys, including the built-in nested help commands.
fn command_paths(command: &Command) -> Vec<String> {
	all_subcommands(command)
		.into_iter()
		.map(|(_, path)| format!("'{}'", path.replace(' ', ";")))
		.collect()
}

/// Replaces the argument scan in a generated script. Retains the upstream
/// script if its layout has changed and either marker is absent.
fn replace_dispatch(
	script: &str,
	start: &str,
	end: &str,
	dispatch: &str,
) -> String {
	if let Some((prefix, scan)) = script.split_once(start)
		&& let Some((_, suffix)) = scan.split_once(end)
	{
		format!("{prefix}{dispatch}\n{end}{suffix}")
	} else {
		script.to_owned()
	}
}

#[cfg(test)]
mod tests {
	use clap::ValueEnum as _;

	use super::{Shell, script};

	/// The names assigned while scanning arguments reach the cases for
	/// those commands, including the nested help commands.
	#[test]
	fn bash_dispatches_to_its_subcommand_options() {
		let script = script(Shell::Bash);
		let selected = script
			.lines()
			.filter_map(|line| line.trim().strip_prefix("cmd=\""))
			.filter_map(|value| value.strip_suffix('"'))
			.filter(|value| value.starts_with("source__sentry__subcmd__"));
		let mut count = 0;

		for command in selected {
			assert!(
				script.contains(&format!("\n        {command})\n")),
				"{command}"
			);
			count += 1;
		}
		assert!(count > 3, "expected subcommand dispatches");

		for (command, option) in [
			("init", "--all"),
			("check", "--fail-on"),
			("migrate", "--dry-run"),
		] {
			let (_, case) = script
				.split_once(&format!("\n        source__sentry__subcmd__{command})\n"))
				.unwrap();
			assert!(case.lines().next().unwrap().contains(option), "{command}");
		}
	}

	#[cfg(unix)]
	#[test]
	fn bash_skips_command_names_given_as_directory_values() {
		let script = script(Shell::Bash);
		let command = format!(
			r#"{script}
for directory in check help; do
    COMP_WORDS=(source-sentry --color never -C "$directory" init --a)
    COMP_CWORD=6
    _source__sentry source-sentry --a init
    printf '%s\n' "${{COMPREPLY[@]}}"
done"#
		);
		let output = std::process::Command::new("bash")
			.args(["-c", &command])
			.output();
		let output = match output {
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
			result => result.unwrap(),
		};

		assert!(output.status.success(), "{output:?}");
		assert_eq!(String::from_utf8(output.stdout).unwrap(), "--all\n--all\n");
	}

	/// An option value that can be a file name gets an empty reply, which
	/// Bash replaces with its own, correctly quoted file names.
	#[test]
	fn bash_completes_file_names_of_option_values_itself() {
		let script = script(Shell::Bash);
		assert!(!script.contains("compgen -f"), "{script}");

		let (_, attest) = script
			.split_once("\n        source__sentry__subcmd__attest)\n")
			.unwrap();
		for option in ["--source", "-C"] {
			let (_, case) = attest
				.split_once(&format!("\n                {option})\n"))
				.unwrap();
			let mut lines = case.lines().map(str::trim);
			assert_eq!(lines.next(), Some("COMPREPLY=()"), "{option}");
			assert_eq!(lines.next(), Some("return 0"), "{option}");
		}

		let registrations = script
			.lines()
			.map(str::trim)
			.filter(|line| line.starts_with("complete "))
			.collect::<Vec<_>>();
		assert!(!registrations.is_empty());
		for registration in registrations {
			assert!(registration.contains(" -o default "), "{registration}");
		}
	}

	/// Global values are skipped and only known commands extend the key.
	#[test]
	fn powershell_keeps_subcommand_options_after_global_options_and_paths() {
		let script = script(Shell::PowerShell);
		let (dispatch, cases) =
			script.split_once("$completions = @(switch").unwrap();
		assert!(dispatch.contains("$valueOptions = @('-C', '--color')"));
		assert!(dispatch.contains("$skipValue = $word -cin $valueOptions"));
		assert!(dispatch.contains("$next -cnotin $commandPaths"));
		assert!(dispatch.contains("'source-sentry;init'"));
		assert!(dispatch.contains("'source-sentry;help;init'"));

		let (_, init) = cases.split_once("'source-sentry;init' {").unwrap();
		let (options, _) = init.split_once("            break").unwrap();
		assert!(options.contains("[CompletionResult]::new('--all'"));
	}

	/// Global values are skipped and a positional path leaves the
	/// selected command's entry in the generated map accessible.
	#[test]
	fn elvish_keeps_subcommand_options_after_global_options_and_paths() {
		let script = script(Shell::Elvish);
		let (dispatch, cases) = script.split_once("var completions = [").unwrap();
		assert!(dispatch.contains("var value-options = ['-C' '--color']"));
		assert!(
			dispatch.contains("set skip-value = (has-value $value-options $word)")
		);
		assert!(dispatch.contains("not (has-value $command-paths $next)"));
		assert!(dispatch.contains("'source-sentry;init'"));
		assert!(dispatch.contains("'source-sentry;help;init'"));

		let (_, init) = cases.split_once("&'source-sentry;init'= {").unwrap();
		let (options, _) = init.split_once("\n        }").unwrap();
		assert!(options.contains("cand --all "));
	}

	/// Every shell gets a script that names the binary and its commands.
	#[test]
	fn every_shell_gets_a_script_naming_the_commands() {
		for shell in Shell::value_variants() {
			let script = script(*shell);
			assert!(script.contains("source-sentry"), "{shell}: {script}");
			for command in ["check", "review", "attest", "completions"] {
				assert!(script.contains(command), "{shell} lacks {command}");
			}
		}
	}
}
