//! `diff`: each source's changes since its attestation, and the `attest`
//! command that binds exactly what was shown.

use std::fmt::Write as _;

use similar::{ChangeTag, TextDiff};
use source_sentry_core::claims::Inventory;
use source_sentry_core::mutate::{
	Baseline, Current, DocumentDiff, EntryDiff, Selection, SourceSpec, diff,
};
use source_sentry_core::ports::Snapshot as _;
use source_sentry_core::report::{DiffReport, to_project_json};

use crate::cli::{DiffArgs, DocumentArg, Format, parse_document};
use crate::describe;
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::{Workspace, load};

/// Lines of context around each change.
const CONTEXT_LINES: usize = 3;

/// Runs `diff` on the working tree.
///
/// # Errors
///
/// Exit 2, 3 or 4 when `diff` refuses or the repository cannot be read, and
/// 64 for a document that cannot be named.
pub(super) fn run(
	workspace: &Workspace,
	args: &DiffArgs,
	printer: Printer,
) -> Result<u8, Failure> {
	let snapshot = workspace
		.repository
		.working_tree_snapshot()
		.map_err(|error| Failure::backend_in(workspace, &error))?;
	let (_, inventory) = load(workspace, &snapshot)?;
	let document = workspace.document(&args.document)?;
	let selection = workspace.selection(&inventory, &document, &args.sources)?;
	let compared = diff(
		&snapshot,
		&workspace.repository,
		&inventory,
		&document,
		&selection,
	)
	.map_err(|error| Failure::mutate(workspace, &error))?;
	let attest = attest_command(workspace, args, &inventory, &compared)?;
	match args.format {
		Format::Json => {
			let report =
				DiffReport::new(&compared, snapshot.revision(), attest, plain_hunks);
			let json =
				to_project_json(&report, &inventory.project, &workspace.projects)
					.map_err(|error| {
						Failure::new(
							exit::OPERATIONAL,
							format!("cannot write the diff: {error}"),
						)
					})?;
			output::data(&json);
		}
		Format::Human => printer.print(&render(workspace, &compared, &attest)),
	}
	Ok(exit::SUCCESS)
}

/// The arguments of the `attest` command that binds what `diff` showed:
/// the same document and selection, and every expectation. A document with
/// no sources can only be reviewed by rereading it, so the command then
/// carries `--reread`.
fn attest_command(
	workspace: &Workspace,
	args: &DiffArgs,
	inventory: &Inventory,
	compared: &DocumentDiff,
) -> Result<Vec<String>, Failure> {
	let mut command = vec![source_sentry_core::SLUG.to_owned()];
	if let (Format::Human, Some(repo)) = (args.format, workspace.repo_argument())
	{
		option(&mut command, "-C", repo.display().to_string());
	}
	command.push("attest".to_owned());
	let document = match (args.format, &compared.document) {
		(Format::Json, source_sentry_core::model::DocumentId::Local(path)) => path
			.strip_prefix(&inventory.project)
			.unwrap_or(path.as_str())
			.to_owned(),
		_ => workspace.display_document(&compared.document),
	};
	// Keep a local path from reading as an option or a remote identity.
	let local_identity =
		matches!(
			compared.document,
			source_sentry_core::model::DocumentId::Local(_)
		) && matches!(parse_document(&document), Ok(DocumentArg::Remote(_)));
	command.push(if document.starts_with('-') || local_identity {
		format!("./{document}")
	} else {
		document
	});
	for source in &args.sources {
		let selector = command_selector(
			workspace,
			inventory,
			&compared.document,
			source,
			args.format,
		)?;
		option(&mut command, "--source", selector);
	}
	for expectation in &compared.expectations {
		let path = match args.format {
			Format::Human => workspace.display_path(expectation.path()),
			Format::Json => format!(
				"{}{}",
				if inventory.project.is_root() {
					"/"
				} else {
					":/"
				},
				expectation.path().as_str()
			),
		};
		let state = expectation.to_string();
		let state = state.rsplit_once('@').map_or("absent", |(_, state)| state);
		option(&mut command, "--expect", format!("{path}@{state}"));
	}
	if compared.sources.is_empty() {
		command.push("--reread".to_owned());
	}
	Ok(command)
}

