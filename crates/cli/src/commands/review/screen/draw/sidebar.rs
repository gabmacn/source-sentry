//! The sidebar: the documents that need review, then all the others.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use source_sentry_core::model::Outcome;

use super::super::super::state::{Key as Id, Named as _};
use super::super::app::{App, Cursor, Focus, Kind, Target};
use super::super::text::{fit, fit_path};
use super::{
	BLUE, CREAM, DIM, INK, NOT_DUE, Pen, dim, hovered, muted, not_due,
	outcome_color, picked_bar, selected, text,
};
use crate::{mark, output};

/// How a row of the sidebar is marked: strongly under the cursor while the
/// sidebar has the focus, and mutedly when it is only the row on display or
/// one of the picked rows.
fn marked(app: &App, row: Cursor, id: &Id) -> Option<Style> {
	let under = app.sidebar.cursor == row;
	let shown = app.shown.as_ref().is_some_and(|shown| &shown.id == id);
	if under && app.focus() == Focus::Sidebar {
		Some(selected())
	} else if under || shown || app.picks.documents.contains(id) {
		Some(muted())
	} else {
		None
	}
}

/// The documents that need review, then all the others, then the mark when
/// there is room for it.
pub(super) fn sidebar(app: &App, pen: &mut Pen, area: Rect) {
	let y = queue(app, pen, area) + 1;
	if y >= area.bottom() {
		return;
	}
	let row = Rect::new(area.x, y, area.width, 1);
	let on = app.sidebar.cursor == Cursor::Others;
	let over = pen.hit(row, Target::Row(Cursor::Others));
	if on {
		pen.fill(row, selected());
	} else if over {
		pen.fill(row, hovered());
	}
	let label = if on {
		selected().add_modifier(Modifier::BOLD)
	} else {
		dim().add_modifier(Modifier::BOLD)
	};
	let arrow = if app.sidebar.expanded { "▾" } else { "▸" };
	pen.text(
		area.x + 1,
		y,
		&format!("{arrow} OTHER DOCUMENTS"),
		label,
		u16::MAX,
	);
	pen.right(
		area.right() - 1,
		y,
		&app.sidebar.others.len().to_string(),
		if on { selected() } else { dim() },
	);
	let below = Rect::new(
		area.x,
		y + 1,
		area.width,
		area.bottom().saturating_sub(y + 1),
	);
	if app.sidebar.expanded {
		others(app, pen, below);
	} else {
		glow(pen, below);
	}
}

/// The documents that need review, two rows each, around the cursor when
/// they do not all fit. Returns the row after the last.
fn queue(app: &App, pen: &mut Pen, area: Rect) -> u16 {
	let workspace = app.workspace();
	let name_width = area.width.saturating_sub(8);
	let mut y = area.y;
	pen.text(
		area.x + 1,
		y,
		if app.session.by_source {
			"BY SOURCE"
		} else {
			"NEEDS REVIEW"
		},
		dim().add_modifier(Modifier::BOLD),
		u16::MAX,
	);
	pen.right(
		area.right() - 1,
		y,
		&app.sidebar.open.len().to_string(),
		dim(),
	);
	y += 1;
	// The queue keeps the rows it needs, and leaves three for what follows.
	let room = usize::from(area.height.saturating_sub(4) / 2).max(1);
	let at = match app.sidebar.cursor {
		Cursor::Open(index) => index,
		_ => 0,
	};
	for (index, id) in app
		.sidebar
		.open
		.iter()
		.enumerate()
		.skip(at.saturating_sub(room - 1))
		.take(room)
	{
		let row = Rect::new(area.x, y, area.width, 2);
		let mark = marked(app, Cursor::Open(index), id);
		let over = pen.hit(row, Target::Row(Cursor::Open(index)));
		if let Some(style) = mark {
			pen.fill(row, style);
		} else if over {
			pen.fill(row, hovered());
		}
		if app.picks.documents.contains(id) {
			picked_bar(pen, area.x, y, 2);
		}
		if app.related().contains(&index) {
			pen.text(area.x + 5, y, "•", mark.unwrap_or_else(text), 1);
		}
		let strong = |plain: Style| {
			mark.map_or(plain, |style| style.add_modifier(Modifier::BOLD))
		};
		if let Some(document) = app.session.state.documents.get(id) {
			let outcome = document.outcome();
			let label = Style::new()
				.fg(outcome_color(outcome))
				.add_modifier(Modifier::BOLD);
			pen.text(
				area.x + 1,
				y,
				output::outcome_name(outcome),
				strong(label),
				4,
			);
			// A document that is not due yet carries a tag; its facts say
			// when it will be.
			let mut facts_width = name_width;
			if !document.due {
				let tag = pen.right(area.right() - 1, y + 1, NOT_DUE, not_due());
				facts_width = tag.saturating_sub(area.x + 8);
			}
			pen.text(
				area.x + 7,
				y + 1,
				&fit(&document.facts.replace(", ", " · "), facts_width),
				mark.unwrap_or_else(dim),
				facts_width,
			);
		}
		pen.text(
			area.x + 7,
			y,
			&fit_path(&id.display(workspace), name_width),
			strong(text()),
			name_width,
		);
		y += 2;
	}
	y
}

