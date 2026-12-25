//! The boxes over the screen.

use std::collections::{BTreeMap, BTreeSet};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use source_sentry_core::model::Outcome;

use super::super::super::session::Comparison;
use super::super::super::state::{Key as Id, Named as _};
use super::super::super::{Batch, BulkReread};
use super::super::app::{App, Kept, Listed, Overlay, Past, Shown, Target};
use super::super::text::{fit, fit_end, fit_path, width, wrap, wrap_words};
use super::pane::thumb;
use super::{
	ADDED, BLUE, CREAM, DIM, DIM_BLUE, FAINT, INK, NOT_DUE, Pen, REMOVED, dim,
	hovered, not_due, outcome_color, selected, strong, text,
};
use crate::output;

/// Draws the `rows` of a box's content that fit in `area`, from the row the
/// box is scrolled to, each by `draw` within its own line of `area`. When
/// they do not all fit, the scrollbar stands in the box's rightmost inner
/// column: the content leaves two columns before the box's right border,
/// and the bar takes the one beside the border. Notes how far the box
/// scrolls, for the keys and the wheel.
fn scrolled<T>(
	app: &App,
	pen: &mut Pen,
	area: Rect,
	rows: &[T],
	mut draw: impl FnMut(&mut Pen, &T, Rect),
) {
	let height = usize::from(area.height);
	let last = rows.len().saturating_sub(height);
	pen.extent = Some((last, height));
	// A resize can leave the position past the last; it shows the last.
	let at = app.box_scroll().min(last);
	for (y, row) in (area.y..area.bottom()).zip(rows.iter().skip(at)) {
		draw(pen, row, Rect::new(area.x, y, area.width, 1));
	}
	let track = Rect::new(area.right().saturating_add(1), area.y, 1, area.height);
	thumb(pen, track, (at, last), rows.len());
}

/// Sends the screen behind a box back: its text fades and its fills dim.
pub(super) fn step_back(buffer: &mut Buffer) {
	for cell in &mut buffer.content {
		cell.modifier = Modifier::empty();
		if cell.bg == BLUE {
			cell.bg = DIM_BLUE;
			cell.fg = FAINT;
		} else if cell.bg == CREAM {
			cell.bg = FAINT;
			cell.fg = INK;
		} else {
			cell.bg = INK;
			cell.fg = FAINT;
		}
	}
}

/// A bordered box in the middle of the screen, with a title in its border.
fn frame(
	pen: &mut Pen,
	area: Rect,
	columns: u16,
	rows: u16,
	title: &str,
) -> Rect {
	let columns = columns.min(area.width.saturating_sub(2));
	let rows = rows.min(area.height.saturating_sub(2));
	let inside = Rect::new(
		(area.width - columns) / 2,
		(area.height - rows) / 2,
		columns,
		rows,
	);
	let (last_column, last_row) = (
		inside.right().saturating_sub(1),
		inside.bottom().saturating_sub(1),
	);
	pen.hits.push((inside, Target::Box));
	// The box starts from empty cells, so that nothing it covers shows
	// through: neither a character nor its weight.
	for y in inside.y..inside.bottom() {
		for x in inside.x..inside.right() {
			if let Some(cell) = pen.buffer.cell_mut((x, y)) {
				cell.reset();
			}
		}
	}
	pen.fill(inside, Style::new().fg(CREAM).bg(INK));
	pen.rule(inside.x, inside.y, inside.width, "─", text());
	pen.rule(inside.x, last_row, inside.width, "─", text());
	for y in inside.y..inside.bottom() {
		pen.text(inside.x, y, "│", text(), 1);
		pen.text(last_column, y, "│", text(), 1);
	}
	for (x, y, corner) in [
		(inside.x, inside.y, "┌"),
		(last_column, inside.y, "┐"),
		(inside.x, last_row, "└"),
		(last_column, last_row, "┘"),
	] {
		pen.text(x, y, corner, text(), 1);
	}
	pen.text(
		inside.x + 2,
		inside.y,
		&format!(" {title} "),
		strong(),
		inside.width.saturating_sub(4),
	);
	Rect::new(
		inside.x + 3,
		inside.y + 2,
		inside.width.saturating_sub(6),
		inside.height.saturating_sub(3),
	)
}

