//! Document identities: local paths, and remote service or abstract
//! identities.

use std::{fmt, str::FromStr};

use super::{RepoPath, escape_controls};

/// A service whose file IDs Source Sentry can read from a URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Service {
	/// Canva designs.
	Canva,
	/// Google Drive files.
	GoogleDrive,
	/// Miro boards.
	Miro,
}

impl Service {
	/// Every service, in declaration order. A new variant belongs here too,
	/// so that its name is accepted as an identity kind.
	pub const ALL: [Self; 3] = [Self::Canva, Self::GoogleDrive, Self::Miro];

	/// The name used in identity keys: the one spelling of each service.
	#[must_use]
	pub fn name(self) -> &'static str {
		match self {
			Self::Canva => "canva",
			Self::GoogleDrive => "google-drive",
			Self::Miro => "miro",
		}
	}

	/// The service whose [`Service::name`] is `name`, if any.
	#[must_use]
	pub fn from_name(name: &str) -> Option<Self> {
		Self::ALL.into_iter().find(|service| service.name() == name)
	}
}

/// The identity of a document outside the repository.
///
/// The two kinds never merge: an abstract identity and a service identity are
/// different even when their IDs are equal.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RemoteIdentity {
	/// A document identified by a name the user chose, such as a video.
	Abstract(String),
	/// A file on a supported service.
	Service {
		/// The service.
		service: Service,
		/// The service's stable file ID.
		file_id: String,
	},
}

impl RemoteIdentity {
	/// The kind of an abstract identity: the prefix of `abstract:<name>`.
	pub const ABSTRACT: &'static str = "abstract";

	/// Every kind that prefixes a remote identity: [`RemoteIdentity::ABSTRACT`],
	/// then each service's name in the order of [`Service::ALL`].
	pub fn kinds() -> impl Iterator<Item = &'static str> {
		std::iter::once(Self::ABSTRACT)
			.chain(Service::ALL.into_iter().map(Service::name))
	}
}

/// Why an identity was rejected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
	/// The `<kind>:` prefix is missing.
	#[error("`{}` has no prefix; write `abstract:<name>` or `<service>:<id>`", escape_controls(.0))]
	MissingKind(String),
	/// The prefix is neither `abstract` nor a supported service.
	#[error("`{}` is neither `abstract` nor a supported service", escape_controls(.0))]
	UnknownKind(String),
	/// The ID is empty or uses characters other than ASCII letters, digits,
	/// `-`, `_` and `.`.
	#[error(
		"`{}` must be ASCII letters, digits, `-`, `_` or `.`, and not empty",
		escape_controls(.0)
	)]
	BadId(String),
}

impl fmt::Display for RemoteIdentity {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Abstract(id) => write!(formatter, "{}:{id}", Self::ABSTRACT),
			Self::Service { service, file_id } => {
				write!(formatter, "{}:{file_id}", service.name())
			}
		}
	}
}

impl FromStr for RemoteIdentity {
	type Err = IdentityError;

	fn from_str(value: &str) -> Result<Self, Self::Err> {
		let (kind, id) = value
			.split_once(':')
			.ok_or_else(|| IdentityError::MissingKind(value.to_owned()))?;
		let valid = !id.is_empty()
			&& id
				.bytes()
				.all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
		if !valid {
			return Err(IdentityError::BadId(id.to_owned()));
		}
		if kind == Self::ABSTRACT {
			return Ok(Self::Abstract(id.to_owned()));
		}

		let service = Service::from_name(kind)
			.ok_or_else(|| IdentityError::UnknownKind(kind.to_owned()))?;
		Ok(Self::Service {
			service,
			file_id: id.to_owned(),
		})
	}
}

/// The identity of any tracked document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DocumentId {
	/// A document in the repository, by its canonical path.
	Local(RepoPath),
	/// A document outside the repository.
	Remote(RemoteIdentity),
}

impl fmt::Display for DocumentId {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Local(path) => path.fmt(formatter),
			Self::Remote(identity) => identity.fmt(formatter),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The kinds keep their spellings and order, and each one parses back to
	/// an identity that displays it.
	#[test]
	fn every_kind_round_trips() {
		assert_eq!(
			RemoteIdentity::kinds().collect::<Vec<_>>(),
			["abstract", "canva", "google-drive", "miro"]
		);

		for kind in RemoteIdentity::kinds() {
			let key = format!("{kind}:a-1");
			let identity: RemoteIdentity = key.parse().unwrap();
			assert_eq!(identity.to_string(), key);
		}

		for service in Service::ALL {
			assert_eq!(Service::from_name(service.name()), Some(service));
		}
		assert_eq!(Service::from_name("abstract"), None);
	}
}
