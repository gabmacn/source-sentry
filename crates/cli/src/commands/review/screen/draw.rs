//! Draws the full screen into a grid of cells: a header of session facts, a
//! sidebar of documents, a pane for the document on display and, in one
//! fixed place, the question.
//!
//! The colours are the deck's: an ink ground, cream text, and blue only as
//! a fill, never as text.

mod boxes;
mod header;
mod pane;
mod question;
mod sidebar;
mod text;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use source_sentry_core::model::Outcome;

use self::boxes::{overlay_box, step_back};
use self::header::header;
#[cfg(test)]
pub(super) use self::pane::joint;
pub(super) use self::pane::pane_rows;
use self::pane::{pane, pane_width};
use self::question::question;
use self::sidebar::sidebar;
#[cfg(test)]
pub(super) use self::text::wrap;
use self::text::{fit, width};
use super::app::{App, Area, Key, Target};

/// The smallest screen the layout fits: columns, then rows.
pub(super) const MINIMUM: (u16, u16) = (80, 20);
/// The sidebar's width.
const SIDEBAR: u16 = 30;
/// The width from which the changes and the document sit side by side.
const WIDE: u16 = 200;
/// The rows the header and the question take around the body.
const HEADER: u16 = 2;
/// The rows of the question: a rule, the question and the keys' line.
const QUESTION: u16 = 3;

const INK: Color = Color::Rgb(22, 19, 14);
const CREAM: Color = Color::Rgb(241, 230, 208);
const BLUE: Color = Color::Rgb(31, 43, 255);
const DIM: Color = Color::Rgb(149, 141, 127);
const FAINT: Color = Color::Rgb(75, 70, 61);
const DIM_BLUE: Color = Color::Rgb(25, 26, 86);
/// The ground under the pointer, where a click would act.
pub(super) const HOVER: Color = Color::Rgb(46, 42, 35);
/// The selection in a list that does not have the focus.
pub(super) const MUTED_BLUE: Color = Color::Rgb(27, 32, 140);
const ADDED: (Color, Color) =
	(Color::Rgb(195, 230, 171), Color::Rgb(26, 41, 21));
const REMOVED: (Color, Color) =
	(Color::Rgb(243, 174, 164), Color::Rgb(47, 26, 24));

/// Cream text on the ground.
fn text() -> Style {
	Style::new().fg(CREAM)
}

/// Bold cream text.
fn strong() -> Style {
	text().add_modifier(Modifier::BOLD)
}

/// Secondary text.
fn dim() -> Style {
	Style::new().fg(DIM)
}

/// Rules and borders.
fn faint() -> Style {
	Style::new().fg(FAINT)
}

/// The selection: cream on blue.
fn selected() -> Style {
	Style::new().fg(CREAM).bg(BLUE)
}

/// The selection in a list without the focus: cream on a muted blue.
fn muted() -> Style {
	Style::new().fg(CREAM).bg(MUTED_BLUE)
}

/// A cream bar at the left edge of a picked row, over `rows` rows. It tells
/// a picked row from the one that is only on display.
fn picked_bar(pen: &mut Pen, x: u16, y: u16, rows: u16) {
	for row in y..y + rows {
		pen.text(x, row, "▌", Style::new().fg(CREAM), 1);
	}
}

/// The tag of a document that needs review but is not due yet.
const NOT_DUE: &str = " not due ";

/// The tag's style: cream on the dim blue, a chip that stays readable on
/// every row, marked or not.
fn not_due() -> Style {
	Style::new().fg(CREAM).bg(DIM_BLUE)
}

/// What the pointer is over: the same text on a slightly lighter ground.
fn hovered() -> Style {
	Style::new().bg(HOVER)
}

/// The key that a cap presses, when its label names exactly one.
fn cap_key(label: &str) -> Option<Key> {
	let mut characters = label.chars();
	match (label, characters.next(), characters.next()) {
		("Enter", ..) => Some(Key::Enter),
		("Esc", ..) => Some(Key::Escape),
		("Space", ..) => Some(Key::Char(' ')),
		("↓", ..) => Some(Key::Down),
		(_, Some(character), None) if character.is_ascii_graphic() => {
			Some(Key::Char(character))
		}
		_ => None,
	}
}

