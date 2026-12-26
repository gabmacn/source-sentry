//! The exact text, exit code and sources of every planner refusal, and
//! of the configuration and canonicalization failures that share its
//! rendering, as the CLI prints them from different directories.

use std::error::Error as _;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use source_sentry_core::adapters::Adapter;
use source_sentry_core::adapters::frontmatter::FrontmatterError;
use source_sentry_core::adapters::lockfile::LockfileError;
use source_sentry_core::claims::{Diagnostic, DiagnosticKind, Location};
use source_sentry_core::config::{ConfigError, ConfigErrorKind, LoadError};
use source_sentry_core::evaluate::schedule::{ScheduleError, TimeZone};
use source_sentry_core::model::{
	ClassName, DocumentId, PathError, RebaseError, RepoPath,
};
use source_sentry_core::mutate::{
	Expectation, Mismatch, MutateError, Placement, Target,
};
use source_sentry_core::ports::{
	BackendError, BackendErrorKind, HashAlgorithm, ObjectId, Refusal,
};
use source_sentry_git::{ApplyError, AssumeUnchangedPlaceholder, Unwritable};

use super::super::Failure;
use crate::commands::load;
use crate::workspace::Workspace;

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
	let oid = || {
		"sha1:ed7002b439e9ac845f22357d822bac1444730fbd"
			.parse()
			.unwrap()
	};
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

/// A lockfile that lists nothing.
const LOCKFILE: &str =
	"{\n  \"documents\": {},\n  \"retired\": {},\n  \"schema\": 1\n}\n";

/// A repository with a nested project, a nested lockfile and a few
/// documents, all in the index.
fn repository() -> tempfile::TempDir {
	let directory = tempfile::tempdir().unwrap();
	let root = directory.path();
	let files = [
		("docs/.source-sentry/source-sentry.yaml", "version: 1\n"),
		("docs/guide.md", "# Guide\n"),
		("docs/-dash file.md", "# Dash\n"),
		("docs/sub/source-sentry.lock", LOCKFILE),
		("docs/sub/deep/x.md", "# X\n"),
		("src/lib.rs", "fn a() {}\n"),
	];
	for (file, contents) in files {
		let file = root.join(file);
		std::fs::create_dir_all(file.parent().unwrap()).unwrap();
		std::fs::write(file, contents).unwrap();
	}

	for args in [&["init", "--quiet"][..], &["add", "--all"]] {
		let status = Command::new("git")
			.args(["-c", "core.autocrlf=false"])
			.args(args)
			.current_dir(root)
			.env_remove("GIT_DIR")
			.env_remove("GIT_WORK_TREE")
			.env_remove("GIT_INDEX_FILE")
			.status()
			.unwrap();
		assert!(status.success());
	}
	directory
}

/// Every refusal as the CLI prints it from `start`, with its exit code,
/// and again from a planner that read the inventory when that changes it.
/// The `-C` argument, which names a temporary directory, reads `<repo>`.
fn transcript(start: &Path, base: &str) -> String {
	let workspace = Workspace::open(Some(start)).unwrap();
	let snapshot = workspace.repository.working_tree_snapshot().unwrap();
	let (_, inventory) = load(&workspace, &snapshot).unwrap();
	let mut errors = fixtures(base);
	for document in ["docs/sub/deep/x.md", "docs/guide.md"] {
		errors.push(MutateError::OnFileRecord {
			document: DocumentId::Local(RepoPath::new(document).unwrap()),
		});
	}

	let mut text = String::new();
	for error in &errors {
		let failure = Failure::mutate(&workspace, error);
		let _ = writeln!(text, "[{}] {}", failure.code, failure.message);
		let read = Failure::mutate_in(&workspace, &inventory, error);
		assert_eq!(read.code, failure.code);
		if read.message != failure.message {
			let _ = writeln!(text, "  with the inventory: {}", read.message);
		}
	}
	anonymous(&text, start)
}

/// The configuration and canonicalization failures that render paths and
/// commands as refusals do.
fn other_failures(start: &Path) -> String {
	let workspace = Workspace::open(Some(start)).unwrap();
	let path = |name: &str| RepoPath::new(name).unwrap();
	let errors = vec![
		ConfigError {
			file: path("docs/preset.yaml"),
			position: None,
			setting: Some("documents.ignore[1]".to_owned()),
			import_chain: vec![
				path("docs/.source-sentry/source-sentry.yaml"),
				path("src/lib.rs"),
			],
			kind: ConfigErrorKind::NotUtf8,
			correction: Some("Use '*.md'".to_owned()),
		},
		ConfigError {
			file: path("src/lib.rs"),
			position: None,
			setting: None,
			import_chain: Vec::new(),
			kind: ConfigErrorKind::NotUtf8,
			correction: None,
		},
	];

	let mut text = String::new();
	for error in &errors {
		let _ = writeln!(text, "{}", super::super::config_error(&workspace, error));
	}
	let failure = Failure::load(&workspace, &LoadError::Invalid(errors));
	let _ = writeln!(text, "[{}] {}", failure.code, failure.message);

	let reasons = [
		Refusal::UnsupportedFilter {
			filter: "lfs".to_owned(),
			attribute_origin: ".gitattributes:1".to_owned(),
		},
		Refusal::UnsupportedLfsExtension,
		Refusal::CrlfInIndex,
		Refusal::Submodule,
	];
	for file in ["docs/a.rs", "src/lib.rs"] {
		for reason in &reasons {
			let error = ApplyError::Unverifiable {
				path: path(file),
				reason: reason.clone(),
			};
			let failure = Failure::apply(&workspace, &error);
			let _ = writeln!(text, "[{}] {}", failure.code, failure.message);
		}
	}

	// The advice to clear an assume-unchanged mark, through each failure
	// that can carry it.
	let placeholder = || {
		BackendError::new(
			BackendErrorKind::Git,
			AssumeUnchangedPlaceholder {
				path: path("src/link"),
			},
		)
	};
	let failures = [
		Failure::backend_in(&workspace, &placeholder()),
		Failure::load(&workspace, &LoadError::Backend(placeholder())),
		Failure::mutate(&workspace, &MutateError::Backend(placeholder())),
		Failure::apply(&workspace, &ApplyError::Backend(placeholder())),
	];
	for failure in failures {
		let _ = writeln!(text, "[{}] {}", failure.code, failure.message);
	}
	anonymous(&text, start)
}

