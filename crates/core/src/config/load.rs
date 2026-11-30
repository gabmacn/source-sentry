//! Loading every config of a snapshot, and the checks that need more than one
//! file.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod sharing;

use super::error::{ConfigError, ConfigErrorKind, LoadError};
use super::parse::{self, ConfigKind, Parsed};
use super::resolve::{
	BuiltIn, ClassDefinition, ConfigOrigin, ContextDefinition, Origin, Resolved,
	Scope,
};
use super::{
	DEFAULT_CONTEXT, DEFAULT_TIME_ZONE, IMPLICIT_VERSION, MAX_EXPANDED_IMPORTS,
	MAX_IMPORT_DEPTH,
};
use crate::model::{
	ClassName, OWNER_NAME_RULE, Position, RepoPath, is_owner_name,
};
use crate::ports::{BackendError, Revision, Snapshot};
use crate::yaml::quote;
use crate::{
	CONFIG_NAME, DIR_NAME, LOCKFILE_NAME, PRESETS_DIR_NAME, REMOTES_DIR_NAME,
};

/// Every config of one snapshot, parsed and validated together.
///
/// Built by [`ConfigSet::load`]. Its queries, such as
/// [`ConfigSet::settings`], cannot fail, because loading has already checked
/// everything they rely on.
#[derive(Clone, Debug)]
pub struct ConfigSet {
	/// The project governed by these configs.
	pub(super) project: RepoPath,
	/// Every tracked project root in the repository.
	pub(super) projects: BTreeSet<RepoPath>,
	/// The snapshot the configs were read from, which completes every [`Origin`].
	pub(super) revision: Revision,
	pub(super) version: Resolved<u32>,
	pub(super) time_zone: Resolved<String>,
	pub(super) classes: BTreeMap<ClassName, ClassDefinition>,
	pub(super) contexts: BTreeMap<String, ContextDefinition>,
	/// The definitions of loaded presets that the project's config does not
	/// import, which are validated all the same.
	pub(super) unimported: Vec<Unimported>,
	pub(super) repository: Option<Node>,
	/// Directory configs, by the directory that holds them.
	pub(super) directories: BTreeMap<RepoPath, Node>,
	/// Paired configs, by owner.
	pub(super) remotes: BTreeMap<String, Node>,
	pub(super) lockfile_directories: BTreeSet<RepoPath>,
	pub(super) built_in: BuiltIn,
}

/// A config with its imports expanded.
#[derive(Clone, Debug)]
pub(super) struct Node {
	pub(super) file: Arc<Parsed>,
	/// Every preset the config imports, depth-first in the order listed, with
	/// repetitions, each after the presets it imports itself.
	pub(super) imports: Vec<Expanded>,
}

/// The classes and contexts that a preset defines while the project's config
/// does not import it.
#[derive(Clone, Debug)]
pub(crate) struct Unimported {
	/// The classes the preset defines.
	pub(crate) classes: BTreeSet<ClassName>,
	/// The contexts the preset defines.
	pub(crate) contexts: BTreeMap<String, ContextDefinition>,
}

/// One preset in a config's expanded imports.
#[derive(Clone, Debug)]
pub(super) struct Expanded {
	pub(super) preset: Arc<Parsed>,
	/// The config that imports it, then every preset on the way, outermost
	/// first.
	pub(super) chain: Vec<RepoPath>,
}

/// The config files and lockfiles among a snapshot's paths.
#[derive(Debug, Default)]
struct Found {
	repository: Option<RepoPath>,
	/// Names owned by this project; all are parsed, even when unused.
	own_presets: BTreeSet<String>,
	/// Presets, by import identifier.
	presets: BTreeMap<String, RepoPath>,
	/// `.yml` files in the presets folder, by the identifier they would have
	/// as `.yaml` files, for a correction.
	misnamed_presets: BTreeMap<String, RepoPath>,
	/// Paired configs, by owner.
	remotes: BTreeMap<String, RepoPath>,
	/// Directory configs, by the directory that holds them.
	directories: BTreeMap<RepoPath, RepoPath>,
	lockfile_directories: BTreeSet<RepoPath>,
}