/// The selector for the `attest` command, which selects exactly the source
/// that `selector` selected here when the command runs where it is meant
/// to: the effective directory for people, the document's project root for
/// JSON.
///
/// A pattern keeps the spelling it was selected by when that still selects
/// it there; otherwise it is spelled as declared, or rooted at the project or
/// the repository. A path is relative to the effective directory for people,
/// and rooted for JSON; redundant `./` components after any root marker
/// distinguish it from a pattern with the same spelling. A finite
/// declaration has only finitely many such spellings, so inserting them
/// finds an unambiguous path selector.
///
/// Each candidate is resolved as `attest` will resolve it, and only one that
/// selects the same declared source is accepted.
fn command_selector(
	workspace: &Workspace,
	inventory: &Inventory,
	document: &source_sentry_core::model::DocumentId,
	selector: &str,
	format: Format,
) -> Result<String, Failure> {
	let selected =
		workspace.selection(inventory, document, &[selector.to_owned()])?;
	let Selection::Declared(sources) = &selected else {
		// The planner has already reported a document without a declaration.
		return Ok(selector.to_owned());
	};
	let start = match format {
		Format::Human => workspace.start().to_path_buf(),
		Format::Json => workspace.project_directory(&inventory.project),
	};
	let selects = |candidate: &str| {
		workspace
			.selection_from(&start, inventory, document, &[candidate.to_owned()])
			.is_ok_and(|resolved| resolved == selected)
	};
	let candidates = match sources.as_slice() {
		[SourceSpec::Pattern(declared)] => {
			let mut spellings = vec![selector.to_owned()];
			spellings.extend(workspace.pattern_spellings(document, declared));
			spellings
		}
		[SourceSpec::Path(_)] => {
			let path = workspace.source_path(std::path::Path::new(selector))?;
			let mut shown = match format {
				Format::Human => workspace.display_path(&path),
				Format::Json => format!(
					"{}{}",
					if inventory.project.is_root() {
						"/"
					} else {
						":/"
					},
					path.as_str()
				),
			};
			let attempts = inventory
				.claims
				.iter()
				.find(|claim| &claim.document == document)
				.map_or(0, |claim| claim.declaration.sources.len());
			let mut spellings = vec![shown.clone()];
			for _ in 0..attempts {
				let marker = if shown.starts_with(":/") {
					2
				} else {
					usize::from(shown.starts_with('/'))
				};
				shown.insert_str(marker, "./");
				spellings.push(shown.clone());
			}
			spellings
		}
		_ => Vec::new(),
	};
	candidates
		.into_iter()
		.find(|candidate| selects(candidate))
		.ok_or_else(|| {
			Failure::new(
				exit::OPERATIONAL,
				format!(
					"cannot write a `--source` for the `attest` command that selects \
					 exactly what `{selector}` selected here; this is a bug in \
					 Source Sentry"
				),
			)
		})
}

/// Appends one option, protecting a value that begins with `-` from parsing
/// as another option when the command is copied.
fn option(command: &mut Vec<String>, flag: &str, value: String) {
	if value.starts_with('-') {
		command.push(format!("{flag}={value}"));
	} else {
		command.push(flag.to_owned());
		command.push(value);
	}
}

/// The human output: each source with its files and their diffs, then the
/// `attest` command on its own line, last.
fn render(
	workspace: &Workspace,
	compared: &DocumentDiff,
	attest: &[String],
) -> String {
	let changed = compared
		.sources
		.iter()
		.flat_map(|source| &source.entries)
		.filter(|entry| entry.is_changed())
		.count();
	let mut text = format!(
		"{} · {} changed since attested\n",
		output::bold(&workspace.display_document(&compared.document)),
		describe::count(changed, "file", "files")
	);
	for source in &compared.sources {
		let kind = if source.pattern { " (pattern)" } else { "" };
		let _ = write!(
			text,
			"\n{}{kind}\n",
			output::bold(&format!("`{}`", source.declared))
		);
		if source.entries.is_empty() && source.reviewed.is_some() {
			text.push_str("  matches no file; its previous review is retained\n");
		} else if source.entries.is_empty() {
			text.push_str(
				"  matches no file and was never attested, so `attest` refuses it: \
				 correct the pattern, or `untrack` it\n",
			);
		}
		for entry in &source.entries {
			entry_text(workspace, &mut text, entry);
		}
	}
	let line = attest
		.iter()
		.map(|word| shell_word(word))
		.collect::<Vec<_>>()
		.join(" ");
	if compared.sources.is_empty() {
		text.push_str(
			"\nThis document declares no sources, so reviewing it means rereading \
			 it.\n",
		);
	}
	let _ = write!(
		text,
		"\nAfter the review, record exactly what was shown with:\n  {line}"
	);
	text
}

