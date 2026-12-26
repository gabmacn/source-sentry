//! The exact text and sources of every mutation refusal, as `Display`
//! writes it with the paths the repository records.

use std::collections::BTreeSet;
use std::error::Error as _;
use std::fmt::Write as _;
use std::mem;

use super::super::{Expectation, Mismatch, MutateError, Placement, Target};
use crate::adapters::Adapter;
use crate::adapters::frontmatter::FrontmatterError;
use crate::adapters::lockfile::LockfileError;
use crate::claims::{Diagnostic, DiagnosticKind, Location};
use crate::config::{ConfigError, ConfigErrorKind};
use crate::evaluate::schedule::{ScheduleError, TimeZone};
use crate::model::{ClassName, DocumentId, PathError, RebaseError, RepoPath};
use crate::ports::{BackendError, BackendErrorKind, Refusal};
use crate::testing::fake_oid;

/// Every refusal, with variations for each branch of its message, whose
/// paths lie below `base`.
#[expect(
	clippy::too_many_lines,
	reason = "one fixture per refusal and per branch of its message"
)]
fn fixtures(base: &str) -> Vec<MutateError> {
	let path = |name: &str| {
		if base.is_empty() {
			RepoPath::new(name).unwrap()
		} else {
			RepoPath::new(&format!("{base}/{name}")).unwrap()
		}
	};
	let directory = || {
		if base.is_empty() {
			RepoPath::ROOT
		} else {
			RepoPath::new(base).unwrap()
		}
	};
	let local = |name: &str| DocumentId::Local(path(name));
	let remote = || DocumentId::Remote("google-drive:abc".parse().unwrap());
	let class = || ClassName::new("api").unwrap();
	let outside = || RepoPath::new("src/lib.rs").unwrap();
	let location = Location {
		file: path("source-sentry.lock"),
		line: Some(3),
		column: Some(7),
		field: Some("documents[\"a.md\"]".to_owned()),
	};
	let sites = vec![
		Location::file(path("a.md")),
		location.clone(),
		Location {
			file: outside(),
			line: None,
			column: None,
			field: Some("source-sentry".to_owned()),
		},
		Location {
			file: path("b.md"),
			line: Some(2),
			column: None,
			field: None,
		},
	];
	let diagnostics = || {
		vec![
			Diagnostic {
				kind: DiagnosticKind::DoubleClaim,
				message: "claimed twice".to_owned(),
				location: location.clone(),
				related: Vec::new(),
				document: None,
			},
			Diagnostic {
				kind: DiagnosticKind::InvalidLockfile,
				message: "broken".to_owned(),
				location: Location::file(outside()),
				related: Vec::new(),
				document: None,
			},
		]
	};
	let oid = || fake_oid(b"content");
	let present = |name: &str| Expectation::Present {
		path: path(name),
		oid: oid(),
	};
	let absent = |name: &str| Expectation::Absent { path: path(name) };
	let canonical = |reason| MutateError::NotCanonical {
		path: path("a.rs"),
		reason,
	};

	vec![
		MutateError::OutsideProject {
			document: local("a.md"),
			project: directory(),
			destination: outside(),
		},
		MutateError::DestinationClass {
			class: class(),
			project: path("sub"),
		},
		MutateError::RenameRefused {
			old: local("a.md"),
			new: remote(),
			reason: "the destination exists",
		},
		MutateError::RenamedCaseUntracked {
			new: path("B.md"),
			spellings: vec![path("b.md")],
		},
		MutateError::CannotRenameSource {
			document: local("a.md"),
			declared: "../x".to_owned(),
			error: RebaseError::Path(PathError::EscapesRepository("../x".to_owned())),
		},
		MutateError::CannotRenameSource {
			document: local("a.md"),
			declared: "*/../x".to_owned(),
			error: RebaseError::ParentAfterWildcard,
		},
		MutateError::CannotRenameSource {
			document: local("a.md"),
			declared: "*.rs".to_owned(),
			error: RebaseError::PatternDirectory(path("[x]")),
		},
		MutateError::CannotRenameSource {
			document: local("a.md"),
			declared: "[".to_owned(),
			error: RebaseError::Glob("unclosed".to_owned()),
		},
		MutateError::RenameMemberConflict {
			document: local("a.md"),
			pattern: "*.rs".to_owned(),
			path: outside(),
		},
		MutateError::CannotInherit {
			document: local("b.md"),
			predecessor: path("a.md"),
			declared: "*.rs".to_owned(),
			error: RebaseError::PatternDirectory(outside()),
		},
		MutateError::Backend(BackendError::new(
			BackendErrorKind::Io,
			std::io::Error::other("Access is denied"),
		)),
		MutateError::NotTracked {
			document: local("a.md"),
			retired: false,
			spellings: Vec::new(),
		},
		MutateError::NotTracked {
			document: remote(),
			retired: true,
			spellings: Vec::new(),
		},
		MutateError::DoubleClaim {
			document: local("a.md"),
			sites: sites.clone(),
		},
		MutateError::DocumentHasErrors {
			document: local("a.md"),
			diagnostics: diagnostics(),
		},
		MutateError::SourceNotDeclared {
			document: local("a.md"),
			declared: "x.rs".to_owned(),
			spellings: Vec::new(),
		},
		MutateError::RepeatedSource {
			document: local("a.md"),
			declared: "x.rs".to_owned(),
		},
		MutateError::Sealed {
			document: local("a.md"),
		},
		MutateError::AlreadySealed {
			document: local("a.md"),
			at: "2026-01-02T03:04:05Z".parse().unwrap(),
			zone: TimeZone::utc(),
		},
		canonical(Refusal::UnsupportedFilter {
			filter: "lfs".to_owned(),
			attribute_origin: ".gitattributes:1".to_owned(),
		}),
		canonical(Refusal::UnsupportedLfsExtension),
		canonical(Refusal::CrlfInIndex),
		canonical(Refusal::Submodule),
		MutateError::NothingSelected {
			document: local("a.md"),
		},
		MutateError::UnknownSource {
			document: local("a.md"),
			selector: "y.rs".to_owned(),
			declared: vec!["x.rs".to_owned(), "*.md".to_owned()],
		},
		MutateError::MissingSource {
			document: local("a.md"),
			declared: "../src/lib.rs".to_owned(),
			path: outside(),
			spellings: Vec::new(),
		},
		MutateError::LockfileSource {
			document: local("a.md"),
			declared: "source-sentry.lock".to_owned(),
		},
		MutateError::UnmergedSources {
			document: local("a.md"),
			paths: vec![path("a.rs"), outside()],
		},
		MutateError::EmptyPattern {
			document: local("a.md"),
			pattern: "*.none".to_owned(),
		},
		MutateError::UnattestedEmptyPattern {
			document: local("a.md"),
			pattern: "*.none".to_owned(),
		},
		MutateError::SubmoduleSource {
			document: local("a.md"),
			declared: "vendor/**".to_owned(),
			path: path("vendor/lib"),
		},
		MutateError::ExpectationMismatch {
			document: local("a.md"),
			mismatches: vec![
				Mismatch::Unexpected(present("x.rs")),
				Mismatch::Differs {
					expected: present("x.rs"),
					actual: Some(absent("x.rs")),
				},
				Mismatch::Differs {
					expected: absent("y.rs"),
					actual: None,
				},
				Mismatch::Repeated(outside()),
			],
		},
		MutateError::NothingToAttest {
			document: local("a.md"),
		},
		MutateError::RemoteRecord { document: remote() },
		MutateError::OnFileRecord {
			document: local("a.md"),
		},
		MutateError::OnFileRecord {
			document: local("-dash file.md"),
		},
		MutateError::OnFileRecord { document: remote() },
		MutateError::RecordToOnFile {
			document: local("a.md"),
		},
		MutateError::SealLivingHead {
			document: local("a.md"),
			series: "adr".to_owned(),
		},
		MutateError::RetireLivingHead {
			document: local("a.md"),
			series: "adr".to_owned(),
			config: None,
		},
		MutateError::RetireLivingHead {
			document: local("a.md"),
			series: "adr".to_owned(),
			config: Some(path(".source-sentry/source-sentry.yaml")),
		},
		MutateError::OnFileRetire {
			document: local("a.md"),
		},
		MutateError::AlreadyClaimed {
			document: local("a.md"),
			sites,
		},
		MutateError::NotADocument {
			path: path("source-sentry.lock"),
		},
		MutateError::DocumentNotFound {
			path: outside(),
			spellings: Vec::new(),
		},
		MutateError::NotDeclarationCapable {
			document: local("a.pdf"),
			adapter: None,
		},
		MutateError::NotDeclarationCapable {
			document: local("a.bin"),
			adapter: Some(Adapter::Opaque),
		},
		MutateError::UsedAsSource {
			document: local("a.md"),
			dependents: vec![local("b.md"), remote(), DocumentId::Local(outside())],
		},
		MutateError::TargetMismatch {
			document: remote(),
			target: Target::OnFile,
		},
		MutateError::TargetMismatch {
			document: remote(),
			target: Target::Lockfile { directory: None },
		},
		MutateError::TargetMismatch {
			document: remote(),
			target: Target::Lockfile {
				directory: Some(directory()),
			},
		},
		MutateError::TargetMismatch {
			document: remote(),
			target: Target::Lockfile {
				directory: Some(RepoPath::ROOT),
			},
		},
		MutateError::TargetMismatch {
			document: local("a.md"),
			target: Target::Remote {
				project: directory(),
				owner: "acme".to_owned(),
			},
		},
		MutateError::InvalidSource {
			document: local("a.md"),
			declared: "C:/x".to_owned(),
			error: PathError::FilesystemAbsolute("C:/x".to_owned()),
		},
		MutateError::DuplicateSource {
			document: local("a.md"),
			first: "x.rs".to_owned(),
			declared: "./x.rs".to_owned(),
			pattern: false,
		},
		MutateError::DuplicateSource {
			document: local("a.md"),
			first: "*.rs".to_owned(),
			declared: "./*.rs".to_owned(),
			pattern: true,
		},
		MutateError::SelfDependency {
			document: local("a.md"),
			declared: "a.md".to_owned(),
		},
		MutateError::UndeclaredClass { class: class() },
		MutateError::EmptyOwner,
		MutateError::InvalidOwner {
			owner: "ops\nforged".to_owned(),
		},
		MutateError::InvalidOwnerName {
			owner: ".acme".to_owned(),
		},
		MutateError::InvalidReviewer {
			reviewer: "a\nb".to_owned(),
			reason: "it spans lines",
		},
		MutateError::InvalidSchedule(ScheduleError::UnknownTimeZone(
			"Mars/Base".to_owned(),
		)),
		MutateError::GraceOutOfRange { days: u32::MAX },
		MutateError::NoDueDate {
			rule: "cadence",
			error: ScheduleError::OutOfRange,
		},
		MutateError::UrlNotRemote {
			document: local("a.md"),
		},
		MutateError::EmptyUrl,
		MutateError::NotAnAncestor {
			document: outside(),
			directory: directory(),
		},
		MutateError::NearerLockfile {
			document: path("sub/a.md"),
			directory: RepoPath::ROOT,
			nearest: path("sub/source-sentry.lock"),
		},
		MutateError::StrandedEntries {
			lockfile: path("source-sentry.lock"),
			directory: path("sub"),
			documents: vec![local("sub/a.md"), remote()],
		},
		MutateError::InvalidLockfile {
			path: path("source-sentry.lock"),
			error: LockfileError::OutsideDirectory {
				path: outside(),
				directory: directory(),
			},
		},
		MutateError::InvalidLockfile {
			path: path("source-sentry.lock"),
			error: LockfileError::UnsupportedSchema {
				found: "9".to_owned(),
			},
		},
		MutateError::LockfileDeleted {
			path: path("source-sentry.lock"),
			documents: vec![local("a.md"), remote()],
		},
		MutateError::LockfileDeleted {
			path: path("source-sentry.lock"),
			documents: Vec::new(),
		},
		MutateError::LockfileUnmerged {
			path: path("source-sentry.lock"),
		},
		MutateError::InvalidFrontmatter {
			document: path("a.md"),
			error: FrontmatterError::Unlocatable { line: 4 },
		},
		MutateError::RoundTrip {
			path: path("source-sentry.lock"),
		},
		MutateError::WrongOrigin {
			document: local("a.md"),
			expected: Box::new(Placement::OnFile),
			actual: Box::new(Placement::Lockfile {
				directory: directory(),
			}),
		},
		MutateError::WrongOrigin {
			document: local("a.md"),
			expected: Box::new(Placement::Lockfile {
				directory: RepoPath::ROOT,
			}),
			actual: Box::new(Placement::Lockfile {
				directory: outside(),
			}),
		},
		MutateError::SamePlacement {
			document: remote(),
			placement: Placement::Remote {
				project: directory(),
				owner: "acme".to_owned(),
			},
		},
		MutateError::NothingToMove,
		MutateError::RepeatedDocument {
			document: local("a.md"),
		},
		MutateError::TombstoneConflict {
			document: local("sub/a.md"),
			from: path("source-sentry.lock"),
			to: path("sub/source-sentry.lock"),
		},
		MutateError::WouldIntroduce {
			diagnostics: diagnostics(),
		},
		MutateError::InvalidConfigs {
			errors: vec![
				ConfigError {
					file: path("preset.yaml"),
					position: None,
					setting: Some("documents.ignore[1]".to_owned()),
					import_chain: vec![
						path(".source-sentry/source-sentry.yaml"),
						outside(),
					],
					kind: ConfigErrorKind::NotUtf8,
					correction: Some("Use '*.md'".to_owned()),
				},
				ConfigError {
					file: outside(),
					position: None,
					setting: None,
					import_chain: Vec::new(),
					kind: ConfigErrorKind::NotUtf8,
					correction: None,
				},
			],
		},
		MutateError::NotACandidate {
			path: path("a.md"),
			spellings: Vec::new(),
		},
		MutateError::UnreadableSchema {
			path: path("source-sentry.lock"),
			reason: "no `schema` field".to_owned(),
		},
		MutateError::UnknownSchema {
			path: path("source-sentry.lock"),
			found: 9,
			current: 2,
		},
	]
}

