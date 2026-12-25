//! Text measured in the cells of the grid: cut to fit, or wrapped.

use ratatui::buffer::CellWidth as _;
use ratatui::style::Style;
use ratatui::text::Span;

/// The graphemes of `text`, each with the cells the grid gives it. A wide
/// character takes two cells, and a combining mark belongs to the grapheme
/// of the character before it. A control character is a grapheme of its
/// own that takes no cell, because the grid leaves it out.
fn graphemes(text: &str) -> Vec<(&str, u16)> {
	let mut graphemes = Vec::new();
	let mut rest = text;
	while !rest.is_empty() {
		let plain = rest.find(char::is_control).unwrap_or(rest.len());
		let (run, after) = rest.split_at(plain);
		// The grid splits text into the same graphemes; there is no control
		// character in the run for it to leave out.
		let mut start = 0;
		for grapheme in Span::raw(run).styled_graphemes(Style::new()) {
			let end = start + grapheme.symbol.len();
			if let Some(symbol) = run.get(start..end) {
				graphemes.push((symbol, symbol.cell_width()));
			}
			start = end;
		}
		let control = after.chars().next().map_or(0, char::len_utf8);
		let (control, next) = after.split_at(control);
		if !control.is_empty() {
			graphemes.push((control, 0));
		}
		rest = next;
	}
	graphemes
}

/// The cells `text` takes.
pub(super) fn width(text: &str) -> u16 {
	graphemes(text)
		.iter()
		.fold(0, |total, (_, cells)| total.saturating_add(*cells))
}

/// The longest start of `text` that fits in `columns` cells.
fn head(text: &str, columns: u16) -> String {
	let mut head = String::new();
	let mut used: u16 = 0;
	for (symbol, cells) in graphemes(text) {
		used = used.saturating_add(cells);
		if used > columns {
			break;
		}
		head.push_str(symbol);
	}
	head
}

/// `text` cut to `columns`, with an ellipsis when something was cut.
pub(super) fn fit(text: &str, columns: u16) -> String {
	if width(text) <= columns {
		return text.to_owned();
	}
	if columns == 0 {
		return String::new();
	}
	let mut cut = head(text, columns - 1);
	cut.push('…');
	cut
}

/// `text` cut to `columns` at its start, so that its end stays, with an
/// ellipsis when something was cut.
pub(super) fn fit_end(text: &str, columns: u16) -> String {
	if width(text) <= columns {
		return text.to_owned();
	}
	if columns == 0 {
		return String::new();
	}
	let mut used: u16 = 1;
	let mut end: Vec<&str> = graphemes(text)
		.into_iter()
		.rev()
		.take_while(|(_, cells)| {
			used = used.saturating_add(*cells);
			used <= columns
		})
		.map(|(symbol, _)| symbol)
		.collect();
	end.push("…");
	end.reverse();
	end.concat()
}

/// A path cut to `columns` in its middle, so that the file's name stays.
pub(super) fn fit_path(path: &str, columns: u16) -> String {
	if width(path) <= columns {
		return path.to_owned();
	}
	let Some((directory, file)) = path.rsplit_once('/') else {
		return fit(path, columns);
	};
	let room = columns.saturating_sub(width(file).saturating_add(2));
	if room < 3 {
		return fit(path, columns);
	}
	format!("{}…/{file}", head(directory, room))
}

/// `text` in rows of at most `columns` cells. Each grapheme lands in
/// exactly one row: a wide character that does not fit moves whole to the
/// next row, and one that takes no cell stays with the one before it.
pub(super) fn wrap(text: &str, columns: u16) -> Vec<String> {
	let mut rows = Vec::new();
	let mut row = String::new();
	let mut used: u16 = 0;
	for (symbol, cells) in graphemes(text) {
		if cells > 0 && used > 0 && used.saturating_add(cells) > columns {
			rows.push(std::mem::take(&mut row));
			used = 0;
		}
		row.push_str(symbol);
		used = used.saturating_add(cells);
	}
	rows.push(row);
	rows
}

/// A sentence in rows of at most `columns` cells, broken between its words.
/// A word longer than a row is broken within it, as `wrap` does.
pub(super) fn wrap_words(text: &str, columns: u16) -> Vec<String> {
	let mut rows = Vec::new();
	let mut row = String::new();
	for word in text.split(' ') {
		let joined = width(&row).saturating_add(1).saturating_add(width(word));
		if !row.is_empty() && joined <= columns {
			row.push(' ');
			row.push_str(word);
			continue;
		}

		if !row.is_empty() {
			rows.push(std::mem::take(&mut row));
		}
		let mut parts = wrap(word, columns);
		row = parts.pop().unwrap_or_default();
		rows.append(&mut parts);
	}
	rows.push(row);
	rows
}
