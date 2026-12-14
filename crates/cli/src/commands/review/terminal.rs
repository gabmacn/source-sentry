//! Inquire prompts on the user's terminal. Text input preserves the one-letter
//! answers and the empty answer, while Confirm protects an unseen batch.

use std::io;

use inquire::ui::RenderConfig;
use inquire::validator::Validation;
use inquire::{Confirm, InquireError, Select, Text};
use source_sentry_core::model::DocumentId;
use source_sentry_core::mutate::DocumentDiff;

use super::closing::{self, Closing, Part};
use super::opening::Opening;
use super::render::{self, Paint};
use super::{Answer, Batch, Bulk, Interface, View};
use crate::exit::{self, Failure};
use crate::output::{self, Printer};
use crate::workspace::Workspace;

/// The production interaction boundary, using inquire's crossterm backend.
pub(super) struct Terminal {
	/// Prints what `--quiet` leaves out: the session's opening.
	printer: Printer,
	/// The document the next question is about, as it was shown.
	asked: String,
	/// Prints the closing, after a blank line that parts it from the
	/// session.
	closing: closing::Writer,
}

impl Terminal {
	/// A terminal that has shown nothing yet.
	pub(super) fn new(printer: Printer) -> Self {
		Self {
			printer,
			asked: String::new(),
			closing: closing::Writer::new(printer.is_quiet(), true),
		}
	}
}

/// The measure for a document's display: the terminal's width, kept between
/// 60 and 100 columns so that the right-hand column stays near its file.
fn width() -> usize {
	ratatui::crossterm::terminal::size()
		.map_or(80, |(columns, _)| usize::from(columns))
		.clamp(60, 100)
}

impl Interface for Terminal {
	fn open(&mut self, opening: &Opening) {
		self.printer.print(&opening.text());
	}

	fn show(
		&mut self,
		workspace: &Workspace,
		view: &View,
		shared: Option<render::Shared<'_>>,
	) {
		self.asked = workspace.display_document(&view.compared.diff.document);
		output::data(&render::document(
			workspace,
			view,
			Paint::Styled,
			width(),
			shared,
		));
	}

	fn answer(&mut self) -> Result<Option<Answer>, Failure> {
		let question = format!("Is {} still accurate? [y/n/r/a/d/e/q]", self.asked);
		let answer = Text::new(&question)
			.with_default("n")
			.with_render_config(render_config())
			.with_help_message("y attest · r attest and reread · n leave · a all · d full diff · e edit · q quit · Enter submits")
			.with_validator(|value: &str| Ok(if Answer::parse(value).is_some() {
				Validation::Valid
			} else {
				Validation::Invalid("Enter n, y, r, a, d, e or q.".into())
			}))
			.prompt();
		Ok(answer_or_end(answer)?.and_then(|value| Answer::parse(&value)))
	}

	fn confirm_all(&mut self, batch: &Batch) -> Result<Option<Bulk>, Failure> {
		// Which documents: the due ones, or those not due yet too. When every
		// document can only be recorded by a reread and there is no choice
		// between the two, the question about rereads alone remains.
		let alone = batch.rereads_alone();
		let later = match alone {
			Some(later) => later,
			None => match scope(batch)? {
				Some(Bulk::Record { later, .. }) => later,
				Some(Bulk::Leave) => return Ok(Some(Bulk::Leave)),
				None => return Ok(None),
			},
		};

		let (due, sourceless, unseen) = batch.reread_counts(later);
		let count = due + sourceless;
		if count == 0 {
			return Ok(Some(Bulk::Record {
				later,
				rereads: false,
			}));
		}
		// Each of them by name, with why and whether it was seen, before the
		// question that records them.
		output::data(batch.rereads_listing(later).trim_end_matches('\n'));
		let documents = crate::describe::count(count, "document", "documents");
		let question = if alone.is_some() {
			format!(
				"The remaining {documents} can only be recorded as reread: {}. Record that each was reread, including {unseen} you have not seen?",
				batch.rereads_named(later)
			)
		} else {
			format!(
				"{documents} of these can only be recorded as reread: {}. Record that each of them was reread too, including {unseen} you have not seen? No leaves them for answers of their own.",
				batch.rereads_named(later)
			)
		};
		let answer = answer_or_end(
			Confirm::new(&question)
				.with_default(false)
				.with_render_config(render_config())
				.prompt(),
		)?;
		// Declining records the others, or nothing when there are none,
		// rather than an empty batch taken for an answer.
		Ok(answer.map(|rereads| {
			if rereads {
				Bulk::Record { later, rereads }
			} else {
				batch.without_rereads(later)
			}
		}))
	}

