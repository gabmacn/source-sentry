//! Diagnostics: what discovery and evaluation found wrong, how severe it is,
//! and where.
//!
//! Diagnostics are data for the report module to render. Each carries a
//! stable [`DiagnosticKind`], which fixes its [`Severity`], a message that
//! names what to fix, the [`Location`] to fix it at, any related locations,
//! and the document it concerns.
//!
//! Discovery ([`discover`](super::discover)) reports problems with claims,
//! sources, series membership and paths. Evaluation, which builds on
//! discovery, adds its own kinds to the same type:
//! the context and the time zone, schedules, canonicalization, clocks, seals
//! and the heads of `living` series.

use std::fmt;

use crate::model::{DocumentId, RepoPath};
use crate::policy::ErrorKind;
use crate::schedule::ScheduleError;

/// How severe a diagnostic is.
///
/// Ordered from least to most severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
	/// Probably a mistake, but evaluation can proceed: a pattern with no
	/// matches, or paths that differ only in case. A
	/// warning is neither a fact nor an error, so no context maps it and it
	/// never sets the exit code on its own.
	Warning,
	/// A configuration error, which exits 3 and which no context can
	/// downgrade.
	Configuration,
	/// An integrity error: what Source Sentry protects is broken, such as a
	/// double claim or a missing sealed record. It exits 3, and no context can
	/// downgrade it.
	Integrity,
	/// An operational error: the evaluation could not complete, for example
	/// because a file cannot be canonicalized or the history is shallow. It
	/// exits 4, and no context can downgrade it.
	Operational,
}

impl Severity {
	/// The policy module's kind of error for a fatal severity, or `None` for
	/// a warning.
	#[must_use]
	pub fn error_kind(self) -> Option<ErrorKind> {
		match self {
			Self::Warning => None,
			Self::Configuration => Some(ErrorKind::Configuration),
			Self::Integrity => Some(ErrorKind::Integrity),
			Self::Operational => Some(ErrorKind::Operational),
		}
	}

	/// Whether the severity is an error: a configuration or integrity error,
	/// which exits 3, or an operational error, which exits 4.
	#[must_use]
	pub fn is_fatal(self) -> bool {
		self.error_kind().is_some()
	}

	/// The name used in reports, in kebab-case.
	#[must_use]
	pub fn name(self) -> &'static str {
		match self {
			Self::Warning => "warning",
			Self::Configuration => "configuration-error",
			Self::Integrity => "integrity-error",
			Self::Operational => "operational-error",
		}
	}
}

impl fmt::Display for Severity {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str(self.name())
	}
}

