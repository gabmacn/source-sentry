//! The unattested declaration that a request describes.

use super::super::MutateError;
use super::super::declare::sources;
use super::super::repo::Repo;
use super::TrackRequest;
use crate::config::ConfigSet;
use crate::evaluate::schedule::invalid_rules;
use crate::model::{Declaration, DocumentId, OwnerProblem};
use crate::ports::Snapshot;

/// The unattested declaration that `request` describes.
///
/// # Errors
///
/// Fails with [`MutateError::UndeclaredClass`], [`MutateError::EmptyOwner`],
/// [`MutateError::InvalidOwner`], [`MutateError::InvalidSchedule`],
/// [`MutateError::UrlNotRemote`], [`MutateError::EmptyUrl`], and as
/// [`sources`] does.
pub(super) fn declaration<S: Snapshot>(
	repo: &Repo<'_, S>,
	configs: &ConfigSet,
	request: &TrackRequest,
) -> Result<Declaration, MutateError> {
	if let Some(class) = request
		.classes
		.iter()
		.find(|class| !configs.classes().contains_key(*class))
	{
		return Err(MutateError::UndeclaredClass {
			class: class.clone(),
		});
	}

	for owner in &request.owners {
		match OwnerProblem::of(owner) {
			Some(OwnerProblem::Blank) => return Err(MutateError::EmptyOwner),
			Some(OwnerProblem::ControlCharacter) => {
				return Err(MutateError::InvalidOwner {
					owner: owner.clone(),
				});
			}
			None => {}
		}
	}

	let schedule = request.schedule.as_ref().map(|given| &given.schedule);
	if let Some(schedule) = schedule
		&& let Some((_, error)) = invalid_rules(schedule).into_iter().next()
	{
		return Err(error.into());
	}
	if request.url.is_some() && !matches!(request.document, DocumentId::Remote(_))
	{
		return Err(MutateError::UrlNotRemote {
			document: request.document.clone(),
		});
	}
	if request
		.url
		.as_ref()
		.is_some_and(|url| url.trim().is_empty())
	{
		return Err(MutateError::EmptyUrl);
	}
	Ok(Declaration {
		classes: request.classes.clone(),
		owners: request.owners.clone(),
		schedule: schedule.cloned(),
		sources: sources(repo, &request.document, &request.sources)?,
		url: request.url.clone(),
		..Declaration::default()
	})
}