/// Sorts the snapshot's paths into config files and lockfiles.
///
/// Nothing under `.source-sentry/` is a directory config or a local
/// lockfile: the repository config, presets and remote files live there.
fn discover(paths: Vec<RepoPath>, project: &RepoPath) -> Found {
	let mut found = Found::default();
	for path in paths {
		if let Some(inside) = path
			.strip_prefix(project)
			.and_then(|path| path.strip_prefix(DIR_NAME))
			.and_then(|rest| rest.strip_prefix('/'))
		{
			discover_inside(&mut found, &path, inside);
			continue;
		}
		if path.components().any(|part| part == DIR_NAME) {
			continue;
		}
		let Some(directory) = path.parent() else {
			continue;
		};
		match path.file_name() {
			Some(CONFIG_NAME) => {
				found.directories.insert(directory, path);
			}
			Some(LOCKFILE_NAME) => {
				found.lockfile_directories.insert(directory);
			}
			_ => {}
		}
	}
	found
}

/// Sorts a path inside `.source-sentry/`, given relative to it.
fn discover_inside(found: &mut Found, path: &RepoPath, inside: &str) {
	if inside == CONFIG_NAME {
		found.repository = Some(path.clone());
	} else if let Some(preset) = inside
		.strip_prefix(PRESETS_DIR_NAME)
		.and_then(|rest| rest.strip_prefix('/'))
	{
		if let Some(name) = file_stem(preset, ".yaml") {
			found.own_presets.insert(name.to_owned());
			found.presets.insert(name.to_owned(), path.clone());
		} else if let Some(name) = file_stem(preset, ".yml") {
			found.misnamed_presets.insert(name.to_owned(), path.clone());
		}
	} else if let Some(remote) = inside
		.strip_prefix(REMOTES_DIR_NAME)
		.and_then(|rest| rest.strip_prefix('/'))
		&& !remote.contains('/')
		&& let Some(owner) = file_stem(remote, ".yaml")
	{
		found.remotes.insert(owner.to_owned(), path.clone());
	}
}

/// `path` without `extension`, when it has the extension and a non-empty
/// file name before it.
fn file_stem<'p>(path: &'p str, extension: &str) -> Option<&'p str> {
	path
		.strip_suffix(extension)
		.filter(|stem| !stem.is_empty() && !stem.ends_with('/'))
}

/// The files parsed from a snapshot. A file that failed to parse is absent,
/// and its errors are already recorded.
#[derive(Debug, Default)]
struct Files {
	repository: Option<Arc<Parsed>>,
	presets: BTreeMap<String, Arc<Parsed>>,
	directories: BTreeMap<RepoPath, Arc<Parsed>>,
	remotes: BTreeMap<String, Arc<Parsed>>,
}

impl Files {
	/// Reads and parses every config that `found` lists.
	fn read<S: Snapshot>(
		snapshot: &S,
		found: &Found,
		errors: &mut Vec<ConfigError>,
	) -> Result<Self, BackendError> {
		let mut read = |path: &RepoPath, kind| -> Result<_, BackendError> {
			let name = path.file_name().unwrap_or_default();
			if kind == ConfigKind::Paired
				&& !file_stem(name, ".yaml").is_some_and(is_owner_name)
			{
				let error = ConfigError::new(
					path,
					ConfigErrorKind::InvalidName {
						name: name.to_owned(),
						what: "remote owner name",
					},
				);
				errors.push(error.correct(format!(
					"Rename the paired config and its owner lockfile; owner names \
					 {OWNER_NAME_RULE}"
				)));
				return Ok(None);
			}
			let bytes = snapshot.read(path)?;
			Ok(match parse::parse(path, kind, &bytes) {
				Ok(parsed) => Some(Arc::new(parsed)),
				Err(file_errors) => {
					errors.extend(file_errors);
					None
				}
			})
		};
		let mut files = Self::default();
		if let Some(path) = &found.repository {
			files.repository = read(path, ConfigKind::Repository)?;
		}
		for (name, path) in found
			.presets
			.iter()
			.filter(|(name, _)| found.own_presets.contains(*name))
		{
			if let Some(parsed) = read(path, ConfigKind::Preset)? {
				files.presets.insert(name.clone(), parsed);
			}
		}
		for (directory, path) in &found.directories {
			if let Some(parsed) = read(path, ConfigKind::Directory)? {
				files.directories.insert(directory.clone(), parsed);
			}
		}
		for (owner, path) in &found.remotes {
			if let Some(parsed) = read(path, ConfigKind::Paired)? {
				files.remotes.insert(owner.clone(), parsed);
			}
		}
		let mut attempted = found.own_presets.clone();
		loop {
			let needed: BTreeSet<_> = files
				.all()
				.flat_map(|file| file.imports.iter().map(|import| import.value.clone()))
				.filter(|name| !attempted.contains(name))
				.collect();
			if needed.is_empty() {
				break;
			}
			for name in needed {
				attempted.insert(name.clone());
				if let Some(path) = found.presets.get(&name)
					&& let Some(parsed) = read(path, ConfigKind::Preset)?
				{
					files.presets.insert(name, parsed);
				}
			}
		}
		Ok(files)
	}

