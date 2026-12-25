//! Pattern sources: globs resolved against a base directory and expanded
//! over tracked paths.

use std::borrow::Cow;
use std::collections::BTreeSet;

use globset::{Glob, GlobBuilder};
use regex::bytes::{Regex, RegexBuilder};

mod alternatives;

use self::alternatives::Alternatives;
use crate::model::{
	Forbidden, GLOB_SYNTAX, PathError, RepoPath, Segment, forbidden, has_glob,
	segments,
};

/// A pattern source, resolved against the repository root and compiled.
///
/// The base depends on the spelling: a leading `/` is the repository root,
/// and any other pattern is relative to the directory of the document that
/// declares it, where leading `./` and `../` components apply and may climb
/// no higher than the root. A remote document has no directory, so its
/// patterns must start with `/`. The base's directories are taken literally,
/// whatever characters their names hold; only the pattern as written has
/// glob meaning.
///
/// Matching uses gitignore-style glob conventions on the whole repository
/// path: `*`, `?` and classes such as `[*]` never match `/`, while `**`
/// matches any number of directories when it is a whole component (elsewhere
/// it acts as `*`). `?` and a class match one character, such as `é`,
/// however many bytes it takes. Each brace alternative uses its own
/// component boundaries, including resolution of empty, `.` and `..`
/// components. For example,
/// `input/{**,./a}/leaf.rs` can match `input/leaf.rs` and `input/a/leaf.rs`.
/// An empty alternative can omit part of the pattern, as in `{,a}b.txt`.
/// Every arm must leave a nonempty body without a trailing slash, and must
/// resolve to a pattern below the repository root.
/// Matching is case-sensitive everywhere.
///
/// Discovery expands every live pattern source with it. It is public so that
/// the mutation commands can expand a pattern before recording it,
/// and so that evaluation can compare patterns by their resolved glob.
///
/// # Examples
///
/// ```
/// use std::collections::BTreeSet;
///
/// use source_sentry_core::model::SourceGlob;
/// use source_sentry_core::model::RepoPath;
///
/// let path = |path| RepoPath::new(path).unwrap();
/// let document = path("docs/guide.md");
/// let glob = SourceGlob::compile(Some(&document), "../src/*.rs").unwrap();
/// assert_eq!(glob.rooted(), "/src/*.rs");
///
/// let tracked = BTreeSet::from([path("src/a.rs"), path("src/deep/b.rs")]);
/// assert_eq!(glob.expand(&tracked), BTreeSet::from([path("src/a.rs")]));
/// assert!(!glob.is_match(&path("src/deep/b.rs")));
/// ```
#[derive(Clone, Debug)]
pub struct SourceGlob {
	/// The resolved pattern, without its leading `/`.
	glob: String,
	/// The literal directories before the first wildcard, under which every
	/// match lies.
	prefix: RepoPath,
	matcher: Matcher,
	/// An arm climbs out of a base directory that rooting spells as a glob.
	needs_rooted_reexpression: bool,
}

#[derive(Clone, Debug)]
enum Matcher {
	Regex(Regex),
	Alternatives(Alternatives),
}

