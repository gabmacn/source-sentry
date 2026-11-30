//! The pane: the document on display, its changes and its text.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::super::super::changes::Row;
use super::super::app::{App, Focus, Pane, Shown, Target};
use super::text::{fit_path, width, wrap};
use super::{
	ADDED, CREAM, DIM, Pen, REMOVED, SIDEBAR, WIDE, dim, faint, hovered, muted,
	outcome_color, picked_bar, selected, strong, text,
};
use crate::output;

/// The document on display: its name and details, then its changes, its
/// text, or on a wide screen both.
pub(super) fn pane(app: &App, shown: &Shown, pen: &mut Pen, area: Rect) {
	// The facts end at the pane's right edge, after the outcome. Both keep
	// within the pane, the facts cut where they would leave the outcome no
	// room.
	let outcome = shown.outcome().map(output::outcome_name);
	let before = outcome.map_or(0, |outcome| width(outcome) + 2);
	let mut end = pen.right_within(
		(area.x.saturating_add(before), area.right()),
		area.y,
		&shown.facts().replace(", ", " · "),
		text(),
	);
	if let (Some(outcome), Some(kind)) = (outcome, shown.outcome()) {
		end = pen.right_within(
			(area.x, end.saturating_sub(2)),
			area.y,
			outcome,
			Style::new()
				.fg(outcome_color(kind))
				.add_modifier(Modifier::BOLD),
		);
	}
	// The name takes what the outcome and the facts leave. It can take the
	// focus and a click, which show it whole.
	let room = end.saturating_sub(area.x + 2);
	let name = fit_path(&shown.name, room);
	let title = Rect::new(area.x, area.y, width(&name).min(room), 1);
	let over = pen.hit(title, Target::Title);
	pen.text(area.x, area.y, &name, strong(), room);
	if app.focus() == Focus::Title {
		pen.fill(title, selected());
	} else if over {
		pen.fill(title, hovered());
	}
	let mut x = area.x;
	for (label, value) in [
		("Reviewed", shown.reviewed().unwrap_or("never").to_owned()),
		("Project", app.workspace().display_path(&shown.id.project)),
		(
			"Waits on",
			if shown.upstreams().is_empty() {
				"nothing".to_owned()
			} else {
				shown.upstreams().join(", ")
			},
		),
	] {
		x = pen.text(
			x,
			area.y + 1,
			&format!("{label} "),
			dim(),
			area.right().saturating_sub(x),
		);
		x = pen.text(
			x,
			area.y + 1,
			&value,
			text(),
			area.right().saturating_sub(x),
		) + 3;
	}
	let mut top = area.y + 3;
	if let Some(reason) = &shown.reason {
		pen.text(area.x, area.y + 2, reason, text(), area.width);
		top += 1;
	}
	let below =
		Rect::new(area.x, top, area.width, area.bottom().saturating_sub(top));
	let (left, right, divider) = sides(below);
	if let Some(divider) = divider {
		for y in below.y..below.bottom() {
			pen.text(divider, y, "│", faint(), 1);
		}
		changes(app, shown, pen, left);
		document(app, shown, pen, right);
	} else if app.pane() == Pane::Changes {
		changes(app, shown, pen, left);
	} else {
		document(app, shown, pen, right);
	}
}

/// The pane's width on a screen `columns` wide: what the sidebar, its
/// divider and the margins leave.
pub(super) fn pane_width(columns: u16) -> u16 {
	columns.saturating_sub(SIDEBAR + 3)
}

