//! Why a mutation command refuses.
//!
//! Every refusal names what to fix. None of them is a partial result: a
//! refused command plans nothing.
//!
//! Each message is written once, in [`MutateError::display`], against a
//! [`RenderContext`] that shows its paths, locations and commands.

mod context;

use std::error::Error;
use std::fmt;

use jiff::Timestamp;

pub use self::context::{RenderContext, Suggestion};
use super::{Expectation, Placement, Target};
use crate::adapters::Adapter;
use crate::adapters::frontmatter::FrontmatterError;
use crate::adapters::lockfile::LockfileError;
use crate::claims::{Diagnostic, Location};
use crate::config::{ConfigError, LoadError};
use crate::evaluate::schedule::{ScheduleError, TimeZone};
use crate::model::{
	ClassName, DocumentId, OwnerProblem, PathDisplay, PathError, RebaseError,
	RecordedPaths, RepoPath, escape_controls,
};
use crate::ports::{BackendError, Refusal};
use crate::{CONFIG_NAME, DIR_NAME};

/// Why a mutation command planned nothing.
#[derive(Debug)]
pub enum MutateError {
	/// A local declaration cannot be placed outside the document's own project.
	OutsideProject {
		/// The document that stays in place.
		document: DocumentId,
		/// Its owning project.
		project: RepoPath,
		/// The refused placement.
		destination: RepoPath,
	},
	/// A destination project lacks an explicitly assigned class.
	DestinationClass {
		/// The missing class.
		class: ClassName,
		/// The destination project.
		project: RepoPath,
	},