	/// Every parsed file.
	fn all(&self) -> impl Iterator<Item = &Arc<Parsed>> {
		self
			.repository
			.iter()
			.chain(self.presets.values())
			.chain(self.directories.values())
			.chain(self.remotes.values())
	}
}

impl ConfigSet {
	/// Reads and validates every config of `snapshot`.
	///
	/// Directory configs are found among all of the snapshot's paths, whatever
	/// the ignore patterns say. Without a repository config, the repository uses
	/// [`IMPLICIT_VERSION`](super::IMPLICIT_VERSION), UTC, no declared classes,
	/// and only the built-in [`DEFAULT_CONTEXT`](super::DEFAULT_CONTEXT).
	///
	/// # Errors
	///
	/// - [`LoadError::Backend`] when the snapshot cannot list or read its
	///   files.
	/// - [`LoadError::Invalid`] with every configuration error found: each
	///   file's own mistakes (see the [module documentation](super)), classes
	///   and contexts that the repository config does not declare, unknown
	///   presets, import cycles, and paired configs that import presets with
	///   settings a paired config may not have.
	pub fn load<S: Snapshot>(snapshot: &S) -> Result<Self, LoadError> {
		Self::load_project(snapshot, &RepoPath::ROOT)
	}

	/// Loads the project containing `start`, excluding nested projects.
	///
	/// # Errors
	///
	/// Fails with the same errors as [`Self::load`].
	pub fn load_project<S: Snapshot>(
		snapshot: &S,
		start: &RepoPath,
	) -> Result<Self, LoadError> {
		let paths = snapshot.paths()?;
		let projects = super::project_roots(&paths);
		let project = super::project_of(&projects, start);
		let owned = paths
			.iter()
			.filter(|path| super::project_of(&projects, path) == project)
			.cloned()
			.collect();
		let mut found = discover(owned, &project);
		sharing::find_presets(&mut found, &paths, &projects, &project);
		let mut errors = Vec::new();
		let files = Files::read(snapshot, &found, &mut errors)?;

		let definitions = sharing::definitions(&files, &mut errors);
		sharing::validate(&files, &definitions, &mut errors);

		// Without a valid repository config, declarations are unknown, and
		// checking against them would only repeat its own errors.
		if found.repository.is_none() || files.repository.is_some() {
			let declarations = Declarations::of(&definitions);
			for file in files.all() {
				declarations.check(file, &mut errors);
			}
		}
		check_imports(&files, &found, &mut errors);

		let mut node = |file: &Arc<Parsed>| Node {
			file: Arc::clone(file),
			imports: expand(file, &files.presets, &mut errors),
		};
		let repository = files.repository.as_ref().map(&mut node);
		let directories: BTreeMap<_, _> = files
			.directories
			.iter()
			.map(|(directory, file)| (directory.clone(), node(file)))
			.collect();
		let remotes: BTreeMap<_, _> = files
			.remotes
			.iter()
			.map(|(owner, file)| (owner.clone(), node(file)))
			.collect();
		for remote in remotes.values() {
			check_paired_imports(remote, &mut errors);
		}

		if !errors.is_empty() {
			errors.sort_by(|left, right| {
				(&left.file, left.position).cmp(&(&right.file, right.position))
			});
			errors.dedup();
			return Err(LoadError::Invalid(errors));
		}
		let repository_file = repository.as_ref().map(|node| node.file.as_ref());
		Ok(Self {
			project,
			projects,
			revision: snapshot.revision().clone(),
			version: version(repository_file),
			time_zone: time_zone(repository_file),
			classes: sharing::classes_from(&definitions),
			contexts: sharing::contexts_from(&definitions),
			unimported: sharing::unimported(&files, &definitions),
			repository,
			directories,
			remotes,
			lockfile_directories: found.lockfile_directories,
			built_in: BuiltIn::new(),
		})
	}
}

