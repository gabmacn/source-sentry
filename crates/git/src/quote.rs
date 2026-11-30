//! Reads strings that git quotes as in C.

/// Unquotes a C-style quoted string at the start of `text`, as git's
/// `unquote_c_style` does, returning its bytes and how many bytes of `text`
/// it used, or `None` when it is not a valid quoted string.
pub(crate) fn unquote(text: &[u8]) -> Option<(Vec<u8>, usize)> {
	if text.first() != Some(&b'"') {
		return None;
	}
	let mut out = Vec::new();
	let mut position = 1;
	loop {
		let byte = *text.get(position)?;
		position += 1;
		match byte {
			b'"' => return Some((out, position)),
			b'\\' => {
				let escaped = *text.get(position)?;
				position += 1;
				let plain = match escaped {
					b'a' => 0x07,
					b'b' => 0x08,
					b'f' => 0x0c,
					b'n' => b'\n',
					b'r' => b'\r',
					b't' => b'\t',
					b'v' => 0x0b,
					b'\\' | b'"' => escaped,
					b'0'..=b'3' => {
						let second = *text.get(position)?;
						let third = *text.get(position + 1)?;
						if !(b'0'..=b'7').contains(&second)
							|| !(b'0'..=b'7').contains(&third)
						{
							return None;
						}
						position += 2;
						((escaped - b'0') << 6) | ((second - b'0') << 3) | (third - b'0')
					}
					_ => return None,
				};
				out.push(plain);
			}
			_ => out.push(byte),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Quoted paths are read as git writes them, and anything else is not
	/// a quoted path.
	#[test]
	fn quoted_paths_are_read_as_git_writes_them() {
		assert_eq!(unquote(br#""a b""#), Some((b"a b".to_vec(), 5)));
		assert_eq!(
			unquote(br#""a\101\\\"\t" rest"#),
			Some((b"aA\\\"\t".to_vec(), 13))
		);
		assert_eq!(unquote(b"plain"), None);
		assert_eq!(unquote(br#""unterminated"#), None);
		assert_eq!(unquote(br#""\9""#), None);
	}
}