	/// A rename does not satisfy its preconditions.
	RenameRefused {
		/// The old identity.
		old: DocumentId,
		/// The destination identity.
		new: DocumentId,
		/// What to correct before retrying.
		reason: &'static str,
	},
	/// The new path of a rename exists, but git tracks it only in another
	/// letter case.
	RenamedCaseUntracked {
		/// The new path, as it was named.
		new: RepoPath,
		/// The tracked paths that differ from it only in letter case, sorted
		/// and never empty.
		spellings: Vec<RepoPath>,
	},
	/// A source cannot retain its identity after a document rename.
	CannotRenameSource {
		/// The document whose declaration changes.
		document: DocumentId,
		/// The source's old spelling.
		declared: String,
		/// Why re-expression failed, which is also the refusal's source.
		error: RebaseError,
	},
	/// A pattern already holds a review at the destination path.
	RenameMemberConflict {
		/// The dependent document.
		document: DocumentId,
		/// Its declared pattern.
		pattern: String,
		/// The conflicting destination.
		path: RepoPath,
	},
	/// A predecessor's source cannot retain its identity at the new location.
	CannotInherit {
		/// The new entry.
		document: DocumentId,
		/// The declared earlier entry.
		predecessor: RepoPath,
		/// The source spelling in the predecessor.
		declared: String,
		/// Why re-expression failed, which is also the refusal's source.
		error: RebaseError,
	},
	/// The repository could not be read, so the command could not complete
	/// (exit 4). The refusal reads as the backend error, whose source is
	/// its own.
	Backend(BackendError),
	/// The document has no claim.
	NotTracked {
		/// The document.
		document: DocumentId,
		/// Whether a tombstone names it.
		retired: bool,
		/// The tracked paths that differ from a local document only in letter
		/// case, sorted.
		spellings: Vec<RepoPath>,
	},
	/// A remote document is tracked in another project.
	TrackedElsewhere {
		/// The remote document.
		document: DocumentId,
		/// Its declarations in other projects.
		sites: Vec<Location>,
	},
	/// The document has more than one claim.
	DoubleClaim {
		/// The document.
		document: DocumentId,
		/// Every declaration of it.
		sites: Vec<Location>,
	},
	/// Discovery reports configuration or integrity errors about the
	/// document, which must be fixed first.
	DocumentHasErrors {
		/// The document.
		document: DocumentId,
		/// The errors.
		diagnostics: Vec<Diagnostic>,
	},
	/// `untrack` named a source that the declaration does not have.
	SourceNotDeclared {
		/// The document.
		document: DocumentId,
		/// The source as given.
		declared: String,
		/// The declared source files that differ from a given path only in
		/// letter case, sorted.
		spellings: Vec<RepoPath>,
	},
	/// `untrack` named the same declared source more than once.
	RepeatedSource {
		/// The document.
		document: DocumentId,
		/// The source, as declared.
		declared: String,
	},
	/// The document is a sealed record, whose sources are frozen.
	Sealed {
		/// The record.
		document: DocumentId,
	},
	/// `seal` on a record that is already sealed.
	AlreadySealed {
		/// The record.
		document: DocumentId,
		/// When it was sealed.
		at: Timestamp,
		/// The time zone of the record's project, in which people read `at`.
		zone: TimeZone,
	},
	/// A file's canonical oid could not be computed, so none was guessed.
	NotCanonical {
		/// The file.
		path: RepoPath,
		/// Why the backend computed no oid.
		reason: Refusal,
	},
	/// An explicit selection that names no source.
	NothingSelected {
		/// The document.
		document: DocumentId,
	},
	/// A selector that matches none of the document's sources.
	UnknownSource {
		/// The document.
		document: DocumentId,
		/// The selector as given.
		selector: String,
		/// The document's sources, as declared.
		declared: Vec<String>,
	},
	/// An explicitly named source that the snapshot lacks.
	MissingSource {
		/// The document.
		document: DocumentId,
		/// The source, as declared.
		declared: String,
		/// The path it resolves to.
		path: RepoPath,
		/// The tracked paths that differ from it only in letter case, sorted.
		spellings: Vec<RepoPath>,
	},
	/// An explicit source names a Source Sentry lockfile.
	LockfileSource {
		/// The document.
		document: DocumentId,
		/// The source as declared.
		declared: String,
	},
	/// Selected sources that git lists as unmerged, whose content is not
	/// decided yet.
	UnmergedSources {
		/// The document.
		document: DocumentId,
		/// The unmerged files, sorted.
		paths: Vec<RepoPath>,
	},
	/// A new pattern that matches nothing.
	EmptyPattern {
		/// The document.
		document: DocumentId,
		/// The pattern, as declared.
		pattern: String,
	},
	/// A declared pattern that matches nothing and was never attested, so it
	/// has nothing to review.
	UnattestedEmptyPattern {
		/// The document.
		document: DocumentId,
		/// The pattern, as declared.
		pattern: String,
	},
	/// A new source names a submodule, which has no content to review.
	SubmoduleSource {
		/// The document.
		document: DocumentId,
		/// The path or pattern, as declared.
		declared: String,
		/// The submodule.
		path: RepoPath,
	},
	/// A new path source lies inside a submodule.
	SourceInsideSubmodule {
		/// The document.
		document: DocumentId,
		/// The source path, as declared.
		declared: String,
		/// The submodule containing the source.
		path: RepoPath,
	},
	/// A new pattern lies wholly inside a submodule.
	PatternInsideSubmodule {
		/// The document.
		document: DocumentId,
		/// The pattern, as declared.
		pattern: String,
		/// The submodule containing every match.
		path: RepoPath,
	},
	/// The snapshot differs from the expectations the reviewer approved.
	ExpectationMismatch {
		/// The document.
		document: DocumentId,
		/// Every difference, sorted by path.
		mismatches: Vec<Mismatch>,
	},
	/// `attest` with no source in the selection and no reread.
	NothingToAttest {
		/// The document.
		document: DocumentId,
	},
	/// `seal` on a remote document.
	RemoteRecord {
		/// The document.
		document: DocumentId,
	},
	/// `seal` on an on-file document.
	OnFileRecord {
		/// The document.
		document: DocumentId,
	},
	/// `track --from` that would move a record on-file.
	RecordToOnFile {
		/// The record.
		document: DocumentId,
	},
	/// `seal` on the living head of a series.
	SealLivingHead {
		/// The head.
		document: DocumentId,
		/// The series' name.
		series: String,
	},
	/// `retire` on the living head of a series.
	RetireLivingHead {
		/// The head.
		document: DocumentId,
		/// The series' name.
		series: String,
		/// The config that defines the series.
		config: Option<RepoPath>,
	},
	/// `retire` on an on-file document.
	OnFileRetire {
		/// The document.
		document: DocumentId,
	},
	/// `track` on a document that is already claimed.
	AlreadyClaimed {
		/// The document.
		document: DocumentId,
		/// Its declarations.
		sites: Vec<Location>,
	},
	/// A path that is one of Source Sentry's own files.
	NotADocument {
		/// The path.
		path: RepoPath,
	},
	/// A local document that the snapshot lacks.
	DocumentNotFound {
		/// The path.
		path: RepoPath,
		/// The tracked paths that differ from it only in letter case, sorted.
		spellings: Vec<RepoPath>,
	},
	/// On-file tracking of a document whose adapter cannot carry a
	/// declaration.
	NotDeclarationCapable {
		/// The document.
		document: DocumentId,
		/// Its adapter, or `None` when no mapping matches it.
		adapter: Option<Adapter>,
	},
	/// On-file tracking of a document that is a source of another document.
	UsedAsSource {
		/// The document.
		document: DocumentId,
		/// The documents that list it as a source.
		dependents: Vec<DocumentId>,
	},
	/// A target that does not fit the document's kind.
	TargetMismatch {
		/// The document.
		document: DocumentId,
		/// The requested placement, retaining its structured paths.
		target: Target,
	},
	/// A source path or pattern that cannot be resolved.
	InvalidSource {
		/// The document.
		document: DocumentId,
		/// The source, as declared.
		declared: String,
		/// Why it was rejected.
		error: PathError,
	},
	/// Two sources that name the same file, or the same pattern.
	DuplicateSource {
		/// The document.
		document: DocumentId,
		/// The earlier source.
		first: String,
		/// The later source.
		declared: String,
		/// Whether both are patterns.
		pattern: bool,
	},
	/// A source that resolves to the document itself.
	SelfDependency {
		/// The document.
		document: DocumentId,
		/// The source, as declared.
		declared: String,
	},
	/// A class that the config of the command's project does not declare.
	UndeclaredClass {
		/// The class.
		class: ClassName,
	},
	/// An empty owner identifier.
	EmptyOwner,
	/// An owner identifier that contains a control character.
	InvalidOwner {
		/// The owner, as given.
		owner: String,
	},
	/// A remote owner whose name cannot name a lockfile.
	InvalidOwnerName {
		/// The owner, as given.
		owner: String,
	},
	/// A tracked owner lockfile with an invalid name.
	InvalidOwnerLockfileName {
		/// The lockfile.
		path: RepoPath,
		/// The invalid owner name from the filename.
		owner: String,
	},
	/// A reviewer name that cannot be written.
	InvalidReviewer {
		/// The name, as given.
		reviewer: String,
		/// Why it was rejected.
		reason: &'static str,
	},
	/// A schedule that evaluation would reject, which is also the refusal's
	/// source.
	InvalidSchedule(ScheduleError),
	/// A grace period that leads past the last supported date, so that no
	/// deadline could be computed from it.
	GraceOutOfRange {
		/// The grace period, in days.
		days: u32,
	},
	/// A valid cadence or reread schedule whose next due date cannot be
	/// computed.
	NoDueDate {
		/// The rule: `cadence` or `reread schedule`.
		rule: &'static str,
		/// Why it cannot, which is also the refusal's source.
		error: ScheduleError,
	},
	/// A `url` for a local document.
	UrlNotRemote {
		/// The document.
		document: DocumentId,
	},
	/// A blank `url`.
	EmptyUrl,
	/// A lockfile directory that does not contain the document.
	NotAnAncestor {
		/// The document.
		document: RepoPath,
		/// The requested directory.
		directory: RepoPath,
	},
	/// A lockfile directory with a nearer lockfile in between.
	NearerLockfile {
		/// The document.
		document: RepoPath,
		/// The requested directory.
		directory: RepoPath,
		/// The nearer lockfile.
		nearest: RepoPath,
	},
	/// A change of authority below a directory that would leave entries
	/// behind in the wrong lockfile: a new lockfile that
	/// would take over another lockfile's entries (splitting), or a nested
	/// lockfile that would keep entries after some of them move to its parent
	/// (merging).
	StrandedEntries {
		/// The lockfile that lists them now.
		lockfile: RepoPath,
		/// The directory below which authority changes: the new lockfile's
		/// when splitting, the nested lockfile's when merging.
		directory: RepoPath,
		/// The entries left behind.
		documents: Vec<DocumentId>,
	},
	/// A lockfile that cannot be read or written.
	InvalidLockfile {
		/// The lockfile.
		path: RepoPath,
		/// Why.
		error: LockfileError,
	},
	/// A lockfile that was deleted from the working tree, while git's index
	/// still holds entries that are declared nowhere else. The change would
	/// create it again, or declare one of its documents in another place.
	LockfileDeleted {
		/// The lockfile.
		path: RepoPath,
		/// The documents whose entries would be lost, sorted, or none when the
		/// lockfile cannot be read as the index holds it.
		documents: Vec<DocumentId>,
	},
	/// A lockfile that the working tree lacks and that git's index lists as
	/// unmerged, so which entries it should hold is undecided. The change
	/// would create it, or declare in another place a document that it can list.
	LockfileUnmerged {
		/// The lockfile.
		path: RepoPath,
	},
	/// Frontmatter that cannot be read or rewritten.
	InvalidFrontmatter {
		/// The document.
		document: RepoPath,
		/// Why.
		error: FrontmatterError,
	},
	/// A written file that would not read back as planned. This is a bug in
	/// Source Sentry, never in the repository.
	RoundTrip {
		/// The file.
		path: RepoPath,
	},
	/// `track --from` naming the wrong current placement.
	WrongOrigin {
		/// The document.
		document: DocumentId,
		/// Where the command said it is.
		expected: Box<Placement>,
		/// Where it is.
		actual: Box<Placement>,
	},
	/// `track --from` to where the document already is.
	SamePlacement {
		/// The document.
		document: DocumentId,
		/// Where it is.
		placement: Placement,
	},
	/// `track --from` without documents.
	NothingToMove,
	/// A document named twice in one command.
	RepeatedDocument {
		/// The document.
		document: DocumentId,
	},
	/// A tombstone that a move would carry into a lockfile that already has
	/// one for the same document.
	TombstoneConflict {
		/// The document.
		document: DocumentId,
		/// The lockfile the tombstone would leave.
		from: RepoPath,
		/// The lockfile it would join.
		to: RepoPath,
	},
	/// The plan would introduce configuration or integrity errors.
	WouldIntroduce {
		/// The errors that discovery would report after the change.
		diagnostics: Vec<Diagnostic>,
	},
	/// The configs could not be loaded before planning the change.
	ExistingInvalidConfigs {
		/// The configuration errors.
		errors: Vec<ConfigError>,
	},
	/// A project the plan operates on has invalid contexts.
	InvalidContexts {
		/// The policy configuration diagnostics.
		diagnostics: Vec<Diagnostic>,
	},
	/// The configs would no longer load after the change.
	InvalidConfigs {
		/// The configuration errors.
		errors: Vec<ConfigError>,
	},
	/// `init` naming a path that is not an unclaimed candidate.
	NotACandidate {
		/// The path.
		path: RepoPath,
		/// The tracked paths that differ from it only in letter case, sorted.
		spellings: Vec<RepoPath>,
	},
	/// A lockfile whose schema cannot be read.
	UnreadableSchema {
		/// The lockfile.
		path: RepoPath,
		/// What is wrong.
		reason: String,
	},
	/// A lockfile schema that this version of Source Sentry cannot migrate.
	UnknownSchema {
		/// The lockfile.
		path: RepoPath,
		/// The schema found.
		found: u64,
		/// The schema this version writes.
		current: u32,
	},
}