/// The open box.
pub(super) fn overlay_box(
	app: &App,
	overlay: &Overlay,
	pen: &mut Pen,
	area: Rect,
) {
	match overlay {
		Overlay::Keys => keys_box(app, pen, area),
		Overlay::Path(path) => whole_box(app, pen, area, "Source", path),
		Overlay::Name(name) => whole_box(app, pen, area, "Document", name),
		Overlay::Sources(at) => sources_box(app, *at, pen, area),
		Overlay::Log(said) => log_box(app, said.as_deref(), pen, area),
		Overlay::History(past, at) => history_box(past, *at, pen, area),
		Overlay::All(batch) => batch_box(app, batch, pen, area),
		Overlay::BatchProblems(summary) => {
			whole_box(app, pen, area, "Review batch", summary);
		}
		Overlay::NotRecorded(notice) => {
			whole_box(app, pen, area, "Review not recorded", notice);
		}
		Overlay::DocumentChanged(id, _) => document_changed_box(app, id, pen, area),
		Overlay::Picked(comparisons, unseen, reread) => {
			picked_box(app, comparisons, unseen, *reread, pen, area);
		}
		Overlay::Reviewer(name) => {
			let inside = frame(pen, area, 60, 8, "Reviewer");
			for (y, line) in (inside.y..).zip([
				"The name of each review recorded from now on.",
				"Git's configuration remembers it for this repository.",
			]) {
				pen.text(inside.x, y, line, dim(), inside.width);
			}
			// The end of a long name stays in sight, where it is typed, with a
			// cell after it for the cursor.
			let room = inside.width.saturating_sub(1);
			let end =
				pen.text(inside.x, inside.y + 2, &fit_end(name, room), strong(), room);
			pen.text(end, inside.y + 2, "█", text(), 1);
			pen.keys(
				inside.x,
				inside.y + 4,
				&[("Enter", "keep and remember"), ("Esc", "cancel")],
			);
		}
		Overlay::Contexts(at) => {
			let contexts = app.contexts();
			let inside =
				frame(pen, area, 60, count(contexts.len().min(12)) + 6, "Context");
			// Twelve rows at most, scrolled so that the cursor stays in them.
			let first = at.saturating_sub(11);
			for (y, (index, context)) in
				(inside.y..).zip(contexts.iter().enumerate().skip(first).take(12))
			{
				let row = Rect::new(inside.x, y, inside.width, 1);
				let on = index == *at;
				let over = pen.hit(row, Target::Context(index));
				if on {
					pen.fill(row, selected());
				} else if over {
					pen.fill(row, hovered());
				}
				let room = inside.width.saturating_sub(1);
				pen.text(
					inside.x + 1,
					y,
					&fit(context, room),
					if on { selected() } else { text() },
					room,
				);
			}
			pen.keys(
				inside.x,
				inside.bottom() - 1,
				&[("Enter", "evaluate under it"), ("Esc", "cancel")],
			);
		}
		Overlay::Projects => {
			// Every project, a path too long for its row wrapped onto the next.
			let rows: Vec<String> = app
				.session
				.state
				.projects
				.iter()
				.flat_map(|project| wrap(&app.workspace().display_path(project), 53))
				.collect();
			let height = count(rows.len()).saturating_add(6);
			let inside = frame(pen, area, 60, height, "Projects");
			let list = Rect::new(
				inside.x + 1,
				inside.y,
				inside.width.saturating_sub(1),
				inside.height.saturating_sub(3),
			);
			scrolled(app, pen, list, &rows, |pen, project, row| {
				pen.text(row.x, row.y, project, text(), row.width);
			});
			pen.keys(inside.x, inside.bottom() - 1, &[("Esc", "close")]);
		}
	}
}

/// The confirmation for recording an answer after the document was edited.
fn document_changed_box(app: &App, id: &Id, pen: &mut Pen, area: Rect) {
	let inside = frame(pen, area, 66, 8, "Document changed");
	let name = fit_path(&id.display(app.workspace()), inside.width);
	pen.text(inside.x, inside.y, &name, strong(), inside.width);
	pen.text(
		inside.x,
		inside.y + 1,
		"The document changed after it was shown.",
		text(),
		inside.width,
	);
	pen.text(
		inside.x,
		inside.y + 2,
		"Record the answer anyway?",
		strong(),
		inside.width,
	);
	pen.keys(
		inside.x,
		inside.bottom() - 1,
		&[("y", "record anyway"), ("Esc", "go back")],
	);
}

