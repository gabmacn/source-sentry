//! Reading claims and tombstones: local lockfiles, remote owner lockfiles and
//! on-file declarations.

use std::collections::{BTreeMap, BTreeSet};

use super::{
	Claim, Diagnostic, DiagnosticKind, Directories, Location, LockfileInfo,
	LockfileKind, Mode, Presence, Tombstone, in_tool_directory,
	is_source_sentry_file,
};
use crate::adapters::frontmatter::{self, FrontmatterError};
use crate::adapters::lockfile::{
	LocalLockfile, LockfileError, RemoteLockfile, without_bom,
};
use crate::adapters::{Adapter, DeclarationError};
use crate::model::{
	DocumentId, Position, RepoPath, invalid_owner_lockfile_name, is_owner_name,
};
use crate::ports::{BackendError, Snapshot};
use crate::{DIR_NAME, LOCKFILE_NAME, REMOTES_DIR_NAME};

/// The field of an on-file declaration, as claims and diagnostics name it.
pub const FRONTMATTER_FIELD: &str = "source-sentry";

/// What reading produced.
#[derive(Default)]
pub(super) struct Found {
	pub(super) lockfiles: Vec<LockfileInfo>,
	pub(super) claims: Vec<Claim>,
	pub(super) tombstones: Vec<Tombstone>,
	/// Documents whose own declaration is in UTF-16 or UTF-32 text, which is
	/// not read.
	pub(super) unread: Vec<RepoPath>,
}

/// The kind of lockfile at `path`, relative to the project being discovered,
/// or `None` when `path` is not one.
///
/// A local lockfile is any `source-sentry.lock` outside `.source-sentry/`.
/// A remote owner lockfile is a direct child of the project root's
/// `.source-sentry/remotes/` whose name ends in `.lock`. Discovery checks
/// the owner name after classification, including the empty name in
/// `.lock`. A `.source-sentry/` directory deeper in the project belongs to
/// no project, so nothing in it is a lockfile.
pub(super) fn lockfile_kind(path: &RepoPath) -> Option<LockfileKind> {
	if in_tool_directory(path) {
		let file = path
			.as_str()
			.strip_prefix(&format!("{DIR_NAME}/{REMOTES_DIR_NAME}/"))?;
		let owner = file.strip_suffix(".lock")?;
		return (!owner.contains('/')).then(|| LockfileKind::Remote {
			owner: owner.to_owned(),
		});
	}
	(path.file_name() == Some(LOCKFILE_NAME)).then(|| LockfileKind::Local {
		directory: path.parent().unwrap_or(RepoPath::ROOT),
	})
}

/// The field of a lockfile entry, written as the adapters write it, such as
/// `documents["a.md"]`.
///
/// `section` is `documents` or `retired`, and `key` is the entry's key as
/// written: a path relative to the lockfile's directory, or a remote
/// identity. [`Claim::field`] uses this spelling; [`Tombstone::field`]
/// appends the tombstone's list index.
#[must_use]
pub fn entry_field(section: &str, key: &str) -> String {
	format!("{section}[{key:?}]")
}