impl MutateError {
	/// This refusal with its paths, locations and suggested commands shown
	/// by `context`.
	pub fn display<'a, C: RenderContext + ?Sized>(
		&'a self,
		context: &'a C,
	) -> impl fmt::Display + 'a {
		fmt::from_fn(move |formatter| self.write(context, formatter))
	}

	/// Writes this refusal as `context` shows it.
	#[expect(
		clippy::too_many_lines,
		reason = "one exhaustive match holds every refusal's message, so a new \
		          variant needs a message and every path in it goes through \
		          the context"
	)]
	fn write<C: RenderContext + ?Sized>(
		&self,
		context: &C,
		formatter: &mut fmt::Formatter<'_>,
	) -> fmt::Result {
		match self {
			Self::OutsideProject {
				document,
				project,
				destination,
			} => write!(
				formatter,
				"`{document}` belongs to project {project}, so its declaration \
				 cannot be placed in {destination}. To move the document, use \
				 `git mv` followed by `source-sentry rename`",
				document = context.document(document),
				project = context.path(project),
				destination = context.path(destination),
			),
			Self::DestinationClass { class, project } => write!(
				formatter,
				"destination project {project} does not define class `{class}`; \
				 declare or import the class before moving the declaration",
				project = context.path(project),
			),
			Self::RenameRefused { old, new, reason } => write!(
				formatter,
				"cannot rename `{old}` to `{new}`: {reason}",
				old = context.document(old),
				new = context.document(new),
			),
			Self::RenamedCaseUntracked { new, spellings } => write!(
				formatter,
				"git does not track `{new}`, but it tracks {known} in another letter \
				 case. If they are the same file, change the case in git with \
				 `git mv`; if not, add the new file with `git add -N`",
				new = context.path(new),
				known = quoted(spellings.iter().map(|path| context.path(path))),
			),
			Self::CannotRenameSource {
				document,
				declared,
				error,
			} => write!(
				formatter,
				"cannot rename `{document}`: cannot re-express source \
				 `{declared}`: {error}",
				document = context.document(document),
				error = error.display(context),
			),
			Self::RenameMemberConflict {
				document,
				pattern,
				path,
			} => write!(
				formatter,
				"the pattern `{pattern}` of `{document}` already reviews \
				 `{path}`. Run `diff` and review the pattern's membership before \
				 renaming; neither review was discarded",
				document = context.document(document),
				path = context.path(path),
			),
			Self::CannotInherit {
				document,
				predecessor,
				declared,
				error,
			} => write!(
				formatter,
				"cannot register `{document}`: cannot inherit source \
				 `{declared}` from `{predecessor}`: {error}",
				document = context.document(document),
				predecessor = context.path(predecessor),
				error = error.display(context),
			),
			Self::Backend(error) => fmt::Display::fmt(error, formatter),
			Self::NotTracked {
				document,
				retired,
				spellings,
			} => write!(
				formatter,
				"`{document}` is not tracked. {advice}",
				document = context.document(document),
				advice = spelling_advice(context, spellings).unwrap_or_else(|| {
					if *retired {
						"It was retired; `track` registers a new document under the \
						 same name"
							.to_owned()
					} else {
						"Register it with `track` first".to_owned()
					}
				}),
			),
			Self::TrackedElsewhere { document, sites } => write!(
				formatter,
				"`{document}` is tracked in another project ({sites}). Run the command \
				 from the project that holds its owner lockfile",
				document = context.document(document),
				sites = list(sites.iter().map(|site| context.location(site))),
			),
			Self::DoubleClaim { document, sites } => write!(
				formatter,
				"`{document}` is claimed {count} times ({sites}). Keep one \
				 declaration and remove the others first",
				document = context.document(document),
				count = sites.len(),
				sites = list(sites.iter().map(|site| context.location(site))),
			),
			Self::DocumentHasErrors {
				document,
				diagnostics,
			} => write!(
				formatter,
				"`{document}` has errors to fix first:\n{diagnostics}",
				document = context.document(document),
				diagnostics = lines(
					diagnostics
						.iter()
						.map(|diagnostic| context.diagnostic(diagnostic))
				),
			),
			Self::SourceNotDeclared {
				document,
				declared,
				spellings,
			} => write!(
				formatter,
				"`{document}` declares no source `{declared}`{advice}",
				document = context.document(document),
				declared = escape_controls(declared),
				advice = spelling_advice(context, spellings).map_or_else(
					|| "; `explain` lists the sources it declares".to_owned(),
					|advice| format!(". {advice}"),
				),
			),
			Self::RepeatedSource { document, declared } => write!(
				formatter,
				"the source `{declared}` of `{document}` is named more than \
				 once; name it once",
				document = context.document(document),
				declared = escape_controls(declared),
			),
			Self::Sealed { document } => write!(
				formatter,
				"`{document}` is a sealed record: its sources are frozen, and \
				 `attest` never seals or reseals. A correction is a new, \
				 superseding record",
				document = context.document(document),
			),
			Self::AlreadySealed { document, at, zone } => write!(
				formatter,
				"`{document}` was already sealed at {at}. A correction is a new, \
				 superseding record",
				document = context.document(document),
				at = zone.display_instant(*at),
			),
			Self::NotCanonical { path, reason } => write!(
				formatter,
				"cannot canonicalize `{shown}`: {problem}; no oid was guessed",
				shown = context.path(path),
				problem = canonical_problem(context, path, reason),
			),
			Self::NothingSelected { document } => write!(
				formatter,
				"the selection names no source of `{document}`; name at least \
				 one declared path or pattern, or select all of them",
				document = context.document(document),
			),
			Self::UnknownSource {
				document,
				selector,
				declared,
			} => write!(
				formatter,
				"`{document}` declares no source `{selector}`; its sources are \
				 {declared}",
				document = context.document(document),
				selector = escape_controls(selector),
				declared = quoted(declared),
			),
			Self::MissingSource {
				document,
				declared,
				path,
				spellings,
			} => write!(
				formatter,
				"the source `{declared}` of `{document}` is `{path}`, which is \
				 not tracked in this snapshot. {advice}",
				document = context.document(document),
				path = context.path(path),
				advice = spelling_advice(context, spellings).unwrap_or_else(|| {
					"Restore the file or correct the path; only a pattern's \
					 membership can acknowledge a removal"
						.to_owned()
				}),
			),
			Self::LockfileSource { document, declared } => write!(
				formatter,
				"the source `{declared}` of `{document}` names a Source Sentry \
				 lockfile. A lockfile cannot be a source: recording a review \
				 rewrites it and makes the document stale again. Choose a \
				 source file instead",
				document = context.document(document),
			),
			Self::UnmergedSources { document, paths } => write!(
				formatter,
				"`{document}` cannot be attested while git lists {files} as \
				 unmerged. Resolve the conflict and stage the resolution with \
				 `{stage}` first",
				document = context.document(document),
				files = quoted(paths.iter().map(|path| context.path(path))),
				stage = context.command(&Suggestion::StageResolution(paths)),
			),
			Self::EmptyPattern { document, pattern } => write!(
				formatter,
				"the new pattern `{pattern}` of `{document}` matches no tracked \
				 file, and a new pattern that matches nothing is never \
				 recorded. Correct the pattern, or add its files to git first",
				document = context.document(document),
			),
			Self::UnattestedEmptyPattern { document, pattern } => write!(
				formatter,
				"the pattern `{pattern}` of `{document}` matches no tracked file \
				 and was never attested, so it has nothing to review. Correct the \
				 pattern, add its files to git, or remove it with `untrack`",
				document = context.document(document),
			),
			Self::SubmoduleSource {
				document,
				declared,
				path,
			}
			| Self::SourceInsideSubmodule {
				document,
				declared,
				path,
			} => write!(
				formatter,
				"the source `{declared}` of `{document}` {relation} `{path}`, which \
				 is a submodule. Source Sentry does not support submodules: \
				 name files outside it, or narrow the pattern to leave it out",
				document = context.document(document),
				path = context.path(path),
				relation = if matches!(self, Self::SourceInsideSubmodule { .. }) {
					"lies inside"
				} else {
					"names"
				},
			),
			Self::PatternInsideSubmodule {
				document,
				pattern,
				path,
			} => write!(
				formatter,
				"the pattern `{pattern}` of `{document}` lies inside `{path}`, \
				 which is a submodule. Files there belong to the submodule, \
				 so the pattern cannot match files in the parent repository. \
				 Name files outside it",
				document = context.document(document),
				path = context.path(path),
			),
			Self::ExpectationMismatch {
				document,
				mismatches,
			} => write!(
				formatter,
				"the snapshot does not match the expectations for \
				 `{document}`:\n{mismatches}\nRun `diff` again, and have the \
				 changes reviewed",
				document = context.document(document),
				mismatches =
					lines(mismatches.iter().map(|mismatch| mismatch.display(context))),
			),
			Self::NothingToAttest { document } => write!(
				formatter,
				"nothing to attest: `{document}` has no source in the \
				 selection. Pass the reread option to record a review of the \
				 whole document",
				document = context.document(document),
			),
			Self::RemoteRecord { document } => write!(
				formatter,
				"`{document}` is a remote document, and remote documents cannot \
				 be records",
				document = context.document(document),
			),
			Self::OnFileRecord { document } => write!(
				formatter,
				"`{shown}` is tracked on-file, but records are tracked through \
				 lockfiles only. Move it into a lockfile with `{command}` \
				 first, then seal it",
				shown = context.document(document),
				command = context.command(&Suggestion::TrackInLockfile(document)),
			),
			Self::RecordToOnFile { document } => write!(
				formatter,
				"`{document}` is a sealed record, and records are tracked \
				 through lockfiles only; move it to another lockfile instead",
				document = context.document(document),
			),
			Self::SealLivingHead { document, series } => write!(
				formatter,
				"`{document}` is the living head of the series `{series}`, and a \
				 `living` series whose newest entry is sealed is an error. Add a \
				 successor first; this entry can be sealed once it is a \
				 predecessor",
				document = context.document(document),
			),
			Self::RetireLivingHead {
				document,
				series,
				config,
			} => write!(
				formatter,
				"`{document}` is the living head of the series `{series}`. \
				 Retiring it requires retiring the series, which is defined in \
				 {config}: remove the series there first. A head created by \
				 mistake is replaced by adding a new successor",
				document = context.document(document),
				config = config.as_ref().map_or_else(
					|| "the built-in defaults".to_owned(),
					|config| context.path(config)
				),
			),
			Self::OnFileRetire { document } => write!(
				formatter,
				"`{document}` is tracked on-file, so it needs no tombstone: \
				 deleting the file, or its `source-sentry` key, removes its \
				 claim. Only lockfile entries are retired",
				document = context.document(document),
			),
			Self::AlreadyClaimed { document, sites } => write!(
				formatter,
				"`{document}` is already tracked ({sites}), and a second claim \
				 would be a double claim. Use `track --from` to move it",
				document = context.document(document),
				sites = list(sites.iter().map(|site| context.location(site))),
			),
			Self::NotADocument { path } => write!(
				formatter,
				"`{path}` is one of Source Sentry's own files (a file under \
				 `.source-sentry/`, a lockfile or a directory config), never a \
				 document",
				path = context.path(path),
			),
			Self::DocumentNotFound { path, spellings } => write!(
				formatter,
				"`{path}` is not tracked in this snapshot{advice}",
				path = context.path(path),
				advice = spelling_advice(context, spellings).map_or_else(
					|| "; add it to git first".to_owned(),
					|advice| format!(". {advice}"),
				),
			),
			Self::NotDeclarationCapable { document, adapter } => write!(
				formatter,
				"`{document}` is read as {adapter}, which cannot carry an \
				 on-file declaration; track it in a lockfile instead",
				document = context.document(document),
				adapter = adapter.map_or("no adapter", Adapter::name),
			),
			Self::UsedAsSource {
				document,
				dependents,
			} => write!(
				formatter,
				"`{document}` is a source of {dependents}, so it must be tracked \
				 through a lockfile: attesting an on-file document rewrites it, \
				 which would make every document that depends on it stale",
				document = context.document(document),
				dependents = quoted(
					dependents
						.iter()
						.map(|dependent| context.document(dependent))
				),
			),
			Self::TargetMismatch { document, target } => write!(
				formatter,
				"`{document}` cannot be tracked {target}: local documents are \
				 tracked on-file or in a local lockfile, and remote documents in \
				 an owner lockfile",
				document = context.document(document),
				target = target.display(context),
			),
			Self::InvalidSource {
				document,
				declared,
				error,
			} => write!(
				formatter,
				"the source `{declared}` of `{document}` is invalid: {error}",
				declared = escape_controls(declared),
				document = context.document(document),
			),
			Self::DuplicateSource {
				document,
				first,
				declared,
				pattern,
			} => write!(
				formatter,
				"the sources `{first}` and `{declared}` of `{document}` name the \
				 same {kind}; declare it once",
				document = context.document(document),
				kind = if *pattern { "pattern" } else { "file" },
			),
			Self::SelfDependency { document, declared } => write!(
				formatter,
				"the source `{declared}` is `{document}` itself, and a document \
				 cannot be its own source",
				document = context.document(document),
			),
			Self::UndeclaredClass { class } => write!(
				formatter,
				"class `{class}` is not declared. Declare it under \
				 `define.classes` in {config}",
				config = context
					.file_in(&context.project(), &format!("{DIR_NAME}/{CONFIG_NAME}")),
			),
			Self::EmptyOwner => {
				formatter.write_str("owner identifiers cannot be empty")
			}
			Self::InvalidOwner { owner } => write!(
				formatter,
				"`{}` is not a valid owner identifier. {}",
				escape_controls(owner),
				OwnerProblem::ControlCharacter.correction()
			),
			Self::InvalidOwnerName { owner } => write!(
				formatter,
				"`{}` cannot name an owner lockfile; {}",
				escape_controls(owner),
				crate::model::owner_name_rule(owner)
			),
			Self::InvalidOwnerLockfileName { path, owner } => write!(
				formatter,
				"{path}: {message}",
				path = context.path(path),
				message = crate::model::invalid_owner_lockfile_name(owner),
			),
			Self::InvalidReviewer { reviewer, reason } => write!(
				formatter,
				"the reviewer `{}` cannot be written: {reason}",
				escape_controls(reviewer)
			),
			Self::InvalidSchedule(error) => {
				write!(formatter, "the schedule is invalid: {error}")
			}
			Self::GraceOutOfRange { days } => write!(
				formatter,
				"a grace period of {days} days leads past the end of the \
				 supported calendar, in December 9999, so no deadline could be \
				 computed. Shorten the grace period",
			),
			Self::NoDueDate { rule, error } => write!(
				formatter,
				"the {rule} has no due date that can be computed: {error}. Choose \
				 a start date and a rule with a due date in the next 400 years",
			),
			Self::UrlNotRemote { document } => write!(
				formatter,
				"`{document}` is a local document; only remote documents carry \
				 a `url`",
				document = context.document(document),
			),
			Self::EmptyUrl => formatter
				.write_str("the url is blank; omit it if the document has none"),
			Self::NotAnAncestor {
				document,
				directory,
			} => write!(
				formatter,
				"`{directory}` does not contain `{document}`, and a lockfile \
				 lists only documents inside its directory",
				document = context.path(document),
				directory = context.path(directory),
			),
			Self::NearerLockfile {
				document,
				directory,
				nearest,
			} => write!(
				formatter,
				"{nearest} is nearer to `{document}` than `{directory}`, and \
				 only the nearest lockfile may list a document. Use that \
				 lockfile, or a directory below it",
				document = context.path(document),
				directory = context.path(directory),
				nearest = context.path(nearest),
			),
			Self::StrandedEntries {
				lockfile,
				directory,
				documents,
			} => write!(
				formatter,
				"the lockfile with authority below `{directory}` changes, and \
				 {lockfile} would keep entries there: {documents}. Move them in \
				 the same `track --from`",
				lockfile = context.path(lockfile),
				directory = context.path(directory),
				documents =
					quoted(documents.iter().map(|document| context.document(document))),
			),
			Self::InvalidLockfile { path, error } => write!(
				formatter,
				"{path} cannot be used: {error}. Correct it first",
				path = context.path(path),
				error = error.display(context),
			),
			Self::LockfileDeleted { path, documents } => write!(
				formatter,
				"{shown} was deleted from the working tree, but git's index still \
				 holds it, {held}. Restore it with `{restore}`, or stage its \
				 deletion with `{unstage}` if its entries are meant to go, and \
				 run the command again",
				shown = context.path(path),
				held = if documents.is_empty() {
					"and this command could lose its entries".to_owned()
				} else {
					format!(
						"and this command would lose its entries for {}",
						quoted(documents.iter().map(|document| context.document(document)))
					)
				},
				restore = context.command(&Suggestion::Restore(path)),
				unstage = context.command(&Suggestion::StageDeletion(path)),
			),
			Self::LockfileUnmerged { path } => write!(
				formatter,
				"{shown} is missing from the working tree, and git lists it as \
				 unmerged. Resolve the conflict and stage the lockfile with \
				 `{stage}`, or stage its deletion with `{unstage}` if its entries \
				 are meant to go, and run the command again",
				shown = context.path(path),
				stage = context
					.command(&Suggestion::StageResolution(std::slice::from_ref(path))),
				unstage = context.command(&Suggestion::StageDeletion(path)),
			),
			Self::InvalidFrontmatter { document, error } => write!(
				formatter,
				"the frontmatter of `{document}` cannot be rewritten: {error}",
				document = context.path(document),
			),
			Self::RoundTrip { path } => write!(
				formatter,
				"{path} would not read back as planned, so nothing was planned; \
				 this is a bug in Source Sentry",
				path = context.path(path),
			),
			Self::WrongOrigin {
				document,
				expected,
				actual,
			} => write!(
				formatter,
				"`{document}` is tracked {actual}, not {expected}",
				document = context.document(document),
				actual = actual.display(context),
				expected = expected.display(context),
			),
			Self::SamePlacement {
				document,
				placement,
			} => write!(
				formatter,
				"`{document}` is already tracked {placement}",
				document = context.document(document),
				placement = placement.display(context),
			),
			Self::NothingToMove => {
				formatter.write_str("name at least one document to move")
			}
			Self::RepeatedDocument { document } => write!(
				formatter,
				"`{document}` is named more than once",
				document = context.document(document),
			),
			Self::TombstoneConflict { document, from, to } => write!(
				formatter,
				"`{document}` has tombstones in both {from} and {to}; resolve \
				 one of them in review first",
				document = context.document(document),
				from = context.path(from),
				to = context.path(to),
			),
			Self::WouldIntroduce { diagnostics } => write!(
				formatter,
				"the change would introduce these errors, so nothing was \
				 planned:\n{diagnostics}",
				diagnostics = lines(
					diagnostics
						.iter()
						.map(|diagnostic| context.diagnostic(diagnostic))
				),
			),
			Self::ExistingInvalidConfigs { errors } => write!(
				formatter,
				"the configs are invalid:\n{errors}",
				errors = lines(errors.iter().map(|error| error.display(context))),
			),
			Self::InvalidContexts { diagnostics } => write!(
				formatter,
				"the configs are invalid:\n{errors}",
				errors = lines(
					diagnostics
						.iter()
						.map(|diagnostic| context.diagnostic(diagnostic))
				),
			),
			Self::InvalidConfigs { errors } => write!(
				formatter,
				"the configs would no longer load after the change, so nothing \
				 was planned:\n{errors}",
				errors = lines(errors.iter().map(|error| error.display(context))),
			),
			Self::NotACandidate { path, spellings } => write!(
				formatter,
				"`{path}` is not an unclaimed candidate{advice}",
				path = context.path(path),
				advice = spelling_advice(context, spellings).map_or_else(
					|| {
						"; `init` registers only files that a root's scan finds and \
						 nothing claims"
							.to_owned()
					},
					|advice| format!(". {advice}"),
				),
			),
			Self::UnreadableSchema { path, reason } => write!(
				formatter,
				"{path} has no readable schema: {reason}. Correct it first",
				path = context.path(path),
			),
			Self::UnknownSchema {
				path,
				found,
				current,
			} => write!(
				formatter,
				"{path} uses lockfile schema {found}, which this version of \
				 Source Sentry does not know; it reads schema {current}. Use a \
				 version of Source Sentry that supports it",
				path = context.path(path),
			),
		}
	}
}