/// A key's cap: ink on cream.
fn cap() -> Style {
	Style::new().fg(INK).bg(CREAM).add_modifier(Modifier::BOLD)
}

/// A button of the footer: a quieter cap, so that the answers stay the
/// strongest thing in the last rows.
fn button() -> Style {
	Style::new()
		.fg(CREAM)
		.bg(FAINT)
		.add_modifier(Modifier::BOLD)
}

/// An outcome's colour.
fn outcome_color(outcome: Outcome) -> Color {
	match outcome {
		Outcome::Fail => Color::Rgb(240, 86, 74),
		Outcome::Warn => Color::Rgb(232, 185, 60),
		Outcome::Notice => Color::Rgb(92, 200, 214),
		Outcome::Pass => Color::Rgb(143, 199, 107),
	}
}

/// A pen over the grid. Everything it draws is clipped to the grid.
struct Pen<'b> {
	/// The grid.
	buffer: &'b mut Buffer,
	/// What a click acts on, and where, in drawing order.
	hits: Vec<(Rect, Target)>,
	/// What the pointer is over.
	hover: Option<Target>,
	/// How far the open box's content scrolls at most, and how many of its
	/// rows are in sight, once a box that scrolls inside itself is drawn.
	extent: Option<(usize, usize)>,
}

/// What a drawing tells the controller about the screen as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Drawing {
	/// What a click acts on, and where, in drawing order: later entries lie
	/// over earlier ones.
	pub(super) hits: Vec<(Rect, Target)>,
	/// Whether the window held the layout.
	pub(super) fits: bool,
	/// The width where the changes and the document wrapped their lines,
	/// when the layout was drawn.
	pub(super) columns: Option<u16>,
	/// How far the open box's content scrolls at most, and how many of its
	/// rows are in sight, when a box that scrolls inside itself was drawn.
	pub(super) extent: Option<(usize, usize)>,
}

impl Pen<'_> {
	/// Writes `text` from `(x, y)` in at most `columns` cells, and returns
	/// the column after it.
	fn text(
		&mut self,
		x: u16,
		y: u16,
		text: &str,
		style: Style,
		columns: u16,
	) -> u16 {
		if y >= self.buffer.area.bottom() || x >= self.buffer.area.right() {
			return x;
		}
		let room = columns.min(self.buffer.area.right() - x);
		self
			.buffer
			.set_stringn(x, y, text, usize::from(room), style)
			.0
	}

	/// Writes `text` so that it ends before column `end`, and returns the
	/// column where it starts.
	fn right(&mut self, end: u16, y: u16, text: &str, style: Style) -> u16 {
		let start = end.saturating_sub(width(text));
		self.text(start, y, text, style, end - start);
		start
	}

	/// Writes `text` so that it ends before column `end` and starts at
	/// column `from` or after it, cut with an ellipsis where it does not fit,
	/// and returns the column where it starts.
	fn right_within(
		&mut self,
		(from, end): (u16, u16),
		y: u16,
		text: &str,
		style: Style,
	) -> u16 {
		self.right(end, y, &fit(text, end.saturating_sub(from)), style)
	}

	/// Gives every cell of `area` this style.
	fn fill(&mut self, area: Rect, style: Style) {
		self
			.buffer
			.set_style(area.intersection(self.buffer.area), style);
	}

	/// Repeats `symbol` over `columns` cells of row `y`.
	fn rule(&mut self, x: u16, y: u16, columns: u16, symbol: &str, style: Style) {
		for column in x..x.saturating_add(columns) {
			self.text(column, y, symbol, style, 1);
		}
	}

	/// Notes that a click in `area` acts on `target`, and returns whether the
	/// pointer is over it now.
	fn hit(&mut self, area: Rect, target: Target) -> bool {
		self.hits.push((area, target));
		self.hover == Some(target)
	}

	/// Writes key caps with their labels from `(x, y)`. A cap that names one
	/// key takes clicks, and turns blue under the pointer.
	fn keys(&mut self, x: u16, y: u16, keys: &[(&str, &str)]) {
		let end = self.buffer.area.right();
		self.caps(x, y, keys, (cap(), text()), 4, end);
	}

	/// Writes caps with their labels in the styles given, `gap` cells apart,
	/// each one that fits whole before column `end`.
	fn caps(
		&mut self,
		mut x: u16,
		y: u16,
		keys: &[(&str, &str)],
		(cap, label): (Style, Style),
		gap: u16,
		end: u16,
	) {
		for (key, action) in keys {
			// One that does not fit whole is left out; a shorter one after it
			// may still fit.
			let needs = width(key).saturating_add(3).saturating_add(width(action));
			if x.saturating_add(needs) > end {
				continue;
			}
			let start = x;
			x = self.text(x, y, &format!(" {key} "), cap, u16::MAX);
			let after = self.text(x + 1, y, action, label, u16::MAX);
			if let Some(pressed) = cap_key(key)
				&& self.hit(Rect::new(start, y, after - start, 1), Target::Cap(pressed))
			{
				self.fill(
					Rect::new(start, y, x - start, 1),
					selected().add_modifier(Modifier::BOLD),
				);
			}
			x = after + gap;
		}
	}
}

