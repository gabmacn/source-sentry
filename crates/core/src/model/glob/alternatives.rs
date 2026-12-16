//! Match brace alternatives with path components determined by the chosen
//! path through the pattern.

use std::borrow::Cow;
use std::collections::HashSet;
use std::iter::Peekable;
use std::sync::Arc;

use regex::bytes::Regex;

use super::{
	PatternProblem, RepoPath, Unit, compile_path_glob, components, spell,
};

mod parents;
mod spelling;

/// A glob's alternatives as a graph. Arms converge at their shared suffix
/// so that consecutive groups do not multiply the size of the matcher.
#[derive(Clone, Debug)]
pub(super) struct Alternatives {
	steps: Vec<Step>,
	start: usize,
}

/// Authored syntax facts and the graph that selects files.
pub(super) struct ParsedAlternatives {
	pub(super) arms: Alternatives,
	/// A group with both an empty and a nonempty arm.
	pub(super) has_empty_arm: bool,
	/// An expansion emits no atoms.
	pub(super) omits_body: bool,
	ends_in_separator: bool,
}

impl ParsedAlternatives {
	/// An omitted body leaves a trailing slash when the pattern is rooted.
	pub(super) fn has_trailing_slash(&self, anchored: bool) -> bool {
		self.ends_in_separator || (anchored && self.omits_body)
	}
}

#[derive(Clone, Debug)]
enum Step {
	End,
	Choice(Vec<usize>),
	Match(Atom, usize),
}

#[derive(Clone, Debug)]
enum Atom {
	Byte(u8),
	Any,
	Class { matcher: Regex, spelling: Arc<str> },
	Star,
}

enum Token {
	Open,
	Comma,
	Close,
	Atom(Atom),
}

/// What a path through the graph has emitted at a component boundary. A
/// separator and the first dot are held until a component must be kept.
#[derive(Clone, Copy)]
enum Boundary {
	Start,
	StartDot,
	Between,
	BetweenDot,
	Body,
}

impl Boundary {
	const ALL: [Self; 5] = [
		Self::Start,
		Self::StartDot,
		Self::Between,
		Self::BetweenDot,
		Self::Body,
	];
}

#[derive(Clone, Copy)]
struct Normalized {
	step: usize,
	trimmed: bool,
	can_be_empty: bool,
}

/// The work at a particular step, including whether a globstar can start or
/// finish there in the chosen arm.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Mode {
	ComponentStart,
	ComponentBody,
	OneStar,
	TwoStars,
	Directories,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct State {
	step: usize,
	offset: usize,
	mode: Mode,
}

impl Alternatives {
	/// Parse brace choices with shared suffixes and record which spellings
	/// end in a separator or omit the entire body.
	pub(super) fn parse(glob: &str) -> Result<ParsedAlternatives, String> {
		let mut steps = vec![Step::End];
		let mut head = 0;
		let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
		let mut has_empty_arm = false;
		let mut ends_in_separator = false;
		let mut empty_suffixes = HashSet::from([0]);

		for token in tokens(glob)?.into_iter().rev() {
			match token {
				Token::Close => groups.push((head, Vec::new())),
				Token::Comma => {
					if let Some((suffix, arms)) = groups.last_mut() {
						arms.push(head);
						head = *suffix;
					} else {
						head = push(&mut steps, Step::Match(Atom::Byte(b','), head));
					}
				}
				Token::Open => {
					let Some((suffix, mut arms)) = groups.pop() else {
						return Err("unclosed brace group".into());
					};
					arms.push(head);
					has_empty_arm |=
						arms.contains(&suffix) && arms.iter().any(|&arm| arm != suffix);
					let can_be_empty =
						arms.iter().any(|arm| empty_suffixes.contains(arm));
					head = choice(&mut steps, arms);

					if can_be_empty {
						empty_suffixes.insert(head);
					}
				}
				Token::Atom(atom) => {
					ends_in_separator |=
						matches!(atom, Atom::Byte(b'/')) && empty_suffixes.contains(&head);
					head = push(&mut steps, Step::Match(atom, head));
				}
			}
		}

		if !groups.is_empty() {
			return Err("unopened brace group".into());
		}
		Ok(ParsedAlternatives {
			arms: Self { steps, start: head },
			has_empty_arm,
			omits_body: empty_suffixes.contains(&head),
			ends_in_separator,
		})
	}

	/// Resolve parents against a literal prefix, returning the minimum
	/// retained length when parents or empty arms require the graph matcher.
	pub(super) fn resolve_parents(
		&self,
		prefix: &[&str],
		keep_without_parents: bool,
	) -> Result<Option<(Self, usize)>, PatternProblem> {
		parents::resolve(self, prefix, keep_without_parents)
	}