/// The confirmation before recording the explicitly picked documents.
fn picked_box(
	app: &App,
	comparisons: &[(Id, Comparison)],
	unseen: &BTreeSet<Id>,
	reread: bool,
	pen: &mut Pen,
	area: Rect,
) {
	let ask = format!(
		"Record the {}, including {} you have not seen?",
		crate::describe::count(
			comparisons.len(),
			"picked document",
			"picked documents"
		),
		unseen.len()
	);
	let title = if reread {
		"Record the picked, each reread in full"
	} else {
		"Record the picked"
	};
	let keys = [("y", "record them all"), ("n", "go back, the default")];
	let listed: Vec<_> = comparisons
		.iter()
		.map(|(id, _)| (id, unseen.contains(id)))
		.collect();
	all_box(app, &listed, (title, &ask), None, &keys, pen, area);
}

/// The confirmation of `a`: the due documents, recorded by `y`, and those
/// not due yet, which `i` includes.
fn batch_box(app: &App, batch: &Batch, pen: &mut Pen, area: Rect) {
	let documents =
		|count| crate::describe::count(count, "document", "documents");
	let with = batch.with_rereads;
	let ((due, unseen), (later, unseen_later)) =
		(batch.counts(false, with), batch.counts(true, with));
	let ask = if due > 0 {
		format!(
			"Record the {} that {} due, including {unseen} you have not seen?",
			documents(due),
			if due == 1 { "is" } else { "are" }
		)
	} else if later > 0 {
		format!(
			"Nothing else is due. Record the {} not due yet anyway, including \
			 {unseen_later} you have not seen?",
			documents(later)
		)
	} else {
		"Every document left can only be recorded as reread.".to_owned()
	};
	// The documents recorded only by a reread are named, and included only
	// when the reviewer says so.
	let note = (!batch.rereads.is_empty()).then(|| {
		let named = batch.rereads_named(true);
		if with {
			format!("Recorded as reread, each read whole: {named}.")
		} else {
			format!("Left out, as they can only be recorded as reread: {named}.")
		}
	});
	let listed: Vec<_> = batch
		.due
		.iter()
		.chain(&batch.later)
		.map(|(id, _)| (id, batch.unseen_documents.contains(id)))
		.collect();
	let mut keys = Vec::new();
	if due > 0 {
		keys.push(("y", "record the due ones"));
	}
	if later > 0 {
		keys.push(("i", "include those not due yet"));
	}
	if !batch.rereads.is_empty() {
		keys.push(("r", if with { "no rereads" } else { "rereads too" }));
	}
	keys.push(("n", "go back, the default"));
	let rereads = Rereads {
		marked: &batch.rereads,
		included: with,
		note: note.as_deref(),
	};
	all_box(
		app,
		&listed,
		("Record all remaining", &ask),
		Some(&rereads),
		&keys,
		pen,
		area,
	);
}

/// The documents of a confirmation that can only be recorded by a reread:
/// each is marked in the list, and a note under the question names them.
struct Rereads<'a> {
	/// The documents, and why each is recorded by a reread.
	marked: &'a BTreeMap<Id, BulkReread>,
	/// Whether the reviewer included them.
	included: bool,
	/// The note that names them, if any.
	note: Option<&'a str>,
}

/// A box with a path or a name whole, wrapped where a row had to cut it,
/// and scrolled when its rows do not all fit above its keys.
fn whole_box(app: &App, pen: &mut Pen, area: Rect, title: &str, whole: &str) {
	let lines: Vec<_> = whole.lines().flat_map(|line| wrap(line, 66)).collect();
	let rows = count(lines.len()).saturating_add(6);
	let inside = frame(pen, area, 72, rows, title);
	let list = Rect::new(
		inside.x,
		inside.y,
		inside.width,
		inside.height.saturating_sub(3),
	);
	scrolled(app, pen, list, &lines, |pen, line, row| {
		pen.text(row.x, row.y, line, text(), row.width);
	});
	pen.keys(inside.x, inside.bottom() - 1, &[("Esc", "close")]);
}