/// `text` with the shell word of `start` replaced by `<repo>`.
fn anonymous(text: &str, start: &Path) -> String {
	text.replace(
		&crate::quote::shell_word(&start.display().to_string()),
		"<repo>",
	)
}

/// The fixtures that every refusal is rendered from include every variant,
/// and each one keeps its sources.
#[test]
fn the_fixtures_cover_every_refusal() {
	let kinds: std::collections::BTreeSet<_> = fixtures("")
		.iter()
		.map(|error| format!("{:?}", std::mem::discriminant(error)))
		.collect();

	assert_eq!(kinds.len(), 69);
	assert!(fixtures("").iter().any(|error| error.source().is_some()));
}

/// Refusals about files at the root, printed from the root.
#[test]
fn refusals_print_exactly_from_the_root() {
	let repository = repository();

	let text = transcript(repository.path(), "");

	assert_eq!(text, ROOT_AT_ROOT, "\n{text}");
}

/// Refusals about files in a project directory, printed from the root.
#[test]
fn refusals_about_a_directory_print_exactly_from_the_root() {
	let repository = repository();

	let text = transcript(repository.path(), "docs");

	assert_eq!(text, DIRECTORY_AT_ROOT, "\n{text}");
}

/// Refusals about files in a project directory, printed from it.
#[test]
fn refusals_print_exactly_from_a_project_directory() {
	let repository = repository();

	let text = transcript(&repository.path().join("docs"), "docs");

	assert_eq!(text, DIRECTORY_IN_PROJECT, "\n{text}");
}

/// Refusals about files in a project directory, printed from a directory
/// below it.
#[test]
fn refusals_print_exactly_from_below_a_project_directory() {
	let repository = repository();

	let text = transcript(&repository.path().join("docs/sub"), "docs");

	assert_eq!(text, DIRECTORY_BELOW_PROJECT, "\n{text}");
}

/// Configuration and canonicalization failures, printed from the root and
/// from a directory below it.
#[test]
fn other_failures_print_exactly() {
	let repository = repository();

	let text = [
		other_failures(repository.path()),
		other_failures(&repository.path().join("docs/sub")),
	]
	.join("--\n");

	assert_eq!(text, OTHER_FAILURES, "\n{text}");
}

/// Every failure to apply a plan names its files from the directory the
/// command runs in, as the plan does, also when it is the cause of a failed
/// rollback.
#[test]
fn failures_to_apply_a_plan_name_files_from_the_current_directory() {
	let repository = repository();
	let workspace =
		Workspace::open(Some(&repository.path().join("docs/sub"))).unwrap();
	let path = |name: &str| RepoPath::new(name).unwrap();
	let lockfile = || path("docs/sub/a.lock");
	let denied = || std::io::Error::other("denied");
	let oid = |digit: &str| {
		Some(ObjectId::new(HashAlgorithm::Sha1, &digit.repeat(40)).unwrap())
	};

	let failures = [
		ApplyError::DuplicatePath(lockfile()),
		ApplyError::Unwritable {
			path: lockfile(),
			reason: Unwritable::NotAFile,
		},
		ApplyError::Stale {
			path: lockfile(),
			expected: oid("a"),
			actual: None,
		},
		ApplyError::Stale {
			path: lockfile(),
			expected: oid("a"),
			actual: oid("a"),
		},
		ApplyError::ChangedDuringVerification(lockfile()),
		ApplyError::WriteFailed {
			path: lockfile(),
			source: denied(),
		},
		ApplyError::DeleteFailed {
			path: lockfile(),
			source: denied(),
		},
		ApplyError::IntentToAddFailed {
			paths: vec![lockfile(), path("src/b.lock")],
			source: BackendError::new(BackendErrorKind::GitExecutable, denied()),
		},
		ApplyError::RollbackFailed {
			path: lockfile(),
			source: std::io::Error::other(ApplyError::ChangedDuringVerification(
				path("docs/c.lock"),
			)),
			unrestored: vec![path("docs/d.lock")],
			changed: vec![path("src/b.lock")],
		},
	];
	let text: String = failures
		.iter()
		.map(|error| Failure::apply(&workspace, error).message + "\n")
		.collect();

	assert_eq!(text, APPLY_FAILURES, "\n{text}");
}

/// The expected messages of
/// [`failures_to_apply_a_plan_name_files_from_the_current_directory`].
const APPLY_FAILURES: &str = "\
the write plan names a.lock more than once; nothing was changed
cannot change a.lock: it is not a regular file; nothing was changed
a.lock changed since the plan was made: expected \
sha1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, found no file; nothing was \
changed. Run the command again for a fresh preview
a.lock changed since the plan was made: its bytes differ, although git would \
store them as the same object, sha1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; \
nothing was changed. Run the command again for a fresh preview
a.lock changed while the write plan was being verified; nothing was changed. \
Run the command again for a fresh preview
cannot write a.lock; nothing was changed: denied
cannot delete a.lock; nothing was changed: denied
cannot mark a.lock, ../../src/b.lock intent-to-add; nothing was changed: the \
repository backend failed (the git executable is missing or failed): denied
cannot change a.lock, cannot restore ../d.lock, and left ../../src/b.lock as \
it is, because another program changed it meanwhile: ../c.lock changed while \
the write plan was being verified
";