	fn full_diff(
		&mut self,
		workspace: &Workspace,
		compared: &DocumentDiff,
	) -> Result<(), Failure> {
		super::external::full_diff(workspace, compared)
	}

	fn edit(
		&mut self,
		workspace: &Workspace,
		document: &DocumentId,
	) -> Result<(), Failure> {
		super::external::edit(workspace, document)
	}

	fn message(&mut self, text: &str) {
		output::data(text);
	}

	fn close(&mut self, closing: &Closing, part: Part) {
		self.closing.show(closing, part);
	}
}

/// Asks which documents `a` records: the due ones, or those not due yet as
/// well, as a [`Bulk`] that leaves out the rereads; `None` is the end of
/// input. The counts include the documents that can only be recorded by a
/// reread, about which a question of their own follows.
fn scope(batch: &Batch) -> Result<Option<Bulk>, Failure> {
	let record = |later| Bulk::Record {
		later,
		rereads: false,
	};
	let documents =
		|count| crate::describe::count(count, "document", "documents");
	let (due, later) = (batch.due.len(), batch.later.len());

	// Without a choice between the two, a plain question.
	if due == 0 || later == 0 {
		let question = if later == 0 {
			format!(
				"Record the remaining {}, including {} you have not seen?",
				documents(due),
				batch.unseen
			)
		} else {
			format!(
				"None is due yet. Record the remaining {} anyway, including {} you have not seen?",
				documents(later),
				batch.unseen_later
			)
		};
		let answer = answer_or_end(
			Confirm::new(&question)
				.with_default(false)
				.with_render_config(render_config())
				.prompt(),
		)?;
		return Ok(answer.map(
			|yes| {
				if yes { record(later > 0) } else { Bulk::Leave }
			},
		));
	}

	// The first choice is the default: it keeps the documents not due yet
	// for their review day.
	let choices = vec![
		format!(
			"Record the {} that {} due, including {} you have not seen",
			documents(due),
			if due == 1 { "is" } else { "are" },
			batch.unseen
		),
		format!(
			"Record all {}, including the {} not due yet; {} you have not seen",
			due + later,
			later,
			batch.unseen + batch.unseen_later
		),
		"Record nothing".to_owned(),
	];
	let answer = answer_or_end(
		Select::new("Record which documents?", choices.clone())
			.with_render_config(render_config())
			.prompt(),
	)?;
	Ok(answer.map(|chosen| {
		match choices.iter().position(|choice| *choice == chosen) {
			Some(0) => record(false),
			Some(1) => record(true),
			_ => Bulk::Leave,
		}
	}))
}

/// Applies the CLI's explicit colour choice to inquire as well as to normal
/// output. Auto uses inquire's default, which respects `NO_COLOR`.
fn render_config() -> RenderConfig<'static> {
	match anstream::ColorChoice::global() {
		anstream::ColorChoice::Never => RenderConfig::empty(),
		anstream::ColorChoice::Always => RenderConfig::default_colored(),
		_ => RenderConfig::default(),
	}
}

/// Cancellation, interruption and end of input mean quit. Other terminal I/O
/// errors retain an operational exit code instead of accepting an answer.
fn answer_or_end<T>(
	answer: Result<T, InquireError>,
) -> Result<Option<T>, Failure> {
	match answer {
		Ok(answer) => Ok(Some(answer)),
		Err(
			InquireError::OperationCanceled | InquireError::OperationInterrupted,
		) => Ok(None),
		Err(InquireError::IO(error))
			if matches!(
				error.kind(),
				io::ErrorKind::UnexpectedEof | io::ErrorKind::NotConnected
			) =>
		{
			Ok(None)
		}
		Err(error) => Err(Failure::new(
			exit::OPERATIONAL,
			format!("cannot read the review answer: {error}"),
		)),
	}
}

#[cfg(test)]
mod tests {
	use std::io;

	use inquire::InquireError;

	use super::answer_or_end;

	/// Cancellation and EOF have the same quit semantics for every prompt type.
	#[test]
	fn cancellation_interruption_and_eof_end_the_session() {
		for error in [
			InquireError::OperationCanceled,
			InquireError::OperationInterrupted,
			InquireError::IO(io::Error::from(io::ErrorKind::UnexpectedEof)),
		] {
			assert_eq!(answer_or_end::<bool>(Err(error)).unwrap(), None);
		}
		assert_eq!(answer_or_end(Ok(false)).unwrap(), Some(false));
	}

	/// Other prompt failures are operational errors, never affirmative answers.
	#[test]
	fn terminal_io_errors_refuse_the_answer() {
		assert_eq!(
			answer_or_end::<bool>(Err(InquireError::IO(io::Error::from(
				io::ErrorKind::PermissionDenied
			))))
			.unwrap_err()
			.code,
			4
		);
	}
}
