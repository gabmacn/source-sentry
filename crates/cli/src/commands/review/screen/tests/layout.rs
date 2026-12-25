//! How the panes lay text out: wrapping by the cells a character takes,
//! scrolling through every wrapped row, and headings that stay within their
//! pane at any size.

use std::rc::Rc;

use super::super::app::{App, Area, Key, Pane, Target, pane_rows};
use super::super::{geometry, text};
use super::{Repo, drawn, fixture, json, press, show, shows};

/// Forty-eight different ideographs, each two cells wide.
fn ideographs() -> String {
	('\u{4e00}'..).take(48).collect()
}

/// A row keeps to its cells: a wide character that does not fit moves whole
/// to the next row, a combining mark stays with the letter before it, and
/// every character lands in exactly one row.
#[test]
fn rows_wrap_by_the_cells_each_character_takes() {
	let wide = ideographs();
	let rows = text::wrap(&wide, 9);
	assert!(rows.iter().all(|row| row.chars().count() == 4), "{rows:?}");
	assert_eq!(rows.concat(), wide);
	let combined = "e\u{301}e\u{301}e\u{301}";
	assert_eq!(text::wrap(combined, 2), ["e\u{301}e\u{301}", "e\u{301}"]);
	assert_eq!(text::wrap("ab\u{200b}cd", 2), ["ab\u{200b}", "cd"]);
	assert_eq!(text::wrap("", 5), [""]);
}

/// Text cut at its start keeps its end within the cells it is given: a wide
/// character is kept or cut whole, and a combining mark stays with its
/// letter.
#[test]
fn text_cut_at_its_start_keeps_its_end() {
	assert_eq!(text::fit_end("abcdef", 6), "abcdef");
	assert_eq!(text::fit_end("abcdef", 5), "…cdef");
	assert_eq!(text::fit_end("名字名字", 5), "…名字");
	assert_eq!(text::fit_end("名字名字", 6), "…名字");
	assert_eq!(text::fit_end("abe\u{301}f", 3), "…e\u{301}f");
	assert_eq!(text::fit_end("ab", 1), "…");
	assert_eq!(text::fit_end("ab", 0), "");
}

/// A sentence breaks between its words, measured in the cells they take,
/// and a word longer than a row breaks within itself.
#[test]
fn sentences_wrap_between_their_words() {
	assert_eq!(text::wrap_words("one two three", 7), ["one two", "three"]);
	assert_eq!(
		text::wrap_words("one two three", 6),
		["one", "two", "three"]
	);
	assert_eq!(text::wrap_words("a 名字 b", 6), ["a 名字", "b"]);
	assert_eq!(text::wrap_words("a 名字 b", 5), ["a", "名字", "b"]);
	assert_eq!(
		text::wrap_words("to abcdefgh i", 5),
		["to", "abcde", "fgh i"]
	);
	assert_eq!(text::wrap_words("", 5), [""]);
}

/// A line of wide characters shows every one of them, in the changes and in
/// the document.
#[test]
fn wide_characters_wrap_whole_in_both_panes() {
	let repo = fixture();
	let line = ideographs();
	repo.write("docs/a.md", &format!("{line}\n"));
	repo.write("src/a.rs", &format!("{line}\n"));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	for pane in ["changes", "document"] {
		let screen = drawn(&mut app, 80, 20).join("\n");
		let missing: String = line
			.chars()
			.filter(|wide| !screen.contains(*wide))
			.collect();
		assert!(missing.is_empty(), "the {pane} lose {missing}:\n{screen}");
		press(&mut app, &[Key::Char('v')]);
	}
}