/// Where the changes and the document go in `below`, the pane under its
/// heading: side by side on a wide screen, with the column of the divider
/// between them, and otherwise each in the whole of it.
fn sides(below: Rect) -> (Rect, Rect, Option<u16>) {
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
const CHANGE_MARGIN: u16 = 9;
/// The cells a side of the pane keeps for a line's number and the
/// scrollbar, beside the document's text.
const TEXT_MARGIN: u16 = 7;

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
fn change_rows(app: &App, width: u16) -> Vec<(usize, bool, String)> {
	wrapped(
		app.rows().iter().map(said),
		width.saturating_sub(CHANGE_MARGIN),
	)
}

/// The document's text as drawn on a side of the pane `width` cells wide,
/// row by row.
fn text_rows(lines: &[String], width: u16) -> Vec<(usize, bool, String)> {
	wrapped(lines, width.saturating_sub(TEXT_MARGIN))
}

/// How many rows the changes or the document take on a screen `columns`
/// wide, once their lines are wrapped: the rows that scrolling reaches. The
/// drawing wraps them in the same sides of the pane.
pub(in super::super) fn pane_rows(
	app: &App,
	pane: Pane,
	columns: u16,
) -> usize {
	let Some(shown) = &app.shown else {
		return 0;
	};
	let (changes, document, _) =
		sides(Rect::new(SIDEBAR + 2, 0, pane_width(columns), 0));
	match pane {
		Pane::Changes => change_rows(app, changes.width).len(),
		Pane::Document => shown
			.text
			.as_ref()
			.map_or(0, |lines| text_rows(lines, document.width).len()),
	}
}

/// The changed files, then the selected file's changes.
fn changes(app: &App, shown: &Shown, pen: &mut Pen, area: Rect) {
	let heading = if app.pane() == Pane::Changes {
		strong()
	} else {
		dim().add_modifier(Modifier::BOLD)
	};
	let after = pen.text(area.x, area.y, "SOURCES", heading, area.width);
	pen.right_within(
		(after.saturating_add(1), area.right()),
		area.y,
		&format!("{} changed of {}", shown.files().len(), shown.total()),
		dim(),
	);
	if shown.files().is_empty() {
		let note = if shown.is_sealed() {
			"A sealed record must not change, so there is nothing to compare."
		} else if shown.compared().is_none() {
			"This document could not be compared."
		} else if shown.total() == 0 {
			"No sources: recording a review records a whole-document reread."
		} else if shown.pending() {
			"No source content changed; the facts above still require review."
		} else {
			"Nothing changed since the last review."
		};
		pen.text(
			area.x + 1,
			area.y + 1,
			note,
			dim(),
			area.width.saturating_sub(1),
		);
		return;
	}
	let y = files(app, shown, pen, area);
	pen.rule(area.x, y, area.width, "─", faint());
	let below = Rect::new(
		area.x,
		y + 1,
		area.width,
		area.bottom().saturating_sub(y + 1),
	);
	let drawn = change_rows(app, area.width);
	// A resize can leave the position past the last row; it shows that row.
	let at = app.scroll.0.min(drawn.len().saturating_sub(1));
	rows(app, drawn.get(at..).unwrap_or_default(), pen, below);
	scrollbar(pen, area, at, drawn.len());
}

/// The changed files with their counts and object names: at most five at
/// once, around the selected one, which is marked strongly while the
/// sources have the focus. A bracket in the margin joins the files of one
/// pattern, and gives way to the bar when they are picked. Returns the row
/// after the last.
fn files(app: &App, shown: &Shown, pen: &mut Pen, area: Rect) -> u16 {
	let mut y = area.y + 1;
	let owners = shown.owners();
	for (index, file) in shown
		.files()
		.iter()
		.enumerate()
		.skip(app.file.saturating_sub(4))
		.take(5)
	{
		let row = Rect::new(area.x, y, area.width, 1);
		let picked = owners
			.get(index)
			.is_some_and(|owner| app.picks.sources.contains(owner));
		let mark = if index == app.file && app.focus() == Focus::Sources {
			Some(selected())
		} else if index == app.file || picked {
			Some(muted())
		} else {
			None
		};
		let over = pen.hit(row, Target::Source(index));
		if let Some(style) = mark {
			pen.fill(row, style);
		} else if over {
			pen.fill(row, hovered());
		}
		if picked {
			picked_bar(pen, area.x, y, 1);
		} else if let Some(joint) = joint(&owners, index) {
			pen.text(area.x, y, joint, mark.unwrap_or_else(dim), 1);
		}
		let from = area.x + 1;
		let mut start = pen.right_within(
			(from, area.right().saturating_sub(1)),
			y,
			&format!("{} → {}", file.entry.old, file.entry.new),
			mark.unwrap_or_else(dim),
		);
		if let Some((added, removed)) = file.entry.counts {
			start = pen.right_within(
				(from, start.saturating_sub(3)),
				y,
				&format!("-{removed}"),
				mark.unwrap_or(Style::new().fg(REMOVED.0)),
			);
			start = pen.right_within(
				(from, start.saturating_sub(1)),
				y,
				&format!("+{added}"),
				mark.unwrap_or(Style::new().fg(ADDED.0)),
			);
		}
		let room = start.saturating_sub(area.x + 4);
		pen.text(
			area.x + 1,
			y,
			&fit_path(&file.entry.path, room),
			mark.map_or_else(text, |style| style.add_modifier(Modifier::BOLD)),
			room,
		);
		y += 1;
	}
	y
}

/// The piece of the bracket that joins a file to its neighbours of the same
/// source in the margin. Only the files of a pattern share a source, and a
/// pattern is reviewed as a whole, so the bracket shows which files go
/// together before any is picked.
pub(in super::super) fn joint(
	owners: &[usize],
	index: usize,
) -> Option<&'static str> {
	let owner = owners.get(index)?;
	let above = index.checked_sub(1).and_then(|above| owners.get(above));
	match (above == Some(owner), owners.get(index + 1) == Some(owner)) {
		(false, true) => Some("┌"),
		(true, true) => Some("│"),
		(true, false) => Some("└"),
		(false, false) => None,
	}
}