/// Each refusal's message, then each source in its chain, one per line.
fn transcript(
	errors: &[MutateError],
	render: impl Fn(&MutateError) -> String,
) -> String {
	let mut text = String::new();
	for error in errors {
		let _ = writeln!(text, "{}", render(error));
		let mut source = error.source();
		while let Some(cause) = source {
			let _ = writeln!(text, "  source: {cause}");
			source = cause.source();
		}
	}
	text
}

/// The fixtures include every variant.
#[test]
fn the_fixtures_cover_every_refusal() {
	let kinds: BTreeSet<_> = fixtures("")
		.iter()
		.map(|error| format!("{:?}", mem::discriminant(error)))
		.collect();

	assert_eq!(kinds.len(), 69);
}

/// Refusals about files at the repository root.
#[test]
fn refusals_at_the_root_display_exactly() {
	let text = transcript(&fixtures(""), ToString::to_string);

	assert_eq!(text, AT_ROOT, "\n{text}");
}

/// Refusals about files in a directory.
#[test]
fn refusals_in_a_directory_display_exactly() {
	let text = transcript(&fixtures("docs"), ToString::to_string);

	assert_eq!(text, IN_DIRECTORY, "\n{text}");
}

/// The expected transcript of [`refusals_at_the_root_display_exactly`].
const AT_ROOT: &str = r#"`a.md` belongs to project /, so its declaration cannot be placed in src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
destination project sub does not define class `api`; declare or import the class before moving the declaration
cannot rename `a.md` to `google-drive:abc`: the destination exists
git does not track `B.md`, but it tracks `b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
cannot rename `a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
  source: `../x` climbs above the repository root