/// Reads every lockfile among `paths` into `found`. A lockfile that fails to
/// parse is recorded as unparsed, with a diagnostic.
///
/// # Errors
///
/// Fails when the snapshot cannot read a lockfile.
pub(super) fn lockfiles<S: Snapshot>(
	snapshot: &S,
	paths: &[RepoPath],
	tracked: &BTreeSet<RepoPath>,
	project: &RepoPath,
	found: &mut Found,
	diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), BackendError> {
	for path in paths {
		let relative = path.strip_prefix(project).unwrap_or(path.as_str());
		let Some(kind) =
			lockfile_kind(&RepoPath::new(relative).map_err(|error| {
				BackendError::new(crate::ports::BackendErrorKind::Io, error.to_string())
			})?)
			.map(|kind| match kind {
				LockfileKind::Local { .. } => LockfileKind::Local {
					directory: path.parent().unwrap_or(RepoPath::ROOT),
				},
				remote @ LockfileKind::Remote { .. } => remote,
			})
		else {
			continue;
		};
		if let LockfileKind::Remote { owner } = &kind
			&& !is_owner_name(owner)
		{
			diagnostics.push(Diagnostic::new(
				DiagnosticKind::InvalidLockfile,
				Location::file(path.clone()),
				invalid_owner_lockfile_name(owner),
			));
			found.lockfiles.push(LockfileInfo {
				path: path.clone(),
				kind,
				parsed: false,
			});
			continue;
		}
		let bytes = snapshot.read(path)?;
		let parsed = match &kind {
			LockfileKind::Local { directory } => LocalLockfile::parse_in_project(
				project, directory, &bytes,
			)
			.map(|lockfile| {
				add_local(path, lockfile, &lockfile_lines(&bytes), tracked, found);
			}),
			LockfileKind::Remote { owner } => {
				RemoteLockfile::parse_in_project(project, &bytes).map(|lockfile| {
					add_remote(path, owner, lockfile, &lockfile_lines(&bytes), found);
				})
			}
		};
		if let Err(error) = &parsed {
			diagnostics.push(invalid_lockfile(path, error));
		}
		found.lockfiles.push(LockfileInfo {
			path: path.clone(),
			kind,
			parsed: parsed.is_ok(),
		});
	}
	Ok(())
}

/// Positions for a successfully parsed JSON lockfile, in diagnostic field
/// spelling. The shared YAML walker also reads JSON with key and item spans.
/// Build this map once per lockfile, before distributing it among entries.
/// A leading byte order mark is skipped, as parsing skips it; the mark is on
/// the first line, so every line number stays the same.
fn lockfile_lines(bytes: &[u8]) -> BTreeMap<String, u64> {
	let Ok(text) = std::str::from_utf8(without_bom(bytes)) else {
		return BTreeMap::new();
	};
	crate::yaml::field_lines_with(text, |path, key| match path {
		"" => key.to_owned(),
		"documents" | "retired" => entry_field(path, key),
		_ => format!("{path}.{key}"),
	})
	.unwrap_or_default()
	.into_iter()
	// Match frontmatter's line-only locations. The JSON report deliberately
	// omits columns, even though text locations can display them.
	.map(|(field, (line, _))| (field, line))
	.collect()
}

/// Only `field` and its children. Their keys are contiguous in the sorted
/// map, so looking up an entry does not scan or copy the whole lockfile.
fn entry_lines(
	lines: &BTreeMap<String, u64>,
	field: &str,
) -> BTreeMap<String, u64> {
	let prefix = format!("{field}.");
	lines
		.range(field.to_owned()..)
		.take_while(|(key, _)| key.as_str() == field || key.starts_with(&prefix))
		.map(|(key, &line)| (key.clone(), line))
		.collect()
}

/// Adds a local lockfile's documents and tombstones.
fn add_local(
	path: &RepoPath,
	lockfile: LocalLockfile,
	lines: &BTreeMap<String, u64>,
	tracked: &BTreeSet<RepoPath>,
	found: &mut Found,
) {
	let LocalLockfile {
		directory,
		documents,
		retired,
	} = lockfile;
	// Parsing has checked that every key lies strictly inside `directory`.
	let key = |document: &RepoPath| {
		document
			.strip_prefix(&directory)
			.unwrap_or(document.as_str())
			.to_owned()
	};
	let presence = |document: &RepoPath| {
		if tracked.contains(document) {
			Presence::Present
		} else {
			Presence::Missing
		}
	};
	for (document, declaration) in documents {
		let field = entry_field("documents", &key(&document));
		let presence = presence(&document);
		found.claims.push(Claim {
			document: DocumentId::Local(document),
			mode: Mode::LocalLockfile,
			declared_in: path.clone(),
			lines: entry_lines(lines, &field),
			field,
			declaration,
			sources: Vec::new(),
			presence,
		});
	}
	for (document, tombstones) in retired {
		let presence = presence(&document);
		for (index, retired) in tombstones.into_iter().enumerate() {
			let field =
				format!("{}[{index}]", entry_field("retired", &key(&document)));
			found.tombstones.push(Tombstone {
				document: DocumentId::Local(document.clone()),
				lockfile: path.clone(),
				lines: entry_lines(lines, &field),
				field,
				retired,
				presence,
			});
		}
	}
}