/// The expected transcript of [`refusals_print_exactly_from_the_root`].
const ROOT_AT_ROOT: &str = r"[2] `a.md` belongs to project ., so its declaration cannot be placed in src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
[2] destination project sub does not define class `api`; declare or import the class before moving the declaration
[2] cannot rename `a.md` to `google-drive:abc`: the destination exists
[2] git does not track `B.md`, but it tracks `b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
[2] cannot rename `a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
[2] cannot rename `a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
[2] cannot rename `a.md`: cannot re-express source `*.rs`: the directory `[x]` contains glob metacharacters
[2] cannot rename `a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
[2] the pattern `*.rs` of `a.md` already reviews `src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
[2] cannot register `b.md`: cannot inherit source `*.rs` from `a.md`: the directory `src/lib.rs` contains glob metacharacters
[4] the repository backend failed (a file could not be read): Access is denied
[2] `a.md` is not tracked. Register it with `track` first
[2] `google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
[3] `a.md` is claimed 4 times (a.md, source-sentry.lock:3:7, src/lib.rs `source-sentry`, b.md:2). Keep one declaration and remove the others first
[3] `a.md` has errors to fix first:
  - source-sentry.lock:3:7: claimed twice
  - src/lib.rs: broken
[2] `a.md` declares no source `x.rs`; `explain` lists the sources it declares
[2] the source `x.rs` of `a.md` is named more than once; name it once
[2] `a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
[2] `a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
[4] cannot canonicalize `a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
[4] cannot canonicalize `a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
[4] cannot canonicalize `a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- a.rs`; no oid was guessed
[4] cannot canonicalize `a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
[2] the selection names no source of `a.md`; name at least one declared path or pattern, or select all of them
[2] `a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
[2] the source `../src/lib.rs` of `a.md` is `src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
[2] the source `source-sentry.lock` of `a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
[2] `a.md` cannot be attested while git lists `a.rs`, `src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git -C <repo> --literal-pathspecs add -- a.rs src/lib.rs` first
[2] the new pattern `*.none` of `a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
[2] the pattern `*.none` of `a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
[2] the source `vendor/**` of `a.md` names `vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
[2] the snapshot does not match the expectations for `a.md`:
  - `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `x.rs@absent`
  - expected `y.rs@absent`, but `y.rs` is not part of the selection
  - `src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
[2] nothing to attest: `a.md` has no source in the selection. Pass the reread option to record a review of the whole document
[2] `google-drive:abc` is a remote document, and remote documents cannot be records
[2] `a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track a.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track a.md --from on-file --to lockfile:.` first, then seal it
[2] `-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track './-dash file.md' --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track './-dash file.md' --from on-file --to lockfile:.` first, then seal it
[2] `google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track google-drive:abc --from on-file --to lockfile:<directory>` first, then seal it
[2] `a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
[2] `a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
[2] `a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in .source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
[2] `a.md` is already tracked (a.md, source-sentry.lock:3:7, src/lib.rs `source-sentry`, b.md:2), and a second claim would be a double claim. Use `track --from` to move it
[2] `source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
[2] `src/lib.rs` is not tracked in this snapshot; add it to git first
[2] `a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `a.md` is a source of `b.md`, `google-drive:abc`, `src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
[2] `google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `a.md` cannot be tracked in the owner lockfile of `acme` in project .: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] the source `C:/x` of `a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
[2] the sources `x.rs` and `./x.rs` of `a.md` name the same file; declare it once
[2] the sources `*.rs` and `./*.rs` of `a.md` name the same pattern; declare it once
[2] the source `a.md` is `a.md` itself, and a document cannot be its own source
[2] class `api` is not declared. Declare it under `define.classes` in .source-sentry/source-sentry.yaml
[2] owner identifiers cannot be empty
[2] `ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
[2] `.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
[2] the reviewer `a\nb` cannot be written: it spans lines
[2] the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
[2] a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
[2] the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
[2] `a.md` is a local document; only remote documents carry a `url`
[2] the url is blank; omit it if the document has none
[2] `.` does not contain `src/lib.rs`, and a lockfile lists only documents inside its directory
[2] sub/source-sentry.lock is nearer to `sub/a.md` than `.`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
[2] the lockfile with authority below `sub` changes, and source-sentry.lock would keep entries there: `sub/a.md`, `google-drive:abc`. Move them in the same `track --from`
[3] source-sentry.lock cannot be used: `src/lib.rs` is not inside the lockfile's directory `.`. Correct it first
[3] source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
[2] source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `a.md`, `google-drive:abc`. Restore it with `git -C <repo> restore -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[2] source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git -C <repo> restore -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[2] source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git -C <repo> --literal-pathspecs add -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[3] the frontmatter of `a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
[4] source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
[2] `a.md` is tracked in source-sentry.lock, not on-file
[2] `a.md` is tracked in src/lib.rs/source-sentry.lock, not in source-sentry.lock
[2] `google-drive:abc` is already tracked in the owner lockfile of `acme` in project .
[2] name at least one document to move
[2] `a.md` is named more than once
[2] `sub/a.md` has tombstones in both source-sentry.lock and sub/source-sentry.lock; resolve one of them in review first
[3] the change would introduce these errors, so nothing was planned:
  - source-sentry.lock:3:7: claimed twice
  - src/lib.rs: broken
[3] the configs would no longer load after the change, so nothing was planned:
  - preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through .source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
  - src/lib.rs: the file is not valid UTF-8
[2] `a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
[3] source-sentry.lock has no readable schema: no `schema` field. Correct it first
[3] source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
[2] `docs/sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/sub/deep/x.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/sub/deep/x.md --from on-file --to lockfile:docs/sub/deep` first, then seal it
[2] `docs/guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/guide.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/guide.md --from on-file --to lockfile:docs` first, then seal it
";

/// The expected transcript of
/// [`refusals_about_a_directory_print_exactly_from_the_root`].
const DIRECTORY_AT_ROOT: &str = r"[2] `docs/a.md` belongs to project docs, so its declaration cannot be placed in src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
[2] destination project docs/sub does not define class `api`; declare or import the class before moving the declaration
[2] cannot rename `docs/a.md` to `google-drive:abc`: the destination exists
[2] git does not track `docs/B.md`, but it tracks `docs/b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
[2] cannot rename `docs/a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
[2] cannot rename `docs/a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
[2] cannot rename `docs/a.md`: cannot re-express source `*.rs`: the directory `docs/[x]` contains glob metacharacters
[2] cannot rename `docs/a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
[2] the pattern `*.rs` of `docs/a.md` already reviews `src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
[2] cannot register `docs/b.md`: cannot inherit source `*.rs` from `docs/a.md`: the directory `src/lib.rs` contains glob metacharacters
[4] the repository backend failed (a file could not be read): Access is denied
[2] `docs/a.md` is not tracked. Register it with `track` first
[2] `google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
[3] `docs/a.md` is claimed 4 times (docs/a.md, docs/source-sentry.lock:3:7, src/lib.rs `source-sentry`, docs/b.md:2). Keep one declaration and remove the others first
[3] `docs/a.md` has errors to fix first:
  - docs/source-sentry.lock:3:7: claimed twice
  - src/lib.rs: broken
[2] `docs/a.md` declares no source `x.rs`; `explain` lists the sources it declares
[2] the source `x.rs` of `docs/a.md` is named more than once; name it once
[2] `docs/a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
[2] `docs/a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
[4] cannot canonicalize `docs/a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
[4] cannot canonicalize `docs/a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
[4] cannot canonicalize `docs/a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- docs/a.rs`; no oid was guessed
[4] cannot canonicalize `docs/a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
[2] the selection names no source of `docs/a.md`; name at least one declared path or pattern, or select all of them
[2] `docs/a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
[2] the source `../src/lib.rs` of `docs/a.md` is `src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
[2] the source `source-sentry.lock` of `docs/a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
[2] `docs/a.md` cannot be attested while git lists `docs/a.rs`, `src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git -C <repo> --literal-pathspecs add -- docs/a.rs src/lib.rs` first
[2] the new pattern `*.none` of `docs/a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
[2] the pattern `*.none` of `docs/a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
[2] the source `vendor/**` of `docs/a.md` names `docs/vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
[2] the snapshot does not match the expectations for `docs/a.md`:
  - `docs/x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `docs/x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `docs/x.rs@absent`
  - expected `docs/y.rs@absent`, but `docs/y.rs` is not part of the selection
  - `src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
[2] nothing to attest: `docs/a.md` has no source in the selection. Pass the reread option to record a review of the whole document
[2] `google-drive:abc` is a remote document, and remote documents cannot be records
[2] `docs/a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/a.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/a.md --from on-file --to lockfile:docs` first, then seal it
[2] `docs/-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track 'docs/-dash file.md' --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track 'docs/-dash file.md' --from on-file --to lockfile:docs` first, then seal it
[2] `google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track google-drive:abc --from on-file --to lockfile:<directory>` first, then seal it
[2] `docs/a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
[2] `docs/a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
[2] `docs/a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `docs/a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in docs/.source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `docs/a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
[2] `docs/a.md` is already tracked (docs/a.md, docs/source-sentry.lock:3:7, src/lib.rs `source-sentry`, docs/b.md:2), and a second claim would be a double claim. Use `track --from` to move it
[2] `docs/source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
[2] `src/lib.rs` is not tracked in this snapshot; add it to git first
[2] `docs/a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `docs/a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `docs/a.md` is a source of `docs/b.md`, `google-drive:abc`, `src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
[2] `google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in docs/source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `docs/a.md` cannot be tracked in the owner lockfile of `acme` in project docs: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] the source `C:/x` of `docs/a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
[2] the sources `x.rs` and `./x.rs` of `docs/a.md` name the same file; declare it once
[2] the sources `*.rs` and `./*.rs` of `docs/a.md` name the same pattern; declare it once
[2] the source `a.md` is `docs/a.md` itself, and a document cannot be its own source
[2] class `api` is not declared. Declare it under `define.classes` in .source-sentry/source-sentry.yaml
[2] owner identifiers cannot be empty
[2] `ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
[2] `.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
[2] the reviewer `a\nb` cannot be written: it spans lines
[2] the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
[2] a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
[2] the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
[2] `docs/a.md` is a local document; only remote documents carry a `url`
[2] the url is blank; omit it if the document has none
[2] `docs` does not contain `src/lib.rs`, and a lockfile lists only documents inside its directory
[2] docs/sub/source-sentry.lock is nearer to `docs/sub/a.md` than `.`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
[2] the lockfile with authority below `docs/sub` changes, and docs/source-sentry.lock would keep entries there: `docs/sub/a.md`, `google-drive:abc`. Move them in the same `track --from`
[3] docs/source-sentry.lock cannot be used: `src/lib.rs` is not inside the lockfile's directory `docs`. Correct it first
[3] docs/source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
[2] docs/source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `docs/a.md`, `google-drive:abc`. Restore it with `git -C <repo> restore -- docs/source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
[2] docs/source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git -C <repo> restore -- docs/source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
[2] docs/source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git -C <repo> --literal-pathspecs add -- docs/source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- docs/source-sentry.lock` if its entries are meant to go, and run the command again
[3] the frontmatter of `docs/a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
[4] docs/source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
[2] `docs/a.md` is tracked in docs/source-sentry.lock, not on-file
[2] `docs/a.md` is tracked in src/lib.rs/source-sentry.lock, not in source-sentry.lock
[2] `google-drive:abc` is already tracked in the owner lockfile of `acme` in project docs
[2] name at least one document to move
[2] `docs/a.md` is named more than once
[2] `docs/sub/a.md` has tombstones in both docs/source-sentry.lock and docs/sub/source-sentry.lock; resolve one of them in review first
[3] the change would introduce these errors, so nothing was planned:
  - docs/source-sentry.lock:3:7: claimed twice
  - src/lib.rs: broken
[3] the configs would no longer load after the change, so nothing was planned:
  - docs/preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through docs/.source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
  - src/lib.rs: the file is not valid UTF-8
[2] `docs/a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
[3] docs/source-sentry.lock has no readable schema: no `schema` field. Correct it first
[3] docs/source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
[2] `docs/sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/sub/deep/x.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/sub/deep/x.md --from on-file --to lockfile:docs/sub/deep` first, then seal it
[2] `docs/guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/guide.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `docs/guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track docs/guide.md --from on-file --to lockfile:docs` first, then seal it
";

/// The expected transcript of
/// [`refusals_print_exactly_from_a_project_directory`].
const DIRECTORY_IN_PROJECT: &str = r"[2] `a.md` belongs to project ., so its declaration cannot be placed in ../src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
[2] destination project sub does not define class `api`; declare or import the class before moving the declaration
[2] cannot rename `a.md` to `google-drive:abc`: the destination exists
[2] git does not track `B.md`, but it tracks `b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
[2] cannot rename `a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
[2] cannot rename `a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
[2] cannot rename `a.md`: cannot re-express source `*.rs`: the directory `[x]` contains glob metacharacters
[2] cannot rename `a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
[2] the pattern `*.rs` of `a.md` already reviews `../src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
[2] cannot register `b.md`: cannot inherit source `*.rs` from `a.md`: the directory `../src/lib.rs` contains glob metacharacters
[4] the repository backend failed (a file could not be read): Access is denied
[2] `a.md` is not tracked. Register it with `track` first
[2] `google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
[3] `a.md` is claimed 4 times (a.md, source-sentry.lock:3:7, ../src/lib.rs `source-sentry`, b.md:2). Keep one declaration and remove the others first
[3] `a.md` has errors to fix first:
  - source-sentry.lock:3:7: claimed twice
  - ../src/lib.rs: broken
[2] `a.md` declares no source `x.rs`; `explain` lists the sources it declares
[2] the source `x.rs` of `a.md` is named more than once; name it once
[2] `a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
[2] `a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
[4] cannot canonicalize `a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
[4] cannot canonicalize `a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
[4] cannot canonicalize `a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- a.rs`; no oid was guessed
[4] cannot canonicalize `a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
[2] the selection names no source of `a.md`; name at least one declared path or pattern, or select all of them
[2] `a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
[2] the source `../src/lib.rs` of `a.md` is `../src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
[2] the source `source-sentry.lock` of `a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
[2] `a.md` cannot be attested while git lists `a.rs`, `../src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git -C <repo> --literal-pathspecs add -- a.rs ../src/lib.rs` first
[2] the new pattern `*.none` of `a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
[2] the pattern `*.none` of `a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
[2] the source `vendor/**` of `a.md` names `vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
[2] the snapshot does not match the expectations for `a.md`:
  - `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `x.rs@absent`
  - expected `y.rs@absent`, but `y.rs` is not part of the selection
  - `../src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
[2] nothing to attest: `a.md` has no source in the selection. Pass the reread option to record a review of the whole document
[2] `google-drive:abc` is a remote document, and remote documents cannot be records
[2] `a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track a.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track a.md --from on-file --to lockfile:.` first, then seal it
[2] `-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track './-dash file.md' --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track './-dash file.md' --from on-file --to lockfile:.` first, then seal it
[2] `google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track google-drive:abc --from on-file --to lockfile:<directory>` first, then seal it
[2] `a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
[2] `a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
[2] `a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in .source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
[2] `a.md` is already tracked (a.md, source-sentry.lock:3:7, ../src/lib.rs `source-sentry`, b.md:2), and a second claim would be a double claim. Use `track --from` to move it
[2] `source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
[2] `../src/lib.rs` is not tracked in this snapshot; add it to git first
[2] `a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `a.md` is a source of `b.md`, `google-drive:abc`, `../src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
[2] `google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in ../source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `a.md` cannot be tracked in the owner lockfile of `acme` in project .: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] the source `C:/x` of `a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
[2] the sources `x.rs` and `./x.rs` of `a.md` name the same file; declare it once
[2] the sources `*.rs` and `./*.rs` of `a.md` name the same pattern; declare it once
[2] the source `a.md` is `a.md` itself, and a document cannot be its own source
[2] class `api` is not declared. Declare it under `define.classes` in .source-sentry/source-sentry.yaml
[2] owner identifiers cannot be empty
[2] `ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
[2] `.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
[2] the reviewer `a\nb` cannot be written: it spans lines
[2] the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
[2] a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
[2] the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
[2] `a.md` is a local document; only remote documents carry a `url`
[2] the url is blank; omit it if the document has none
[2] `.` does not contain `../src/lib.rs`, and a lockfile lists only documents inside its directory
[2] sub/source-sentry.lock is nearer to `sub/a.md` than `..`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
[2] the lockfile with authority below `sub` changes, and source-sentry.lock would keep entries there: `sub/a.md`, `google-drive:abc`. Move them in the same `track --from`
[3] source-sentry.lock cannot be used: `../src/lib.rs` is not inside the lockfile's directory `.`. Correct it first
[3] source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
[2] source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `a.md`, `google-drive:abc`. Restore it with `git -C <repo> restore -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[2] source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git -C <repo> restore -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[2] source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git -C <repo> --literal-pathspecs add -- source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- source-sentry.lock` if its entries are meant to go, and run the command again
[3] the frontmatter of `a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
[4] source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
[2] `a.md` is tracked in source-sentry.lock, not on-file
[2] `a.md` is tracked in ../src/lib.rs/source-sentry.lock, not in ../source-sentry.lock
[2] `google-drive:abc` is already tracked in the owner lockfile of `acme` in project .
[2] name at least one document to move
[2] `a.md` is named more than once
[2] `sub/a.md` has tombstones in both source-sentry.lock and sub/source-sentry.lock; resolve one of them in review first
[3] the change would introduce these errors, so nothing was planned:
  - source-sentry.lock:3:7: claimed twice
  - ../src/lib.rs: broken
[3] the configs would no longer load after the change, so nothing was planned:
  - preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through .source-sentry/source-sentry.yaml → ../src/lib.rs). Use '*.md'
  - ../src/lib.rs: the file is not valid UTF-8
[2] `a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
[3] source-sentry.lock has no readable schema: no `schema` field. Correct it first
[3] source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
[2] `sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track sub/deep/x.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `sub/deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track sub/deep/x.md --from on-file --to lockfile:sub` first, then seal it
[2] `guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track guide.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track guide.md --from on-file --to lockfile:.` first, then seal it
";

/// The expected transcript of
/// [`refusals_print_exactly_from_below_a_project_directory`].
const DIRECTORY_BELOW_PROJECT: &str = r"[2] `../a.md` belongs to project .., so its declaration cannot be placed in ../../src/lib.rs. To move the document, use `git mv` followed by `source-sentry rename`
[2] destination project . does not define class `api`; declare or import the class before moving the declaration
[2] cannot rename `../a.md` to `google-drive:abc`: the destination exists
[2] git does not track `../B.md`, but it tracks `../b.md` in another letter case. If they are the same file, change the case in git with `git mv`; if not, add the new file with `git add -N`
[2] cannot rename `../a.md`: cannot re-express source `../x`: `../x` climbs above the repository root
[2] cannot rename `../a.md`: cannot re-express source `*/../x`: `..` follows a wildcard; write the directories out instead
[2] cannot rename `../a.md`: cannot re-express source `*.rs`: the directory `../[x]` contains glob metacharacters
[2] cannot rename `../a.md`: cannot re-express source `[`: invalid glob syntax: unclosed
[2] the pattern `*.rs` of `../a.md` already reviews `../../src/lib.rs`. Run `diff` and review the pattern's membership before renaming; neither review was discarded
[2] cannot register `../b.md`: cannot inherit source `*.rs` from `../a.md`: the directory `../../src/lib.rs` contains glob metacharacters
[4] the repository backend failed (a file could not be read): Access is denied
[2] `../a.md` is not tracked. Register it with `track` first
[2] `google-drive:abc` is not tracked. It was retired; `track` registers a new document under the same name
[3] `../a.md` is claimed 4 times (../a.md, ../source-sentry.lock:3:7, ../../src/lib.rs `source-sentry`, ../b.md:2). Keep one declaration and remove the others first
[3] `../a.md` has errors to fix first:
  - ../source-sentry.lock:3:7: claimed twice
  - ../../src/lib.rs: broken
[2] `../a.md` declares no source `x.rs`; `explain` lists the sources it declares
[2] the source `x.rs` of `../a.md` is named more than once; name it once
[2] `../a.md` is a sealed record: its sources are frozen, and `attest` never seals or reseals. A correction is a new, superseding record
[2] `../a.md` was already sealed at 2026-01-02 03:04:05 UTC. A correction is a new, superseding record
[4] cannot canonicalize `../a.rs`: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; no oid was guessed
[4] cannot canonicalize `../a.rs`: its Git LFS pointer uses extensions, which are not supported; no oid was guessed
[4] cannot canonicalize `../a.rs`: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- ../a.rs`; no oid was guessed
[4] cannot canonicalize `../a.rs`: it is a submodule, and submodules are not supported; no oid was guessed
[2] the selection names no source of `../a.md`; name at least one declared path or pattern, or select all of them
[2] `../a.md` declares no source `y.rs`; its sources are `x.rs`, `*.md`
[2] the source `../src/lib.rs` of `../a.md` is `../../src/lib.rs`, which is not tracked in this snapshot. Restore the file or correct the path; only a pattern's membership can acknowledge a removal
[2] the source `source-sentry.lock` of `../a.md` names a Source Sentry lockfile. A lockfile cannot be a source: recording a review rewrites it and makes the document stale again. Choose a source file instead
[2] `../a.md` cannot be attested while git lists `../a.rs`, `../../src/lib.rs` as unmerged. Resolve the conflict and stage the resolution with `git -C <repo> --literal-pathspecs add -- ../a.rs ../../src/lib.rs` first
[2] the new pattern `*.none` of `../a.md` matches no tracked file, and a new pattern that matches nothing is never recorded. Correct the pattern, or add its files to git first
[2] the pattern `*.none` of `../a.md` matches no tracked file and was never attested, so it has nothing to review. Correct the pattern, add its files to git, or remove it with `untrack`
[2] the source `vendor/**` of `../a.md` names `../vendor/lib`, which is a submodule. Source Sentry does not support submodules: name files outside it, or narrow the pattern to leave it out
[2] the snapshot does not match the expectations for `../a.md`:
  - `../x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd` is in the snapshot, but no expectation names it
  - expected `../x.rs@sha1:ed7002b439e9ac845f22357d822bac1444730fbd`, found `../x.rs@absent`
  - expected `../y.rs@absent`, but `../y.rs` is not part of the selection
  - `../../src/lib.rs` is named more than once
Run `diff` again, and have the changes reviewed
[2] nothing to attest: `../a.md` has no source in the selection. Pass the reread option to record a review of the whole document
[2] `google-drive:abc` is a remote document, and remote documents cannot be records
[2] `../a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track ../a.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `../a.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track ../a.md --from on-file --to lockfile:..` first, then seal it
[2] `../-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track '../-dash file.md' --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `../-dash file.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track '../-dash file.md' --from on-file --to lockfile:..` first, then seal it
[2] `google-drive:abc` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track google-drive:abc --from on-file --to lockfile:<directory>` first, then seal it
[2] `../a.md` is a sealed record, and records are tracked through lockfiles only; move it to another lockfile instead
[2] `../a.md` is the living head of the series `adr`, and a `living` series whose newest entry is sealed is an error. Add a successor first; this entry can be sealed once it is a predecessor
[2] `../a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in the built-in defaults: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `../a.md` is the living head of the series `adr`. Retiring it requires retiring the series, which is defined in ../.source-sentry/source-sentry.yaml: remove the series there first. A head created by mistake is replaced by adding a new successor
[2] `../a.md` is tracked on-file, so it needs no tombstone: deleting the file, or its `source-sentry` key, removes its claim. Only lockfile entries are retired
[2] `../a.md` is already tracked (../a.md, ../source-sentry.lock:3:7, ../../src/lib.rs `source-sentry`, ../b.md:2), and a second claim would be a double claim. Use `track --from` to move it
[2] `../source-sentry.lock` is one of Source Sentry's own files (a file under `.source-sentry/`, a lockfile or a directory config), never a document
[2] `../../src/lib.rs` is not tracked in this snapshot; add it to git first
[2] `../a.pdf` is read as no adapter, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `../a.bin` is read as opaque, which cannot carry an on-file declaration; track it in a lockfile instead
[2] `../a.md` is a source of `../b.md`, `google-drive:abc`, `../../src/lib.rs`, so it must be tracked through a lockfile: attesting an on-file document rewrites it, which would make every document that depends on it stale
[2] `google-drive:abc` cannot be tracked on-file: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in a local lockfile: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in ../source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `google-drive:abc` cannot be tracked in ../../source-sentry.lock: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] `../a.md` cannot be tracked in the owner lockfile of `acme` in project ..: local documents are tracked on-file or in a local lockfile, and remote documents in an owner lockfile
[2] the source `C:/x` of `../a.md` is invalid: `C:/x` is a filesystem path; use a repository path instead
[2] the sources `x.rs` and `./x.rs` of `../a.md` name the same file; declare it once
[2] the sources `*.rs` and `./*.rs` of `../a.md` name the same pattern; declare it once
[2] the source `a.md` is `../a.md` itself, and a document cannot be its own source
[2] class `api` is not declared. Declare it under `define.classes` in ../.source-sentry/source-sentry.yaml
[2] owner identifiers cannot be empty
[2] `ops\nforged` is not a valid owner identifier. Remove its control characters, such as line breaks and tabs
[2] `.acme` cannot name an owner lockfile; use ASCII letters, digits, `-`, `_` and `.`, not starting with `.`
[2] the reviewer `a\nb` cannot be written: it spans lines
[2] the schedule is invalid: `Mars/Base` is not an IANA time zone name, such as `Europe/Madrid`; names are case-sensitive, and fixed offsets such as `+01:00` are not accepted
[2] a grace period of 4294967295 days leads past the end of the supported calendar, in December 9999, so no deadline could be computed. Shorten the grace period
[2] the cadence has no due date that can be computed: a date or instant falls outside the supported calendar. Choose a start date and a rule with a due date in the next 400 years
[2] `../a.md` is a local document; only remote documents carry a `url`
[2] the url is blank; omit it if the document has none
[2] `..` does not contain `../../src/lib.rs`, and a lockfile lists only documents inside its directory
[2] source-sentry.lock is nearer to `a.md` than `../..`, and only the nearest lockfile may list a document. Use that lockfile, or a directory below it
[2] the lockfile with authority below `.` changes, and ../source-sentry.lock would keep entries there: `a.md`, `google-drive:abc`. Move them in the same `track --from`
[3] ../source-sentry.lock cannot be used: `../../src/lib.rs` is not inside the lockfile's directory `..`. Correct it first
[3] ../source-sentry.lock cannot be used: lockfile schema 9 is not supported; this version of Source Sentry reads schema 1. Correct it first
[2] ../source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command would lose its entries for `../a.md`, `google-drive:abc`. Restore it with `git -C <repo> restore -- ../source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- ../source-sentry.lock` if its entries are meant to go, and run the command again
[2] ../source-sentry.lock was deleted from the working tree, but git's index still holds it, and this command could lose its entries. Restore it with `git -C <repo> restore -- ../source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- ../source-sentry.lock` if its entries are meant to go, and run the command again
[2] ../source-sentry.lock is missing from the working tree, and git lists it as unmerged. Resolve the conflict and stage the lockfile with `git -C <repo> --literal-pathspecs add -- ../source-sentry.lock`, or stage its deletion with `git -C <repo> rm --cached -- ../source-sentry.lock` if its entries are meant to go, and run the command again
[3] the frontmatter of `../a.md` cannot be rewritten: line 4 mentions `source-sentry`, but not as a key Source Sentry can locate; write `source-sentry:` at the start of a line
[4] ../source-sentry.lock would not read back as planned, so nothing was planned; this is a bug in Source Sentry
[2] `../a.md` is tracked in ../source-sentry.lock, not on-file
[2] `../a.md` is tracked in ../../src/lib.rs/source-sentry.lock, not in ../../source-sentry.lock
[2] `google-drive:abc` is already tracked in the owner lockfile of `acme` in project ..
[2] name at least one document to move
[2] `../a.md` is named more than once
[2] `a.md` has tombstones in both ../source-sentry.lock and source-sentry.lock; resolve one of them in review first
[3] the change would introduce these errors, so nothing was planned:
  - ../source-sentry.lock:3:7: claimed twice
  - ../../src/lib.rs: broken