cannot rename `a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
  source: `..` follows a wildcard; write the directories out instead
cannot rename `a.md`: cannot re-express source `*.rs`: the directory `[x]` contains glob metacharacters
  source: the directory `[x]` contains glob metacharacters
cannot rename `a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
  source: invalid glob syntax: unclosed
the pattern `*.rs` of `a.md` already reviews `src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
cannot register `b.md`: cannot inherit source `*.rs` from `a.md`: the directory `src/lib.rs` contains glob metacharacters
  source: the directory `src/lib.rs` contains glob metacharacters
the repository backend failed (a file could not be read)
  source: Access is denied
`a.md` is not tracked. Register it with `track` first
`google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
`a.md` is claimed 4 times (a.md, source-sentry.lock:3:7 `documents["a.md"]`, src/lib.rs `source-sentry`, b.md:2). Keep one declaration and remove the others first
`a.md` has errors to fix first:
  - integrity-error [double-claim] source-sentry.lock:3:7 `documents["a.md"]`: claimed twice
  - configuration-error [invalid-lockfile] src/lib.rs: broken
`a.md` declares no source `x.rs`; `explain` lists the sources it declares
the source `x.rs` of `a.md` is named more than once; name it once
`a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
`a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
cannot canonicalize `a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
cannot canonicalize `a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
cannot canonicalize `a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git add --renormalize .`; no oid was guessed
cannot canonicalize `a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
the selection names no source of `a.md`; name at least one declared path or pattern, or select all of them
`a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
the source `../src/lib.rs` of `a.md` is `src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
the source `source-sentry.lock` of `a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
`a.md` cannot be attested while git lists `a.rs`, `src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git --literal-pathspecs add -- a.rs src/lib.rs` first
the new pattern `*.none` of `a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
the pattern `*.none` of `a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
the source `vendor/**` of `a.md` names `vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
the snapshot does not match the expectations for `a.md`:
  - `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `x.rs@absent`
  - expected `y.rs@absent`, but `y.rs` is not part of the selection
  - `src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
nothing to attest: `a.md` has no source in the selection. Pass the reread option to record a review of the whole document
`google-drive:abc` is a remote document, and remote documents cannot be records
`a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
`a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
`a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
`a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in .source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
`a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
`a.md` is already tracked (a.md, source-sentry.lock:3:7 `documents["a.md"]`, src/lib.rs `source-sentry`, b.md:2), and a second claim would be a double claim. Use `track --from` to move it
`source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
`src/lib.rs` is not tracked in this snapshot; add it to git first
`a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
`a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
`a.md` is a source of `b.md`, `google-drive:abc`, `src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
`google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`a.md` cannot be tracked in the owner lockfile of `acme` in project /: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
the source `C:/x` of `a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
the sources `x.rs` and `./x.rs` of `a.md` name the same file; declare it once
the sources `*.rs` and `./*.rs` of `a.md` name the same pattern; declare it once
the source `a.md` is `a.md` itself, and a document cannot be its own source
class `api` is not declared. Declare it under `define.classes` in .source-sentry/source-sentry.yaml
owner identifiers cannot be empty
`ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
`.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
the reviewer `a\nb` cannot be written: it spans lines
the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
  source: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
  source: a date or instant falls outside the supported calendar