/// Adds a remote owner lockfile's documents and tombstones.
fn add_remote(
	path: &RepoPath,
	owner: &str,
	lockfile: RemoteLockfile,
	lines: &BTreeMap<String, u64>,
	found: &mut Found,
) {
	for (identity, declaration) in lockfile.documents {
		let field = entry_field("documents", &identity.to_string());
		found.claims.push(Claim {
			document: DocumentId::Remote(identity),
			mode: Mode::RemoteLockfile {
				owner: owner.to_owned(),
			},
			declared_in: path.clone(),
			lines: entry_lines(lines, &field),
			field,
			declaration,
			sources: Vec::new(),
			presence: Presence::Unknown,
		});
	}
	for (identity, tombstones) in lockfile.retired {
		for (index, retired) in tombstones.into_iter().enumerate() {
			let field =
				format!("{}[{index}]", entry_field("retired", &identity.to_string()));
			found.tombstones.push(Tombstone {
				document: DocumentId::Remote(identity.clone()),
				lockfile: path.clone(),
				lines: entry_lines(lines, &field),
				field,
				retired,
				presence: Presence::Unknown,
			});
		}
	}
}

/// Reads the on-file declaration of every tracked file whose adapter can
/// carry one, eligible or not, because ignores never affect the validation of
/// existing claims. `.source-sentry/`, lockfiles and configs are
/// not documents, so they are skipped.
///
/// Every path belongs to `project`, the project being discovered, so each
/// declaration is validated there, as lockfile entries are: its `/` source
/// paths start at that project's root.
///
/// # Errors
///
/// Fails when the snapshot cannot read a file.
pub(super) fn on_file<S: Snapshot>(
	snapshot: &S,
	paths: &[RepoPath],
	project: &RepoPath,
	directories: &mut Directories<'_>,
	found: &mut Found,
	diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), BackendError> {
	for path in paths {
		let Some(adapter) = on_file_adapter(path, directories) else {
			continue;
		};
		let bytes = snapshot.read(path)?;
		match adapter.read_declaration(project, path, &bytes) {
			Ok(Some(declaration)) => found.claims.push(Claim {
				document: DocumentId::Local(path.clone()),
				mode: Mode::OnFile,
				declared_in: path.clone(),
				field: FRONTMATTER_FIELD.to_owned(),
				declaration,
				sources: Vec::new(),
				presence: Presence::Present,
				lines: frontmatter::field_lines(&bytes),
			}),
			Ok(None) => {
				if frontmatter::holds_wide_declaration(project, path, &bytes) {
					found.unread.push(path.clone());
				}
			}
			Err(error) => diagnostics.push(invalid_declaration(path, &error)),
		}
	}
	Ok(())
}

/// Reports each document in `unread` that nothing else declares, so that a
/// declaration which does not count is not taken for a missing one. A
/// document that a lockfile lists is tracked, whatever its own text holds.
pub(super) fn unread_declarations(
	unread: Vec<RepoPath>,
	claims: &[Claim],
	diagnostics: &mut Vec<Diagnostic>,
) {
	for path in unread {
		let document = DocumentId::Local(path.clone());
		if claims.iter().any(|claim| claim.document == document) {
			continue;
		}

		diagnostics.push(
			Diagnostic::new(
				DiagnosticKind::UnreadDeclaration,
				Location::field(path, FRONTMATTER_FIELD),
				"the document holds a declaration, but it is UTF-16 or UTF-32 text, \
				 and Source Sentry reads declarations only in UTF-8, so this one \
				 does not count. Save the document as UTF-8, or track it in a \
				 lockfile",
			)
			.about(document),
		);
	}
}

/// The declaration-capable adapter of a path discovery can read on-file.
pub(super) fn on_file_adapter(
	path: &RepoPath,
	directories: &mut Directories<'_>,
) -> Option<Adapter> {
	if is_source_sentry_file(path) {
		return None;
	}
	directories
		.of(path)
		.adapter(path)
		.map(|mapping| mapping.value.adapter)
		.filter(|adapter| adapter.carries_declaration())
}