/// Writes the refusal with the paths the repository records.
impl fmt::Display for MutateError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.write(&RecordedPaths, formatter)
	}
}

/// A re-expression or schedule error is the source of the refusal that
/// wraps it. A backend error stands in for the refusal, so its source is
/// the backend error's own.
impl Error for MutateError {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::CannotRenameSource { error, .. }
			| Self::CannotInherit { error, .. } => Some(error),
			Self::Backend(error) => error.source(),
			Self::InvalidSchedule(error) | Self::NoDueDate { error, .. } => {
				Some(error)
			}
			_ => None,
		}
	}
}

/// Converts a backend failure into the refusal that stands for it.
impl From<BackendError> for MutateError {
	fn from(error: BackendError) -> Self {
		Self::Backend(error)
	}
}

/// Converts a schedule that evaluation would reject into a refusal.
impl From<ScheduleError> for MutateError {
	fn from(error: ScheduleError) -> Self {
		Self::InvalidSchedule(error)
	}
}

/// Converts project configuration failures into ordinary mutation refusals.
impl From<LoadError> for MutateError {
	fn from(error: LoadError) -> Self {
		match error {
			LoadError::Backend(error) => Self::Backend(error),
			LoadError::Invalid(errors) => Self::ExistingInvalidConfigs { errors },
		}
	}
}

