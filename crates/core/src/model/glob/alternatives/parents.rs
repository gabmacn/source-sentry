//! Resolve parents over the alternative graph without expanding its arms.

use std::collections::BTreeMap;

use super::{Alternatives, Atom, PatternProblem, Step, choice, push};

/// While reading a component from its right edge, hold up to two dots to
/// distinguish a parent from an ordinary name.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
enum Component {
	#[default]
	Empty,
	Dot,
	TwoDots,
	Name,
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct State {
	/// Parents to be resolved by components to the left.
	parents: usize,
	component: Component,
}

impl State {
	fn finish_component(&mut self) {
		match self.component {
			Component::TwoDots => self.parents += 1,
			Component::Name if self.parents > 0 => self.parents -= 1,
			_ => {}
		}
		self.component = Component::Empty;
	}

	/// Prepend an atom to a resolved suffix, or consume it while finding the
	/// component that pays for a pending parent.
	fn prepend(
		&mut self,
		atom: &Atom,
		mut suffix: usize,
		steps: &mut Vec<Step>,
	) -> Result<usize, PatternProblem> {
		match (&self.component, atom) {
			(_, Atom::Byte(b'/')) => {
				// Keep a separator after a kept component. The ordinary
				// normalization pass will remove any repeated or final ones.
				self.finish_component();
				return Ok(push(steps, Step::Match(atom.clone(), suffix)));
			}
			(Component::Empty, Atom::Byte(b'.')) => {
				self.component = Component::Dot;
				return Ok(suffix);
			}
			(Component::Dot, Atom::Byte(b'.')) => {
				self.component = Component::TwoDots;
				return Ok(suffix);
			}
			_ => {}
		}

		if self.parents > 0 {
			if !matches!(atom, Atom::Byte(byte) if *byte != b']') {
				return Err(PatternProblem::ParentAfterWildcard);
			}
		} else {
			let dots = match self.component {
				Component::Dot => 1,
				Component::TwoDots => 2,
				_ => 0,
			};
			for _ in 0..dots {
				suffix = push(steps, Step::Match(Atom::Byte(b'.'), suffix));
			}
			suffix = push(steps, Step::Match(atom.clone(), suffix));
		}
		self.component = Component::Name;
		Ok(suffix)
	}
}

/// Each step points to an earlier suffix. Combine suffixes that have the
/// same pending parents and component state before proceeding to the left.
pub(super) fn resolve(
	graph: &Alternatives,
	prefix: &[&str],
	keep_without_parents: bool,
) -> Result<Option<(Alternatives, usize)>, PatternProblem> {
	let mut steps = vec![Step::End];
	let mut suffixes: Vec<BTreeMap<State, usize>> = Vec::new();
	let mut resolved_parent = false;
	for step in &graph.steps {
		let mut results = BTreeMap::<State, Vec<usize>>::new();
		match step {
			Step::End => {
				results.insert(State::default(), vec![0]);
			}
			Step::Choice(arms) => {
				for arm in arms {
					for (&state, &suffix) in &suffixes[*arm] {
						results.entry(state).or_default().push(suffix);
					}
				}
			}
			Step::Match(atom, next) => {
				for (&state, &suffix) in &suffixes[*next] {
					resolved_parent |= state.component == Component::TwoDots
						&& matches!(atom, Atom::Byte(b'/'));
					let mut state = state;
					let suffix = state.prepend(atom, suffix, &mut steps)?;
					results.entry(state).or_default().push(suffix);
				}
			}
		}
		suffixes.push(
			results
				.into_iter()
				.map(|(state, arms)| (state, choice(&mut steps, arms)))
				.collect(),
		);
	}

	let mut arms = Vec::new();
	let mut retained = prefix.len();
	for (&state, &suffix) in &suffixes[graph.start] {
		let mut state = state;
		resolved_parent |= state.component == Component::TwoDots;
		state.finish_component();
		let Some(remaining) = prefix.len().checked_sub(state.parents) else {
			return Err(PatternProblem::EscapesRepository);
		};
		retained = retained.min(remaining);
		arms.push(prepend_prefix(&mut steps, &prefix[..remaining], suffix));
	}

	Ok((resolved_parent || keep_without_parents).then(|| {
		let start = choice(&mut steps, arms);
		(Alternatives { steps, start }, retained)
	}))
}

/// The prefix was resolved before glob syntax began, so every byte in it
/// is literal, including directory names containing glob metacharacters.
fn prepend_prefix(
	steps: &mut Vec<Step>,
	prefix: &[&str],
	mut suffix: usize,
) -> usize {
	for component in prefix.iter().rev() {
		suffix = push(steps, Step::Match(Atom::Byte(b'/'), suffix));
		for byte in component.bytes().rev() {
			suffix = push(steps, Step::Match(Atom::Byte(byte), suffix));
		}
	}
	suffix
}