`a.md` is a local document; only remote documents carry a `url`
the url is blank; omit it if the document has none
`/` does not contain `src/lib.rs`, and a lockfile lists only documents inside its directory
sub/source-sentry.lock is nearer to `sub/a.md` than `/`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
the lockfile with authority below `sub` changes, and source-sentry.lock would keep entries there: `sub/a.md`, `google-drive:abc`. Move them in the same `track --from`
source-sentry.lock cannot be used: `src/lib.rs` is not inside the lockfile's directory `/`. Correct it first
source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `a.md`, `google-drive:abc`. Restore it with `git --literal-pathspecs restore -- source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git --literal-pathspecs restore -- source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git --literal-pathspecs add -- source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
the frontmatter of `a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
`a.md` is tracked in source-sentry.lock, not on-file
`a.md` is tracked in src/lib.rs/source-sentry.lock, not in source-sentry.lock
`google-drive:abc` is already tracked in the owner lockfile of `acme` in project /
name at least one document to move
`a.md` is named more than once
`sub/a.md` has tombstones in both source-sentry.lock and sub/source-sentry.lock; resolve one of them in review first
the change would introduce these errors, so nothing was planned:
  - integrity-error [double-claim] source-sentry.lock:3:7 `documents["a.md"]`: claimed twice
  - configuration-error [invalid-lockfile] src/lib.rs: broken