/// One difference between the expectations and the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
	/// The snapshot has this state, which no expectation names, such as a
	/// pattern addition the reviewer did not see.
	Unexpected(Expectation),
	/// An expectation the snapshot does not meet.
	Differs {
		/// What was expected.
		expected: Expectation,
		/// What the snapshot holds for the same path, or `None` when the path
		/// is not part of the selection at all.
		actual: Option<Expectation>,
	},
	/// The expectations name this path more than once.
	Repeated(RepoPath),
}

impl Mismatch {
	/// This difference with its paths shown by `paths`.
	pub fn display<'a, P: PathDisplay + ?Sized>(
		&'a self,
		paths: &'a P,
	) -> impl fmt::Display + 'a {
		fmt::from_fn(move |formatter| match self {
			Self::Unexpected(actual) => write!(
				formatter,
				"`{}` is in the snapshot, but no expectation names it",
				actual.display(paths)
			),
			Self::Differs {
				expected,
				actual: Some(actual),
			} => write!(
				formatter,
				"expected `{}`, found `{}`",
				expected.display(paths),
				actual.display(paths)
			),
			Self::Differs {
				expected,
				actual: None,
			} => write!(
				formatter,
				"expected `{}`, but `{}` is not part of the selection",
				expected.display(paths),
				paths.path(expected.path())
			),
			Self::Repeated(path) => {
				write!(formatter, "`{}` is named more than once", paths.path(path))
			}
		})
	}
}

