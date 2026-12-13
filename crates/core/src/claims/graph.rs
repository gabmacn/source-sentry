//! Documents used as sources of other documents, and cycles among them.

use std::collections::{BTreeMap, BTreeSet};

use super::{
	Claim, Dependency, Diagnostic, DiagnosticKind, Location, Mode, ResolvedSource,
};
use crate::graph::{components, cycle_starting_with};
use crate::model::{DocumentId, RepoPath};

/// How a local document is claimed, as far as its use as a source matters.
#[derive(Default)]
struct Tracking {
	/// The location of its first on-file claim, if any.
	on_file: Option<Location>,
	/// Whether a lockfile claims it.
	lockfile: bool,
}

/// Finds the edges from documents to the lockfile-tracked documents among
/// their current sources, reports sources that are on-file documents, and
/// reports cycles.
///
/// A sealed record's sources are frozen, so it contributes no edges and its
/// sources are not checked. A document that is its own source has
/// a self-dependency diagnostic already, so that edge is left out.
pub(crate) fn dependencies(
	claims: &[Claim],
	diagnostics: &mut Vec<Diagnostic>,
) -> Vec<Dependency> {
	let edges = dependency_edges(claims, diagnostics);
	report_cycles(claims, &edges, None, diagnostics);
	edges.into_iter().collect()
}

/// Finds dependency edges and reports on-file sources. Cycle checks can use
/// the edges directly to compare two snapshots.
pub(crate) fn dependency_edges(
	claims: &[Claim],
	diagnostics: &mut Vec<Diagnostic>,
) -> BTreeSet<Dependency> {
	let mut tracking: BTreeMap<&RepoPath, Tracking> = BTreeMap::new();
	for claim in claims {
		let DocumentId::Local(path) = &claim.document else {
			continue;
		};
		let entry = tracking.entry(path).or_default();
		match claim.mode {
			Mode::OnFile => {
				entry.on_file.get_or_insert_with(|| claim.location());
			}
			Mode::LocalLockfile | Mode::RemoteLockfile { .. } => {
				entry.lockfile = true;
			}
		}
	}
	let mut edges = BTreeSet::new();
	let mut reported = BTreeSet::new();
	for claim in claims.iter().filter(|claim| !claim.is_sealed()) {
		for source in &claim.sources {
			for upstream in current_paths(source) {
				if claim.document == DocumentId::Local(upstream.clone()) {
					continue;
				}
				let Some(tracked) = tracking.get(upstream) else {
					continue;
				};
				if tracked.lockfile {
					edges.insert(Dependency {
						dependent: claim.document.clone(),
						upstream: upstream.clone(),
					});
				}
				if let Some(declaration) = &tracked.on_file
					&& reported.insert((&claim.document, upstream))
				{
					diagnostics.push(on_file_source(
						claim,
						source,
						upstream,
						declaration,
					));
				}
			}
		}
	}
	edges
}

/// The paths a source names now: its path, or its pattern's matches.
fn current_paths(source: &ResolvedSource) -> Vec<&RepoPath> {
	match source {
		ResolvedSource::Path(source) => vec![&source.path],
		ResolvedSource::Pattern(source) => {
			source.matches.iter().flatten().collect()
		}
	}
}

/// The diagnostic for an on-file document used as a source of `claim`.
fn on_file_source(
	claim: &Claim,
	source: &ResolvedSource,
	upstream: &RepoPath,
	declaration: &Location,
) -> Diagnostic {
	let dependent =
		claim.location_of(format!("{}.sources[{}]", claim.field, source.index()));
	Diagnostic::new(
		DiagnosticKind::OnFileSource,
		declaration.clone(),
		format!(
			"`{upstream}` is a source of `{}`, so it must be tracked through a \
			 lockfile: attesting an on-file document rewrites it and would make \
			 every document that depends on it stale. Move its declaration into a \
			 lockfile with `track --from`",
			claim.document
		),
	)
	.with_related(vec![dependent])
	.about(DocumentId::Local(upstream.clone()))
}