the configs would no longer load after the change, so nothing was planned:
  - preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through .source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
  - src/lib.rs: the file is not valid UTF-8
`a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
source-sentry.lock has no readable schema: no `schema` field. Correct it first
source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
"#;

/// The expected transcript of [`refusals_in_a_directory_display_exactly`].
const IN_DIRECTORY: &str = r#"`docs/a.md` belongs to project docs, so its declaration cannot be placed in src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
destination project docs/sub does not define class `api`; declare or import the class before moving the declaration
cannot rename `docs/a.md` to `google-drive:abc`: the destination exists
git does not track `docs/B.md`, but it tracks `docs/b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
cannot rename `docs/a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
  source: `../x` climbs above the repository root
cannot rename `docs/a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
  source: `..` follows a wildcard; write the directories out instead
cannot rename `docs/a.md`: cannot re-express source `*.rs`: the directory `docs/[x]` contains glob metacharacters
  source: the directory `docs/[x]` contains glob metacharacters
cannot rename `docs/a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
  source: invalid glob syntax: unclosed
the pattern `*.rs` of `docs/a.md` already reviews `src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
cannot register `docs/b.md`: cannot inherit source `*.rs` from `docs/a.md`: the directory `src/lib.rs` contains glob metacharacters
  source: the directory `src/lib.rs` contains glob metacharacters