/// Writes the difference with the paths the repository records.
impl fmt::Display for Mismatch {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		self.display(&RecordedPaths).fmt(formatter)
	}
}

/// Why `path` has no canonical oid, and how to fix it, with the command
/// shown by `context`.
pub fn canonical_problem<C: RenderContext + ?Sized>(
	context: &C,
	path: &RepoPath,
	reason: &Refusal,
) -> String {
	match reason {
		Refusal::UnsupportedFilter {
			filter,
			attribute_origin,
		} => format!(
			"unsupported clean filter {filter} ({attribute_origin}). Run `{}` to \
			 evaluate committed blobs, or use a supported conversion",
			context.command(&Suggestion::CheckHead)
		),
		Refusal::UnsupportedLfsExtension => {
			"its Git LFS pointer uses extensions, which are not supported".to_owned()
		}
		Refusal::CrlfInIndex => format!(
			"the index holds it with CRLF line endings although its attributes \
			 ask git to normalize it. Run `{}`",
			context.command(&Suggestion::Renormalize(path))
		),
		Refusal::CrlfInUnmergedIndex => format!(
			"the conflicted index holds it with CRLF line endings although its \
			 attributes ask git to normalize it. Resolve the conflict, stage \
			 the resolution with `{}`, then run `{}`",
			context.command(&Suggestion::StageResolution(std::slice::from_ref(path))),
			context.command(&Suggestion::Renormalize(path))
		),
		Refusal::Submodule => {
			"it is a submodule, and submodules are not supported".to_owned()
		}
	}
}