/// Why a pattern source was rejected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PatternProblem {
	/// The pattern or a complete brace alternative is empty.
	#[error("the pattern is empty")]
	Empty,
	/// A source pattern or an expanded brace alternative ends with a separator.
	#[error(
		"it or one of its brace alternatives ends with `/`. Remove the slash to name a file, or use a file glob \
		 beneath the directory, such as `dir/**`"
	)]
	TrailingSlash,
	/// The pattern contains a control character.
	#[error("it contains a control character")]
	ControlCharacter,
	/// The pattern uses `\`, which no Source Sentry path may.
	#[error(
		"it contains a backslash; separate components with `/`, and match a \
		 literal wildcard with a class such as `[*]`"
	)]
	Backslash,
	/// A filesystem-absolute, drive-letter or UNC spelling.
	#[error(
		"it is a filesystem path; start it with a single `/` for the repository \
		 root"
	)]
	FilesystemAbsolute,
	/// A remote document's pattern that does not start with `/`.
	#[error(
		"it is relative, but a remote document's patterns must start with `/`"
	)]
	NotRooted,
	/// The pattern climbs above the repository root.
	#[error("it climbs above the repository root")]
	EscapesRepository,
	/// A `..` that follows a wildcard, which cannot be resolved lexically.
	#[error("`..` follows a wildcard; write the directories out instead")]
	ParentAfterWildcard,
	/// The pattern or a complete brace alternative resolves to the repository root.
	#[error("it names the repository root rather than files")]
	Root,
	/// The resolved base is not a valid path.
	#[error(transparent)]
	Path(PathError),
	/// The glob syntax is invalid.
	#[error("{0}")]
	Glob(String),
}

/// One component of a resolved pattern.
#[derive(Clone, Copy)]
enum Component<'a> {
	/// A directory of the base, named literally whatever its characters.
	Base(&'a str),
	/// A component of the authored pattern, with its glob meaning.
	Authored(&'a str),
}

impl<'a> Component<'a> {
	/// The component's name as written.
	fn name(self) -> &'a str {
		match self {
			Self::Base(name) | Self::Authored(name) => name,
		}
	}

	/// Whether the component holds glob syntax; a base directory never does.
	fn is_wildcard(self) -> bool {
		match self {
			Self::Base(_) => false,
			Self::Authored(name) => has_glob(name),
		}
	}

	/// The component as glob text: a base directory matches only itself.
	fn glob(self) -> String {
		match self {
			Self::Base(name) => literal_glob(name),
			Self::Authored(name) => name.to_owned(),
		}
	}
}

/// `path` as glob text that matches only `path`: each character of glob
/// syntax is wrapped in a class, such as `[*]`. Resolved patterns name their
/// base directory this way.
pub(crate) fn literal_glob(path: &str) -> String {
	let mut escaped = String::with_capacity(path.len());
	for character in path.chars() {
		if GLOB_SYNTAX.contains(&character) {
			escaped.push('[');
			escaped.push(character);
			escaped.push(']');
		} else {
			escaped.push(character);
		}
	}
	escaped
}

/// The part of a resolved pattern below `project`, with its leading `/`, or
/// `None` when the pattern leaves the project. `rooted` is written as
/// [`SourceGlob::rooted`] writes it, so the project's directory is compared
/// as glob text.
///
/// # Examples
///
/// ```
/// use source_sentry_core::model::{RepoPath, project_pattern};
///
/// let project = RepoPath::new("pkg[1]").unwrap();
/// let inside = project_pattern(&project, "/pkg[[]1[]]/src/*.rs");
/// assert_eq!(inside, Some("/src/*.rs"));
/// assert_eq!(project_pattern(&project, "/pkg[1]/src/*.rs"), None);
/// ```
#[must_use]
pub fn project_pattern<'a>(
	project: &RepoPath,
	rooted: &'a str,
) -> Option<&'a str> {
	if project.is_root() {
		return Some(rooted);
	}
	rooted
		.strip_prefix('/')?
		.strip_prefix(&literal_glob(project.as_str()))
		.filter(|rest| rest.starts_with('/'))
}

impl SourceGlob {
	/// Whether a terminal slash makes the pattern invalid. This lets callers
	/// catch it before rebasing. Malformed brace syntax is diagnosed by
	/// compilation.
	#[must_use]
	pub fn has_trailing_slash(declared: &str) -> bool {
		if declared.ends_with('/') {
			return true;
		}
		if !declared.ends_with('}') || !declared.contains('/') {
			return false;
		}

		let rooted = declared
			.strip_prefix(":/")
			.or_else(|| declared.strip_prefix('/'));
		let body = rooted.unwrap_or(declared);
		let normalized = alternatives::normalize_class_components(body)
			.unwrap_or(Cow::Borrowed(body));
		Alternatives::parse(&normalized)
			.is_ok_and(|parsed| parsed.has_trailing_slash(rooted.is_some()))
	}

