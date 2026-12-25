//! The line mode's display of a document: a ruled header, then each pending
//! file with its changes, under a line budget shared by the whole document.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use source_sentry_core::mutate::{DocumentDiff, EntryDiff};

use super::View;
use super::by_source::{self, Change, Groups};
use super::changes::{self, Entry, Row};
use super::state::{Key, Named as _};
use crate::workspace::Workspace;
use crate::{describe, output};

/// The maximum number of diff lines in a document's initial display.
const PREVIEW_LINES: usize = 40;

/// A preview worth referring to from another document. Keep its omissions
/// explicit even when the lines themselves need not be printed again.
pub(super) struct Preview {
	document: Key,
	omitted: usize,
}

/// The queue behind this question and the previews printed
/// earlier in the line session. A full diff never consults these.
pub(super) struct Shared<'a> {
	pub(super) groups: Groups,
	pub(super) queue: &'a [Key],
	pub(super) current: &'a Key,
	pub(super) previews: &'a mut BTreeMap<Change, Preview>,
}

impl Shared<'_> {
	/// Show the comparison again on a retry of the same document.
	fn previous(&self, entry: &EntryDiff) -> Option<&Preview> {
		if !by_source::available(entry) {
			return None;
		}
		self
			.previews
			.get(&Change::of(entry))
			.filter(|preview| &preview.document != self.current)
	}

	/// How many fresh comparisons still have to share this preview.
	fn remaining(&self, compared: &DocumentDiff) -> usize {
		compared
			.sources
			.iter()
			.flat_map(|source| &source.entries)
			.filter(|entry| entry.is_changed() && self.previous(entry).is_none())
			.count()
	}

	fn others(&self, workspace: &Workspace, change: &Change) -> Option<String> {
		let names: Vec<_> = self
			.groups
			.get(change)?
			.iter()
			.filter_map(|&index| self.queue.get(index))
			.filter(|&id| id != self.current)
			.map(|id| id.display(workspace))
			.collect();
		(!names.is_empty())
			.then(|| format!("Also compared for {}", names.join(", ")))
	}
}

/// Whether text carries terminal styles, or stays plain as a file needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Paint {
	/// Styled for a terminal; the output stream removes styles it cannot use.
	Styled,
	/// Plain text, for the full diff's file and for comparing in tests.
	Plain,
}

impl Paint {
	/// `text` through `style` when styled, and unchanged when plain.
	fn with(self, text: &str, style: fn(&str) -> String) -> String {
		match self {
			Self::Styled => style(text),
			Self::Plain => text.to_owned(),
		}
	}
}

/// The document's place, name, facts and bounded comparison, before its
/// question. `width` is the measure for the rule and the right-hand column.
pub(super) fn document(
	workspace: &Workspace,
	view: &View,
	paint: Paint,
	width: usize,
	shared: Option<Shared<'_>>,
) -> String {
	let position = format!("{} of {}", view.position, view.total);
	let rule = "─".repeat(width.saturating_sub(position.chars().count() + 4));
	let mut text = format!(
		"\n{} {} {}\n",
		paint.with("──", output::dim),
		paint.with(&position, output::bold),
		paint.with(&rule, output::dim)
	);
	let name = workspace.display_document(&view.compared.diff.document);
	let outcome = output::outcome_name(view.outcome);
	let label = match paint {
		Paint::Styled => output::outcome_label(view.outcome),
		Paint::Plain => outcome.to_owned(),
	};
	text.push_str(&spread(
		&format!("  {}", paint.with(&name, output::bold)),
		2 + name.chars().count(),
		&format!("{label}  {}", view.facts),
		outcome.len() + 2 + view.facts.chars().count(),
		width,
	));
	text.push('\n');
	if !view.project.is_root() {
		let _ =
			writeln!(text, "  Project {}", workspace.display_path(&view.project));
	}
	if let Some(reason) = &view.reason {
		let _ = writeln!(text, "  {reason}");
	}
	text.push('\n');
	text.push_str(&changes(
		workspace,
		&view.compared.diff,
		Some(PREVIEW_LINES),
		paint,
		width,
		shared,
	));
	if view.rereads && !view.compared.diff.sources.is_empty() {
		let changed = view
			.compared
			.diff
			.sources
			.iter()
			.flat_map(|source| &source.entries)
			.any(EntryDiff::is_changed);
		text.push_str(if changed {
			"  Its reread is due too: `y` records the sources alone, and `r` the \
			 reread as well.\n"
		} else {
			"  Its reread is due: `y` and `r` both record a whole-document reread.\n"
		});
	}
	text
}