/// The box that lists every source of the document on display, changed or
/// not: each file with what became of it, hung under its pattern when it
/// has one, and when it came to differ or was last reviewed.
fn sources_box(app: &App, at: usize, pen: &mut Pen, area: Rect) {
	let Some(shown) = &app.shown else {
		return;
	};
	let rows = app.every_source();
	let inside = frame(
		pen,
		area,
		140,
		(count(rows.len()) + 7).min(area.height.saturating_sub(2)),
		"Sources",
	);
	let head = format!(
		"{} of {}: {} changed",
		crate::describe::count(shown.total(), "file", "files"),
		shown.name,
		shown.files().len()
	);
	// The list leaves a row for the keys, and keeps its cursor in the middle
	// of the rows in sight where it can.
	let room = usize::from(inside.height.saturating_sub(4));
	let first = at
		.saturating_sub(room / 2)
		.min(rows.len().saturating_sub(room));
	let mut head_width = inside.width;
	if rows.len() > room {
		// Where the rows in sight stand among all of them.
		let place = format!(
			"rows {} to {} of {}",
			first + 1,
			(first + room).min(rows.len()),
			rows.len()
		);
		head_width = head_width.saturating_sub(width(&place) + 2);
		pen.right(inside.right(), inside.y, &place, dim());
	}
	pen.text(
		inside.x,
		inside.y,
		&fit(&head, head_width),
		dim(),
		head_width,
	);
	// The detail of a file takes the room its longest one needs, up to that
	// of a clock's start with the longest name of a zone. A narrower box drops
	// it: the paths come first.
	let detail = rows
		.iter()
		.filter_map(|row| match row {
			Listed::File { detail, .. } => Some(width(detail)),
			Listed::Pattern { .. } => None,
		})
		.max()
		.filter(|_| inside.width >= 90)
		.map_or(0, |longest| longest.min(44));
	for (y, (index, row)) in
		(inside.y + 2..).zip(rows.iter().enumerate().skip(first).take(room))
	{
		let line = Rect::new(inside.x, y, inside.width, 1);
		let over = pen.hit(line, Target::Listed(index));
		if index == at {
			pen.fill(line, selected());
		} else if over {
			pen.fill(line, hovered());
		}
		listed_row(shown, row, (index == at, detail), pen, line);
	}
	pen.keys(
		inside.x,
		inside.bottom() - 1,
		&[("Enter", "go to a changed file"), ("Esc", "close")],
	);
}

/// A row of the box that lists every source, within `line`: a pattern with
/// its count of files and its last review, or a file with what became of it
/// and when. `on` says whether the cursor is on the row, and `detail` how
/// many columns the last of these takes.
fn listed_row(
	shown: &Shown,
	row: &Listed,
	(on, detail): (bool, u16),
	pen: &mut Pen,
	line: Rect,
) {
	let plain = |style: Style| if on { selected() } else { style };
	let y = line.y;
	let mut x = line.x + 1;
	let end = line.right().saturating_sub(1);
	let (name, joint, kept, changed, said) = match row {
		Listed::Pattern { name, detail } => {
			// A pattern's own row: its spelling, then the rest of the row.
			let own = width(name).min(line.width / 2);
			pen.text(x, y, &fit(name, own), plain(strong()), own);
			let rest = end.saturating_sub(x + own + 2);
			pen.text(x + own + 2, y, &fit(detail, rest), plain(dim()), rest);
			return;
		}
		Listed::File {
			name,
			joint,
			kept,
			changed,
			detail,
		} => (name, *joint, *kept, *changed, detail),
	};

	if let Some(joint) = joint {
		pen.text(x, y, joint, plain(dim()), 1);
		x += 2;
	}
	let state = end.saturating_sub(17 + if detail == 0 { 0 } else { detail + 1 });
	let room = state.saturating_sub(x + 1);
	let quiet = kept == Kept::Unchanged;
	pen.text(
		x,
		y,
		&fit_path(name, room),
		plain(if quiet { dim() } else { text() }),
		room,
	);
	let (word, color) = match kept {
		Kept::Unchanged => ("unchanged", DIM),
		Kept::Changed => ("changed", CREAM),
		Kept::New => ("new", ADDED.0),
		Kept::Removed => ("removed", REMOVED.0),
	};
	let mut after = pen.text(state, y, word, plain(Style::new().fg(color)), 17);
	let counts = changed
		.and_then(|file| shown.files().get(file))
		.and_then(|file| file.entry.counts);
	if let Some((added, removed)) = counts {
		after = pen.text(
			after + 1,
			y,
			&format!("+{added}"),
			plain(Style::new().fg(ADDED.0)),
			u16::MAX,
		);
		pen.text(
			after + 1,
			y,
			&format!("-{removed}"),
			plain(Style::new().fg(REMOVED.0)),
			u16::MAX,
		);
	}
	if detail > 0 {
		pen.text(
			end.saturating_sub(detail),
			y,
			&fit(said, detail),
			plain(dim()),
			detail,
		);
	}
}

