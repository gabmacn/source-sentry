//! A port of git's `wildmatch.c`, which matches gitattributes patterns.
//!
//! It works on bytes, as git does. Out-of-range reads yield `0`, standing in
//! for C's terminating NUL, so the control flow mirrors the original closely.
//! The `*` and `[` cases of `dowild` are split into helpers, in the order
//! the original reads them.

/// The result of one matching attempt, as in `wildmatch.c`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
	Match,
	NoMatch,
	AbortAll,
	AbortToStarStar,
}

/// Matching options.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Flags {
	/// `WM_PATHNAME`: wildcards do not match `/`, and `**` spans directories.
	pub pathname: bool,
	/// `WM_CASEFOLD`: ASCII letters match case-insensitively.
	pub casefold: bool,
}

/// Whether `text` matches the wildcard `pattern`.
pub(crate) fn wildmatch(pattern: &[u8], text: &[u8], flags: Flags) -> bool {
	matches(pattern, 0, text, 0, flags) == Outcome::Match
}

/// The byte at `index`, or `0` past the end.
fn at(bytes: &[u8], index: usize) -> u8 {
	bytes.get(index).copied().unwrap_or(0)
}

/// Whether a `/` occurs in `text` from `start`, stopping at a NUL.
fn slash_from(text: &[u8], start: usize) -> Option<usize> {
	text
		.get(start..)?
		.iter()
		.take_while(|&&byte| byte != 0)
		.position(|&byte| byte == b'/')
		.map(|offset| start + offset)
}

/// Lowercases an ASCII letter when folding case.
fn fold(byte: u8, flags: Flags) -> u8 {
	if flags.casefold {
		byte.to_ascii_lowercase()
	} else {
		byte
	}
}

/// `is_glob_special`: the characters `*?[\`.
fn is_glob_special(byte: u8) -> bool {
	matches!(byte, b'*' | b'?' | b'[' | b'\\')
}

/// `dowild`: matches `pattern[p..]` against `text[t..]`.
fn matches(
	pattern: &[u8],
	mut p: usize,
	text: &[u8],
	mut t: usize,
	flags: Flags,
) -> Outcome {
	while at(pattern, p) != 0 {
		let p_ch = at(pattern, p);
		let t_ch = at(text, t);
		if t_ch == 0 && p_ch != b'*' {
			return Outcome::AbortAll;
		}
		let t_ch = fold(t_ch, flags);
		let p_ch = fold(p_ch, flags);

		match p_ch {
			b'?' => {
				if flags.pathname && t_ch == b'/' {
					return Outcome::NoMatch;
				}
			}
			b'*' => match star(pattern, p, text, t, flags) {
				Star::Done(outcome) => return outcome,
				Star::Resume {
					pattern: next_p,
					text: next_t,
				} => {
					p = next_p;
					t = next_t;
					continue;
				}
			},
			b'[' => match bracket(pattern, p, t_ch, flags) {
				// The loop's increment below moves past the closing `]`.
				Ok(end) => p = end,
				Err(outcome) => return outcome,
			},
			b'\\' => {
				// A literal match with the following character, which is
				// compared as written, without case folding.
				p += 1;
				if t_ch != at(pattern, p) {
					return Outcome::NoMatch;
				}
			}
			_ => {
				if t_ch != p_ch {
					return Outcome::NoMatch;
				}
			}
		}
		p += 1;
		t += 1;
	}
	if at(text, t) == 0 {
		Outcome::Match
	} else {
		Outcome::NoMatch
	}
}

/// What `dowild` does after a `*` or `**`.
enum Star {
	/// The attempt ends with this outcome.
	Done(Outcome),
	/// Matching goes on from these positions.
	Resume {
		/// The position in the pattern.
		pattern: usize,
		/// The position in the text.
		text: usize,
	},
}

/// The `*` case of `dowild`, for the star at `pattern[p]` and the text from
/// `text[t]`.
fn star(pattern: &[u8], p: usize, text: &[u8], t: usize, flags: Flags) -> Star {
	let (p, match_slash) = match stars(pattern, p, text, t, flags) {
		Ok(read) => read,
		Err(outcome) => return Star::Done(outcome),
	};

	if at(pattern, p) == 0 {
		// A trailing `**` matches everything; a trailing `*` only when no
		// slash follows.
		let slash_left = !match_slash && slash_from(text, t).is_some();
		return Star::Done(if slash_left {
			Outcome::NoMatch
		} else {
			Outcome::Match
		});
	}

	if !match_slash && at(pattern, p) == b'/' {
		// One `*` followed by a slash matches the next directory, and
		// matching goes on after both slashes.
		return match slash_from(text, t) {
			Some(slash) => Star::Resume {
				pattern: p + 1,
				text: slash + 1,
			},
			None => Star::Done(Outcome::NoMatch),
		};
	}

	Star::Done(retry_after_star(pattern, p, text, t, match_slash, flags))
}

