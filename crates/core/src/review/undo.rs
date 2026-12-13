//! Taking an answer back: what an answer's writes changed, and the write
//! plan that restores it.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::RepoPath;
use crate::ports::{
	BackendError, BackendErrorKind, BytesHash, Canonical, PlannedWrite,
	Precondition, Snapshot, WritePlan,
};

/// The files one answer wrote, kept so that the answer can be taken back:
/// each with its contents before the answer and after it. A file the answer
/// created has nothing before, and cannot be restored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restore {
	/// Each file written, with the contents before the answer and after it.
	files: BTreeMap<RepoPath, (Option<Vec<u8>>, Vec<u8>)>,
	/// The files another program changed between two of its writes, for an
	/// answer given to several documents at once: restoring them would erase
	/// that change, so the answer cannot be taken back.
	interleaved: BTreeSet<RepoPath>,
}

/// Why an answer cannot be taken back.
#[derive(Debug)]
pub enum Unrestorable {
	/// This file is no longer as the answer left it, or the answer created
	/// it, so nothing can be restored.
	Changed(RepoPath),
	/// The snapshot could not be read.
	Backend(BackendError),
}

impl Restore {
	/// What `plan` will change, read from `snapshot`, the snapshot it was
	/// planned on, before the plan is applied: what each file it writes holds
	/// now is what taking the answer back restores.
	///
	/// # Errors
	///
	/// Fails when a file the plan expects to exist cannot be read, or when
	/// the bytes read differ from the plan's precondition.
	pub fn capture<S: Snapshot>(
		snapshot: &S,
		plan: &WritePlan,
	) -> Result<Self, BackendError> {
		let files = plan
			.writes
			.iter()
			.map(|write| {
				let before = match write.precondition {
					Precondition::Present { read_hash, .. } => {
						let bytes = snapshot.read(&write.path)?;
						if BytesHash::of(&bytes) != read_hash {
							return Err(BackendError::new(
								BackendErrorKind::Io,
								format!(
									"{} changed before review could capture its undo",
									write.path
								),
							));
						}
						Some(bytes)
					}
					Precondition::Absent => None,
				};
				Ok((write.path.clone(), (before, write.contents.clone())))
			})
			.collect::<Result<_, BackendError>>()?;
		Ok(Self {
			files,
			interleaved: BTreeSet::new(),
		})
	}

	/// Adds the writes of `later` to this answer's, for an answer given to
	/// several documents at once: taking it back takes all of them back. A
	/// file keeps what it held before the first of them and after the last.
	/// A file that changed between two of them was changed by another
	/// program, whose change restoring the first state would erase, so the
	/// answer can no longer be taken back.
	pub fn then(&mut self, later: Self) {
		self.interleaved.extend(later.interleaved);
		for (path, (before, after)) in later.files {
			match self.files.get_mut(&path) {
				Some(held) => {
					if before.as_ref() != Some(&held.1) {
						self.interleaved.insert(path.clone());
					}
					held.1 = after;
				}
				None => {
					self.files.insert(path, (before, after));
				}
			}
		}
	}

	/// The first file that another program changed between two of the
	/// answer's writes, if any: the answer cannot be taken back then, and a
	/// frontend refuses before it reads the repository at all.
	#[must_use]
	pub fn interleaved(&self) -> Option<&RepoPath> {
		self.interleaved.first()
	}

	/// The plan that returns every file the answer wrote to what it held
	/// before, read against `snapshot`, the working tree as it is now. Each
	/// write expects its file exactly as the answer left it, so that the
	/// backend refuses it if the file changes before it is applied.
	///
	/// # Errors
	///
	/// Fails with [`Unrestorable::Changed`] for the first file, by path, that
	/// cannot be read or is no longer as the answer left it, or that the
	/// answer created; each file's contents are compared before any oid is
	/// computed. Fails with [`Unrestorable::Backend`] when the canonical oids
	/// cannot be computed.
	pub fn plan<S: Snapshot>(
		&self,
		snapshot: &S,
	) -> Result<WritePlan, Unrestorable> {
		let mut read = Vec::with_capacity(self.files.len());
		for (path, (before, after)) in &self.files {
			let Ok(now) = snapshot.read(path) else {
				return Err(Unrestorable::Changed(path.clone()));
			};
			if before.is_none() || now != *after {
				return Err(Unrestorable::Changed(path.clone()));
			}
			read.push(BytesHash::of(&now));
		}

		let paths: Vec<RepoPath> = self.files.keys().cloned().collect();
		let oids = snapshot
			.canonical_oids(&paths)
			.map_err(Unrestorable::Backend)?;

		let mut writes = Vec::new();
		for (((path, (before, _)), oid), read_hash) in
			self.files.iter().zip(oids).zip(read)
		{
			let (Some(before), Canonical::Oid(oid)) = (before, oid) else {
				return Err(Unrestorable::Changed(path.clone()));
			};
			writes.push(PlannedWrite {
				path: path.clone(),
				precondition: Precondition::Present {
					expected: oid,
					read_hash,
				},
				contents: before.clone(),
			});
		}

		Ok(WritePlan {
			writes,
			deletes: Vec::new(),
		})
	}
}

#[cfg(test)]
mod tests;