	/// Resolves and compiles `declared`, a pattern that `document` declares,
	/// or that a remote document declares when `document` is `None`.
	///
	/// # Errors
	///
	/// Fails with the [`PatternProblem`] that applies: an empty pattern, a
	/// trailing slash, a control character, a backslash, a filesystem-absolute
	/// spelling, a relative pattern of a remote document, a climb above the
	/// root, a `..` after a wildcard, a pattern that names the root, or invalid
	/// glob syntax.
	pub fn compile(
		document: Option<&RepoPath>,
		declared: &str,
	) -> Result<Self, PatternProblem> {
		Self::compile_project(&RepoPath::ROOT, document, declared)
	}

	/// Compiles a source glob with project and repository root spellings.
	///
	/// # Errors
	///
	/// Fails for invalid globs or paths outside the repository.
	pub fn compile_project(
		project: &RepoPath,
		document: Option<&RepoPath>,
		declared: &str,
	) -> Result<Self, PatternProblem> {
		reject_forbidden(declared)?;
		if Self::has_trailing_slash(declared) {
			return Err(PatternProblem::TrailingSlash);
		}

		let (base, body) = match (
			declared.strip_prefix(":/"),
			declared.strip_prefix('/'),
			document,
		) {
			(Some(rooted), _, _) => (RepoPath::ROOT, rooted),
			(None, Some(rooted), _) => (project.clone(), rooted),
			(None, None, Some(document)) => {
				(document.parent().unwrap_or(RepoPath::ROOT), declared)
			}
			(None, None, None) => return Err(PatternProblem::NotRooted),
		};
		Self::compile_body(&base, body)
	}

	/// Compiles a relative pattern from the supplied base directory, before
	/// re-expressing its literal prefix. Use [`Self::compile_project`] for a
	/// declaration that can specify its own anchor.
	///
	/// # Errors
	///
	/// Fails for invalid patterns, including an alternative with an empty body
	/// or a path that escapes the repository.
	pub fn compile_relative(
		base: &RepoPath,
		declared: &str,
	) -> Result<Self, PatternProblem> {
		reject_forbidden(declared)?;
		if Self::has_trailing_slash(declared) {
			return Err(PatternProblem::TrailingSlash);
		}
		Self::compile_body(base, declared)
	}

	fn compile_body(base: &RepoPath, body: &str) -> Result<Self, PatternProblem> {
		if body.contains('{')
			&& let Some(glob) = Self::compile_brace_components(base, body)?
		{
			return Ok(glob);
		}

		let components = components(base, body)?;
		if components.is_empty() {
			return Err(PatternProblem::Root);
		}
		let literal = components
			.iter()
			.take_while(|component| !component.is_wildcard())
			.map(|component| component.name())
			.collect::<Vec<_>>();
		let prefix = pattern_prefix(&literal)?;
		let glob = spell(&components, None);
		let matcher = compile_path_glob(&glob, false, Unit::Character)
			.map_err(PatternProblem::Glob)?;
		let alternatives = if body.contains('{') {
			let has_globstar =
				body.bytes().filter(|&byte| byte == b'*').take(2).count() == 2;
			let parsed = Alternatives::parse(&glob).map_err(PatternProblem::Glob)?;
			let (arms, trimmed) = parsed.arms.normalize_components()?;
			(trimmed || has_globstar).then_some(arms)
		} else {
			None
		};
		let matcher =
			alternatives.map_or(Matcher::Regex(matcher), Matcher::Alternatives);

		Ok(Self {
			glob,
			prefix,
			matcher,
			needs_rooted_reexpression: false,
		})
	}

