//! The question about what is selected, and the buttons below it.

use super::super::app::{App, Cursor, Focus, Pane, Shown};
use super::super::text::{width, wrap_words};
use super::{Pen, button, dim, strong, text};

/// One form of a key's label: its cap, its full label and its short one.
type Answer<'t> = (&'t str, &'t str, &'t str);

/// What is asked about the document on display or the picked rows: the
/// question in its long and its short form, and the keys that answer it.
fn asked(app: &App) -> (String, &'static str, &'static [Answer<'static>]) {
	// A review of picked sources says so in its question.
	let covered = if app.picks.sources.is_empty() {
		String::new()
	} else {
		format!(
			" for the {}",
			crate::describe::count(
				app.picks.sources.len(),
				"picked source",
				"picked sources"
			)
		)
	};
	match (&app.shown, app.held(), app.sidebar.cursor) {
		(_, _, Cursor::Header(_)) => (
			"The session's settings.".to_owned(),
			"Settings.",
			&[
				("Enter", "change", "change"),
				("← →", "move", "move"),
				("↓", "back to the documents", "back"),
			],
		),
		(_, _, Cursor::Others) => (
			"The documents that need no review now.".to_owned(),
			"The other documents.",
			&[("Enter", "open or close the list", "open or close")],
		),
		(_, _, _) if !app.picks.documents.is_empty() => (
			format!(
				"Are the {} still accurate?",
				crate::describe::count(
					app.picks.documents.len(),
					"picked document",
					"picked documents"
				)
			),
			"The picked: still accurate?",
			&[
				("y", "yes", "yes"),
				("r", "yes, and I reread all of each", "yes, reread"),
				("Esc", "let go of them", "let go"),
			],
		),
		(Some(shown), Some(reread), _) => (
			format!(
				"Record that {} is still accurate{covered}{}?",
				shown.name,
				if reread { ", reread in full" } else { "" }
			),
			if reread {
				"Record it, reread in full?"
			} else {
				"Record it?"
			},
			&[("Enter", "record", "record"), ("Esc", "cancel", "cancel")],
		),
		(Some(shown), None, _) if !app.picks.sources.is_empty() => (
			format!("Is {} still accurate{covered}?", shown.name),
			"Accurate for the picked?",
			&[
				("y", "yes", "yes"),
				("r", "yes, and I reread all of it", "yes, reread"),
				("Esc", "let go of them", "let go"),
			],
		),
		(Some(shown), None, _) if shown.pending() => (
			format!("Is {} still accurate?", shown.name),
			"Still accurate?",
			&[
				("y", "yes", "yes"),
				("r", "yes, and I reread all of it", "yes, reread"),
				("e", "edit it", "edit"),
				("a", "yes to all", "yes to all"),
			],
		),
		(Some(shown), None, _) if !shown.is_sealed() => (
			"Nothing changed since the last review.".to_owned(),
			"Nothing changed.",
			&[("r", "record a reread", "reread"), ("e", "edit it", "edit")],
		),
		(Some(_), None, _) => (
			"A sealed record: there is nothing to answer.".to_owned(),
			"A sealed record.",
			&[],
		),
		(None, _, _) => {
			let message = super::empty_message(app);
			(message.to_owned(), message, &[("q", "close", "close")])
		}
	}
}

/// The notice in rows that fit a screen `columns` wide, broken between its
/// words, with each of its lines on a row of its own; none without a notice.
/// Of one that takes more than `most` rows, the start and the end stay,
/// since they say what was done and what came of it, around an ellipsis.
pub(super) fn notice_rows(app: &App, columns: u16, most: u16) -> Vec<String> {
	// The row keeps two cells of the rule and a space on each side.
	let room = columns.saturating_sub(6);
	let mut rows: Vec<String> = app
		.notice
		.iter()
		.flat_map(|notice| notice.lines())
		.map(str::trim_end)
		.filter(|line| !line.is_empty())
		.flat_map(|line| wrap_words(line, room))
		.collect();

	let most = usize::from(most.max(1));
	if rows.len() > most {
		let start = most / 2;
		let end = rows.len() - (most - start - 1);
		rows.splice(start..end, ["…".to_owned()]);
	}
	rows
}

/// Writes the notice from row `y`. Its first row sits in the rule above the
/// question and the others below it, so that the question, its keys and the
/// buttons stay in place, in reach of the mouse.
pub(super) fn notice(rows: &[String], pen: &mut Pen, y: u16, columns: u16) {
	for (y, row) in (y..).zip(rows) {
		pen.text(2, y, &format!(" {row} "), text(), columns.saturating_sub(4));
	}
}

/// The question about the document on display, with its keys, and below it
/// the buttons. A narrow screen gets the short form of the question, then of
/// the labels.
pub(super) fn question(app: &App, pen: &mut Pen, y: u16, columns: u16) {
	let (long, short, keys) = asked(app);
	let needs = |sentence: &str, brief: bool| {
		keys
			.iter()
			.fold(1 + width(sentence), |total, (key, label, short)| {
				total + 7 + width(key) + width(if brief { short } else { label })
			})
	};
	let (sentence, brief) = if needs(&long, false) < columns {
		(long.as_str(), false)
	} else if needs(short, false) < columns {
		(short, false)
	} else {
		(short, true)
	};
	let labels: Vec<(&str, &str)> = keys
		.iter()
		.map(|(key, label, short)| (*key, if brief { *short } else { *label }))
		.collect();
	let x = pen.text(1, y, sentence, strong(), columns.saturating_sub(2)) + 4;
	pen.keys(x, y, &labels);
	buttons(app, pen, y + 1, columns);
}

/// The buttons of the last row: one for each action that has no row or cap
/// of its own, so that the mouse reaches every action. Only the actions
/// that apply to what is selected are there: a history is that of a source,
/// the list of sources that of a document. Scrolling has no button, because
/// the wheel does it.
fn buttons(app: &App, pen: &mut Pen, y: u16, columns: u16) {
	const GAP: u16 = 2;
	let on_document =
		matches!(app.sidebar.cursor, Cursor::Open(_) | Cursor::Other(_));
	let shown = app.shown.as_deref();
	let on_source = on_document && app.focus() == Focus::Sources;
	// A sealed record takes no answer, so it is not picked either.
	let on_live_row = on_document
		&& app.focus() == Focus::Sidebar
		&& shown.is_some_and(|shown| !shown.is_sealed());
	// What Enter does where the selection is. The question's own caps say
	// it for a held answer, the header and the label of the others.
	let enter = match (app.held(), app.focus()) {
		_ if !on_document => None,
		(Some(_), _) => None,
		(None, Focus::Sources) => Some("whole path"),
		(None, Focus::Title) => Some("whole name"),
		(None, Focus::Sidebar) => {
			let files = shown.map_or(0, |shown| shown.files().len());
			Some(if files > 0 { "its files" } else { "its name" })
		}
	};
	let row = |swap: &'static str| {
		let mut row = vec![("?", "keys"), ("q", "quit"), ("u", "undo")];
		if shown.is_some() {
			row.push(("v", swap));
		}
		if on_document && shown.is_some_and(Shown::has_sources) {
			row.push(("s", "sources"));
		}
		if on_live_row || on_source {
			row.push(("Space", "pick"));
		}
		if on_source {
			row.push(("h", "history"));
		}
		row.extend(enter.map(|shows| ("Enter", shows)));
		row.push(("o", "others"));
		row
	};
	let needs = |buttons: &[(&str, &str)]| {
		buttons
			.iter()
			.fold(1, |total: u16, (key, action)| {
				total
					.saturating_add(width(key) + 3 + width(action))
					.saturating_add(GAP)
			})
			.saturating_sub(GAP)
	};
	// The pane's swap names where it leads, unless that costs a button.
	let long = row(match app.pane() {
		Pane::Changes => "document",
		Pane::Document => "changes",
	});
	let buttons = if needs(&long) > columns {
		row("view")
	} else {
		long
	};
	pen.caps(1, y, &buttons, (button(), dim()), GAP, columns);
}