/// The classes and contexts that configs may use.
struct Declarations {
	classes: BTreeSet<ClassName>,
	contexts: BTreeSet<String>,
	/// Whether a repository config exists, for corrections.
	has_repository: bool,
}

impl Declarations {
	/// The repository config's declarations, plus the built-in default
	/// context.
	fn of(definitions: &[Expanded]) -> Self {
		let mut classes = BTreeSet::new();
		let mut contexts = BTreeSet::from([DEFAULT_CONTEXT.to_owned()]);
		for definition in definitions {
			if let Some(define) = &definition.preset.define {
				classes.extend(define.classes.keys().cloned());
				contexts.extend(define.contexts.keys().cloned());
			}
		}
		Self {
			classes,
			contexts,
			has_repository: !definitions.is_empty(),
		}
	}

	/// Where to declare a name, for a correction.
	fn correction(&self, key: &str) -> String {
		if self.has_repository {
			format!(
				"Declare it under `define.{key}` in .source-sentry/source-sentry.yaml"
			)
		} else {
			format!(
				"Create .source-sentry/source-sentry.yaml and declare it under \
				 `define.{key}`"
			)
		}
	}

	/// Reports every class and context that `file` uses without a
	/// declaration: in its `classes`, then in its `rules`, then in the rules
	/// of the contexts it defines.
	fn check(&self, file: &Parsed, errors: &mut Vec<ConfigError>) {
		let own = OwnDeclarations::of(file);
		self.check_classes(file, &own, errors);
		self.check_rules(file, &own, errors);
		self.check_defined_contexts(file, &own, errors);
	}

	/// Whether `class` is declared for `file`, by the repository config or
	/// by `file` itself.
	fn knows_class(&self, own: &OwnDeclarations<'_>, class: &ClassName) -> bool {
		self.classes.contains(class) || own.classes.contains(class)
	}

	/// The error for `class`, used without a declaration in `setting` of
	/// `file` at `position`.
	fn undeclared_class(
		&self,
		file: &Parsed,
		class: &ClassName,
		setting: String,
		position: Position,
	) -> ConfigError {
		ConfigError::new(
			&file.path,
			ConfigErrorKind::UndeclaredClass {
				class: class.to_string(),
			},
		)
		.at(Some(position))
		.in_setting(setting)
		.correct(self.correction("classes"))
	}

	/// Reports the undeclared classes of `file`'s own `classes`.
	fn check_classes(
		&self,
		file: &Parsed,
		own: &OwnDeclarations<'_>,
		errors: &mut Vec<ConfigError>,
	) {
		let Some(classes) = &file.classes else {
			return;
		};
		for (index, class) in classes.value.iter().enumerate() {
			if !self.knows_class(own, &class.value) {
				errors.push(self.undeclared_class(
					file,
					&class.value,
					format!("classes[{index}]"),
					class.position,
				));
			}
		}
	}

	/// Reports each undeclared context of `file`'s `rules`, followed by the
	/// undeclared classes of its rules.
	fn check_rules(
		&self,
		file: &Parsed,
		own: &OwnDeclarations<'_>,
		errors: &mut Vec<ConfigError>,
	) {
		for (context, list) in file.rules.iter().flat_map(|rules| &rules.value) {
			if !self.contexts.contains(context) && !own.contexts.contains(context) {
				errors.push(
					ConfigError::new(
						&file.path,
						ConfigErrorKind::UndeclaredContext {
							context: context.clone(),
						},
					)
					.at(Some(list.position))
					.in_setting(format!("rules.{context}"))
					.correct(self.correction("contexts")),
				);
			}
			for (index, rule) in list.value.iter().enumerate() {
				self.check_rule_classes(
					file,
					own,
					&rule.value.classes,
					&format!("rules.{context}[{index}].classes"),
					rule.position,
					errors,
				);
			}
		}
	}