	/// Resolve parent components and empty arms before the lexical pass
	/// can change which path components an alternative exposes.
	fn compile_brace_components(
		base: &RepoPath,
		body: &str,
	) -> Result<Option<Self>, PatternProblem> {
		let (prefix, suffix) = split_pattern_prefix(body);
		if !could_have_brace_parents(suffix) && !could_have_empty_arm(suffix) {
			return Ok(None);
		}

		let base_components = components(base, prefix)?;
		let literal = base_components
			.iter()
			.map(|component| component.name())
			.collect::<Vec<_>>();
		let normalized = alternatives::normalize_class_components(suffix)?;
		path_glob(&normalized, false)
			.map_err(|error| PatternProblem::Glob(error.kind().to_string()))?;
		let parsed =
			Alternatives::parse(&normalized).map_err(PatternProblem::Glob)?;
		if parsed.omits_body {
			return Err(PatternProblem::Empty);
		}

		let Some((arms, retained)) = parsed
			.arms
			.resolve_parents(&literal, parsed.has_empty_arm)?
		else {
			return Ok(None);
		};

		// An empty arm can expose a component that the lexical pass removes.
		let authored = || spell(&base_components, Some(suffix));
		let glob = if parsed.has_empty_arm {
			authored()
		} else {
			components(base, body)
				.ok()
				.filter(|legacy| {
					legacy.get(literal.len()..).is_some_and(|parts| {
						Alternatives::keeps_alternatives(suffix, &spell(parts, None))
					})
				})
				.map_or_else(authored, |legacy| spell(&legacy, None))
		};

		let (arms, _) = arms.normalize_components()?;
		Ok(Some(Self {
			glob,
			prefix: pattern_prefix(&literal[..retained])?,
			matcher: Matcher::Alternatives(arms),
			needs_rooted_reexpression: literal[retained..]
				.iter()
				.any(|part| has_glob(part)),
		}))
	}

	/// The resolved pattern, written with a leading `/`, such as `/src/*.rs`
	/// for `../src/*.rs` declared in `docs/guide.md`. Two patterns with the
	/// same rooted form match the same paths.
	#[must_use]
	pub fn rooted(&self) -> String {
		format!("/{}", self.glob)
	}

	/// A rooted spelling suitable for writing into a project's declaration.
	/// Resolve parents before spelling a base directory they would otherwise
	/// see as glob syntax.
	pub(crate) fn reexpress_rooted(&self) -> Result<String, PatternProblem> {
		if self.needs_rooted_reexpression
			&& let Matcher::Alternatives(arms) = &self.matcher
		{
			return arms.spelling().map(|spelling| format!("/{spelling}"));
		}
		Ok(self.rooted())
	}

	/// The resolved literal prefix, which contains every match.
	#[must_use]
	pub fn literal_prefix(&self) -> &RepoPath {
		&self.prefix
	}

	/// A globset candidate filter that accepts every match of this pattern.
	/// Brace alternatives with normalized components, globstars or empty
	/// arms need the full matcher to be tested. The glob library reads `?`
	/// and a class as one byte, so each is widened to `*`, which accepts any
	/// one character, however many bytes it takes.
	pub(crate) fn prefilter(&self) -> Result<Glob, globset::Error> {
		let glob = match self.matcher {
			Matcher::Regex(_) => widened(&self.glob),
			Matcher::Alternatives(_) => Cow::Borrowed("**"),
		};
		path_glob(&glob, false)
	}

	/// Whether the pattern matches `path`, excluding Source Sentry lockfiles.
	#[must_use]
	pub fn is_match(&self, path: &RepoPath) -> bool {
		if path.is_lockfile() || !path.starts_with(&self.prefix) {
			return false;
		}

		match &self.matcher {
			Matcher::Regex(matcher) => matcher.is_match(path.as_str().as_bytes()),
			Matcher::Alternatives(matcher) => matcher.is_match(path.as_str()),
		}
	}