/// The selected file's rows from where they are scrolled to, `drawn` as
/// wrapped: a line where each group of changes starts, then numbered lines
/// on a tinted ground when added or removed.
fn rows(app: &App, drawn: &[(usize, bool, String)], pen: &mut Pen, area: Rect) {
	let code = area.width.saturating_sub(CHANGE_MARGIN);
	let changes = app.rows();
	for (y, (index, first, line)) in (area.y..area.bottom()).zip(drawn) {
		let (number, sign) = match changes.get(*index) {
			Some(Row::Line { number, sign, .. }) => (number.to_string(), *sign),
			_ => (String::new(), ' '),
		};
		let (ink, ground) = match sign {
			'+' => (ADDED.0, Some(ADDED.1)),
			'-' => (REMOVED.0, Some(REMOVED.1)),
			_ if number.is_empty() => (DIM, None),
			_ => (CREAM, None),
		};
		if let Some(ground) = ground {
			pen.fill(
				Rect::new(area.x, y, area.width.saturating_sub(1), 1),
				Style::new().bg(ground),
			);
		}
		if *first {
			pen.right(
				area.x + 4,
				y,
				&number,
				Style::new().fg(if sign == ' ' { DIM } else { ink }),
			);
			pen.text(
				area.x + 5,
				y,
				&sign.to_string(),
				Style::new().fg(ink).add_modifier(Modifier::BOLD),
				1,
			);
		}
		pen.text(area.x + 7, y, line, Style::new().fg(ink), code);
	}
}

/// The document's own text, numbered.
fn document(app: &App, shown: &Shown, pen: &mut Pen, area: Rect) {
	let active = app.pane() == Pane::Document;
	let after = pen.text(
		area.x,
		area.y,
		"THE DOCUMENT",
		if active {
			strong()
		} else {
			dim().add_modifier(Modifier::BOLD)
		},
		area.width,
	);
	let lines = match &shown.text {
		Ok(lines) => lines,
		Err(reason) => {
			pen.text(
				area.x + 1,
				area.y + 1,
				reason,
				dim(),
				area.width.saturating_sub(1),
			);
			return;
		}
	};
	pen.right_within(
		(after.saturating_add(1), area.right()),
		area.y,
		&format!("{} lines", lines.len()),
		dim(),
	);
	pen.rule(area.x, area.y + 1, area.width, "─", faint());
	let columns = area.width.saturating_sub(TEXT_MARGIN);
	// A heading is strong, and a fenced block dim with its fences.
	let mut fenced = false;
	let styles: Vec<Style> = lines
		.iter()
		.map(|line| {
			let fence = line.trim_start().starts_with("```");
			let style = if line.starts_with('#') {
				strong()
			} else if fence || fenced {
				dim()
			} else {
				text()
			};
			fenced ^= fence;
			style
		})
		.collect();
	let drawn = text_rows(lines, area.width);
	// A resize can leave the position past the last row; it shows that row.
	let at = app.scroll.1.min(drawn.len().saturating_sub(1));
	let shown_rows = drawn.get(at..).unwrap_or_default();
	for (y, (index, first, piece)) in
		(area.y.saturating_add(2)..area.bottom()).zip(shown_rows)
	{
		if *first {
			pen.right(area.x + 4, y, &(index + 1).to_string(), dim());
		}
		let style = styles.get(*index).copied().unwrap_or_else(text);
		pen.text(area.x + 6, y, piece, style, columns);
	}
	scrollbar(pen, area, at, drawn.len());
}

/// A thumb at the pane's right edge when its rows do not all fit. The pane
/// scrolls until its last row is its first in sight.
fn scrollbar(pen: &mut Pen, area: Rect, at: usize, rows: usize) {
	let track = Rect::new(
		area.right().saturating_sub(1),
		area.y + 2,
		1,
		area.height.saturating_sub(2),
	);
	thumb(pen, track, (at, rows.saturating_sub(1)), rows);
}

/// A thumb in the column of `track`, over its rows, when `rows` do not all
/// fit in them: it stands at `at` among the positions `0..=last` that
/// scrolling reaches.
pub(super) fn thumb(
	pen: &mut Pen,
	track: Rect,
	(at, last): (usize, usize),
	rows: usize,
) {
	let height = usize::from(track.height);
	if rows <= height || height == 0 {
		return;
	}
	let thumb = (height * height / rows).max(1);
	let offset = (at * (height - thumb)) / last.max(1);
	for row in 0..height {
		let style = if (offset..offset + thumb).contains(&row) {
			dim()
		} else {
			faint()
		};
		let y = track.y + u16::try_from(row).unwrap_or(u16::MAX);
		pen.text(track.x, y, "▐", style, 1);
	}
}