	/// Whether a lexical rewrite kept the commas and character classes.
	/// It cannot remove a brace, but it can remove a comma while trying to
	/// pop a component or re-interpret a slash inside a class.
	pub(super) fn keeps_alternatives(before: &str, after: &str) -> bool {
		if before == after {
			return true;
		}
		let commas = |text: &str| text.bytes().filter(|&byte| byte == b',').count();
		let classes = |text: &str| {
			tokens(text).ok().map(|tokens| {
				tokens
					.into_iter()
					.filter_map(|token| {
						if let Token::Atom(Atom::Class { spelling, .. }) = token {
							Some(spelling)
						} else {
							None
						}
					})
					.collect::<Vec<_>>()
			})
		};
		commas(before) == commas(after)
			&& (!before.contains('[') || classes(before) == classes(after))
	}

	/// Normalize empty and dot components, recording whether any were removed
	/// and rejecting a graph with an arm that ends at the repository root. Each
	/// original step has one result per boundary state to preserve shared suffixes.
	pub(super) fn normalize_components(
		&self,
	) -> Result<(Self, bool), PatternProblem> {
		let mut steps = vec![Step::End];
		let mut suffixes = Vec::with_capacity(self.steps.len());
		for step in &self.steps {
			let normalized = Boundary::ALL.map(|boundary| {
				let suffix = |next: usize, boundary: Boundary| -> Normalized {
					let next: &[Normalized; Boundary::ALL.len()] = &suffixes[next];
					next[boundary as usize]
				};
				match step {
					Step::End => Normalized {
						step: 0,
						trimmed: !matches!(boundary, Boundary::Start | Boundary::Body),
						can_be_empty: true,
					},
					Step::Choice(arms) => {
						let mut trimmed = false;
						let mut can_be_empty = false;
						let arms = arms
							.iter()
							.map(|&arm| {
								let next = suffix(arm, boundary);
								trimmed |= next.trimmed;
								can_be_empty |= next.can_be_empty;
								next.step
							})
							.collect();
						Normalized {
							step: choice(&mut steps, arms),
							trimmed,
							can_be_empty,
						}
					}
					Step::Match(Atom::Byte(b'/'), next) => {
						let following = match boundary {
							Boundary::Start | Boundary::StartDot => Boundary::Start,
							_ => Boundary::Between,
						};
						let mut next = suffix(*next, following);
						next.trimmed |= !matches!(boundary, Boundary::Body);
						next
					}
					Step::Match(Atom::Byte(b'.'), next)
						if matches!(boundary, Boundary::Start | Boundary::Between) =>
					{
						let following = match boundary {
							Boundary::Start => Boundary::StartDot,
							_ => Boundary::BetweenDot,
						};
						suffix(*next, following)
					}
					Step::Match(atom, next) => {
						let mut next = suffix(*next, Boundary::Body);
						next.can_be_empty = false;
						next.step = push(&mut steps, Step::Match(atom.clone(), next.step));
						if matches!(boundary, Boundary::StartDot | Boundary::BetweenDot) {
							next.step =
								push(&mut steps, Step::Match(Atom::Byte(b'.'), next.step));
						}
						if matches!(boundary, Boundary::Between | Boundary::BetweenDot) {
							next.step =
								push(&mut steps, Step::Match(Atom::Byte(b'/'), next.step));
						}
						next
					}
				}
			});
			suffixes.push(normalized);
		}

		let Normalized {
			step: start,
			trimmed,
			can_be_empty,
		} = suffixes[self.start][Boundary::Start as usize];
		if can_be_empty {
			return Err(PatternProblem::Root);
		}
		Ok((Self { steps, start }, trimmed))
	}

	/// Spell the graph in brace syntax, writing each shared suffix once
	/// at the point where its arms join.
	pub(super) fn spelling(&self) -> Result<String, PatternProblem> {
		spelling::render(self)
	}

	/// Match every byte of a repository path. Each state is visited once,
	/// even when several arms lead to the same suffix and path offset.
	pub(super) fn is_match(&self, path: &str) -> bool {
		let mut pending = vec![State {
			step: self.start,
			offset: 0,
			mode: Mode::ComponentStart,
		}];
		let mut visited = HashSet::new();
		while let Some(state) = pending.pop() {
			if !visited.insert(state) {
				continue;
			}

			let State { step, offset, mode } = state;
			let byte = path.as_bytes().get(offset).copied();
			let mut advance = |step, offset, mode| {
				pending.push(State { step, offset, mode });
			};
			if mode == Mode::Directories {
				if let Some(byte) = byte {
					advance(step, offset + 1, mode);
					if byte == b'/' {
						advance(step, offset + 1, Mode::ComponentStart);
					}
				}
				continue;
			}

			match (&self.steps[step], mode) {
				(Step::Choice(arms), _) => {
					for &arm in arms {
						advance(arm, offset, mode);
					}
				}
				(Step::Match(Atom::Star, next), Mode::OneStar) => {
					advance(*next, offset, Mode::TwoStars);
				}
				(Step::Match(Atom::Byte(b'/'), next), Mode::TwoStars) => {
					// A completed `**/` can consume zero directories or a
					// path prefix up to and including a separator.
					advance(*next, offset, Mode::Directories);
					advance(*next, offset, Mode::ComponentStart);
				}
				(Step::End, Mode::TwoStars) => return true,
				(_, Mode::OneStar | Mode::TwoStars) => {}
				(Step::End, _) if byte.is_none() => return true,
				(Step::End, _) => {}
				(Step::Match(Atom::Star, next), _) => {
					if mode == Mode::ComponentStart {
						advance(*next, offset, Mode::OneStar);
					}
					if byte.is_some_and(|byte| byte != b'/') {
						advance(step, offset + 1, Mode::ComponentBody);
					}
					advance(*next, offset, Mode::ComponentBody);
				}
				(Step::Match(atom, next), _) => {
					if let Some(length) = atom.matched(path, offset) {
						let mode = if byte == Some(b'/') {
							Mode::ComponentStart
						} else {
							Mode::ComponentBody
						};
						advance(*next, offset + length, mode);
					}
				}
			}
		}
		false
	}
}