/// The box with the answers recorded in this session that still stand,
/// newest first, scrolled when they do not all fit above its keys. The
/// newest carries the mark of a selected row: it is the one that `u` takes
/// back.
fn log_box(app: &App, said: Option<&str>, pen: &mut Pen, area: Rect) {
	let answers = app.log();
	let inside = frame(
		pen,
		area,
		96,
		count(answers.len()).saturating_add(7),
		"This session",
	);
	let head = said.map_or_else(
		|| {
			format!(
				"{} recorded in this session.",
				crate::describe::count(answers.len(), "answer", "answers")
			)
		},
		str::to_owned,
	);
	pen.text(
		inside.x,
		inside.y,
		&fit(&head, inside.width),
		if said.is_some() { text() } else { dim() },
		inside.width,
	);
	// Only the list scrolls: the head above it and the keys below it stay
	// in place.
	let list = Rect::new(
		inside.x,
		inside.y + 2,
		inside.width,
		inside.height.saturating_sub(4),
	);
	let rows: Vec<_> = answers.iter().enumerate().collect();
	let times = answers.iter().map(|(at, _)| width(at)).max().unwrap_or(0);
	scrolled(app, pen, list, &rows, |pen, (index, (at, label)), line| {
		let style = if *index == 0 {
			pen.fill(line, selected());
			selected()
		} else {
			dim()
		};
		pen.text(line.x + 1, line.y, at, style, times);
		let room = line.width.saturating_sub(times + 4);
		pen.text(line.x + times + 3, line.y, &fit(label, room), style, room);
	});
	pen.keys(
		inside.x,
		inside.bottom() - 1,
		&[("u", "take back the newest"), ("Esc", "close")],
	);
}

