//! Traversals shared by the document and preset graphs.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Finds the strongly connected components of an indexed directed graph.
/// Uses iterative passes to avoid recursion, even for deep graphs.
pub(crate) fn components(
	successors: &[Vec<usize>],
	predecessors: &[Vec<usize>],
) -> Vec<Vec<usize>> {
	let count = successors.len();
	let mut visited = vec![false; count];
	let mut order = Vec::with_capacity(count);
	for start in 0..count {
		if visited[start] {
			continue;
		}
		visited[start] = true;
		let mut stack = vec![(start, 0)];
		while let Some(top) = stack.last_mut() {
			let node = top.0;
			if let Some(&next) = successors[node].get(top.1) {
				top.1 += 1;
				if !visited[next] {
					visited[next] = true;
					stack.push((next, 0));
				}
			} else {
				order.push(node);
				stack.pop();
			}
		}
	}
	let mut assigned = vec![false; count];
	let mut components = Vec::new();
	for &start in order.iter().rev() {
		if assigned[start] {
			continue;
		}
		assigned[start] = true;
		let mut component = Vec::new();
		let mut stack = vec![start];
		while let Some(node) = stack.pop() {
			component.push(node);
			for &previous in &predecessors[node] {
				if !assigned[previous] {
					assigned[previous] = true;
					stack.push(previous);
				}
			}
		}
		components.push(component);
	}
	components
}

/// A shortest cycle from `start` back to itself within `members`, a
/// strongly connected component, without repeating `start` at the end.
pub(crate) fn cycle_through(
	successors: &[Vec<usize>],
	start: usize,
	members: &BTreeSet<usize>,
) -> Option<Vec<usize>> {
	cycle_starting_with(successors, start, &successors[start], members)
}

/// A shortest cycle within `members` that leaves `start` by one of
/// `first_steps`, without repeating `start` at the end.
pub(crate) fn cycle_starting_with(
	successors: &[Vec<usize>],
	start: usize,
	first_steps: &[usize],
	members: &BTreeSet<usize>,
) -> Option<Vec<usize>> {
	let mut parents: BTreeMap<usize, usize> = BTreeMap::new();
	let mut queue = VecDeque::from([start]);
	while let Some(node) = queue.pop_front() {
		let steps = if node == start {
			first_steps
		} else {
			&successors[node]
		};
		for &next in steps {
			if next == start {
				let mut cycle = vec![node];
				let mut current = node;
				while let Some(&parent) = parents.get(&current) {
					cycle.push(parent);
					current = parent;
				}
				cycle.reverse();
				return Some(cycle);
			}
			if members.contains(&next) && !parents.contains_key(&next) {
				parents.insert(next, node);
				queue.push_back(next);
			}
		}
	}
	None
}
