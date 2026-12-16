//! Checks two things about a lockfile's JSON that `serde_json` would let
//! through:
//!
//! - an object that repeats a key, which `serde_json` resolves silently by
//!   keeping the last value, and which a careless merge can produce;
//! - an array where the format has an object, which serde's derived structs
//!   would read positionally. The typed parser diagnoses unknown fields and
//!   arrays in place of scalar values.

use std::{collections::BTreeSet, fmt};

use serde::de::{
	DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor,
};

use super::{LockfileError, position_of};
use crate::adapters::declaration::FieldPath;

/// Walks all of `bytes` as JSON.
///
/// # Errors
///
/// Fails with [`LockfileError::DuplicateKey`] at the first object that
/// repeats a key, with [`LockfileError::Invalid`] at the first array in place
/// of an object, and with [`LockfileError::Syntax`] when `bytes` are not a
/// single JSON value.
pub(super) fn check(bytes: &[u8]) -> Result<(), LockfileError> {
	walk(bytes, true)
}

/// Checks JSON syntax and duplicate keys before the schema is known. A
/// leading byte order mark is skipped, as the full parse skips it.
pub(crate) fn check_json(bytes: &[u8]) -> Result<(), LockfileError> {
	walk(super::without_bom(bytes), false)
}

/// Walks one JSON value, applying schema 1's array rules when requested.
fn walk(bytes: &[u8], check_arrays: bool) -> Result<(), LockfileError> {
	let mut problem = None;
	let mut deserializer = serde_json::Deserializer::from_slice(bytes);
	let walked = Walk {
		at: FieldPath::default(),
		role: Role::Object(Object::Root),
		problem: &mut problem,
		check_arrays,
	}
	.deserialize(&mut deserializer)
	.and_then(|()| deserializer.end());
	walked.map_err(|error| {
		let (position, message) = position_of(&error);
		match problem {
			Some(Problem::Duplicate { at, key }) => {
				LockfileError::DuplicateKey { at, key, position }
			}
			Some(Problem::Array { at }) => LockfileError::Invalid {
				at,
				position,
				message,
			},
			None => LockfileError::Syntax { position, message },
		}
	})
}

/// The first problem found, kept beside the `serde_json` error that stopped
/// the walk.
enum Problem {
	Duplicate { at: String, key: String },
	Array { at: String },
}

/// What the value being walked is, as far as arrays are concerned.
#[derive(Clone, Copy)]
enum Role {
	/// A struct written as an object.
	Object(Object),
	/// A section whose keys are documents; `retired` holds lists.
	Section { retired: bool },
	/// An array whose elements must be objects.
	ArrayOf(Object),
	/// A value with no object constraint to check here.
	Other,
}

/// Object shapes that can have nested object fields in schema 1.
#[derive(Clone, Copy)]
enum Object {
	Root,
	Declaration,
	Tombstone,
	Source,
	Member,
	Schedule,
	Leaf,
}

/// Visits one value at `at`.
struct Walk<'a> {
	at: FieldPath,
	role: Role,
	problem: &'a mut Option<Problem>,
	check_arrays: bool,
}

impl Walk<'_> {
	/// The role of this object's field `key`.
	fn child_role(&self, key: &str) -> Role {
		use Object::{
			Declaration, Leaf, Member, Root, Schedule, Source, Tombstone,
		};
		match (self.role, key) {
			(Role::Object(Root), "documents" | "retired") => Role::Section {
				retired: key == "retired",
			},
			(Role::Section { retired: true }, _) => Role::ArrayOf(Tombstone),
			(Role::Section { retired: false }, _) => Role::Object(Declaration),
			(Role::Object(Declaration | Tombstone), "renamed") => Role::ArrayOf(Leaf),
			(Role::Object(Declaration), "sources") => Role::ArrayOf(Source),
			(Role::Object(Declaration), "schedule") => Role::Object(Schedule),
			(Role::Object(Source), "members") => Role::ArrayOf(Member),
			(Role::Object(Declaration), "completed" | "reviewed" | "seal")
			| (Role::Object(Tombstone), "completed" | "retired" | "seal")
			| (Role::Object(Source | Member), "reviewed")
			| (Role::Object(Schedule), "cadence" | "reread") => Role::Object(Leaf),
			_ => Role::Other,
		}
	}
}

impl<'de> DeserializeSeed<'de> for Walk<'_> {
	type Value = ();

	fn deserialize<D: Deserializer<'de>>(
		self,
		deserializer: D,
	) -> Result<(), D::Error> {
		deserializer.deserialize_any(self)
	}
}

impl<'de> Visitor<'de> for Walk<'_> {
	type Value = ();

	fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str("a JSON value")
	}

	fn visit_bool<E>(self, _: bool) -> Result<(), E> {
		Ok(())
	}

	fn visit_i64<E>(self, _: i64) -> Result<(), E> {
		Ok(())
	}

	fn visit_u64<E>(self, _: u64) -> Result<(), E> {
		Ok(())
	}

	fn visit_f64<E>(self, _: f64) -> Result<(), E> {
		Ok(())
	}

	fn visit_str<E>(self, _: &str) -> Result<(), E> {
		Ok(())
	}

	fn visit_unit<E>(self) -> Result<(), E> {
		Ok(())
	}

	fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
		if self.check_arrays
			&& matches!(self.role, Role::Object(_) | Role::Section { .. })
		{
			*self.problem = Some(Problem::Array {
				at: self.at.to_string(),
			});
			return Err(A::Error::custom("expected an object, found an array"));
		}

		let role = match self.role {
			Role::ArrayOf(object) => Role::Object(object),
			_ => Role::Other,
		};
		let mut index = 0;
		while seq
			.next_element_seed(Walk {
				at: self.at.index(index),
				role,
				problem: &mut *self.problem,
				check_arrays: self.check_arrays,
			})?
			.is_some()
		{
			index += 1;
		}
		Ok(())
	}

	fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
		let mut seen = BTreeSet::new();
		while let Some(key) = map.next_key::<String>()? {
			if seen.contains(&key) {
				let message = format!("duplicate key {key:?}");
				*self.problem = Some(Problem::Duplicate {
					at: self.at.to_string(),
					key,
				});
				return Err(A::Error::custom(message));
			}
			let at = if matches!(self.role, Role::Section { .. }) {
				self.at.entry(&key)
			} else {
				self.at.key(&key)
			};
			map.next_value_seed(Walk {
				at,
				role: self.child_role(&key),
				problem: &mut *self.problem,
				check_arrays: self.check_arrays,
			})?;
			seen.insert(key);
		}
		Ok(())
	}
}