/// What a diagnostic is about. Each kind has a stable [`code`](Self::code)
/// and a fixed [`severity`](Self::severity).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticKind {
	/// A lockfile that cannot be parsed, so none of its documents or
	/// tombstones are known.
	InvalidLockfile,
	/// An on-file declaration that cannot be read.
	InvalidDeclaration,
	/// An on-file declaration in UTF-16 or UTF-32 text, which is not read, of
	/// a document that nothing else declares. A warning.
	UnreadDeclaration,
	/// A document claimed more than once: on-file and in a lockfile, in two
	/// lockfiles, or one remote identity in two owner lockfiles. An
	/// integrity error.
	DoubleClaim,
	/// A remote identity that one owner lockfile lists or retires while
	/// another retires it, although an identity may appear in only one owner
	/// lockfile.
	RetiredInAnotherLockfile,
	/// A local lockfile that lists or retires a document for which a nested
	/// lockfile is nearer, although only the nearest ancestor lockfile may
	/// list a document.
	OutsideAuthority,
	/// A document that a local lockfile lists but the snapshot lacks.
	MissingDocument,
	/// A sealed record that a local lockfile lists but the snapshot lacks,
	/// without a tombstone. An integrity error.
	MissingRecord,
	/// A declaration that assigns a class the repository config does not
	/// declare.
	UndeclaredClass,
	/// A source or member path that cannot be resolved.
	InvalidSourcePath,
	/// A path source names a Source Sentry lockfile, which reviews rewrite.
	LockfileSource,
	/// An explicitly named source of a live obligation that the snapshot
	/// lacks.
	MissingSource,
	/// A pattern source that cannot be compiled or resolved.
	InvalidPattern,
	/// A path or pattern source that resolves to the document itself.
	SelfDependency,
	/// A pattern that matches no tracked path: a pattern source, or an
	/// `include` pattern with a backslash. A warning.
	EmptyPattern,
	/// A source that is an on-file document, which must use lockfile
	/// tracking instead.
	OnFileSource,
	/// Documents that are sources of each other in a cycle.
	DependencyCycle,
	/// A file that matches more than one series.
	SeriesOverlap,
	/// Two members of a series with the same parsed version.
	DuplicateVersion,
	/// A series member whose version does not parse as its kind.
	InvalidVersion,
	/// Tracked siblings with the same Unicode lowercase spelling. A
	/// warning.
	CaseCollision,
	/// A config cannot be loaded, so nothing was evaluated. Reported by
	/// evaluation; invalid schedules keep their own diagnostic kind.
	InvalidConfig,
	/// The requested context is not declared, so no outcome can be decided.
	/// Reported by evaluation.
	UnknownContext,
	/// A declared context has invalid rules. Reported by
	/// evaluation, which validates every declared context.
	InvalidContext,
	/// The repository config pins a default-policy version that this build
	/// does not ship. Reported by evaluation.
	UnsupportedDefaultsVersion,
	/// The built-in default context shipped with this build cannot be read,
	/// which indicates a defective build. Reported by evaluation.
	BrokenDefaults,
	/// The configured time zone is not an IANA name.
	/// Reported by evaluation.
	InvalidTimeZone,
	/// A cadence that is invalid, reported when configs or declarations load,
	/// or that has no due date where evaluation needs one.
	InvalidSchedule,
	/// A whole-document reread dated after the evaluation instant, on a
	/// document with a reread schedule, which would postpone its next reread.
	/// Reported by evaluation.
	FutureReread,
	/// A source that is a submodule, which Source Sentry does not support.
	/// Reported by evaluation, at the declaration that
	/// names it.
	Submodule,
	/// A `living` series whose newest entry is sealed. Reported by
	/// evaluation.
	SealedHead,
	/// A `living` series whose newest entry is missing from the snapshot or
	/// only retired. Reported by evaluation.
	MissingHead,
	/// A sealed record whose canonical oid differs from its seal. An
	/// integrity error, reported by evaluation.
	BrokenSeal,
	/// A file to which an external clean or process filter applies, so no oid
	/// was guessed. An operational error, reported by evaluation.
	UnsupportedFilter,
	/// A file whose Git LFS pointer uses extensions. An
	/// operational error, reported by evaluation.
	UnsupportedLfsExtension,
	/// A file that the index holds with CRLF line endings although its
	/// attributes ask git to normalize it. An operational error,
	/// reported by evaluation.
	CrlfInIndex,
	/// A conflicted source keeps CRLF from stage 2 of the index.
	CrlfInUnmergedIndex,
	/// A clock whose search reached a shallow clone's boundary before
	/// concluding. An operational error, reported by evaluation.
	ShallowHistory,
	/// A clock whose timestamp lies more than the tolerance after the
	/// evaluation instant. An operational error, reported by
	/// evaluation.
	FutureDated,
	/// A deadline or cadence window that falls outside the calendar the
	/// evaluator supports. An operational error, reported by evaluation.
	DateOutOfRange,
	/// A project whose files or history could not be read during a
	/// multi-project check. The location names the affected project root.
	ProjectReadFailed,
}