/// Reads the run of stars at `pattern[p]`, and returns the position after it
/// with whether it may match a slash: a lone `*` may without `pathname`, a
/// `**` that fills whole path components always may, and any other `**`
/// never does. Fails with [`Outcome::Match`] when a `**/` that matches no
/// directory at all lets the rest of the pattern match here.
fn stars(
	pattern: &[u8],
	p: usize,
	text: &[u8],
	t: usize,
	flags: Flags,
) -> Result<(usize, bool), Outcome> {
	let mut p = p + 1;
	if at(pattern, p) != b'*' {
		return Ok((p, !flags.pathname));
	}

	let before = p.checked_sub(2);
	p += 1;
	while at(pattern, p) == b'*' {
		p += 1;
	}
	let at_start = before.is_none_or(|index| at(pattern, index) == b'/');
	let next = at(pattern, p);
	let whole = at_start
		&& (next == 0
			|| next == b'/'
			|| (next == b'\\' && at(pattern, p + 1) == b'/'));
	if !whole {
		return Ok((p, false));
	}

	if next == b'/' && matches(pattern, p + 1, text, t, flags) == Outcome::Match {
		return Err(Outcome::Match);
	}
	Ok((p, true))
}

/// Tries the rest of the pattern, from `pattern[p]`, at each position from
/// `text[t]` that the star before it may stretch to.
fn retry_after_star(
	pattern: &[u8],
	p: usize,
	text: &[u8],
	mut t: usize,
	match_slash: bool,
	flags: Flags,
) -> Outcome {
	let next = at(pattern, p);
	while at(text, t) != 0 {
		if !is_glob_special(next) {
			// Only a position where the literal after the star occurs can
			// match.
			match find_literal(fold(next, flags), text, t, match_slash, flags) {
				Some(found) => t = found,
				None => return Outcome::NoMatch,
			}
		}

		match matches(pattern, p, text, t, flags) {
			Outcome::NoMatch if !match_slash && at(text, t) == b'/' => {
				return Outcome::AbortToStarStar;
			}
			Outcome::NoMatch => {}
			Outcome::AbortToStarStar if match_slash => {}
			matched => return matched,
		}
		t += 1;
	}
	Outcome::AbortAll
}

/// The first position from `text[t]` whose byte, folded, is `literal`. The
/// search stops at the end of the text, and at a slash unless
/// `match_slash`; that byte is then compared as it is.
fn find_literal(
	literal: u8,
	text: &[u8],
	mut t: usize,
	match_slash: bool,
	flags: Flags,
) -> Option<usize> {
	loop {
		let byte = at(text, t);
		if byte == 0 || (!match_slash && byte == b'/') {
			return (byte == literal).then_some(t);
		}
		if fold(byte, flags) == literal {
			return Some(t);
		}
		t += 1;
	}
}

/// The `[` case of `dowild`: whether `t_ch`, the folded text byte, belongs
/// to the bracket expression at `pattern[p]`. Returns the position of its
/// closing `]`, or fails with the outcome of the whole attempt.
fn bracket(
	pattern: &[u8],
	mut p: usize,
	t_ch: u8,
	flags: Flags,
) -> Result<usize, Outcome> {
	p += 1;
	let mut p_ch = at(pattern, p);
	if p_ch == b'^' {
		p_ch = b'!';
	}
	let negated = p_ch == b'!';
	if negated {
		p += 1;
		p_ch = at(pattern, p);
	}

	let mut prev_ch = 0;
	let mut matched = false;
	loop {
		if p_ch == 0 {
			return Err(Outcome::AbortAll);
		}
		if p_ch == b'\\' {
			p += 1;
			p_ch = at(pattern, p);
			if p_ch == 0 {
				return Err(Outcome::AbortAll);
			}
			matched |= t_ch == p_ch;
		} else if p_ch == b'-'
			&& prev_ch != 0
			&& at(pattern, p + 1) != 0
			&& at(pattern, p + 1) != b']'
		{
			p += 1;
			p_ch = at(pattern, p);
			if p_ch == b'\\' {
				p += 1;
				p_ch = at(pattern, p);
				if p_ch == 0 {
					return Err(Outcome::AbortAll);
				}
			}
			matched |= in_range(prev_ch, p_ch, t_ch, flags);
			p_ch = 0;
		} else if p_ch == b'[' && at(pattern, p + 1) == b':' {
			if let Some((end, member)) = class(pattern, p + 2, t_ch, flags)? {
				matched |= member;
				p = end;
				p_ch = 0;
			} else {
				// No closing `:]`: the `[` is an ordinary member of the set.
				matched |= t_ch == p_ch;
			}
		} else {
			matched |= t_ch == p_ch;
		}

		prev_ch = p_ch;
		p += 1;
		p_ch = at(pattern, p);
		if p_ch == b']' {
			break;
		}
	}

	if matched == negated || (flags.pathname && t_ch == b'/') {
		return Err(Outcome::NoMatch);
	}
	Ok(p)
}