/// The part of a screen `columns` wide that column `x` belongs to.
pub(super) fn area_at(columns: u16, x: u16) -> Area {
	if x <= SIDEBAR {
		Area::Sidebar
	} else if columns < WIDE {
		Area::Pane
	} else if x <= SIDEBAR + 3 + (columns - SIDEBAR - 6) / 2 {
		Area::Changes
	} else {
		Area::Document
	}
}

/// Draws the whole screen.
///
/// Returns what the controller needs to know of the screen as drawn: what a
/// click acts on and where, whether the layout fitted, and how far the panes
/// and the open box scroll.
pub(super) fn draw(app: &App, buffer: &mut Buffer) -> Drawing {
	let area = buffer.area;
	let mut pen = Pen {
		buffer,
		hits: Vec::new(),
		hover: app.pointer.hover,
		extent: None,
	};
	pen.fill(area, Style::new().fg(CREAM).bg(INK));
	// A window too small for the layout shows a warning alone, and the keys
	// keep to quitting until it grows: see `Layout::fits`.
	let fits = area.width >= MINIMUM.0 && area.height >= MINIMUM.1;
	if !fits {
		let note = format!(
			"Source Sentry needs {} by {} cells; this window has {} by {}.",
			MINIMUM.0, MINIMUM.1, area.width, area.height
		);
		let y = area.height.saturating_sub(1) / 2;
		pen.text(1, y, &note, text(), area.width.saturating_sub(2));
		pen.text(
			1,
			y + 1,
			"Enlarge it to go on, or press q to quit.",
			dim(),
			area.width.saturating_sub(2),
		);
		return Drawing {
			hits: pen.hits,
			fits,
			columns: None,
			extent: None,
		};
	}

	let body = Rect::new(0, HEADER, area.width, area.height - HEADER - QUESTION);
	header(app, &mut pen, area.width);
	pen.rule(0, HEADER - 1, area.width, "─", faint());
	pen.rule(0, body.bottom(), area.width, "─", faint());
	for y in body.y..body.bottom() {
		pen.text(SIDEBAR, y, "│", faint(), 1);
	}
	pen.text(SIDEBAR, HEADER - 1, "┬", faint(), 1);
	pen.text(SIDEBAR, body.bottom(), "┴", faint(), 1);
	sidebar(app, &mut pen, Rect::new(0, body.y, SIDEBAR, body.height));
	let right =
		Rect::new(SIDEBAR + 2, body.y, pane_width(area.width), body.height);
	match &app.shown {
		Some(shown) => pane(app, shown, &mut pen, right),
		None => {
			pen.text(
				right.x,
				right.y,
				"Nothing is left to review.",
				dim(),
				right.width,
			);
		}
	}
	question(app, &mut pen, body.bottom() + 1, area.width);
	if let Some(overlay) = app.overlay() {
		step_back(pen.buffer);
		// Under a box, only the box takes clicks; one around it closes it.
		pen.hits.clear();
		pen.hits.push((area, Target::Outside));
		overlay_box(app, overlay, &mut pen, area);
	}
	// Scrolling counts the panes' rows as they wrap at this width.
	Drawing {
		hits: pen.hits,
		fits,
		columns: Some(area.width),
		extent: pen.extent,
	}
}