	/// Every path in `tracked` that the pattern matches: its current matches,
	/// when `tracked` holds a snapshot's tracked paths.
	#[must_use]
	pub fn expand(&self, tracked: &BTreeSet<RepoPath>) -> BTreeSet<RepoPath> {
		tracked
			.iter()
			.filter(|path| self.is_match(path))
			.cloned()
			.collect()
	}
}

/// `glob` with each `?` and each class written as `*`, which matches every
/// path either matches, and more. A glob without them is returned as it is.
fn widened(glob: &str) -> Cow<'_, str> {
	if !glob.contains(['?', '[']) {
		return Cow::Borrowed(glob);
	}

	let mut widened = String::with_capacity(glob.len());
	let mut copied = 0;
	let mut bytes = glob.bytes().enumerate().peekable();
	while let Some((start, byte)) = bytes.next() {
		let end = match byte {
			b'?' => start,
			b'[' => match alternatives::class_end(&mut bytes) {
				Some(end) => end,
				None => break,
			},
			_ => continue,
		};
		widened.push_str(&glob[copied..start]);
		widened.push('*');
		copied = end + 1;
	}

	widened.push_str(&glob[copied..]);
	Cow::Owned(widened)
}

/// Split a pattern before the component that first uses glob syntax.
pub(super) fn split_pattern_prefix(declared: &str) -> (&str, &str) {
	let first = declared.find(GLOB_SYNTAX).unwrap_or(declared.len());
	let split = declared[..first].rfind('/').map_or(0, |index| index + 1);
	declared.split_at(split)
}

/// An alternative can join dots around a group to make a parent.
pub(super) fn could_have_brace_parents(pattern: &str) -> bool {
	pattern.contains('{')
		&& pattern.bytes().filter(|&byte| byte == b'.').take(2).count() == 2
}

/// An arm can be empty directly or contain a group of only empty arms.
pub(super) fn could_have_empty_arm(pattern: &str) -> bool {
	pattern
		.as_bytes()
		.windows(2)
		.any(|pair| matches!(pair, b"{," | b",}" | b",," | b"{}"))
}

/// Resolve the components that can be read directly without branching.
fn components<'a>(
	base: &'a RepoPath,
	body: &'a str,
) -> Result<Vec<Component<'a>>, PatternProblem> {
	let mut components: Vec<_> = base.components().map(Component::Base).collect();
	for segment in segments(body) {
		match segment {
			Segment::Parent => match components.last() {
				None => return Err(PatternProblem::EscapesRepository),
				Some(last) if last.is_wildcard() => {
					return Err(PatternProblem::ParentAfterWildcard);
				}
				Some(_) => {
					components.pop();
				}
			},
			Segment::Name(name) => components.push(Component::Authored(name)),
		}
	}
	Ok(components)
}

fn spell(components: &[Component<'_>], suffix: Option<&str>) -> String {
	components
		.iter()
		.map(|component| component.glob())
		.chain(suffix.map(str::to_owned))
		.collect::<Vec<_>>()
		.join("/")
}

fn pattern_prefix(components: &[&str]) -> Result<RepoPath, PatternProblem> {
	RepoPath::new(&components.join("/")).map_err(|error| match error {
		PathError::FilesystemAbsolute(_) => PatternProblem::FilesystemAbsolute,
		error => PatternProblem::Path(error),
	})
}

/// What `?` and a character class consume of a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
	/// One character, a Unicode scalar value, as source globs read a path.
	Character,
	/// One byte, as git reads a `.gitignore` pattern, so that `?` takes one
	/// of the two bytes of `é`.
	Byte,
}