[3] the configs would no longer load after the change, so nothing was planned:
  - ../preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through ../.source-sentry/source-sentry.yaml → ../../src/lib.rs). Use '*.md'
  - ../../src/lib.rs: the file is not valid UTF-8
[2] `../a.md` is not an unclaimed candidate; `init` registers only files that a root's scan finds and nothing claims
[3] ../source-sentry.lock has no readable schema: no `schema` field. Correct it first
[3] ../source-sentry.lock uses lockfile schema 9, which this version of Source Sentry does not know; it reads schema 2. Use a version of Source Sentry that supports it
[2] `deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track deep/x.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `deep/x.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track deep/x.md --from on-file --to lockfile:.` first, then seal it
[2] `../guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track ../guide.md --from on-file --to lockfile:<directory>` first, then seal it
  with the inventory: `../guide.md` is tracked on-file, but records are tracked through lockfiles only. Move it into a lockfile with `source-sentry -C <repo> track ../guide.md --from on-file --to lockfile:..` first, then seal it
";

/// The expected transcript of [`other_failures_print_exactly`].
const OTHER_FAILURES: &str = r"docs/preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through docs/.source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
src/lib.rs: the file is not valid UTF-8
[3] the configs are invalid:
  - docs/preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through docs/.source-sentry/source-sentry.yaml → src/lib.rs). Use '*.md'
  - src/lib.rs: the file is not valid UTF-8
[4] cannot verify docs/a.rs: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; nothing was changed
[4] cannot verify docs/a.rs: its Git LFS pointer uses extensions, which are not supported; nothing was changed
[4] cannot verify docs/a.rs: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- docs/a.rs`; nothing was changed
[4] cannot verify docs/a.rs: it is a submodule, and submodules are not supported; nothing was changed
[4] cannot verify src/lib.rs: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; nothing was changed
[4] cannot verify src/lib.rs: its Git LFS pointer uses extensions, which are not supported; nothing was changed
[4] cannot verify src/lib.rs: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- src/lib.rs`; nothing was changed
[4] cannot verify src/lib.rs: it is a submodule, and submodules are not supported; nothing was changed
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- src/link` and check again; nothing was changed
--
../preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through ../.source-sentry/source-sentry.yaml → ../../src/lib.rs). Use '*.md'
../../src/lib.rs: the file is not valid UTF-8
[3] the configs are invalid:
  - ../preset.yaml: `documents.ignore[1]`: the file is not valid UTF-8 (imported through ../.source-sentry/source-sentry.yaml → ../../src/lib.rs). Use '*.md'
  - ../../src/lib.rs: the file is not valid UTF-8