/// A line longer than the pane is tall scrolls row by row to its end: a page
/// at a time, by the wheel and back, in the changes and in the document. A
/// wider screen wraps it in fewer rows, and the position keeps within them.
#[test]
fn a_line_taller_than_the_pane_scrolls_to_its_last_row() {
	let repo = fixture();
	let long = format!("{}WRAPPED_TAIL", "x".repeat(1200));
	repo.write(
		"src/a.rs",
		&format!(
			"{long}
"
		),
	);
	repo.write(
		"docs/a.md",
		&format!(
			"{long}
"
		),
	);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	app.layout.page = 6;
	assert!(!shows(&drawn(&mut app, 80, 20), "WRAPPED_TAIL"));
	// At 80 columns, a change's text takes 38 cells of each row, so the line
	// alone takes 32 rows.
	let last = pane_rows(&app, Pane::Changes, 80) - 1;
	assert!(last >= 32, "{last}");
	press(&mut app, &[Key::PageDown]);
	assert_eq!(app.scroll.0, 6);
	press(&mut app, &[Key::PageDown; 10]);
	assert_eq!(app.scroll.0, last);
	assert!(shows(&drawn(&mut app, 80, 20), "WRAPPED_TAIL"));
	press(&mut app, &[Key::Wheel(false, Area::Pane)]);
	assert_eq!(app.scroll.0, last - 3);
	// At 120 columns the line takes 16 rows; the position drawn and the next
	// page start from the last of them.
	press(&mut app, &[Key::PageDown; 10]);
	let wider = pane_rows(&app, Pane::Changes, 120) - 1;
	assert!(wider < last, "{wider}");
	assert!(shows(&drawn(&mut app, 120, 30), "WRAPPED_TAIL"));
	press(&mut app, &[Key::PageUp]);
	assert_eq!(app.scroll.0, wider - 6);
	// The document's text takes 40 cells of each row at 80 columns: 31 rows.
	press(&mut app, &[Key::Char('v')]);
	assert!(!shows(&drawn(&mut app, 80, 20), "WRAPPED_TAIL"));
	press(&mut app, &[Key::PageDown; 10]);
	assert_eq!(app.scroll.1, 30);
	assert!(shows(&drawn(&mut app, 80, 20), "WRAPPED_TAIL"));
}

/// The cells of `row` from column `x`, as drawn.
fn from_column(row: &str, x: usize) -> String {
	row.chars().skip(x).collect()
}

/// The pane's heading keeps within the pane: facts too long for it are cut
/// with an ellipsis, after the outcome, and the sidebar beside it keeps its
/// divider and its count of documents.
#[test]
fn the_pane_heading_keeps_within_the_pane() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let screen = drawn(&mut app, 80, 20);
	assert_eq!(screen[2].chars().nth(28), Some('2'), "{}", screen[2]);
	assert_eq!(screen[2].chars().nth(30), Some('│'), "{}", screen[2]);
	let heading = from_column(&screen[2], 31);
	assert!(heading.starts_with(" warn  overdue"), "{heading}");
	assert!(heading.ends_with('…'), "{heading}");
	// Facts as wide as the screen are cut in the same way.
	Rc::make_mut(app.shown.as_mut().unwrap())
		.live_mut()
		.unwrap()
		.facts = "x".repeat(79);
	let screen = drawn(&mut app, 80, 20);
	assert_eq!(screen[2].chars().nth(30), Some('│'), "{}", screen[2]);
	let heading = from_column(&screen[2], 31);
	assert_eq!(heading, format!(" warn  {}…", "x".repeat(40)));
}

/// On the smallest screen a missed deadline in the pane's heading still names
/// its zone, in fewer words where they do not all fit.
#[test]
fn a_missed_deadline_names_its_zone_on_the_smallest_screen() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	for (facts, shown) in [
		(
			"overdue (missed review by 2026-11-03 CET)",
			"overdue (missed review by 2026-11-03 CET)",
		),
		(
			"overdue (missed review by 2026-10-03 CEST)",
			"overdue (missed 2026-10-03 CEST)",
		),
		(
			"reread-overdue (missed reread by 2026-10-03 CEST)",
			"reread-overdue (missed 2026-10-03 CEST)",
		),
		(
			"overdue (missed review by 2026-10-03 UTC+1345)",
			"overdue (missed 2026-10-03 UTC+1345)",
		),
	] {
		Rc::make_mut(app.shown.as_mut().unwrap())
			.live_mut()
			.unwrap()
			.facts = facts.to_owned();
		let screen = drawn(&mut app, 80, 20);
		let heading = from_column(&screen[2], 31);
		assert!(heading.ends_with(&format!("warn  {shown}")), "{heading}");
	}
}