/// Every pending file with its object names, line counts and located
/// changes. `limit` bounds the diff lines across the document; each file's
/// own line is always shown.
pub(super) fn changes(
	workspace: &Workspace,
	compared: &DocumentDiff,
	limit: Option<usize>,
	paint: Paint,
	width: usize,
	mut shared: Option<Shared<'_>>,
) -> String {
	let mut text = String::new();
	let mut left = limit.unwrap_or(usize::MAX);
	let mut omitted = 0;
	let mut pending = 0;
	let mut remaining = shared
		.as_ref()
		.map_or(0, |shared| shared.remaining(compared));
	let mut notes = BTreeMap::<String, Vec<String>>::new();
	let mut reused = false;
	for source in &compared.sources {
		if changes::is_unmatched(source) {
			text.push_str("  A source pattern matches no file and was never attested; correct it before recording a review.\n");
		}
		if source.entries.iter().any(|entry| entry.unmerged) {
			let _ = writeln!(
				text,
				"  Git lists a file of `{}` as unmerged; resolve the conflict and stage the resolution before recording a review.",
				source.declared
			);
		}
		for entry in source.entries.iter().filter(|entry| entry.is_changed()) {
			let previous = shared.as_ref().and_then(|shared| shared.previous(entry));
			if pending > 0 && (previous.is_none() || !reused) {
				text.push('\n');
			}
			pending += 1;
			if let Some(previous) = previous {
				let heading = changes::heading(workspace, entry);
				file(&heading, &mut text, &mut left, &mut omitted, paint, width);
				let what = if previous.omitted == 0 {
					"Shown"
				} else {
					"Previewed"
				};
				let name = previous.document.display(workspace);
				notes
					.entry(format!("{what} with {name}"))
					.or_default()
					.push(heading.path);
				omitted += previous.omitted;
				reused = true;
				continue;
			}
			let shown = changes::entry(workspace, entry);
			// In source order, leave room for the other new comparisons.
			// The ordinary document preview retains its single running budget.
			let allowance = left.div_ceil(remaining.max(1));
			remaining = remaining.saturating_sub(1);
			let mut unused = allowance;
			let mut missing = 0;
			file(&shown, &mut text, &mut unused, &mut missing, paint, width);
			left -= allowance - unused;
			omitted += missing;
			if let Some(shared) = &mut shared {
				let change = Change::of(entry);
				let note = shared.others(workspace, &change);
				if (missing == 0 || unused < allowance) && shown.can_share_preview() {
					shared.previews.insert(
						change,
						Preview {
							document: shared.current.clone(),
							omitted: missing,
						},
					);
				}
				if let Some(note) = note {
					notes.entry(note).or_default().push(shown.path);
				}
			}
		}
	}
	if compared.sources.is_empty() {
		text.push_str(
			"  No sources: `y` and `r` both record a whole-document reread.\n",
		);
	} else if pending == 0 {
		text.push_str(
			"  No source content changed; the facts above still require review.\n",
		);
	}
	for (note, files) in notes {
		if files.len() == pending {
			let _ = writeln!(text, "    {note}");
		} else {
			let _ = writeln!(text, "    {note} · {}", files.join(", "));
		}
	}
	if omitted > 0 {
		let note = format!(
			"{} · d opens the full diff",
			describe::count(omitted, "more diff line", "more diff lines")
		);
		let _ = writeln!(text, "\n  {}", paint.with(&note, output::dim));
	} else if reused {
		let _ = writeln!(
			text,
			"  {}",
			paint.with("d opens the full diff", output::dim)
		);
	}
	text
}

/// One file: its path with the counts and object names at the right, then
/// its rows behind a bar. A location line opens each group of changes.
fn file(
	entry: &Entry,
	text: &mut String,
	left: &mut usize,
	omitted: &mut usize,
	paint: Paint,
	width: usize,
) {
	let names = format!("{} → {}", entry.old, entry.new);
	let (counts, counts_width) = entry.counts.map_or_else(
		|| (String::new(), 0),
		|(added, removed)| {
			let (added, removed) = (format!("+{added}"), format!("-{removed}"));
			(
				format!(
					"{} {}   ",
					paint.with(&added, output::added),
					paint.with(&removed, output::removed)
				),
				added.len() + removed.len() + 4,
			)
		},
	);
	text.push_str(&spread(
		&format!("  {}", entry.path),
		2 + entry.path.chars().count(),
		&format!("{counts}{}", paint.with(&names, output::dim)),
		counts_width + names.chars().count(),
		width,
	));
	text.push('\n');
	let bar = paint.with("│", output::dim);
	let mut shown = false;
	for row in &entry.rows {
		let line = match row {
			Row::Hunk(line) if *left > 0 => {
				paint.with(&format!("{}:{line}", entry.path), output::hunk)
			}
			Row::Line {
				number,
				sign,
				text: value,
			} => {
				shown = *left > 0;
				if !shown {
					*omitted += 1;
					continue;
				}
				*left -= 1;
				let number = format!("{number:>4}");
				match sign {
					'+' => paint.with(&format!("{number} + {value}"), output::added),
					'-' => paint.with(&format!("{number} - {value}"), output::removed),
					_ => format!("{}   {value}", paint.with(&number, output::dim)),
				}
			}
			Row::NoNewline if shown => {
				"       \\ No newline at end of file".to_owned()
			}
			Row::Note(note) => (*note).to_owned(),
			Row::Hunk(_) | Row::NoNewline => continue,
		};
		let _ = writeln!(text, "  {bar} {}", line.trim_end());
	}
}

/// `left` and `right` on one line, pushed apart to `width` columns. At least
/// two spaces stay between them when the line is too long for that.
fn spread(
	left: &str,
	left_width: usize,
	right: &str,
	right_width: usize,
	width: usize,
) -> String {
	let gap = width.saturating_sub(left_width + right_width).max(2);
	format!("{left}{}{right}", " ".repeat(gap))
}
