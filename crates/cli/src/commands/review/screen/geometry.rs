//! The review screen's geometry: where its parts go, and how many rows the
//! changes and the document take once wrapped. The drawing and the state
//! both measure with it.

use ratatui::layout::Rect;

use super::super::changes::Row;
use super::text::wrap;

/// The smallest screen the layout fits: columns, then rows.
pub(super) const MINIMUM: (u16, u16) = (80, 20);
/// The sidebar's width.
pub(super) const SIDEBAR: u16 = 30;
/// The width from which the changes and the document sit side by side.
pub(super) const WIDE: u16 = 200;

/// The pane's width on a screen `columns` wide: what the sidebar, its
/// divider and the margins leave.
pub(super) fn pane_width(columns: u16) -> u16 {
	columns.saturating_sub(SIDEBAR + 3)
}

/// Where the changes and the document go in `below`, the pane under its
/// heading: side by side on a wide screen, with the column of the divider
/// between them, and otherwise each in the whole of it.
pub(super) fn sides(below: Rect) -> (Rect, Rect, Option<u16>) {
	if below.width.saturating_add(SIDEBAR + 3) < WIDE {
		return (below, below, None);
	}
	let half = below.width.saturating_sub(3) / 2;
	let divider = below.x + half + 1;
	let right = Rect::new(
		divider + 2,
		below.y,
		below.right().saturating_sub(divider + 2),
		below.height,
	);
	(
		Rect::new(below.x, below.y, half, below.height),
		right,
		Some(divider),
	)
}

/// The cells a side of the pane keeps for a change's number, its sign and
/// the scrollbar, beside the change's text.
pub(super) const CHANGE_MARGIN: u16 = 9;
/// The cells a side of the pane keeps for a line's number and the
/// scrollbar, beside the document's text.
pub(super) const TEXT_MARGIN: u16 = 7;

/// `lines` wrapped to `columns` cells, row by row: each row with the index of
/// its line and whether it is the line's first.
fn wrapped<S: AsRef<str>>(
	lines: impl IntoIterator<Item = S>,
	columns: u16,
) -> Vec<(usize, bool, String)> {
	lines
		.into_iter()
		.enumerate()
		.flat_map(|(index, line)| {
			wrap(line.as_ref(), columns)
				.into_iter()
				.enumerate()
				.map(move |(part, row)| (index, part == 0, row))
		})
		.collect()
}

/// What a row of the changes says: where a group of changes starts, a note,
/// or a line's text.
fn said(row: &Row) -> std::borrow::Cow<'_, str> {
	match row {
		Row::Hunk(line) => format!("from line {line}").into(),
		Row::NoNewline => "\\ No newline at end of file".into(),
		Row::Note(note) => (*note).into(),
		Row::Line { text, .. } => text.as_str().into(),
	}
}

/// The selected file's changes as drawn on a side of the pane `width` cells
/// wide, row by row.
pub(super) fn change_rows(
	rows: &[Row],
	width: u16,
) -> Vec<(usize, bool, String)> {
	wrapped(rows.iter().map(said), width.saturating_sub(CHANGE_MARGIN))
}

/// The document's text as drawn on a side of the pane `width` cells wide,
/// row by row.
pub(super) fn text_rows(
	lines: &[String],
	width: u16,
) -> Vec<(usize, bool, String)> {
	wrapped(lines, width.saturating_sub(TEXT_MARGIN))
}
