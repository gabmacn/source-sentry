//! The data Source Sentry reasons about: paths, object IDs, identities,
//! declarations, facts and outcomes.
//!
//! These types own their data and carry the serde
//! representations of the file formats.
//! Parsing whole files and validating where each field may appear belongs to
//! the adapters and the configs, which build on this module.

mod declaration;
mod display;
mod glob;
mod identity;
mod oid;
mod owner;
mod path;
mod position;
mod rebase;
mod rules;
mod series;

pub use declaration::{
	Attestation, Cadence, CadenceSetting, Declaration, Lockfile, Member,
	PathSource, PatternSource, Rename, Retired, Review, Schedule, Seal,
	SourceDecl, UnpairedAttestation, parse_date, whole_second,
};
pub(crate) use display::escape_controls;
pub use display::{PathDisplay, RecordedPaths};
pub use glob::{PatternProblem, SourceGlob, project_pattern};
pub(crate) use glob::{Unit, compile_path_glob, literal_glob};
pub use identity::{DocumentId, IdentityError, RemoteIdentity, Service};
pub use oid::{CommitId, HashAlgorithm, ObjectId, OidError};
pub use owner::{OWNER_NAME_RULE, is_owner_name};
pub(crate) use owner::{invalid_owner_lockfile_name, owner_name_rule};
pub(crate) use path::{
	Forbidden, GLOB_SYNTAX, Segment, forbidden, has_glob, segments,
};
pub use path::{
	PathError, RepoPath, directory, resolve_project_source, resolve_rooted,
	resolve_source,
};
pub use position::Position;
pub use rebase::{RebaseError, rebase_path, rebase_pattern};
pub use rules::{ClassName, ClassNameError, Context, Fact, Outcome, Rule};
pub use series::{Lifecycle, VersionKind};

#[cfg(test)]
mod tests;
