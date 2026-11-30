//! The header: the product, the session's facts and its progress.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::super::app::{App, Cursor, Field, Target};
use super::super::text::{fit, width};
use super::{BLUE, Pen, dim, hovered, selected, text};

/// The product, the session's facts and its progress.
pub(super) fn header(app: &App, pen: &mut Pen, columns: u16) {
	let mut x = pen.text(
		0,
		0,
		" SOURCE SENTRY ",
		selected().add_modifier(Modifier::BOLD),
		u16::MAX,
	) + 3;
	let projects = app.session.state.projects.len().to_string();
	for (field, label, value) in [
		(
			Field::Reviewer,
			"Reviewer",
			app.session.reviewer.as_deref().unwrap_or("not set"),
		),
		(Field::Context, "Context", app.session.context.as_str()),
		(Field::Projects, "Projects", projects.as_str()),
	] {
		let on = app.sidebar.cursor == Cursor::Header(field);
		let start = x;
		x = pen.text(
			x,
			0,
			&format!(" {label} "),
			if on { selected() } else { dim() },
			u16::MAX,
		);
		x = pen.text(
			x,
			0,
			&format!("{} ", fit(value, 24)),
			if on { selected() } else { text() },
			u16::MAX,
		);
		let field_area = Rect::new(start, 0, x - start, 1);
		let over = pen.hit(field_area, Target::Field(field));
		if on {
			pen.fill(field_area, selected());
		} else if over {
			pen.fill(field_area, hovered());
		}
		x += 1;
	}
	progress(app, pen, x, columns);
}

/// The session's progress at the right of the header, after the fields that
/// end at column `from`. A narrow screen drops the bar first and then the
/// words, so that the progress never runs over a field.
fn progress(app: &App, pen: &mut Pen, from: u16, columns: u16) {
	let (done, total) = app.progress();
	let end = columns.saturating_sub(1);
	let room = end.saturating_sub(from);
	let words = format!("{done} of {total} reviewed");
	let bar: u16 = 14;
	if width(&words) + 2 + bar > room {
		let brief = format!("{done}/{total}");
		if width(&words) <= room {
			pen.right(end, 0, &words, dim());
		} else if width(&brief) <= room {
			pen.right(end, 0, &brief, dim());
		}
		return;
	}
	let filled = (usize::from(bar) * done)
		.checked_div(total)
		.and_then(|filled| u16::try_from(filled).ok())
		.unwrap_or(bar)
		.min(bar);
	pen.rule(end - bar, 0, filled, "█", Style::new().fg(BLUE));
	pen.rule(
		end - bar + filled,
		0,
		bar.saturating_sub(filled),
		"░",
		Style::new().fg(BLUE),
	);
	pen.right(end - bar - 2, 0, &words, dim());
}