/// Whether `t_ch` lies in the range from `low` to `high`, or, when folding
/// case, its upper-case form does.
fn in_range(low: u8, high: u8, t_ch: u8, flags: Flags) -> bool {
	let range = low..=high;
	range.contains(&t_ch)
		|| (flags.casefold
			&& t_ch.is_ascii_lowercase()
			&& range.contains(&t_ch.to_ascii_uppercase()))
}

/// Reads the `[:name:]` class whose name starts at `pattern[start]`, inside
/// a bracket expression. Returns the position of the class's closing `]`
/// with whether `t_ch` belongs to it, or `None` when no `:]` closes it. Fails
/// with [`Outcome::AbortAll`] when the pattern ends first or the class is
/// unknown.
fn class(
	pattern: &[u8],
	start: usize,
	t_ch: u8,
	flags: Flags,
) -> Result<Option<(usize, bool)>, Outcome> {
	let mut p = start;
	while at(pattern, p) != 0 && at(pattern, p) != b']' {
		p += 1;
	}
	if at(pattern, p) == 0 {
		return Err(Outcome::AbortAll);
	}
	if p == start || at(pattern, p - 1) != b':' {
		return Ok(None);
	}
	match class_matches(&pattern[start..p - 1], t_ch, flags) {
		Some(member) => Ok(Some((p, member))),
		None => Err(Outcome::AbortAll),
	}
}