/// Reports one cycle for each mutually dependent group. When `before` is
/// supplied, reports only cycles that use a new edge and shows that edge
/// in the witness.
pub(crate) fn report_cycles(
	claims: &[Claim],
	edges: &BTreeSet<Dependency>,
	before: Option<&BTreeSet<Dependency>>,
	diagnostics: &mut Vec<Diagnostic>,
) {
	let graph = Graph::new(edges);
	let new_edges = before.map(|before| {
		edges
			.difference(before)
			.map(|edge| (&edge.dependent, &edge.upstream))
			.collect()
	});
	for Cycle {
		documents: cycle,
		members,
		more,
	} in graph.cycles(new_edges.as_ref())
	{
		let Some(first) = cycle.first() else {
			continue;
		};
		let location = |document: &DocumentId| {
			claims
				.iter()
				.filter(|claim| &claim.document == document)
				.min_by_key(|claim| claim.mode == Mode::OnFile)
				.map(Claim::location)
		};
		let Some(first_location) = location(first) else {
			continue;
		};
		let related = members
			.iter()
			.filter(|member| *member != first)
			.filter_map(location)
			.collect();
		let names: Vec<String> = cycle
			.iter()
			.map(|document| format!("`{document}`"))
			.collect();
		let mut message = format!(
			"documents are sources of each other in a cycle: {} → `{first}`. \
			 Remove one of these sources to break it",
			names.join(" → ")
		);
		if more {
			message.push_str(
				". Other cycles may remain among these documents, and will be \
				 reported once this one is broken",
			);
		}
		diagnostics.push(
			Diagnostic::new(DiagnosticKind::DependencyCycle, first_location, message)
				.with_related(related)
				.about(first.clone()),
		);
	}
}

/// One cycle of a group of documents that depend on each other.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Cycle {
	/// The witness's documents, without repeating the starting document.
	documents: Vec<DocumentId>,
	/// Every document in the strongly connected component.
	members: Vec<DocumentId>,
	/// Whether the group holds more dependencies than the cycle uses, so
	/// that at least one other cycle runs through it.
	more: bool,
}

/// The dependency graph, with documents numbered in sorted order.
struct Graph {
	documents: Vec<DocumentId>,
	successors: Vec<Vec<usize>>,
	predecessors: Vec<Vec<usize>>,
}

impl Graph {
	fn new(edges: &BTreeSet<Dependency>) -> Self {
		let ends = |edge: &Dependency| {
			(
				edge.dependent.clone(),
				DocumentId::Local(edge.upstream.clone()),
			)
		};
		let mut numbers: BTreeMap<DocumentId, usize> = BTreeMap::new();
		for (from, to) in edges.iter().map(ends) {
			numbers.insert(from, 0);
			numbers.insert(to, 0);
		}
		for (number, value) in numbers.values_mut().enumerate() {
			*value = number;
		}
		let mut successors = vec![Vec::new(); numbers.len()];
		let mut predecessors = vec![Vec::new(); numbers.len()];
		for (from, to) in edges.iter().map(ends) {
			// Every end was numbered above.
			let (Some(&from), Some(&to)) = (numbers.get(&from), numbers.get(&to))
			else {
				continue;
			};
			successors[from].push(to);
			predecessors[to].push(from);
		}
		Self {
			documents: numbers.into_keys().collect(),
			successors,
			predecessors,
		}
	}

	/// One cycle through each strongly connected component of two or more
	/// documents, starting at the smallest document or with a new edge
	/// when requested. Found with Kosaraju's algorithm, iteratively, so a
	/// long chain of documents cannot overflow the stack.
	///
	/// A component whose only cycle is the one found has as many edges
	/// among its members as the cycle has documents; any further edge closes
	/// another cycle.
	fn cycles(
		&self,
		new_edges: Option<&BTreeSet<(&DocumentId, &RepoPath)>>,
	) -> Vec<Cycle> {
		let mut cycles = Vec::new();
		for component in components(&self.successors, &self.predecessors) {
			if component.len() < 2 {
				continue;
			}
			let members: BTreeSet<usize> = component.iter().copied().collect();
			let Some((start, steps)) = self.cycle_start(&members, new_edges) else {
				continue;
			};
			let Some(cycle) =
				cycle_starting_with(&self.successors, start, steps, &members)
			else {
				continue;
			};
			let edges: usize = members
				.iter()
				.map(|&node| {
					self.successors[node]
						.iter()
						.filter(|next| members.contains(next))
						.count()
				})
				.sum();
			cycles.push(Cycle {
				more: edges > cycle.len(),
				documents: cycle
					.into_iter()
					.map(|node| self.documents[node].clone())
					.collect(),
				members: members
					.into_iter()
					.map(|node| self.documents[node].clone())
					.collect(),
			});
		}
		cycles.sort();
		cycles
	}

	/// The start of a witness and the first edge it may take. A new cycle
	/// exists exactly when a new edge has both ends in the same component.
	fn cycle_start(
		&self,
		members: &BTreeSet<usize>,
		new_edges: Option<&BTreeSet<(&DocumentId, &RepoPath)>>,
	) -> Option<(usize, &[usize])> {
		let Some(new_edges) = new_edges else {
			let &start = members.first()?;
			return Some((start, &self.successors[start]));
		};
		for &start in members {
			for next in &self.successors[start] {
				if members.contains(next)
					&& let DocumentId::Local(path) = &self.documents[*next]
					&& new_edges.contains(&(&self.documents[start], path))
				{
					return Some((start, std::slice::from_ref(next)));
				}
			}
		}
		None
	}
}