/// The history of a source fits the smallest screen with the longest name
/// that a zone has: the head and every commit's date are whole.
#[test]
fn the_history_names_a_long_zone_whole_on_the_smallest_screen() {
	let repo =
		Repo::new(json!({"docs/a.md": {"sources": [{"path": "/src/a.rs"}]}}));
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ntime-zone: Pacific/Chatham\n",
	);
	repo.attest("docs/a.md");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Record the review"]);
	repo.write("src/a.rs", "second a\n");
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Change a"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right, Key::Char('h')]);

	let screen = drawn(&mut app, 80, 20).join("\n");
	for text in [
		"The commits since its review of 2026-10-02 23:45 UTC+1345.",
		"2026-10-01 UTC+1345  Test Reviewer       Change a",
	] {
		assert!(screen.contains(text), "{text}:\n{screen}");
	}
}

/// The whole screen draws at the smallest size it supports and just below
/// it, with long facts, a long path, no changes to show and a document of
/// wide characters, in both panes. At the smallest size the sidebar keeps
/// its divider on every row.
#[test]
fn the_screen_draws_at_its_smallest_size_and_below() {
	let path = format!("docs/{}/{}.md", "nested".repeat(12), "name".repeat(10));
	let repo = Repo::new(json!({
		path.as_str(): {"sources": [{"path": "/src/a.rs"}]},
	}));
	repo.write(&path, &format!("{}\n\n{}\n", ideographs(), ideographs()));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	let shown = Rc::make_mut(app.shown.as_mut().unwrap());
	shown.live_mut().unwrap().facts =
		format!("{}, {}", "y".repeat(60), "z".repeat(60));
	shown.compared_mut().unwrap().files.clear();
	let (columns, rows) = geometry::MINIMUM;
	for _ in ["changes", "document"] {
		for (width, height) in [
			(columns, rows),
			(columns - 1, rows),
			(columns, rows - 1),
			(columns - 1, rows - 1),
		] {
			let screen = drawn(&mut app, width, height);
			if (width, height) != geometry::MINIMUM {
				continue;
			}
			for row in &screen[2..usize::from(rows) - 3] {
				assert_eq!(row.chars().nth(30), Some('│'), "{}", screen.join("\n"));
			}
		}
		press(&mut app, &[Key::Char('v')]);
	}
}

/// The words of the notice on `screen`, which is `columns` wide, with one
/// space between them, and the first row it takes: the row of the rule. The
/// rows below it, down to the question, are its own.
fn noticed(screen: &[String], columns: usize) -> (String, usize) {
	let question = screen.len() - 2;
	let rule = (0..question)
		.rev()
		.find(|row| screen[*row].starts_with("──"))
		.expect("a rule above the question");
	let words: Vec<String> = screen[rule..question]
		.iter()
		.map(|row| {
			let row: String = row.chars().skip(3).take(columns - 6).collect();
			row.trim_end_matches(['─', '┴', ' ']).to_owned()
		})
		.collect();
	(words.join(" "), rule)
}

/// The refusal to take an answer back is whole on the smallest screen: its
/// end says that the answer stands.
#[test]
fn the_refusal_to_take_an_answer_back_is_whole() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Char('y'), Key::Enter]);
	repo.attest("docs/b.md");
	press(&mut app, &[Key::Char('u'), Key::Char('u')]);
	for (columns, rows) in [(80, 20), (120, 30)] {
		let screen = drawn(&mut app, columns, rows);
		let (said, _) = noticed(&screen, usize::from(columns));
		assert_eq!(
			said,
			"source-sentry.lock is no longer as that answer left it, so the answer was not taken back.",
			"{}",
			screen.join("\n")
		);
	}
}