/// The box with the commits that changed a source since its review: what
/// is not committed yet first, then each commit with its date, its author
/// and the first line of its message.
fn history_box(past: &Past, at: usize, pen: &mut Pen, area: Rect) {
	let total = past.rows();
	let inside = frame(
		pen,
		area,
		124,
		(count(total.max(1)) + 8).min(area.height.saturating_sub(2)),
		"History",
	);
	// The list leaves two rows to the head and one to the keys.
	let room = usize::from(inside.height.saturating_sub(5));
	let first = at.min(total.saturating_sub(room));
	let mut path_width = inside.width;
	if total > room {
		let place = format!(
			"rows {} to {} of {total}",
			first + 1,
			(first + room).min(total)
		);
		path_width = path_width.saturating_sub(width(&place) + 2);
		pen.right(inside.right(), inside.y, &place, dim());
	}
	pen.text(
		inside.x,
		inside.y,
		&fit_path(&past.path, path_width),
		strong(),
		path_width,
	);
	pen.text(
		inside.x,
		inside.y + 1,
		&fit(&past.head, inside.width),
		dim(),
		inside.width,
	);
	let dates: Vec<String> = past
		.commits
		.iter()
		.map(|commit| {
			commit.committed.map_or_else(
				|| "unknown date".to_owned(),
				|at| past.zone.display_date_at(at),
			)
		})
		.collect();
	let mut rows: Vec<[&str; 4]> = Vec::new();
	if past.uncommitted {
		rows.push(["·", "", "", "Not committed: changes in the working tree"]);
	}
	for (commit, date) in past.commits.iter().zip(&dates) {
		rows.push([
			commit.id.get(..7).unwrap_or(&commit.id),
			date,
			&commit.author,
			&commit.subject,
		]);
	}
	if past.more {
		rows.push(["", "", "", "Earlier commits are not listed."]);
	}
	if rows.is_empty() {
		rows.push(["", "", "", "Nothing to list."]);
	}
	// Every date names its zone, and the author and the message come after the
	// longest one.
	let date_width = dates.iter().map(|date| width(date)).max().unwrap_or(0);
	let author_at = 12 + date_width;
	let subject_at = author_at + 20;
	let subject = inside.width.saturating_sub(subject_at);
	for (y, [id, date, author, text_of]) in
		(inside.y + 3..).zip(rows.iter().skip(first).take(room))
	{
		pen.text(inside.x + 1, y, id, dim(), 7);
		if date.is_empty() {
			// A row that is not a commit is a sentence across the columns.
			let whole = inside.width.saturating_sub(10);
			pen.text(inside.x + 10, y, &fit(text_of, whole), text(), whole);
			continue;
		}
		pen.text(inside.x + 10, y, date, dim(), date_width);
		pen.text(inside.x + author_at, y, &fit(author, 18), dim(), 18);
		pen.text(
			inside.x + subject_at,
			y,
			&fit(text_of, subject),
			text(),
			subject,
		);
	}
	let keys: &[(&str, &str)] = if total > room {
		&[("↑ ↓", "scroll"), ("Esc", "close")]
	} else {
		&[("Esc", "close")]
	};
	pen.keys(inside.x, inside.bottom() - 1, keys);
}

/// A count of rows, as a coordinate.
fn count(rows: usize) -> u16 {
	u16::try_from(rows).unwrap_or(u16::MAX)
}

/// The list of keys. On a screen too short for it, the list scrolls above
/// the keys that scroll and close it.
fn keys_box(app: &App, pen: &mut Pen, area: Rect) {
	// Each key says what it acts on, because it acts only on that.
	let keys = [
		(
			"↑ ↓ Tab",
			"Move in the list that has the focus; Shift+Tab moves back",
		),
		("→ Enter", "On a document: go to its changed files"),
		("← Esc", "On a source or the name: return to the documents"),
		("Enter", "On a source or the name: show it whole"),
		(
			"Space",
			"On a document or a source: pick it; Shift+↑↓ a range",
		),
		("y", "On a document: answer yes, it is still accurate"),
		(
			"r",
			"On a document: answer yes, and that all of it was reread",
		),
		("Enter", "Record a held answer; Esc withdraws it"),
		("e", "On a document: edit it in your editor"),
		("s", "On a document: list every source, changed or not"),
		("h", "On a source: list the commits that changed it"),
		("a", "Answer yes to every document, after a confirmation"),
		("u", "List this session's answers; u there takes one back"),
		("v", "Swap the pane between the changes and the document"),
		(
			"PgUp PgDn",
			"Scroll the pane by a page; the wheel by three rows",
		),
		(
			"o",
			"Open or close the others; Enter or Space on their label",
		),
		("↑", "From the first document, enter the header"),
		("Click", "Like the key; a drag over rows picks that range"),
		("q", "Quit; reviews already recorded stay"),
	];
	let source_keys = [
		("[ ]", "Previous or next distinct change in the queue"),
		("n", "Next document comparing the same versions (•)"),
	];
	let extra = if app.session.by_source {
		&source_keys[..]
	} else {
		&[]
	};
	let rows: Vec<_> = extra.iter().copied().chain(keys).collect();
	let inside = frame(pen, area, 78, count(rows.len()) + 4, "Keys");

	let fits = rows.len() <= usize::from(inside.height);
	let below = if fits { 0 } else { 2 };
	let list = Rect::new(
		inside.x,
		inside.y,
		inside.width,
		inside.height.saturating_sub(below),
	);
	scrolled(app, pen, list, &rows, |pen, (key, action), row| {
		pen.text(row.x, row.y, key, strong(), 10);
		pen.text(
			row.x + 11,
			row.y,
			action,
			text(),
			row.width.saturating_sub(11),
		);
	});

	if !fits {
		pen.keys(
			inside.x,
			inside.bottom() - 1,
			&[("↑ ↓", "scroll"), ("Esc", "close")],
		);
	}
}

