//! The commits that changed one path, as `git log` tells them, for a
//! reviewer who asks what happened to a source since its review.

use jiff::Timestamp;
use source_sentry_core::evaluate::HistoricalSourcePath;
use source_sentry_core::ports::{BackendError, CommitId, RepoPath};

use crate::repository::GitRepository;

/// One commit that changed a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathCommit {
	/// The commit's full object name, in hexadecimal.
	pub id: String,
	/// When it was committed, or `None` when the commit records no date that
	/// can be read.
	pub committed: Option<Timestamp>,
	/// Its author's name.
	pub author: String,
	/// Its subject, as git's `%s` gives it: the first paragraph of the
	/// message, after any leading blank lines, with its lines joined by
	/// single spaces and trailing whitespace removed from each.
	pub subject: String,
}

/// The commits that changed a path, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathCommits {
	/// The commits, at most as many as were asked for.
	pub commits: Vec<PathCommit>,
	/// Whether more commits changed the path than `commits` holds.
	pub more: bool,
}

impl GitRepository {
	/// The commits reachable from `HEAD` that changed `path`, newest first,
	/// and at most `limit` of them.
	///
	/// With `since`, the list starts at that commit: it leaves out what the
	/// commit's first parent already held, so a change that a merge brought
	/// is listed with the commits of its branch. Without it, or when `since`
	/// has no parent, the whole history of the path is listed. `path` is
	/// taken literally, never as a pattern.
	///
	/// # Errors
	///
	/// Fails when `HEAD` cannot be read, or when `git log` cannot run or
	/// fails.
	pub fn path_commits(
		&self,
		path: &RepoPath,
		since: Option<&CommitId>,
		limit: usize,
	) -> Result<PathCommits, BackendError> {
		self.source_commits(path, &[], since, limit)
	}

	/// Lists the commits that changed a source, following its historical paths
	/// when `history` gives the paths occupied during its first-parent drift
	/// walk, newest segment first. With no segments, lists the current path
	/// as [`Self::path_commits`] does.
	///
	/// # Errors
	///
	/// Fails as [`Self::path_commits`] does.
	pub fn source_commits(
		&self,
		path: &RepoPath,
		history: &[HistoricalSourcePath],
		since: Option<&CommitId>,
		limit: usize,
	) -> Result<PathCommits, BackendError> {
		let parent = since
			.and_then(|commit| self.git_oid(&commit.0))
			.and_then(|oid| self.raw().find_commit(oid).ok())
			.and_then(|commit| commit.parent_id(0).ok())
			.map(|parent| format!("^{parent}"));
		if history.is_empty() {
			let Some(head) = self.head()? else {
				return Ok(PathCommits::default());
			};
			return self.path_commits_between(
				path,
				&head,
				parent.iter().map(String::as_str),
				limit,
			);
		}

		let mut listed = PathCommits::default();
		for (index, segment) in history.iter().enumerate() {
			let earlier = history
				.get(index + 1)
				.map(|next| format!("^{}", next.tip.0.hex()));
			let excludes = parent.iter().chain(&earlier).map(String::as_str);
			let next = self.path_commits_between(
				&segment.path,
				&segment.tip,
				excludes,
				limit - listed.commits.len(),
			)?;
			listed.commits.extend(next.commits);
			if next.more {
				listed.more = true;
				break;
			}
		}
		Ok(listed)
	}

	/// Lists path changes reachable from the tip and outside the excluded
	/// histories. The exclusions are Git revisions with a leading caret.
	fn path_commits_between<'a>(
		&self,
		path: &RepoPath,
		tip: &CommitId,
		excludes: impl Iterator<Item = &'a str>,
		limit: usize,
	) -> Result<PathCommits, BackendError> {
		// One more than asked for tells whether the list was cut.
		let count = format!("--max-count={}", limit.saturating_add(1));
		let mut args = vec![
			"--literal-pathspecs",
			"log",
			// Keep the merge that brought the change and the branch's commits.
			"--full-history",
			"--show-pulls",
			// The user's settings must not add text to the records, recode them,
			// or list the commits of an earlier path.
			"--no-show-signature",
			"--encoding=UTF-8",
			"--no-follow",
			"-z",
			// Fields are separated, and with `-z` records ended, by NUL, the one
			// byte that a commit's metadata cannot hold.
			"--format=%H%x00%ct%x00%an%x00%s",
			count.as_str(),
			tip.0.hex(),
		];
		for excluded in excludes {
			args.push(excluded);
		}
		args.extend(["--", path.as_str()]);
		let output = self.git().output(&args, None)?;
		let fields: Vec<&[u8]> = output
			.strip_suffix(&[0])
			.map(|fields| fields.split(|&byte| byte == 0).collect())
			.unwrap_or_default();
		let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
		let (records, _) = fields.as_chunks::<4>();
		let mut commits: Vec<PathCommit> = records
			.iter()
			.map(|[id, committed, author, subject]| PathCommit {
				id: text(id).trim_matches('\n').to_owned(),
				committed: text(committed)
					.parse()
					.ok()
					.and_then(|seconds| Timestamp::from_second(seconds).ok()),
				author: text(author),
				subject: text(subject),
			})
			.collect();
		let more = commits.len() > limit;
		commits.truncate(limit);
		Ok(PathCommits { commits, more })
	}
}