/// Compiles a path glob with the caller's escape rules and with `/`
/// excluded from `*`, `?` and both positive and negated character classes.
/// `?` and each class consume one `unit` of the path; `*` and `**` match the
/// same paths whatever the unit.
///
/// # Errors
///
/// Returns a description of invalid glob or regex syntax, or a regex
/// compilation limit exceeded by the pattern.
pub(crate) fn compile_path_glob(
	glob: &str,
	backslash_escape: bool,
	unit: Unit,
) -> Result<Regex, String> {
	let glob = path_glob(glob, backslash_escape)
		.map_err(|error| error.kind().to_string())?;
	let source = match unit {
		Unit::Character => Cow::Owned(character_regex(glob.regex())?),
		Unit::Byte => Cow::Borrowed(glob.regex()),
	};

	// Globset emits flat regex classes and escapes literal brackets, but
	// literal_separator only affects the star and question-mark tokens.
	// Intersect each complete class with `[^/]`, including its negation.
	let mut regex = String::with_capacity(source.len());
	let mut characters = source.chars();
	while let Some(character) = characters.next() {
		match character {
			'\\' => {
				regex.push(character);
				regex.extend(characters.next());
			}
			'[' => regex.push_str("[["),
			']' => regex.push_str("]&&[^/]]"),
			_ => regex.push(character),
		}
	}

	RegexBuilder::new(&regex)
		.dot_matches_new_line(true)
		.build()
		.map_err(|error| error.to_string())
}

/// Globset's regex `source`, rewritten to read characters. Globset turns
/// Unicode off, with a leading `(?-u)`, and spells each non-ASCII character
/// as the `\xNN` escapes of its UTF-8 bytes, so that `?` and a class consume
/// one byte, and `[é]` holds two bytes rather than one character. With
/// Unicode on, and each run of such escapes written as the characters it
/// encodes, they consume one character, and a range such as `[à-é]` spans
/// characters. Other escapes are copied as they are.
fn character_regex(source: &str) -> Result<String, String> {
	let invalid =
		|| format!("the glob library wrote an unexpected regex: {source}");
	let source = source.strip_prefix("(?-u)").unwrap_or(source);
	let mut rewritten = String::with_capacity(source.len());
	let mut encoded = Vec::new();
	let mut characters = source.chars();
	while let Some(character) = characters.next() {
		let escaped = (character == '\\').then(|| characters.next());
		if let Some(Some('x')) = escaped {
			let mut byte = 0;
			for _ in 0..2 {
				let digit = characters.next().and_then(|digit| digit.to_digit(16));
				byte = byte * 16 + digit.ok_or_else(invalid)?;
			}
			encoded.push(u8::try_from(byte).map_err(|_| invalid())?);
			continue;
		}

		// Globset escapes every byte of a character, so a run of escapes
		// ends with a whole character.
		let decoded =
			String::from_utf8(std::mem::take(&mut encoded)).map_err(|_| invalid())?;
		rewritten.push_str(&decoded);
		rewritten.push(character);
		if let Some(escaped) = escaped {
			rewritten.extend(escaped);
		}
	}

	let decoded = String::from_utf8(encoded).map_err(|_| invalid())?;
	rewritten.push_str(&decoded);
	Ok(rewritten)
}

/// Build a globset pattern with the shared path and escape rules.
fn path_glob(
	glob: &str,
	backslash_escape: bool,
) -> Result<Glob, globset::Error> {
	GlobBuilder::new(glob)
		.literal_separator(true)
		.backslash_escape(backslash_escape)
		.build()
}

/// Rejects the spellings that no Source Sentry path may use.
fn reject_forbidden(declared: &str) -> Result<(), PatternProblem> {
	if declared.is_empty() {
		return Err(PatternProblem::Empty);
	}
	match forbidden(declared) {
		Some(Forbidden::ControlCharacter) => Err(PatternProblem::ControlCharacter),
		Some(Forbidden::Backslash) => Err(PatternProblem::Backslash),
		Some(Forbidden::FilesystemAbsolute) => {
			Err(PatternProblem::FilesystemAbsolute)
		}
		// A pattern also may not start with `//`, the UNC spelling.
		None if declared.starts_with("//") => {
			Err(PatternProblem::FilesystemAbsolute)
		}
		None => Ok(()),
	}
}