/// The advice for a path that is not tracked as it is written, when
/// `spellings` holds the tracked paths that differ from it only in letter
/// case: a sentence without its full stop, or none when there are none.
pub fn spelling_advice<P: PathDisplay + ?Sized>(
	paths: &P,
	spellings: &[RepoPath],
) -> Option<String> {
	let known = quoted(spellings.iter().map(|path| paths.path(path)));

	match spellings {
		[] => None,
		[_] => Some(format!(
			"Paths are case-sensitive, and the tracked spelling is {known}; \
			 correct the path"
		)),
		_ => Some(format!(
			"Paths are case-sensitive, and the tracked spellings are {known}; \
			 use one of them"
		)),
	}
}

/// Items in backticks, separated by commas.
fn quoted<T: fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
	items
		.into_iter()
		.map(|item| format!("`{item}`"))
		.collect::<Vec<_>>()
		.join(", ")
}

/// Items separated by commas.
fn list<T: fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
	items
		.into_iter()
		.map(|item| item.to_string())
		.collect::<Vec<_>>()
		.join(", ")
}

/// Items on lines of their own, each indented and bulleted. Items that read
/// the same, such as two authority failures that lead to the same advice,
/// share one line.
fn lines<T: fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
	let mut kept: Vec<String> = Vec::new();
	for item in items {
		let line = format!("  - {item}");
		if !kept.contains(&line) {
			kept.push(line);
		}
	}

	kept.join("\n")
}