/// The diagnostic for a lockfile that failed to parse.
fn invalid_lockfile(path: &RepoPath, error: &LockfileError) -> Diagnostic {
	let (position, field) = match error {
		LockfileError::Syntax { position, .. } => (Some(*position), None),
		LockfileError::DuplicateKey { at, position, .. }
		| LockfileError::Invalid { at, position, .. } => (
			Some(*position),
			Some(at.clone()).filter(|at| !at.is_empty()),
		),
		LockfileError::UnsupportedSchema { .. } => {
			(None, Some("schema".to_owned()))
		}
		LockfileError::Key { at, .. }
		| LockfileError::InvalidTombstones { at, .. } => (None, Some(at.clone())),
		LockfileError::Declaration(error) => {
			(None, Some(declaration_field(error).to_owned()))
		}
		LockfileError::OutsideDirectory { .. } => (None, None),
	};
	let kind = match error {
		LockfileError::Invalid { at, .. }
			if crate::schedule::is_dtstart_field(at) =>
		{
			DiagnosticKind::InvalidSchedule
		}
		_ => DiagnosticKind::InvalidLockfile,
	};
	Diagnostic::new(
		kind,
		located(path, position, field),
		format!(
			"{error}. Until the lockfile is corrected, none of its documents or \
			 tombstones are read"
		),
	)
}

/// The diagnostic for an on-file declaration that failed to read.
fn invalid_declaration(
	path: &RepoPath,
	error: &FrontmatterError,
) -> Diagnostic {
	let line = |line: &usize| {
		Some(Position {
			line: u64::try_from(*line).ok()?,
			column: 1,
		})
	};
	let (position, field) = match error {
		FrontmatterError::DuplicateKey { second: at, .. }
		| FrontmatterError::Unlocatable { line: at }
		| FrontmatterError::InsideValue { line: at, .. }
		| FrontmatterError::UnclearEnd { line: at, .. }
		| FrontmatterError::CannotInsert { line: at, .. }
		| FrontmatterError::NotUtf8 { line: at }
		| FrontmatterError::NoValue { line: at }
		| FrontmatterError::BreaksYaml { line: at }
		| FrontmatterError::Ambiguous { line: Some(at) } => {
			(line(at), Some(FRONTMATTER_FIELD.to_owned()))
		}
		FrontmatterError::Ambiguous { line: None } => {
			(None, Some(FRONTMATTER_FIELD.to_owned()))
		}
		FrontmatterError::Yaml { position, at, .. } => (
			*position,
			Some(if at.is_empty() {
				FRONTMATTER_FIELD.to_owned()
			} else {
				at.clone()
			}),
		),
		FrontmatterError::Declaration(error) => {
			(None, Some(declaration_field(error).to_owned()))
		}
	};
	let kind = match error {
		FrontmatterError::Yaml { at, .. }
			if crate::schedule::is_dtstart_field(at) =>
		{
			DiagnosticKind::InvalidSchedule
		}
		_ => DiagnosticKind::InvalidDeclaration,
	};
	Diagnostic::new(
		kind,
		located(path, position, field),
		format!(
			"{error}. Until the declaration is corrected, this document is not \
			 tracked"
		),
	)
	.about(DocumentId::Local(path.clone()))
}

/// The field that a declaration error names.
fn declaration_field(error: &DeclarationError) -> &str {
	match error {
		DeclarationError::InvalidRename { at, .. }
		| DeclarationError::NotAllowed { at, .. }
		| DeclarationError::Unpaired { at, .. }
		| DeclarationError::Path { at, .. }
		| DeclarationError::Duplicate { at, .. }
		| DeclarationError::BlankOwner { at }
		| DeclarationError::InvalidOwner { at, .. } => at,
	}
}

/// A location in `file`, at an adapter's position, in `field`.
fn located(
	file: &RepoPath,
	position: Option<Position>,
	field: Option<String>,
) -> Location {
	Location {
		file: file.clone(),
		line: position.map(|position| position.line),
		column: position.map(|position| position.column),
		field,
	}
}