/// One file: what changed, and its diff.
fn entry_text(workspace: &Workspace, text: &mut String, entry: &EntryDiff) {
	let attested = match &entry.baseline {
		Baseline::Unattested => None,
		Baseline::Unavailable { oid } | Baseline::Available { oid, .. } => {
			Some(describe::short(oid).to_owned())
		}
	};
	let current = match &entry.current {
		Current::Missing => None,
		Current::Present { oid, .. } => Some(describe::short(oid).to_owned()),
	};
	let status = match (&attested, &current) {
		_ if !entry.is_changed() => format!(
			"unchanged since attested at {}",
			attested.as_deref().unwrap_or_default()
		),
		(Some(attested), Some(current)) => {
			format!("changed: {attested} → {current}")
		}
		(None, Some(current)) => format!("never attested; now {current}"),
		(Some(attested), None) => {
			format!("no longer matches its pattern; attested at {attested}")
		}
		(None, None) => "absent".to_owned(),
	};
	let _ = writeln!(
		text,
		"  {}  {status}",
		output::bold(&workspace.display_path(&entry.path))
	);
	if !entry.is_changed() {
		return;
	}
	let versions = versions(entry);
	if versions.baseline_unavailable {
		text.push_str(
			"  baseline unavailable: the attested version is not in the object \
			 database, so the whole current file follows; review all of it\n",
		);
	}
	let (old, new) = match versions.texts {
		Texts::Both(old, new) => (old, new),
		Texts::Unrebuilt => {
			text.push_str(
				"  content not shown: git stores this file converted, for example \
				 by `working-tree-encoding`; `git add` it to show its changes\n",
			);
			return;
		}
		Texts::Binary => {
			text.push_str("  binary content is not shown\n");
			return;
		}
	};
	let path = workspace.display_path(&entry.path);
	let _ = writeln!(
		text,
		"  {}\n  {}",
		output::removed(&format!(
			"--- {}",
			attested.map_or_else(
				|| "/dev/null".to_owned(),
				|oid| format!("{path} ({oid})")
			)
		)),
		output::added(&format!(
			"+++ {}",
			current.map_or_else(
				|| "/dev/null".to_owned(),
				|oid| format!("{path} ({oid})")
			)
		))
	);
	coloured_hunks(text, old, new);
}

/// A changed file's two versions as texts to compare, and whether its
/// attested version is missing, as every way of showing its changes reads
/// them.
pub(super) struct Versions<'a> {
	/// Whether the attested version is not in the object database, so that
	/// the whole current file stands for the change.
	pub(super) baseline_unavailable: bool,
	/// The two texts, or why they cannot be compared.
	pub(super) texts: Texts<'a>,
}

/// The texts of a changed file's two versions, or why they cannot be
/// compared.
pub(super) enum Texts<'a> {
	/// The attested text, then the current one. A side that does not exist,
	/// or whose attested version is unavailable, is empty.
	Both(&'a str, &'a str),
	/// Git stores the current file converted, so its content as committed
	/// cannot be rebuilt. This wins over a side that is not text.
	Unrebuilt,
	/// A side is not text.
	Binary,
}

/// Reads `entry`'s two versions as texts to compare.
pub(super) fn versions(entry: &EntryDiff) -> Versions<'_> {
	let old = match &entry.baseline {
		Baseline::Unattested | Baseline::Unavailable { .. } => Some(""),
		Baseline::Available { content, .. } => std::str::from_utf8(content).ok(),
	};
	let baseline_unavailable =
		matches!(entry.baseline, Baseline::Unavailable { .. });

	let new = match &entry.current {
		Current::Missing => Some(""),
		Current::Present { content: None, .. } => {
			return Versions {
				baseline_unavailable,
				texts: Texts::Unrebuilt,
			};
		}
		Current::Present {
			content: Some(content),
			..
		} => std::str::from_utf8(content).ok(),
	};

	let texts = match (old, new) {
		(Some(old), Some(new)) => Texts::Both(old, new),
		_ => Texts::Binary,
	};
	Versions {
		baseline_unavailable,
		texts,
	}
}