impl Atom {
	/// How many bytes of `path` the atom matches at `offset`, with the source
	/// pattern's separator rules: a literal matches its own byte, while `?`
	/// and a class match the whole character that starts there, never `/`,
	/// and nothing at an offset inside a character. A star is matched by
	/// the caller.
	fn matched(&self, path: &str, offset: usize) -> Option<usize> {
		let character = || path.get(offset..)?.chars().next();
		match self {
			Self::Byte(literal) => {
				(path.as_bytes().get(offset) == Some(literal)).then_some(1)
			}
			Self::Any => character()
				.filter(|&character| character != '/')
				.map(char::len_utf8),
			Self::Class { matcher, .. } => {
				let character = character()?;
				let mut encoded = [0; 4];
				matcher
					.is_match(character.encode_utf8(&mut encoded).as_bytes())
					.then(|| character.len_utf8())
			}
			Self::Star => None,
		}
	}
}

/// Append a step and return its index for other steps to target.
fn push(steps: &mut Vec<Step>, step: Step) -> usize {
	let index = steps.len();
	steps.push(step);
	index
}

/// Elide a choice when every arm leads to the same step.
fn choice(steps: &mut Vec<Step>, mut arms: Vec<usize>) -> usize {
	arms.sort_unstable();
	arms.dedup();
	match arms.as_slice() {
		[arm] => *arm,
		_ => push(steps, Step::Choice(arms)),
	}
}

/// Apply the standalone lexical pass inside classes before the parent
/// graph treats each class as one atom. The brackets keep the first and
/// last raw components attached to the rest of the pattern, so only the
/// complete slash-delimited components between them can disappear.
pub(super) fn normalize_class_components(
	glob: &str,
) -> Result<Cow<'_, str>, PatternProblem> {
	let root = RepoPath::ROOT;
	let mut rewritten = String::new();
	let mut copied = 0;
	let mut bytes = glob.bytes().enumerate().peekable();
	while let Some((start, _)) = bytes.find(|&(_, byte)| byte == b'[') {
		let Some(end) = class_end(&mut bytes) else {
			break;
		};
		let class = &glob[start..=end];
		if class.contains("//") || class.contains("/./") || class.contains("/../") {
			let normalized = components(&root, class)?;
			rewritten.push_str(&glob[copied..start]);
			rewritten.push_str(&spell(&normalized, None));
			copied = end + 1;
		}
	}

	if copied == 0 {
		return Ok(Cow::Borrowed(glob));
	}
	rewritten.push_str(&glob[copied..]);
	Ok(Cow::Owned(rewritten))
}

/// Consume a class after its open bracket. The first member may be `]`.
pub(super) fn class_end(
	bytes: &mut Peekable<impl Iterator<Item = (usize, u8)>>,
) -> Option<usize> {
	if matches!(bytes.peek(), Some((_, b'!' | b'^'))) {
		bytes.next();
	}
	bytes.next();
	bytes.find(|&(_, byte)| byte == b']').map(|(end, _)| end)
}

/// Split valid glob syntax, delegating each complete class to globset. The
/// first class member may be a literal closing bracket.
fn tokens(glob: &str) -> Result<Vec<Token>, String> {
	let mut tokens = Vec::new();
	let mut bytes = glob.bytes().enumerate().peekable();
	while let Some((start, byte)) = bytes.next() {
		let token = match byte {
			b'{' => Token::Open,
			b'}' => Token::Close,
			b',' => Token::Comma,
			b'?' => Token::Atom(Atom::Any),
			b'*' => Token::Atom(Atom::Star),
			b'[' => {
				let Some(end) = class_end(&mut bytes) else {
					return Err("unclosed character class".into());
				};
				let spelled = &glob[start..=end];
				let class = compile_path_glob(spelled, false, Unit::Character)?;
				Token::Atom(Atom::Class {
					matcher: class,
					spelling: Arc::from(spelled),
				})
			}
			byte => Token::Atom(Atom::Byte(byte)),
		};
		tokens.push(token);
	}
	Ok(tokens)
}