impl DiagnosticKind {
	/// The stable code, in kebab-case, for reports and JSON output.
	#[must_use]
	pub fn code(self) -> &'static str {
		match self {
			Self::InvalidLockfile => "invalid-lockfile",
			Self::InvalidDeclaration => "invalid-declaration",
			Self::UnreadDeclaration => "unread-declaration",
			Self::DoubleClaim => "double-claim",
			Self::RetiredInAnotherLockfile => "retired-in-another-lockfile",
			Self::OutsideAuthority => "outside-authority",
			Self::MissingDocument => "missing-document",
			Self::MissingRecord => "missing-record",
			Self::UndeclaredClass => "undeclared-class",
			Self::InvalidSourcePath => "invalid-source-path",
			Self::LockfileSource => "lockfile-source",
			Self::MissingSource => "missing-source",
			Self::InvalidPattern => "invalid-pattern",
			Self::SelfDependency => "self-dependency",
			Self::EmptyPattern => "empty-pattern",
			Self::OnFileSource => "on-file-source",
			Self::DependencyCycle => "dependency-cycle",
			Self::SeriesOverlap => "series-overlap",
			Self::DuplicateVersion => "duplicate-version",
			Self::InvalidVersion => "invalid-version",
			Self::CaseCollision => "case-collision",
			Self::InvalidConfig => "invalid-config",
			Self::UnknownContext => "unknown-context",
			Self::InvalidContext => "invalid-context",
			Self::UnsupportedDefaultsVersion => "unsupported-defaults-version",
			Self::BrokenDefaults => "broken-defaults",
			Self::InvalidTimeZone => "invalid-time-zone",
			Self::InvalidSchedule => "invalid-schedule",
			Self::FutureReread => "future-reread",
			Self::Submodule => "submodule",
			Self::SealedHead => "sealed-head",
			Self::MissingHead => "missing-head",
			Self::BrokenSeal => "broken-seal",
			Self::UnsupportedFilter => "unsupported-filter",
			Self::UnsupportedLfsExtension => "unsupported-lfs-extension",
			Self::CrlfInIndex | Self::CrlfInUnmergedIndex => "crlf-in-index",
			Self::ShallowHistory => "shallow-history",
			Self::FutureDated => "future-dated",
			Self::DateOutOfRange => "date-out-of-range",
			Self::ProjectReadFailed => "project-read-failed",
		}
	}

	/// The severity every diagnostic of this kind has.
	#[must_use]
	pub fn severity(self) -> Severity {
		match self {
			Self::UnreadDeclaration | Self::EmptyPattern | Self::CaseCollision => {
				Severity::Warning
			}
			Self::DoubleClaim | Self::MissingRecord | Self::BrokenSeal => {
				Severity::Integrity
			}
			Self::UnsupportedFilter
			| Self::UnsupportedLfsExtension
			| Self::CrlfInIndex
			| Self::CrlfInUnmergedIndex
			| Self::ShallowHistory
			| Self::FutureDated
			| Self::DateOutOfRange
			| Self::ProjectReadFailed => Severity::Operational,
			Self::InvalidLockfile
			| Self::InvalidDeclaration
			| Self::RetiredInAnotherLockfile
			| Self::OutsideAuthority
			| Self::MissingDocument
			| Self::UndeclaredClass
			| Self::InvalidSourcePath
			| Self::LockfileSource
			| Self::MissingSource
			| Self::InvalidPattern
			| Self::SelfDependency
			| Self::OnFileSource
			| Self::DependencyCycle
			| Self::SeriesOverlap
			| Self::DuplicateVersion
			| Self::InvalidVersion
			| Self::InvalidConfig
			| Self::UnknownContext
			| Self::InvalidContext
			| Self::UnsupportedDefaultsVersion
			| Self::BrokenDefaults
			| Self::InvalidTimeZone
			| Self::InvalidSchedule
			| Self::FutureReread
			| Self::Submodule
			| Self::SealedHead
			| Self::MissingHead => Severity::Configuration,
		}
	}
}

impl fmt::Display for DiagnosticKind {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str(self.code())
	}
}

/// Where a diagnostic points: a file, and within it a line, a column or a
/// field when they are known.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Location {
	/// The file to fix: a lockfile, a document or a config. For a document
	/// that a lockfile lists but the snapshot lacks, the path it should have.
	pub file: RepoPath,
	/// The line, counted from 1.
	pub line: Option<u64>,
	/// The column, in characters, counted from 1.
	pub column: Option<u64>,
	/// The field, such as `documents["a.md"].sources[0].path` in a lockfile
	/// or `source-sentry.classes[1]` in frontmatter.
	pub field: Option<String>,
}

impl Location {
	/// The whole of `file`.
	#[must_use]
	pub fn file(file: RepoPath) -> Self {
		Self {
			file,
			line: None,
			column: None,
			field: None,
		}
	}

	/// The field `field` of `file`.
	#[must_use]
	pub fn field(file: RepoPath, field: impl Into<String>) -> Self {
		Self {
			field: Some(field.into()),
			..Self::file(file)
		}
	}

	/// The same location, at `line` and `column` where they are known.
	#[must_use]
	pub fn at(mut self, line: Option<u64>, column: Option<u64>) -> Self {
		self.line = line;
		self.column = column;
		self
	}
}

impl fmt::Display for Location {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(formatter, "{}", self.file)?;
		if let Some(line) = self.line {
			write!(formatter, ":{line}")?;
			if let Some(column) = self.column {
				write!(formatter, ":{column}")?;
			}
		}
		if let Some(field) = &self.field {
			write!(formatter, " `{field}`")?;
		}
		Ok(())
	}
}

/// One problem that discovery or evaluation found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
	/// What the problem is, which fixes its severity.
	pub kind: DiagnosticKind,
	/// What is wrong and what to do about it, in a sentence or two.
	pub message: String,
	/// Where to fix it.
	pub location: Location,
	/// Other places involved, such as the other declarations of a double
	/// claim, sorted.
	pub related: Vec<Location>,
	/// The document the problem is about, when it is about one. A duplicate
	/// version is about the first member of its group;
	/// [`Diagnostic::documents`] gives them all.
	pub document: Option<DocumentId>,
}

impl Diagnostic {
	/// The explanation of a CRLF disagreement, with the source path and
	/// renormalization command spelled for this invocation. A conflicted
	/// file needs a `stage_resolution` command first.
	#[must_use]
	pub fn crlf_in_index_message(
		path: &str,
		stage_resolution: Option<&str>,
		renormalize: &str,
	) -> String {
		let remedy = match stage_resolution {
			Some(stage) => format!(
				"Resolve the conflict, stage the resolution with `{stage}`, then run `{renormalize}`"
			),
			None => format!("Run `{renormalize}`"),
		};
		format!(
			"Cannot canonicalize {path}: the index holds it with CRLF line endings \
			 although its attributes ask git to normalize them, so `git \
			 hash-object` and `git add` disagree; no oid was guessed. {remedy} \
			 and commit the result"
		)
	}