/// The hunks of a unified diff, coloured, indented by two spaces.
fn coloured_hunks(text: &mut String, old: &str, new: &str) {
	let diff = TextDiff::from_lines(old, new);
	for hunk in diff
		.unified_diff()
		.context_radius(CONTEXT_LINES)
		.iter_hunks()
	{
		let _ = writeln!(text, "  {}", output::hunk(&hunk.header().to_string()));
		for change in hunk.iter_changes() {
			let value = change.value();
			let line = value
				.strip_suffix('\n')
				.map_or(value, |line| line.strip_suffix('\r').unwrap_or(line));
			let styled = match change.tag() {
				ChangeTag::Delete => output::removed(&format!("-{line}")),
				ChangeTag::Insert => output::added(&format!("+{line}")),
				ChangeTag::Equal => format!(" {line}"),
			};
			let _ = writeln!(text, "  {styled}");
			if change.missing_newline() {
				text.push_str("  \\ No newline at end of file\n");
			}
		}
	}
}

/// The hunks of a unified diff, without file headers or colour, for JSON.
fn plain_hunks(old: &str, new: &str) -> String {
	let diff = TextDiff::from_lines(old, new);
	let mut unified = diff.unified_diff();
	unified.context_radius(CONTEXT_LINES);
	unified.iter_hunks().map(|hunk| hunk.to_string()).collect()
}