/// Every other document, one row each, around the cursor when they do not
/// all fit.
fn others(app: &App, pen: &mut Pen, area: Rect) {
	let workspace = app.workspace();
	let name_width = area.width.saturating_sub(8);
	let room = usize::from(area.height);
	let at = match app.sidebar.cursor {
		Cursor::Other(index) => index,
		_ => 0,
	};
	let first = at.saturating_sub(room.saturating_sub(1));
	for (y, (index, other)) in
		(area.y..).zip(app.sidebar.others.iter().enumerate().skip(first).take(room))
	{
		let row = Rect::new(area.x, y, area.width, 1);
		let mark = marked(app, Cursor::Other(index), &other.id);
		let over = pen.hit(row, Target::Row(Cursor::Other(index)));
		if let Some(style) = mark {
			pen.fill(row, style);
		} else if over {
			pen.fill(row, hovered());
		}
		if app.picks.documents.contains(&other.id) {
			picked_bar(pen, area.x, y, 1);
		}
		let (label, color, name) = match other.kind {
			Kind::Reviewed => (" ✓", outcome_color(Outcome::Pass), text()),
			Kind::Live(outcome) => {
				(output::outcome_name(outcome), outcome_color(outcome), dim())
			}
			Kind::Record => ("seal", DIM, dim()),
		};
		pen.text(
			area.x + 1,
			y,
			label,
			mark.unwrap_or_else(|| Style::new().fg(color)),
			4,
		);
		pen.text(
			area.x + 7,
			y,
			&fit_path(&other.id.display(workspace), name_width),
			mark.unwrap_or(name),
			name_width,
		);
	}
}

/// The mark in the sidebar's empty lower part, on a field of blue shade
/// characters that thins away from the eye: ordered dithering, in cells.
/// Where the larger mark has no room, the smaller one takes its place, and
/// where that has none either, nothing is drawn.
fn glow(pen: &mut Pen, area: Rect) {
	// Each mark with its grid's width and where its glow thins and ends.
	let marks: [(&str, u16, f32, f32); 2] =
		[(mark::MARK, 24, 8.6, 12.6), (mark::SMALL, 16, 5.7, 8.4)];
	let Some((lines, height, columns, near, far)) =
		marks.into_iter().find_map(|(drawn, columns, near, far)| {
			let lines: Vec<&str> = drawn.lines().collect();
			let height = u16::try_from(lines.len()).ok()?;
			// The glow takes a row above the mark and one below it.
			(area.height >= height + 2 && area.width >= columns)
				.then_some((lines, height, columns, near, far))
		})
	else {
		return;
	};
	let top = area.bottom() - height - 1;
	let left = area.x + (area.width - columns) / 2;
	for y in top - 1..=top + height {
		for x in area.x..area.right() {
			let symbol = y
				.checked_sub(top)
				.and_then(|row| lines.get(usize::from(row)))
				.and_then(|line| line.chars().nth(usize::from(x.saturating_sub(left))))
				.filter(|symbol| *symbol != ' ' && x >= left);
			if let Some(symbol) = symbol {
				pen.text(x, y, &symbol.to_string(), Style::new().fg(CREAM).bg(INK), 1);
				continue;
			}
			// A cell is about twice as tall as it is wide.
			let across = f32::from(x) + 0.5 - f32::from(left + columns / 2);
			let down = (f32::from(y) + 0.5 - f32::from(top + height / 2)) * 2.0;
			let distance = across.hypot(down);
			if distance < near {
				pen.text(x, y, "▒", Style::new().fg(BLUE), 1);
			} else if distance < far {
				pen.text(x, y, "░", Style::new().fg(BLUE), 1);
			}
		}
	}
}