	/// Reports the undeclared classes of the rules of every context that
	/// `file` defines.
	fn check_defined_contexts(
		&self,
		file: &Parsed,
		own: &OwnDeclarations<'_>,
		errors: &mut Vec<ConfigError>,
	) {
		let contexts = file.define.iter().flat_map(|define| &define.contexts);
		for (name, context) in contexts {
			let rules = context
				.value
				.context
				.rules
				.iter()
				.zip(&context.value.rules)
				.enumerate();
			for (index, (rule, position)) in rules {
				self.check_rule_classes(
					file,
					own,
					&rule.classes,
					&format!("define.contexts.{name}.rules[{index}].classes"),
					*position,
					errors,
				);
			}
		}
	}

	/// Reports each undeclared class among `classes`, those of one rule
	/// written at `setting`. The error points at the setting's own position
	/// when it is known, and at the rule's `position` otherwise.
	fn check_rule_classes(
		&self,
		file: &Parsed,
		own: &OwnDeclarations<'_>,
		classes: &[ClassName],
		setting: &str,
		position: Position,
		errors: &mut Vec<ConfigError>,
	) {
		for class in classes {
			if !self.knows_class(own, class) {
				let position = file
					.field_positions
					.get(setting)
					.copied()
					.unwrap_or(position);
				errors.push(self.undeclared_class(
					file,
					class,
					setting.to_owned(),
					position,
				));
			}
		}
	}
}

/// The classes and contexts that one config declares under its own
/// `define`.
struct OwnDeclarations<'a> {
	classes: BTreeSet<&'a ClassName>,
	contexts: BTreeSet<&'a String>,
}

impl<'a> OwnDeclarations<'a> {
	/// The declarations of `file`.
	fn of(file: &'a Parsed) -> Self {
		Self {
			classes: file
				.define
				.iter()
				.flat_map(|define| define.classes.keys())
				.collect(),
			contexts: file
				.define
				.iter()
				.flat_map(|define| define.contexts.keys())
				.collect(),
		}
	}
}

/// Reports imports of presets that do not exist, and import cycles.
fn check_imports(files: &Files, found: &Found, errors: &mut Vec<ConfigError>) {
	let available = found
		.presets
		.keys()
		.map(|name| quote(name))
		.collect::<Vec<_>>()
		.join(", ");
	for file in files.all() {
		for (index, import) in file.imports.iter().enumerate() {
			if found.presets.contains_key(&import.value) {
				continue;
			}
			let correction =
				if let Some(misnamed) = found.misnamed_presets.get(&import.value) {
					format!("Rename {misnamed} to end in `.yaml`")
				} else if available.is_empty() {
					format!(
						"Add .source-sentry/presets/{}.yaml, or remove the import",
						import.value
					)
				} else {
					format!("The presets are {available}")
				};
			errors.push(
				ConfigError::new(
					&file.path,
					ConfigErrorKind::UnknownPreset {
						name: import.value.clone(),
					},
				)
				.at(Some(import.position))
				.in_setting(format!("imports[{index}]"))
				.correct(correction),
			);
		}
	}
	let mut finished = BTreeSet::new();
	for name in files.presets.keys() {
		find_cycles(name, &files.presets, &mut finished, errors);
	}
}