[4] cannot verify ../a.rs: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; nothing was changed
[4] cannot verify ../a.rs: its Git LFS pointer uses extensions, which are not supported; nothing was changed
[4] cannot verify ../a.rs: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- ../a.rs`; nothing was changed
[4] cannot verify ../a.rs: it is a submodule, and submodules are not supported; nothing was changed
[4] cannot verify ../../src/lib.rs: unsupported clean filter lfs (.gitattributes:1). Run `source-sentry -C <repo> check --rev HEAD` to evaluate committed blobs, or use a supported conversion; nothing was changed
[4] cannot verify ../../src/lib.rs: its Git LFS pointer uses extensions, which are not supported; nothing was changed
[4] cannot verify ../../src/lib.rs: the index holds it with CRLF line endings although its attributes ask git to normalize it. Run `git -C <repo> --literal-pathspecs add --renormalize -- ../../src/lib.rs`; nothing was changed
[4] cannot verify ../../src/lib.rs: it is a submodule, and submodules are not supported; nothing was changed
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- ../../src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- ../../src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- ../../src/link` and check again
[4] the repository backend failed (the repository could not be read): `src/link` is an edited placeholder of a symbolic link that is marked assume-unchanged, so git does not compare it with the index, and what `git add` would store for it cannot be computed; clear the mark with `git -C <repo> update-index --no-assume-unchanged -- ../../src/link` and check again; nothing was changed
";