/// A notice longer than a row takes more rows from the panes: the question,
/// its keys and the buttons stay where they are, and what the panes still
/// show is drawn, and takes clicks, above the notice. The selected file and
/// a row of its changes stay in sight.
#[test]
fn a_long_notice_takes_its_rows_from_the_panes() {
	let sources: Vec<_> = (0..7)
		.map(|index| json!({"path": format!("/src/{index}.rs")}))
		.collect();
	let mut entries = json!({"docs/a.md": {"sources": sources}});
	for index in 0..9 {
		entries[format!("docs/z{index}.md")] = json!({});
	}
	let repo = Repo::new(entries);
	for index in 0..7 {
		repo.write(&format!("src/{index}.rs"), "source\n");
	}
	repo.git(&["add", "--all"]);
	repo.git(&["commit", "--quiet", "-m", "Sources"]);
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	press(&mut app, &[Key::Right]);
	press(&mut app, &[Key::Down; 6]);
	assert_eq!(app.file, 6);

	let path = "a-long-directory/".repeat(6);
	let long = "a long directory/".repeat(26);
	for message in [
		"A source changed after it was shown; this review was not recorded. Showing the current changes again.".to_owned(),
		format!("Another program changed {path} while that answer was being written, so the answer was not taken back."),
		format!("Reviews are recorded as Somebody in this session; the name could not be remembered: {path} is locked."),
		format!("cannot read {long}: access is denied."),
	] {
		for (columns, rows) in [(80, 20), (120, 30)] {
			app.notice = None;
			let before = drawn(&mut app, columns, rows);
			app.notice = Some(message.clone());
			show(&mut app, columns, rows);
			let screen = drawn(&mut app, columns, rows);
			let whole = screen.join("\n");

			let (said, rule) = noticed(&screen, usize::from(columns));
			// A path longer than a row is broken within it.
			assert_eq!(said.replace(' ', ""), message.replace(' ', ""), "{whole}");
			let question = screen.len() - 2;
			assert_eq!(screen[question..], before[question..], "{whole}");
			assert_eq!(screen[..2], before[..2], "{whole}");
			for row in &screen[2..rule] {
				assert_eq!(row.chars().nth(30), Some('│'), "{whole}");
			}

			let mut selected = false;
			for (area, target) in &app.layout.hits {
				let y = usize::from(area.y);
				if let Target::Source(file) = target {
					assert!(screen[y].contains(&format!("src/{file}.rs")), "{whole}");
					selected |= *file == 6;
				}
				if matches!(target, Target::Source(_) | Target::Row(_)) {
					assert!(usize::from(area.bottom()) <= rule, "{target:?}\n{whole}");
				}
			}
			assert!(selected, "{whole}");
			assert!(
				screen[..rule].iter().any(|row| row.contains("from line 1")),
				"{whole}"
			);
		}
	}
}

/// A page is shorter by the rows that a long notice takes from the pane, so
/// that the next page starts within what was in sight or right after it.
#[test]
fn a_page_after_a_long_notice_jumps_over_no_row() {
	let repo = fixture();
	repo.write("src/a.rs", &"line\n".repeat(60));
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	app.layout.page = 6;
	app.notice = Some(["word"; 75].join(" "));
	let screen = drawn(&mut app, 80, 20);
	let (_, rule) = noticed(&screen, 80);
	assert_eq!(rule, 13, "{}", screen.join("\n"));
	// The rule below the files, then the changes.
	let top = (0..rule)
		.rev()
		.find(|row| screen[*row].contains("│ ───"))
		.expect("a rule below the files");
	let in_sight = rule - top - 1;
	press(&mut app, &[Key::PageDown]);
	assert!(app.scroll.0 > 0);
	assert!(app.scroll.0 <= in_sight, "{:?}, {in_sight}", app.scroll);

	// Without the notice the page is whole again.
	drawn(&mut app, 80, 20);
	let before = app.scroll.0;
	press(&mut app, &[Key::PageDown]);
	assert_eq!(app.scroll.0, before + 6);
}

/// Each line of an error that has several starts a row of the notice, and
/// an error that would leave the panes no room keeps its start and its end.
#[test]
fn a_notice_keeps_its_lines_apart_and_leaves_the_panes_room() {
	let repo = fixture();
	let (workspace, args) = (repo.workspace(), repo.args(&[]));
	let mut app = App::new(&workspace, &args).unwrap();
	app.notice = Some("git failed:\n\nfatal: no such object\n".to_owned());
	let screen = drawn(&mut app, 80, 20);
	assert!(screen[16].contains("─ git failed: ─"), "{}", screen[16]);
	assert_eq!(screen[17], "   fatal: no such object");

	app.notice =
		Some(format!("The start {}the end.", "of an error ".repeat(200)));
	for (columns, rows) in [(80, 20), (120, 30)] {
		let screen = drawn(&mut app, columns, rows);
		let (said, rule) = noticed(&screen, usize::from(columns));
		assert_eq!(rule, 10, "{}", screen.join("\n"));
		assert!(said.starts_with("The start of an error"), "{said}");
		assert!(said.contains(" … "), "{said}");
		assert!(said.ends_with("the end."), "{said}");
		let question = &screen[screen.len() - 2];
		assert!(question.contains("yes, "), "{question}");
	}
}