/// `word` as one shell word that POSIX shells and PowerShell read alike:
///
/// - bare, when it is made only of characters that no common shell treats
///   specially, does not begin with PowerShell's `@` expression marker, and
///   is not a single `-` followed by anything but letters, digits and `-`,
///   which PowerShell splits at a `.` when passing it to a program;
/// - single-quoted, when it holds no single quotation mark. PowerShell also
///   reads the typographic marks `‘ ’ ‚ ‛` as one;
/// - double-quoted, when it holds one, but nothing that either shell expands
///   or ends a double-quoted word with: `$`, `` ` ``, `\`, `!`, or a double
///   quotation mark, typographic ones included;
/// - otherwise in the POSIX form `'it'\''s'`, which PowerShell cannot read.
pub(crate) fn shell_word(word: &str) -> String {
	const SINGLE: [char; 5] =
		['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];
	const IN_DOUBLE: [char; 8] =
		['$', '`', '\\', '!', '"', '\u{201C}', '\u{201D}', '\u{201E}'];
	let parameter_like = word.strip_prefix('-').is_some_and(|rest| {
		!rest.starts_with('-')
			&& !rest
				.chars()
				.all(|character| character.is_ascii_alphanumeric() || character == '-')
	});
	let bare = !word.is_empty()
		&& !word.starts_with('@')
		&& !parameter_like
		&& word.chars().all(|character| {
			character.is_ascii_alphanumeric() || "-_./:@%+=".contains(character)
		});
	if bare {
		word.to_owned()
	} else if !word.contains(SINGLE) {
		format!("'{word}'")
	} else if !word.contains(IN_DOUBLE) {
		format!("\"{word}\"")
	} else {
		format!("'{}'", word.replace('\'', r"'\''"))
	}
}

#[cfg(test)]
mod tests {
	use source_sentry_core::model::{HashAlgorithm, ObjectId, RepoPath};
	use source_sentry_core::mutate::{Baseline, Current, EntryDiff};

	use super::{Texts, plain_hunks, shell_word, versions};

	/// PowerShell treats leading at signs as expression or splatting syntax.
	#[test]
	fn leading_at_signs_are_quoted() {
		for word in ["@doc.md", "@source.rs@sha1:9c1185a5", "@@doc.md"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
	}

	/// Leading comments and redirections must remain literal file names.
	#[test]
	fn leading_comment_and_redirection_characters_are_quoted() {
		for word in ["#doc.md", "<doc.md", ">doc.md"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
		for word in ["+doc.md", "=doc.md", "%doc.md", ":doc.md"] {
			assert_eq!(shell_word(word), word);
		}
	}

	/// PowerShell passes `-old.md` to a program as `-old` and `.md`; options
	/// and the end-of-options marker stay bare.
	#[test]
	fn single_dash_words_with_punctuation_are_quoted() {
		for word in ["-old.md", "-a/b.c", "-C=-my.repo"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
		for word in ["-C", "--", "--source", "--expect=-old.md@sha1:9c1185a5"] {
			assert_eq!(shell_word(word), word);
		}
	}

	/// PowerShell rejects initial, consecutive and trailing unquoted commas.
	#[test]
	fn commas_are_quoted() {
		for word in [",doc.md", "doc,,name.md", "doc.md,"] {
			assert_eq!(shell_word(word), format!("'{word}'"));
		}
	}

	#[test]
	fn words_are_quoted_only_when_needed() {
		assert_eq!(
			shell_word("db/schema.sql@sha1:9c1185a5"),
			"db/schema.sql@sha1:9c1185a5"
		);
		assert_eq!(shell_word("docs/a b.md"), "'docs/a b.md'");
		assert_eq!(shell_word("/db/*.sql"), "'/db/*.sql'");
		assert_eq!(shell_word("src/[id]/página.ts"), "'src/[id]/página.ts'");
		// A quotation mark that would end a single-quoted word, in either
		// shell, takes double quotes.
		assert_eq!(shell_word("it's"), "\"it's\"");
		assert_eq!(shell_word("guide’s notes.md"), "\"guide’s notes.md\"");
		// Only with something double quotes would expand as well, the POSIX
		// form remains.
		assert_eq!(shell_word("it's $5"), r"'it'\''s $5'");
	}

	/// The one oid every version in these tests carries.
	fn oid() -> ObjectId {
		ObjectId::new(HashAlgorithm::Sha1, &"a".repeat(40)).unwrap()
	}

	/// An attested version with this content.
	fn available(content: &[u8]) -> Baseline {
		Baseline::Available {
			oid: oid(),
			content: content.to_vec(),
		}
	}

	/// A current version with this content, or one that cannot be rebuilt.
	fn present(content: Option<&[u8]>) -> Current {
		Current::Present {
			oid: oid(),
			content: content.map(<[u8]>::to_vec),
		}
	}

	/// The texts to compare of a file with these versions, and whether its
	/// attested version is unavailable.
	fn read(baseline: Baseline, current: Current) -> (bool, String) {
		let entry = EntryDiff {
			path: RepoPath::new("src/a.rs").unwrap(),
			baseline,
			current,
		};
		let versions = versions(&entry);
		let texts = match versions.texts {
			Texts::Both(old, new) => format!("{old:?} -> {new:?}"),
			Texts::Unrebuilt => "unrebuilt".to_owned(),
			Texts::Binary => "binary".to_owned(),
		};
		(versions.baseline_unavailable, texts)
	}

	/// A side that does not exist, or whose attested version is missing,
	/// compares as empty text.
	#[test]
	fn absent_sides_read_as_empty_text() {
		assert_eq!(
			read(Baseline::Unattested, present(Some(b"new\n"))),
			(false, r#""" -> "new\n""#.to_owned())
		);
		assert_eq!(
			read(available(b"old\n"), Current::Missing),
			(false, r#""old\n" -> """#.to_owned())
		);
		assert_eq!(
			read(
				Baseline::Unavailable { oid: oid() },
				present(Some(b"now\n"))
			),
			(true, r#""" -> "now\n""#.to_owned())
		);
	}

	/// A current file that cannot be rebuilt is said so before any side is
	/// found not to be text, and an unavailable baseline is still reported.
	#[test]
	fn an_unrebuilt_file_wins_over_binary_content() {
		assert_eq!(
			read(available(&[0xff, 0xfe]), present(None)),
			(false, "unrebuilt".to_owned())
		);
		assert_eq!(
			read(Baseline::Unavailable { oid: oid() }, present(None)),
			(true, "unrebuilt".to_owned())
		);
		assert_eq!(
			read(available(b"old\n"), present(Some(&[0xff, 0xfe]))),
			(false, "binary".to_owned())
		);
	}

	#[test]
	fn plain_hunks_have_no_file_headers() {
		assert_eq!(
			plain_hunks("a\nb\n", "a\nc\n"),
			"@@ -1,2 +1,2 @@\n a\n-b\n+c\n"
		);
	}
}