/// The confirmation before several documents are recorded: each one with
/// its outcome, and whether its comparison has been seen, in the order they
/// are recorded. The list scrolls when they do not all fit; the question,
/// the note and the keys take the rows they need, so that they are whole.
fn all_box(
	app: &App,
	comparisons: &[(&Id, bool)],
	(title, ask): (&str, &str),
	rereads: Option<&Rereads<'_>>,
	keys: &[(&str, &str)],
	pen: &mut Pen,
	area: Rect,
) {
	// The cells a row of this box has between its borders.
	let columns = 70;
	let ask = wrap_words(ask, columns);
	// Without a note, a blank row parts the question from the list.
	let note = rereads
		.and_then(|rereads| rereads.note)
		.map_or_else(|| vec![String::new()], |note| wrap_words(note, columns));
	let keys = key_rows(keys, columns);
	let above = count(ask.len() + note.len());
	let below = count(keys.len() + 1).max(3);

	let rows = count(comparisons.len())
		.saturating_add(above)
		.saturating_add(below)
		.saturating_add(3);
	let inside = frame(pen, area, 76, rows, title);
	let sentences = ask
		.iter()
		.map(|row| (row, strong()))
		.chain(note.iter().map(|row| (row, dim())));
	for (y, (row, style)) in (inside.y..inside.bottom()).zip(sentences) {
		pen.text(inside.x, y, row, style, inside.width);
	}

	// Only the list scrolls: the question above it and the keys below it
	// stay in place.
	let list = Rect::new(
		inside.x,
		inside.y + above,
		inside.width,
		inside.height.saturating_sub(above + below),
	);
	scrolled(app, pen, list, comparisons, |pen, &(id, unseen), line| {
		let y = line.y;
		if let Some(document) = app.session.state.documents.get(id) {
			let label = Style::new()
				.fg(outcome_color(document.outcome()))
				.add_modifier(Modifier::BOLD);
			pen.text(
				line.x + 2,
				y,
				output::outcome_name(document.outcome()),
				label,
				4,
			);
		}
		let later = !app.session.is_due(id);
		pen.text(
			line.x + 8,
			y,
			&fit_path(&id.display(app.workspace()), line.width.saturating_sub(30)),
			text(),
			line.width.saturating_sub(8),
		);
		let end = pen.right(
			line.right(),
			y,
			if unseen { "not seen" } else { "seen" },
			if unseen {
				Style::new().fg(outcome_color(Outcome::Warn))
			} else {
				dim()
			},
		);
		let end = if later {
			pen.right(end.saturating_sub(2), y, NOT_DUE, not_due())
		} else {
			end
		};
		if let Some(rereads) = rereads
			&& rereads.marked.contains_key(id)
		{
			let (tag, style) = if rereads.included {
				("reread", strong())
			} else {
				("left out", dim())
			};
			pen.right(end.saturating_sub(2), y, tag, style);
		}
	});

	let first = inside.bottom().saturating_sub(count(keys.len()));
	for (y, row) in (first..).zip(&keys) {
		pen.keys(inside.x, y, row);
	}
}

/// The keys of a box in rows of at most `columns` cells, in their order:
/// one that does not fit after the others starts the next row.
fn key_rows<'k>(
	keys: &[(&'k str, &'k str)],
	columns: u16,
) -> Vec<Vec<(&'k str, &'k str)>> {
	let mut rows = Vec::new();
	let mut row = Vec::new();
	let mut used: u16 = 0;
	for (key, action) in keys {
		// The cap has a cell on each side of its key and one after it, and
		// four cells part a label from the next cap: see `Pen::keys`.
		let needs = width(key).saturating_add(3).saturating_add(width(action));
		if !row.is_empty() && used.saturating_add(needs) > columns {
			rows.push(std::mem::take(&mut row));
			used = 0;
		}
		row.push((*key, *action));
		used = used.saturating_add(needs).saturating_add(4);
	}
	rows.push(row);
	rows
}