	/// A schedule error at the setting that caused it, as written or as
	/// resolved. A location whose field ends in `reread` names a reread
	/// schedule, one whose field ends in `grace` a grace period, and any other
	/// a cadence. Calendar overflow remains operational; other schedule errors
	/// are configuration errors, which a grace period never causes.
	pub(crate) fn schedule(error: &ScheduleError, location: Location) -> Self {
		Self::schedule_as(error, &error.to_string(), location)
	}

	/// A schedule error as [`Diagnostic::schedule`] reports it, worded as
	/// `shown`.
	pub(crate) fn schedule_as(
		error: &ScheduleError,
		shown: &str,
		location: Location,
	) -> Self {
		let names = |setting: &str| {
			location
				.field
				.as_deref()
				.is_some_and(|field| field.ends_with(setting))
		};
		let reread = names("reread");
		let consequence = if reread {
			"Until the reread schedule is corrected, the documents that use it have \
			 no reread deadline"
		} else {
			"Until the cadence is corrected, the documents and series that use it \
			 have no deadline"
		};

		let (kind, message) = match error {
			ScheduleError::OutOfRange if reread => (
				DiagnosticKind::DateOutOfRange,
				format!(
					"{shown}, so the reread deadline could not be computed and the \
					 evaluation is incomplete. Check the reread schedule's dates"
				),
			),
			ScheduleError::OutOfRange => {
				let remedy = if names("grace") {
					"Shorten the grace period"
				} else {
					"Check the cadence's dates"
				};
				(
					DiagnosticKind::DateOutOfRange,
					format!(
						"{shown}, so a deadline or cadence window could not be computed \
						 and the evaluation is incomplete. {remedy}"
					),
				)
			}
			ScheduleError::UnknownTimeZone(_)
			| ScheduleError::InvalidRule { .. }
			| ScheduleError::TimeOfDay { .. }
			| ScheduleError::Bounded { .. }
			| ScheduleError::UnsupportedRule { .. }
			| ScheduleError::NoOccurrence { .. }
			| ScheduleError::DtstartNotOccurrence { .. } => (
				DiagnosticKind::InvalidSchedule,
				format!("{shown}. {consequence}"),
			),
		};
		Self::new(kind, location, message)
	}

	/// A diagnostic of `kind` at `location`, about no document in particular
	/// and with no related locations.
	#[must_use]
	pub fn new(
		kind: DiagnosticKind,
		location: Location,
		message: impl Into<String>,
	) -> Self {
		Self {
			kind,
			message: message.into(),
			location,
			related: Vec::new(),
			document: None,
		}
	}

	/// The same diagnostic, about `document`.
	#[must_use]
	pub fn about(mut self, document: DocumentId) -> Self {
		self.document = Some(document);
		self
	}

	/// The same diagnostic, with `related` locations, sorted and without
	/// repeats.
	#[must_use]
	pub fn with_related(mut self, mut related: Vec<Location>) -> Self {
		related.sort();
		related.dedup();
		self.related = related;
		self
	}

	/// Every document the problem concerns. That is the one it is about and,
	/// for a duplicate version, every other member with that version, which
	/// `related` names as whole files beside the series' definition.
	pub fn documents(&self) -> impl Iterator<Item = DocumentId> + '_ {
		let others = self
			.related
			.iter()
			.filter(|location| {
				self.kind == DiagnosticKind::DuplicateVersion
					&& location.field.is_none()
			})
			.map(|location| DocumentId::Local(location.file.clone()));

		self.document.iter().cloned().chain(others)
	}

	/// Whether the problem concerns `document`; see [`Self::documents`].
	#[must_use]
	pub fn concerns(&self, document: &DocumentId) -> bool {
		self.documents().any(|concerned| &concerned == document)
	}

	/// The severity, which the kind fixes.
	#[must_use]
	pub fn severity(&self) -> Severity {
		self.kind.severity()
	}

	/// The order diagnostics are reported in: by file, line, column and
	/// field, then by kind and message.
	pub(crate) fn sort_key(
		&self,
	) -> (&Location, DiagnosticKind, &str, &Option<DocumentId>) {
		(&self.location, self.kind, &self.message, &self.document)
	}
}

impl fmt::Display for Diagnostic {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			formatter,
			"{} [{}] {}: {}",
			self.severity(),
			self.kind,
			self.location,
			self.message
		)
	}
}