/// Whether `byte` belongs to the POSIX class `name`, as git's `ctype`
/// defines it, or `None` for an unknown class.
fn class_matches(name: &[u8], byte: u8, flags: Flags) -> Option<bool> {
	Some(match name {
		b"alnum" => byte.is_ascii_alphanumeric(),
		b"alpha" => byte.is_ascii_alphabetic(),
		b"blank" => matches!(byte, b' ' | b'\t'),
		b"cntrl" => byte.is_ascii_control(),
		b"digit" => byte.is_ascii_digit(),
		b"graph" => byte.is_ascii_graphic(),
		b"lower" => byte.is_ascii_lowercase(),
		b"print" => byte.is_ascii_graphic() || byte == b' ',
		b"punct" => byte.is_ascii_punctuation(),
		b"space" => matches!(byte, b' ' | b'\t' | b'\n' | b'\r'),
		b"upper" => {
			byte.is_ascii_uppercase() || (flags.casefold && byte.is_ascii_lowercase())
		}
		b"xdigit" => byte.is_ascii_hexdigit(),
		_ => return None,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	const PATH: Flags = Flags {
		pathname: true,
		casefold: false,
	};
	const BASE: Flags = Flags {
		pathname: false,
		casefold: false,
	};

	fn check(pattern: &str, text: &str, flags: Flags) -> bool {
		wildmatch(pattern.as_bytes(), text.as_bytes(), flags)
	}

	#[test]
	fn matches_literals_and_wildcards() {
		assert!(check("foo", "foo", BASE));
		assert!(!check("foo", "bar", BASE));
		assert!(check("*.dat", "x.dat", BASE));
		assert!(check("???", "abc", BASE));
		assert!(!check("??", "abc", BASE));
		assert!(check("*", "", BASE));
		assert!(check("\\*", "*", BASE));
		assert!(!check("\\*", "x", BASE));
	}

	#[test]
	fn keeps_single_stars_within_a_directory() {
		assert!(check("foo/*", "foo/bar", PATH));
		assert!(!check("foo/*", "foo/bar/baz", PATH));
		assert!(check("*/bar", "foo/bar", PATH));
		assert!(!check("*.c", "dir/a.c", PATH));
		assert!(!check("f?o/bar", "f/o/bar", PATH));
	}

	#[test]
	fn spans_directories_with_double_stars() {
		assert!(check("**/foo", "foo", PATH));
		assert!(check("**/foo", "a/b/foo", PATH));
		assert!(check("foo/**", "foo/a/b", PATH));
		assert!(check("a/**/b", "a/b", PATH));
		assert!(check("a/**/b", "a/x/y/b", PATH));
		assert!(!check("a/**/b", "a/x/c", PATH));
		assert!(check("sub/**", "sub/x.dat", PATH));
	}

	#[test]
	fn matches_bracket_expressions() {
		assert!(check("[abc]", "b", BASE));
		assert!(!check("[!abc]", "b", BASE));
		assert!(check("[^abc]", "d", BASE));
		assert!(check("[a-c]x", "bx", BASE));
		assert!(check("[[:digit:]]", "7", BASE));
		assert!(!check("[[:digit:]]", "x", BASE));
		assert!(check("[]]", "]", BASE));
		assert!(!check("a[/]b", "a/b", PATH));
	}

	#[test]
	fn backtracks_single_and_double_stars() {
		// A single star retries at each later position within a directory,
		// and gives the attempt back to an enclosing `**` at a slash.
		assert!(check("*a*b", "xaxxb", BASE));
		assert!(!check("*a*b", "xaxxc", BASE));
		assert!(check("**/a/*.c", "x/y/a/b.c", PATH));
		assert!(!check("**/a/*.c", "x/a/y/b.c", PATH));
		assert!(check("**/*a/b", "x/ya/b", PATH));
		assert!(!check("**/*a/b", "x/ya/c", PATH));
		assert!(check("*/*/c", "a/b/c", PATH));
		// A trailing star matches only when no slash is left.
		assert!(check("foo*", "foo", PATH));
		assert!(!check("foo*", "foo/bar", PATH));
		assert!(check("foo*", "foo/bar", BASE));
		assert!(!check("*a", "", BASE));
		assert!(check("?", "/", BASE));
		assert!(!check("?", "/", PATH));
	}

	#[test]
	fn treats_double_stars_inside_a_name_as_single_stars() {
		assert!(check("a**b", "axyb", PATH));
		assert!(!check("a**b", "a/b", PATH));
		assert!(!check("**b", "a/b", PATH));
		assert!(check("a/**", "a/b/c", PATH));
		assert!(check("a/**/**/b", "a/b", PATH));
		assert!(check("a/**\\/b", "a/x/b", PATH));
	}

	#[test]
	fn reads_unusual_bracket_expressions() {
		// A dash at either end is a member.
		assert!(check("[a-]", "-", BASE));
		assert!(check("[-a]", "-", BASE));
		assert!(!check("[a-]", "b", BASE));
		// An escaped closing bracket, and escaped range ends.
		assert!(check("[\\]]", "]", BASE));
		assert!(check("[\\a-\\c]", "b", BASE));
		assert!(check("[!]-]", "a", BASE));
		assert!(!check("[!]-]", "]", BASE));
		// `[:` without a closing `:]` is an ordinary member.
		assert!(check("[[:x]", "x", BASE));
		assert!(check("[[:x]", "[", BASE));
		assert!(check("[[:x]", ":", BASE));
		assert!(!check("[[:x]", "y", BASE));
		// An unknown class, and an unterminated set, match nothing.
		assert!(!check("[[:nope:]]", "a", BASE));
		assert!(!check("[[:alpha:]", "a", BASE));
		assert!(!check("[abc", "a", BASE));
		assert!(!check("[\\", "\\", BASE));
		assert!(check("[[:digit:][:upper:]]", "Q", BASE));
		assert!(!check("[[:digit:][:upper:]]", "q", BASE));
	}

	#[test]
	fn folds_case_when_asked() {
		let fold = Flags {
			pathname: true,
			casefold: true,
		};
		assert!(check("*.DAT", "x.dat", fold));
		assert!(check("[A-C]", "b", fold));
		assert!(check("[a-c]", "B", fold));
		assert!(!check("[A-C]", "b", PATH));
		assert!(check("[[:upper:]]", "a", fold));
		assert!(!check("[[:upper:]]", "a", PATH));
		assert!(check("*X", "abx", fold));
		// An escaped character is compared as written.
		assert!(!check("\\X", "x", fold));
		assert!(!check("*.DAT", "x.dat", PATH));
	}
}