/// Walks the imports of the preset `name` depth-first, reporting every
/// import that closes a cycle on the active stack.
///
/// The walk keeps its own stack rather than recursing, so that no chain of
/// presets, however long, can exhaust the program's stack.
fn find_cycles<'p>(
	name: &'p str,
	presets: &'p BTreeMap<String, Arc<Parsed>>,
	finished: &mut BTreeSet<&'p str>,
	errors: &mut Vec<ConfigError>,
) {
	let Some(preset) = presets.get(name) else {
		return;
	};
	if finished.contains(name) {
		return;
	}
	// The presets being walked, each with the index of its next import.
	let mut active: Vec<(&'p str, &'p Parsed, usize)> = vec![(name, preset, 0)];
	while let Some(frame) = active.last_mut() {
		let (name, preset, index) = *frame;
		frame.2 += 1;
		let Some(import) = preset.imports.get(index) else {
			active.pop();
			finished.insert(name);
			continue;
		};
		let imported = import.value.as_str();
		if let Some(start) = active.iter().position(|(open, ..)| *open == imported)
		{
			let mut cycle: Vec<String> = active[start..]
				.iter()
				.map(|(open, ..)| (*open).to_owned())
				.collect();
			cycle.push(imported.to_owned());
			errors.push(
				ConfigError::new(&preset.path, ConfigErrorKind::ImportCycle { cycle })
					.at(Some(import.position))
					.in_setting(format!("imports[{index}]"))
					.correct("Remove one of the imports on the cycle"),
			);
		} else if !finished.contains(imported)
			&& let Some(next) = presets.get(imported)
		{
			active.push((imported, next, 0));
		}
	}
}

/// Expands `file`'s imports depth-first, in the order listed, keeping
/// repetitions.
///
/// Unknown presets and imports that close a cycle are skipped here, because
/// [`check_imports`] reports them and loading then fails. An import nested
/// deeper than [`MAX_IMPORT_DEPTH`], or one that would take the expansion
/// past [`MAX_EXPANDED_IMPORTS`], stops the expansion and is reported in
/// `errors`, so that loading fails too.
fn expand(
	file: &Parsed,
	presets: &BTreeMap<String, Arc<Parsed>>,
	errors: &mut Vec<ConfigError>,
) -> Vec<Expanded> {
	let mut expansion = Expansion {
		presets,
		active: Vec::new(),
		chain: Vec::new(),
		expanded: Vec::new(),
	};
	if let Err(error) = expansion.visit(file) {
		errors.push(*error);
	}
	expansion.expanded
}

/// The state of one config's import expansion.
struct Expansion<'p> {
	presets: &'p BTreeMap<String, Arc<Parsed>>,
	/// The names of the presets being expanded, outermost first.
	active: Vec<&'p str>,
	/// The config, then every preset being expanded, outermost first.
	chain: Vec<RepoPath>,
	/// The presets expanded so far.
	expanded: Vec<Expanded>,
}

impl<'p> Expansion<'p> {
	/// Expands the imports of `file`, the config or a preset being expanded.
	/// It recurses no deeper than [`MAX_IMPORT_DEPTH`].
	///
	/// # Errors
	///
	/// Fails with the error of the import that passes a limit.
	fn visit(&mut self, file: &'p Parsed) -> Result<(), Box<ConfigError>> {
		self.chain.push(file.path.clone());
		for (index, import) in file.imports.iter().enumerate() {
			let Some(preset) = self.presets.get(&import.value) else {
				continue;
			};
			if self.active.contains(&import.value.as_str()) {
				continue;
			}
			if self.active.len() >= MAX_IMPORT_DEPTH {
				return Err(self.passed(
					file,
					index,
					ConfigErrorKind::ImportTooDeep {
						limit: MAX_IMPORT_DEPTH,
					},
					"Import some of these presets directly, instead of through one \
					 another",
				));
			}
			self.active.push(&import.value);
			self.visit(preset)?;
			self.active.pop();
			if self.expanded.len() >= MAX_EXPANDED_IMPORTS {
				return Err(self.passed(
					file,
					index,
					ConfigErrorKind::TooManyImports {
						limit: MAX_EXPANDED_IMPORTS,
					},
					"Remove repeated imports",
				));
			}
			self.expanded.push(Expanded {
				preset: Arc::clone(preset),
				chain: self.chain.clone(),
			});
		}
		self.chain.pop();
		Ok(())
	}

