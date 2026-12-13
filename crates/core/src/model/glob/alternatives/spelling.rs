//! Re-express an alternative graph as glob syntax.

use super::{Alternatives, Atom, PatternProblem, Step};

pub(super) fn render(graph: &Alternatives) -> Result<String, PatternProblem> {
	let mut joins = Vec::with_capacity(graph.steps.len());
	for step in &graph.steps {
		let join = match step {
			Step::End => 0,
			Step::Match(_, next) => *next,
			Step::Choice(arms) => arms
				.iter()
				.copied()
				.reduce(|left, right| common_suffix(&joins, left, right))
				.unwrap_or_default(),
		};
		joins.push(join);
	}

	let mut spelling = Vec::new();
	render_fragment(&graph.steps, &joins, graph.start, 0, &mut spelling);
	String::from_utf8(spelling)
		.map_err(|error| PatternProblem::Glob(error.to_string()))
}

/// Find where two branches rejoin so the common suffix is written once.
fn common_suffix(joins: &[usize], mut left: usize, mut right: usize) -> usize {
	while left != right {
		if left > right {
			left = joins[left];
		} else {
			right = joins[right];
		}
	}
	left
}

fn render_fragment(
	steps: &[Step],
	joins: &[usize],
	mut start: usize,
	stop: usize,
	spelling: &mut Vec<u8>,
) {
	while start != stop {
		match &steps[start] {
			Step::End => break,
			Step::Match(atom, next) => {
				write_atom(spelling, atom);
				start = *next;
			}
			Step::Choice(arms) => {
				let join = joins[start];
				spelling.push(b'{');
				for (index, &arm) in arms.iter().enumerate() {
					if index != 0 {
						spelling.push(b',');
					}
					render_fragment(steps, joins, arm, join, spelling);
				}
				spelling.push(b'}');
				start = join;
			}
		}
	}
}

fn write_atom(out: &mut Vec<u8>, atom: &Atom) {
	match atom {
		Atom::Byte(byte @ (b'?' | b'*' | b'[' | b']' | b'{' | b'}' | b',')) => {
			out.extend([b'[', *byte, b']']);
		}
		Atom::Byte(byte) => out.push(*byte),
		Atom::Any => out.push(b'?'),
		Atom::Star => out.push(b'*'),
		Atom::Class { spelling, .. } => out.extend(spelling.bytes()),
	}
}