the repository backend failed (a file could not be read)
  source: Access is denied
`docs/a.md` is not tracked. Register it with `track` first
`google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
`docs/a.md` is claimed 4 times (docs/a.md, docs/source-sentry.lock:3:7 `documents["a.md"]`, src/lib.rs `source-sentry`, docs/b.md:2). Keep one declaration and remove the others first
`docs/a.md` has errors to fix first:
  - integrity-error [double-claim] docs/source-sentry.lock:3:7 `documents["a.md"]`: claimed twice
  - configuration-error [invalid-lockfile] src/lib.rs: broken
`docs/a.md` declares no source `x.rs`; `explain` lists the sources it declares
the source `x.rs` of `docs/a.md` is named more than once; name it once
`docs/a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
`docs/a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
cannot canonicalize `docs/a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
cannot canonicalize `docs/a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
cannot canonicalize `docs/a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git add --renormalize .`; no oid was guessed
cannot canonicalize `docs/a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
the selection names no source of `docs/a.md`; name at least one declared path or pattern, or select all of them
`docs/a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
the source `../src/lib.rs` of `docs/a.md` is `src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
the source `source-sentry.lock` of `docs/a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
`docs/a.md` cannot be attested while git lists `docs/a.rs`, `src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git --literal-pathspecs add -- docs/a.rs src/lib.rs` first
the new pattern `*.none` of `docs/a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
the pattern `*.none` of `docs/a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
the source `vendor/**` of `docs/a.md` names `docs/vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
the snapshot does not match the expectations for `docs/a.md`:
  - `docs/x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `docs/x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `docs/x.rs@absent`
  - expected `docs/y.rs@absent`, but `docs/y.rs` is not part of the selection
  - `src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
nothing to attest: `docs/a.md` has no source in the selection. Pass the reread option to record a review of the whole document
`google-drive:abc` is a remote document, and remote documents cannot be records
`docs/a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`docs/-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `track --from on-file` first, then seal it
`docs/a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
`docs/a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
`docs/a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
`docs/a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in docs/.source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
`docs/a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
`docs/a.md` is already tracked (docs/a.md, docs/source-sentry.lock:3:7 `documents["a.md"]`, src/lib.rs `source-sentry`, docs/b.md:2), and a second claim would be a double claim. Use `track --from` to move it
`docs/source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
`src/lib.rs` is not tracked in this snapshot; add it to git first
`docs/a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
`docs/a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
`docs/a.md` is a source of `docs/b.md`, `google-drive:abc`, `src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
`google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in docs/source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
`docs/a.md` cannot be tracked in the owner lockfile of `acme` in project docs: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
the source `C:/x` of `docs/a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
the sources `x.rs` and `./x.rs` of `docs/a.md` name the same file; declare it once
the sources `*.rs` and `./*.rs` of `docs/a.md` name the same pattern; declare it once
the source `a.md` is `docs/a.md` itself, and a document cannot be its own source
class `api` is not declared. Declare it under `define.classes` in .source-sentry/source-sentry.yaml
owner identifiers cannot be empty
`ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
`.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
the reviewer `a\nb` cannot be written: it spans lines
the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
  source: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
  source: a date or instant falls outside the supported calendar
`docs/a.md` is a local document; only remote documents carry a `url`
the url is blank; omit it if the document has none
`docs` does not contain `src/lib.rs`, and a lockfile lists only documents inside its directory
docs/sub/source-sentry.lock is nearer to `docs/sub/a.md` than `/`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
the lockfile with authority below `docs/sub` changes, and docs/source-sentry.lock would keep entries there: `docs/sub/a.md`, `google-drive:abc`. Move them in the same `track --from`
docs/source-sentry.lock cannot be used: `src/lib.rs` is not inside the lockfile's directory `docs`. Correct it first
docs/source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
docs/source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `docs/a.md`, `google-drive:abc`. Restore it with `git --literal-pathspecs restore -- docs/source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
docs/source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git --literal-pathspecs restore -- docs/source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
docs/source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git --literal-pathspecs add -- docs/source-sentry.lock`, or stage its deletion with `git --literal-pathspecs rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
the frontmatter of `docs/a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
docs/source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
`docs/a.md` is tracked in docs/source-sentry.lock, not on-file
`docs/a.md` is tracked in src/lib.rs/source-sentry.lock, not in source-sentry.lock
`google-drive:abc` is already tracked in the owner lockfile of `acme` in project docs
name at least one document to move
`docs/a.md` is named more than once
`docs/sub/a.md` has tombstones in both docs/source-sentry.lock and docs/sub/source-sentry.lock; resolve one of them in review first
the change would introduce these errors, so nothing was planned:
  - integrity-error [double-claim] docs/source-sentry.lock:3:7 `documents["a.md"]`: claimed twice
  - configuration-error [invalid-lockfile] src/lib.rs: broken
the configs would no longer load after the change, so nothing was planned:
  - docs/preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through docs/.source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
  - src/lib.rs: the file is not valid UTF-8
`docs/a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
docs/source-sentry.lock has no readable schema: no `schema` field. Correct it first
docs/source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
"#;