	/// The error of `file`'s import at `index`, which passes a limit, with
	/// the chain that brought `file` in.
	fn passed(
		&self,
		file: &Parsed,
		index: usize,
		kind: ConfigErrorKind,
		correction: &str,
	) -> Box<ConfigError> {
		let through = self.chain[..self.chain.len() - 1].to_vec();
		Box::new(
			ConfigError::new(&file.path, kind)
				.at(file.imports.get(index).map(|import| import.position))
				.in_setting(format!("imports[{index}]"))
				.through(through)
				.correct(correction),
		)
	}
}

/// Reports settings that a paired config may not have, but brings in through
/// its imports. A preset's `root`, `inherit`, `version` and `define` are
/// already errors on their own.
fn check_paired_imports(remote: &Node, errors: &mut Vec<ConfigError>) {
	for expanded in &remote.imports {
		let preset = &expanded.preset;
		let forbidden = [
			(
				"documents",
				preset.documents.as_ref().map(|value| value.position),
			),
			("rules", preset.rules.as_ref().map(|value| value.position)),
			("series", preset.series.as_ref().map(|value| value.position)),
		];
		for (key, position) in forbidden {
			let Some(position) = position else {
				continue;
			};
			errors.push(
				ConfigError::new(
					&preset.path,
					ConfigErrorKind::ForbiddenSetting {
						key: key.to_owned(),
						kind: ConfigKind::Paired,
					},
				)
				.at(Some(position))
				.in_setting(key)
				.through(expanded.chain.clone())
				.correct(format!(
					"A paired config allows only `imports`, `classes`, `owners` and \
					 `schedule`, including through its imports; remove `{key}` from \
					 this preset, or stop importing it from {}",
					remote.file.path
				)),
			);
		}
	}
}

/// The origin of a value that the repository config sets at `position`.
fn repository_origin(file: &Parsed, position: Position) -> Origin {
	Origin::Config(ConfigOrigin {
		file: file.path.clone(),
		position: Some(position),
		import_chain: Vec::new(),
		scope: Scope::Repository,
	})
}

/// The repository's version, or the implicit one without a repository config.
/// Loading has checked that a repository config sets a supported version.
fn version(repository: Option<&Parsed>) -> Resolved<u32> {
	match repository
		.and_then(|file| file.version.as_ref().map(|version| (file, version)))
	{
		Some((file, version)) => Resolved {
			value: version.value,
			origin: repository_origin(file, version.position),
		},
		None => Resolved {
			value: IMPLICIT_VERSION,
			origin: Origin::BuiltIn,
		},
	}
}

/// The time zone for cadence dates.
fn time_zone(repository: Option<&Parsed>) -> Resolved<String> {
	let configured = repository
		.and_then(|file| file.time_zone.as_ref().map(|zone| (file, zone)));
	match configured {
		Some((file, zone)) => Resolved {
			value: zone.value.clone(),
			origin: repository_origin(file, zone.position),
		},
		None => Resolved {
			value: DEFAULT_TIME_ZONE.to_owned(),
			origin: Origin::BuiltIn,
		},
	}
}

/// The declared classes.
fn classes(
	repository: Option<&Parsed>,
) -> BTreeMap<ClassName, ClassDefinition> {
	let Some((file, define)) = repository
		.and_then(|file| file.define.as_ref().map(|define| (file, define)))
	else {
		return BTreeMap::new();
	};
	define
		.classes
		.iter()
		.map(|(name, class)| {
			(
				name.clone(),
				ClassDefinition {
					description: class.value.clone(),
					origin: repository_origin(file, class.position),
				},
			)
		})
		.collect()
}

/// The declared contexts.
fn contexts(
	repository: Option<&Parsed>,
) -> BTreeMap<String, ContextDefinition> {
	let Some((file, define)) = repository
		.and_then(|file| file.define.as_ref().map(|define| (file, define)))
	else {
		return BTreeMap::new();
	};
	define
		.contexts
		.iter()
		.map(|(name, context)| {
			(
				name.clone(),
				ContextDefinition {
					context: context.value.context.clone(),
					origin: repository_origin(file, context.position),
					rule_origins: context
						.value
						.rules
						.iter()
						.map(|position| repository_origin(file, *position))
						.collect(),
				},
			)
		})
		.collect()
}
