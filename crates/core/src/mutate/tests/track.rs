//! `track`.

use super::{
	BASE, PLAIN, REPOSITORY, SOURCE, Tree, at, local, lockfile, markdown, path,
	remote,
};
use crate::claims::{DiagnosticKind, Mode};
use crate::evaluate::schedule::{EffectiveSchedule, TimeZone};
use crate::model::{
	Cadence, CadenceSetting, ClassName, Declaration, DocumentId, PathError,
	PathSource, PatternSource, Schedule, SourceDecl,
};
use crate::mutate::{
	MutateError, Placement, ScheduleRequest, SourceSpec, Target, TrackRequest,
	UntrackRequest, track, untrack,
};
use crate::ports::{Canonical, Precondition, WritePlan};

/// A registration of `document` at `target` with `sources`.
fn request(
	document: DocumentId,
	target: Target,
	sources: Vec<SourceSpec>,
) -> TrackRequest {
	TrackRequest {
		document,
		target: Some(target),
		sources,
		classes: Vec::new(),
		owners: Vec::new(),
		schedule: None,
		url: None,
	}
}

/// A path source.
fn source(declared: &str) -> SourceSpec {
	SourceSpec::Path(declared.to_owned())
}

/// The lockfile target, by default.
fn nearest() -> Target {
	Target::Lockfile { directory: None }
}

/// Explicit lockfiles are refused before existence checks, while config
/// files stay valid path sources.
#[test]
fn lockfiles_cannot_be_registered_as_sources() {
	let tree = fixture(&[]);
	for declared in [
		"/source-sentry.lock",
		"source-sentry.lock",
		"/.source-sentry/remotes/legal.lock",
	] {
		let result = track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(local("docs/guide.md"), nearest(), vec![source(declared)]),
		);
		assert!(
			matches!(result, Err(MutateError::LockfileSource { .. })),
			"{result:?}"
		);
	}
	track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			local("docs/guide.md"),
			nearest(),
			vec![source("/.source-sentry/source-sentry.yaml")],
		),
	)
	.unwrap();
}

/// A new pattern with no permitted members is refused as empty.
#[test]
fn a_pattern_matching_only_lockfiles_is_empty() {
	let tree = fixture(&[("source-sentry.lock", &lockfile(&[], &[]))]);
	let result = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			local("docs/guide.md"),
			nearest(),
			vec![SourceSpec::Pattern("/**/source-sentry.lock".to_owned())],
		),
	);
	assert!(
		matches!(result, Err(MutateError::EmptyPattern { .. })),
		"{result:?}"
	);
}

/// The unattested declaration of `/src/a.rs`.
fn unattested() -> Vec<SourceDecl> {
	vec![SourceDecl::Path(PathSource {
		path: "/src/a.rs".to_owned(),
		attestation: None,
	})]
}

/// A tree with a source and an untracked guide, plus `extra` files.
fn fixture(extra: &[(&str, &str)]) -> Tree {
	let mut files = vec![
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/guide.md", PLAIN),
	];
	files.extend_from_slice(extra);
	Tree::new(&files)
}

/// Plans giving `schedule` to the guide of `tree`, with an owner, so that a
/// tracked guide is extended.
fn schedule(tree: &Tree, schedule: Schedule) -> Result<(), MutateError> {
	let request = TrackRequest {
		target: None,
		owners: vec!["legal".to_owned()],
		schedule: Some(ScheduleRequest { schedule, at: at() }),
		..request(local("docs/guide.md"), nearest(), Vec::new())
	};
	track(&tree.snapshot, &tree.configs, &tree.inventory, &request).map(|_| ())
}

/// A schedule that sets nothing.
fn unset() -> Schedule {
	Schedule {
		cadence: CadenceSetting::Inherit,
		grace: None,
		reread: CadenceSetting::Inherit,
	}
}

/// A daily rule from `dtstart`.
fn daily(dtstart: &str) -> CadenceSetting {
	CadenceSetting::Set(Cadence {
		dtstart: dtstart.parse().unwrap(),
		rrule: "FREQ=DAILY".to_owned(),
	})
}

/// `track` accepts the longest grace period whose deadline evaluation can
/// compute, and refuses every longer one.
#[test]
fn a_grace_past_the_calendar_is_refused_where_evaluation_fails() {
	let tree = fixture(&[]);
	let zone = TimeZone::new("UTC").unwrap();
	let computable = |grace| {
		EffectiveSchedule {
			grace,
			cadence: None,
		}
		.deadline(at(), &zone)
		.is_ok()
	};
	let (mut longest, mut refused) = (0, u32::MAX);
	while refused - longest > 1 {
		let middle = longest + (refused - longest) / 2;
		if computable(middle) {
			longest = middle;
		} else {
			refused = middle;
		}
	}

	let grace = |days| Schedule {
		grace: Some(days),
		..unset()
	};
	schedule(&tree, grace(longest)).unwrap();
	for days in [refused, 4_000_000_000] {
		let error = schedule(&tree, grace(days)).unwrap_err();
		assert!(
			matches!(error, MutateError::GraceOutOfRange { days: found } if found == days),
			"{error:?}"
		);
	}
}

/// A cadence or a reread schedule that starts beyond the search for a due
/// date is refused, as `check` could compute no deadline from it.
#[test]
fn a_rule_without_a_due_date_in_reach_is_refused() {
	let tree = fixture(&[]);
	let cadence = |dtstart| Schedule {
		cadence: daily(dtstart),
		..unset()
	};
	let reread = |dtstart| Schedule {
		reread: daily(dtstart),
		..unset()
	};

	for (given, name) in [
		(cadence("2500-01-01"), "cadence"),
		(cadence("9999-12-31"), "cadence"),
		(reread("2500-01-01"), "reread schedule"),
		(reread("9999-12-31"), "reread schedule"),
	] {
		let error = schedule(&tree, given).unwrap_err();
		assert!(
			matches!(error, MutateError::NoDueDate { rule, .. } if rule == name),
			"{error:?}"
		);
	}
	schedule(&tree, cadence("2400-01-01")).unwrap();
	schedule(&tree, reread("2400-01-01")).unwrap();
}

/// Only a value that the request gives is refused: a grace period declared
/// before can be corrected, and does not block another setting.
#[test]
fn an_earlier_grace_past_the_calendar_does_not_block_the_change() {
	let declared = lockfile(
		&[(
			"docs/guide.md",
			r#"{"schedule": {"grace": 4000000000}, "sources": []}"#,
		)],
		&[],
	);
	let tree = fixture(&[("source-sentry.lock", &declared)]);

	for given in [
		Schedule {
			grace: Some(7),
			..unset()
		},
		Schedule {
			cadence: daily("2026-12-01"),
			..unset()
		},
		Schedule {
			reread: daily("2026-12-01"),
			..unset()
		},
	] {
		schedule(&tree, given).unwrap();
	}
}

#[test]
fn on_file_adds_the_key_and_keeps_other_bytes() {
	let tree = fixture(&[]);
	let mut request = request(
		local("docs/guide.md"),
		Target::OnFile,
		vec![source("/src/a.rs")],
	);
	request.classes = vec![ClassName::new("privacy").unwrap()];
	let planned =
		track(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
	let registered = &planned.summary.registered;
	assert_eq!(registered.placement, Placement::OnFile);
	assert!(!registered.created);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let claim = after.claim(&local("docs/guide.md"));
	assert_eq!(claim.mode, Mode::OnFile);
	assert_eq!(claim.declaration.sources, unattested());
	assert_eq!(claim.declaration.reviewed, None);
	let text = after.text("docs/guide.md");
	assert!(
		text.starts_with("---\ntitle: 'Guide'\nsource-sentry:\n"),
		"{text}"
	);
	assert!(text.ends_with("---\n# Guide\n\nBody.\n"), "{text}");
}

#[test]
fn the_nearest_existing_lockfile_is_the_default() {
	let tree = fixture(&[("source-sentry.lock", &lockfile(&[], &[]))]);
	let planned = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/guide.md"), nearest(), vec![source("/src/a.rs")]),
	)
	.unwrap();
	let registered = &planned.summary.registered;
	assert_eq!(
		registered.placement,
		Placement::Lockfile {
			directory: path(""),
		}
	);
	assert!(!registered.created);
	assert_eq!(
		registered.declared_in.field.as_deref(),
		Some("documents[\"docs/guide.md\"]")
	);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(
		after.claim(&local("docs/guide.md")).mode,
		Mode::LocalLockfile
	);
}

#[test]
fn without_a_lockfile_one_is_created_beside_the_document() {
	let tree = fixture(&[]);
	let planned = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			local("docs/guide.md"),
			nearest(),
			vec![SourceSpec::Pattern("../src/*.rs".to_owned())],
		),
	)
	.unwrap();
	let registered = &planned.summary.registered;
	assert!(registered.created);
	assert_eq!(
		registered.placement,
		Placement::Lockfile {
			directory: path("docs"),
		}
	);
	assert_eq!(registered.matches[0].matches, [path("src/a.rs")]);
	let [write] = planned.plan.writes.as_slice() else {
		panic!("expected one write");
	};
	assert_eq!(write.path, path("docs/source-sentry.lock"));
	assert_eq!(write.precondition, Precondition::Absent);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(
		after.claim(&local("docs/guide.md")).declaration.sources,
		[SourceDecl::Pattern(PatternSource {
			members: Vec::new(),
			pattern: "../src/*.rs".to_owned(),
			reviewed: None,
		})]
	);
}

#[test]
fn an_explicit_ancestor_directory_is_accepted() {
	let tree = fixture(&[]);
	let target = Target::Lockfile {
		directory: Some(path("")),
	};
	let planned = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/guide.md"), target, Vec::new()),
	)
	.unwrap();
	assert_eq!(planned.plan.writes[0].path, path("source-sentry.lock"));
	tree.apply(&planned.plan).assert_clean();
}

/// A lockfile that starts with a byte order mark is read, and a rewrite
/// leaves the mark out. The plan expects the bytes that were read, mark
/// included, so removing the mark in the meantime makes the plan stale.
#[test]
fn a_rewritten_lockfile_loses_its_byte_order_mark() {
	let owner = ".source-sentry/remotes/legal.lock";
	let unmarked = lockfile(&[], &[]);
	let marked = format!("\u{FEFF}{unmarked}");
	let tree = fixture(&[("source-sentry.lock", &marked), (owner, &marked)]);
	tree.assert_clean();

	let local_request =
		request(local("docs/guide.md"), nearest(), vec![source("/src/a.rs")]);
	let mut remote_request = request(
		remote("abstract:video"),
		Target::Remote {
			project: crate::model::RepoPath::ROOT,
			owner: "legal".to_owned(),
		},
		vec![source("/src/a.rs")],
	);
	remote_request.url = Some("https://example.com/video".to_owned());

	let mut after = tree;
	for (file, request) in [
		("source-sentry.lock", local_request),
		(owner, remote_request),
	] {
		let planned =
			track(&after.snapshot, &after.configs, &after.inventory, &request)
				.unwrap();

		let saved = Tree::of(
			after
				.snapshot
				.clone()
				.with_file(file, unmarked.as_bytes())
				.with_canonical(file, Canonical::Oid(after.canonical(&path(file)))),
		);
		assert_eq!(saved.try_apply(&planned.plan).err(), Some(path(file)));

		after = after.apply(&planned.plan);
		assert!(after.text(file).starts_with('{'), "{:?}", after.text(file));
	}

	after.assert_clean();
	assert_eq!(
		after.claim(&local("docs/guide.md")).mode,
		Mode::LocalLockfile
	);
	assert_eq!(
		after.claim(&remote("abstract:video")).mode,
		Mode::RemoteLockfile {
			owner: "legal".to_owned(),
		}
	);
}

/// A command that changes no entry leaves a lockfile as it is, with its byte
/// order mark: the mark alone is no reason to write the file.
#[test]
fn a_byte_order_mark_alone_plans_no_write() {
	let owner = ".source-sentry/remotes/legal.lock";
	let marked = |key: &str| {
		format!(
			"\u{FEFF}{}",
			lockfile(&[(key, r#"{"owners": ["legal"]}"#)], &[])
		)
	};
	let tree = fixture(&[
		("source-sentry.lock", &marked("docs/guide.md")),
		(owner, &marked("abstract:video")),
	]);
	tree.assert_clean();

	for document in [local("docs/guide.md"), remote("abstract:video")] {
		let request = TrackRequest {
			target: None,
			owners: vec!["legal".to_owned()],
			..request(document, nearest(), Vec::new())
		};
		let planned =
			track(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
		assert_eq!(planned.plan, WritePlan::default());
	}
}

/// An owner lockfile is created with the identity and a `url`.
#[test]
fn a_remote_document_goes_to_its_owner_lockfile() {
	let tree = fixture(&[]);
	let mut request = request(
		remote("abstract:video"),
		Target::Remote {
			project: crate::model::RepoPath::ROOT,
			owner: "legal".to_owned(),
		},
		vec![source("/src/a.rs")],
	);
	request.url = Some("https://example.com/video".to_owned());
	let planned =
		track(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
	assert!(planned.summary.registered.created);
	assert_eq!(
		planned.plan.writes[0].path,
		path(".source-sentry/remotes/legal.lock")
	);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let claim = after.claim(&remote("abstract:video"));
	assert_eq!(
		claim.declaration,
		Declaration {
			sources: unattested(),
			url: Some("https://example.com/video".to_owned()),
			..Declaration::default()
		}
	);
}

/// A blank `url` is refused for a new document and for a tracked one, whose
/// declaration it would otherwise replace.
#[test]
fn a_blank_url_is_refused() {
	let tree = fixture(&[]);
	let mut request = request(
		remote("abstract:video"),
		Target::Remote {
			project: crate::model::RepoPath::ROOT,
			owner: "legal".to_owned(),
		},
		vec![source("/src/a.rs")],
	);
	let planned =
		track(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
	let tracked = tree.apply(&planned.plan);

	for blank in ["", " \t"] {
		request.url = Some(blank.to_owned());
		for (tree, sources) in
			[(&tree, vec![source("/src/a.rs")]), (&tracked, Vec::new())]
		{
			request.sources = sources;
			let error =
				track(&tree.snapshot, &tree.configs, &tree.inventory, &request)
					.unwrap_err();
			assert!(matches!(error, MutateError::EmptyUrl), "{error:?}");
		}
	}
}

/// A second claim would be a double claim.
#[test]
fn an_already_claimed_document_is_refused() {
	let tree =
		fixture(&[("docs/other.md", &markdown("  classes: ['privacy']\n"))]);
	let error = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/other.md"), nearest(), Vec::new()),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::AlreadyClaimed { .. }),
		"{error:?}"
	);
}

/// An identity may appear in only one owner lockfile in the repository, so
/// one that another project tracks cannot be tracked here as well.
#[test]
fn a_remote_identity_that_another_project_tracks_is_refused() {
	let tree = fixture(&[
		(
			"app/.source-sentry/source-sentry.yaml",
			"version: 1
",
		),
		(
			"app/.source-sentry/remotes/team.lock",
			&lockfile(&[("abstract:video", "{}")], &[]),
		),
	]);
	let error = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			remote("abstract:video"),
			Target::Remote {
				project: crate::model::RepoPath::ROOT,
				owner: "legal".to_owned(),
			},
			vec![source("/src/a.rs")],
		),
	)
	.unwrap_err();
	let MutateError::AlreadyClaimed { document, sites } = &error else {
		panic!("expected a refusal of a second claim, got {error:?}");
	};
	assert_eq!(document, &remote("abstract:video"));
	assert_eq!(
		sites
			.iter()
			.map(|site| (site.file.as_str(), site.field.as_deref()))
			.collect::<Vec<_>>(),
		[(
			"app/.source-sentry/remotes/team.lock",
			Some(r#"documents["abstract:video"]"#)
		)]
	);
}

/// An owner lockfile that cannot be read may already list the identity, in
/// whichever project it lies, so nothing is registered until it is
/// corrected. An identity that is tracked already can still be extended, and
/// a file that is no owner lockfile does not matter.
#[test]
fn an_unreadable_owner_lockfile_refuses_a_new_remote_identity() {
	let conflict = "{\n<<<<<<< HEAD\n";
	let listed = lockfile(&[("abstract:audio", "{}")], &[]);
	let marker = "app/.source-sentry/source-sentry.yaml";
	let attempt = |file: &str, contents: &str, identity: &str| {
		let tree = fixture(&[
			(marker, "version: 1\n"),
			(".source-sentry/remotes/legal.lock", &listed),
			(file, contents),
		]);
		let request = TrackRequest {
			owners: vec!["legal".to_owned()],
			..request(
				remote(identity),
				Target::Remote {
					project: crate::model::RepoPath::ROOT,
					owner: "legal".to_owned(),
				},
				Vec::new(),
			)
		};
		track(&tree.snapshot, &tree.configs, &tree.inventory, &request)
	};

	for file in [
		".source-sentry/remotes/team.lock",
		"app/.source-sentry/remotes/team.lock",
	] {
		let result = attempt(file, conflict, "abstract:video");
		assert!(
			matches!(
				&result,
				Err(MutateError::InvalidLockfile { path: found, .. })
					if *found == path(file)
			),
			"{file}: {result:?}"
		);
		attempt(file, &lockfile(&[], &[]), "abstract:video").unwrap();
		attempt(file, conflict, "abstract:audio").unwrap();
	}

	let misnamed = "app/.source-sentry/remotes/con.lock";
	let result = attempt(misnamed, &listed, "abstract:video");
	assert!(
		matches!(
			&result,
			Err(MutateError::InvalidOwnerLockfileName { path: found, .. })
				if *found == path(misnamed)
		),
		"{result:?}"
	);

	attempt(
		"docs/.source-sentry/remotes/team.lock",
		conflict,
		"abstract:video",
	)
	.unwrap();
}

/// A document used as a source must be lockfile-tracked.
#[test]
fn a_source_of_another_document_cannot_go_on_file() {
	let tree = fixture(&[
		(
			"source-sentry.lock",
			&lockfile(
				&[("docs/decision.md", r#"{"sources": [{"path": "guide.md"}]}"#)],
				&[],
			),
		),
		("docs/decision.md", "# Decision\n"),
	]);
	let error = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/guide.md"), Target::OnFile, Vec::new()),
	)
	.unwrap_err();
	let MutateError::UsedAsSource { dependents, .. } = &error else {
		panic!("expected a refusal, got {error:?}");
	};
	assert_eq!(dependents, &[local("docs/decision.md")]);
	// A lockfile may track it.
	let planned = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/guide.md"), nearest(), Vec::new()),
	)
	.unwrap();
	tree.apply(&planned.plan).assert_clean();
}

#[test]
fn sources_must_resolve() {
	let tree = fixture(&[]);
	let attempt = |document: DocumentId, target: Target, sources| {
		track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(document, target, sources),
		)
		.unwrap_err()
	};
	let video = || remote("abstract:video");
	let legal = || Target::Remote {
		project: crate::model::RepoPath::ROOT,
		owner: "legal".to_owned(),
	};

	let error = attempt(
		local("docs/guide.md"),
		nearest(),
		vec![source("/src/gone.rs")],
	);
	assert!(
		matches!(error, MutateError::MissingSource { .. }),
		"{error:?}"
	);

	let error = attempt(
		local("docs/guide.md"),
		nearest(),
		vec![source("../../src/a.rs")],
	);
	assert!(
		matches!(
			error,
			MutateError::InvalidSource {
				error: PathError::EscapesRepository(_),
				..
			}
		),
		"{error:?}"
	);

	// A remote document's sources start with `/`.
	let error = attempt(video(), legal(), vec![source("src/a.rs")]);
	assert!(
		matches!(
			error,
			MutateError::InvalidSource {
				error: PathError::NotRooted(_),
				..
			}
		),
		"{error:?}"
	);
	let error = attempt(
		video(),
		legal(),
		vec![SourceSpec::Pattern("src/*.rs".to_owned())],
	);
	assert!(
		matches!(
			error,
			MutateError::InvalidSource {
				error: PathError::NotRooted(_),
				..
			}
		),
		"{error:?}"
	);

	let error =
		attempt(local("docs/guide.md"), nearest(), vec![source("guide.md")]);
	assert!(
		matches!(error, MutateError::SelfDependency { .. }),
		"{error:?}"
	);

	let error = attempt(
		local("docs/guide.md"),
		nearest(),
		vec![source("/src/a.rs"), source("../src/a.rs")],
	);
	assert!(
		matches!(error, MutateError::DuplicateSource { .. }),
		"{error:?}"
	);
}

/// A second spelling of a pattern is refused as a second spelling of a path
/// is: in one command line, and against the declaration being extended.
/// Patterns that differ once resolved are added.
#[test]
fn a_pattern_is_tracked_once_whatever_its_spelling() {
	let pattern = |declared: &str| SourceSpec::Pattern(declared.to_owned());
	let attempt = |tree: &Tree, sources: Vec<SourceSpec>| {
		let mut request = request(local("docs/guide.md"), nearest(), sources);
		request.target = None;
		track(&tree.snapshot, &tree.configs, &tree.inventory, &request)
	};
	let refused = |result, first: &str, second: &str| match result {
		Err(error @ MutateError::DuplicateSource { pattern: true, .. }) => {
			assert_eq!(
				error.to_string(),
				format!(
					"the sources `{first}` and `{second}` of `docs/guide.md` name the \
					 same pattern; declare it once"
				)
			);
		}
		other => panic!("`{first}` and `{second}`: {:?}", other.map(|_| ())),
	};

	let tree = fixture(&[("docs/src/a.rs", SOURCE)]);
	for second in ["/docs/src/*.rs", ":/docs/src/*.rs", "./src/*.rs"] {
		refused(
			attempt(&tree, vec![pattern("src/*.rs"), pattern(second)]),
			"src/*.rs",
			second,
		);
	}

	let tree = fixture(&[
		("docs/src/a.rs", SOURCE),
		(
			"docs/source-sentry.lock",
			&lockfile(
				&[("guide.md", r#"{"sources": [{"pattern": "src/*.rs"}]}"#)],
				&[],
			),
		),
	]);
	for second in ["/docs/src/*.rs", ":/docs/src/*.rs", "./src/*.rs"] {
		refused(attempt(&tree, vec![pattern(second)]), "src/*.rs", second);
	}
	for second in ["/src/*.rs", "src/a.rs", "src/[a].rs"] {
		let planned = attempt(&tree, vec![pattern(second)])
			.unwrap_or_else(|error| panic!("`{second}`: {error:?}"));
		assert_eq!(
			planned.summary.registered.declaration.sources.len(),
			2,
			"`{second}`"
		);
	}
}

/// A new pattern that matches nothing is never recorded.
#[test]
fn a_new_empty_pattern_is_refused() {
	let tree = fixture(&[]);
	let error = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			local("docs/guide.md"),
			nearest(),
			vec![SourceSpec::Pattern("/db/*.sql".to_owned())],
		),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::EmptyPattern { .. }),
		"{error:?}"
	);
}

/// Only the nearest lockfile may list a document.
#[test]
fn lockfile_directories_respect_authority() {
	let tree = fixture(&[
		("source-sentry.lock", &lockfile(&[("docs/a.md", "{}")], &[])),
		("docs/a.md", "# A\n"),
		("other/b.md", "# B\n"),
	]);
	let attempt = |document: &str, directory: &str| {
		track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(
				local(document),
				Target::Lockfile {
					directory: Some(path(directory)),
				},
				Vec::new(),
			),
		)
		.unwrap_err()
	};
	let error = attempt("docs/guide.md", "other");
	assert!(
		matches!(error, MutateError::NotAnAncestor { .. }),
		"{error:?}"
	);
	// A new lockfile in `docs` would take `docs/a.md` from the root's.
	let error = attempt("docs/guide.md", "docs");
	let MutateError::StrandedEntries { documents, .. } = &error else {
		panic!("expected a refusal, got {error:?}");
	};
	assert_eq!(documents, &[local("docs/a.md")]);

	let nested = fixture(&[
		("source-sentry.lock", &lockfile(&[], &[])),
		("docs/source-sentry.lock", &lockfile(&[], &[])),
	]);
	let error = track(
		&nested.snapshot,
		&nested.configs,
		&nested.inventory,
		&request(
			local("docs/guide.md"),
			Target::Lockfile {
				directory: Some(path("")),
			},
			Vec::new(),
		),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::NearerLockfile { .. }),
		"{error:?}"
	);
}

/// The nearest lockfile may already list the document, or other documents
/// that a new nested lockfile would take over, so nothing below it is
/// registered until it can be read. A lockfile elsewhere does not matter.
#[test]
fn an_unreadable_nearest_lockfile_refuses_every_local_target() {
	let nested = Target::Lockfile {
		directory: Some(path("docs")),
	};
	let attempt = |broken: &str, target: Target| {
		let tree =
			fixture(&[(broken, "{\n<<<<<<< HEAD\n"), ("other/b.md", "# B\n")]);
		track(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(local("docs/guide.md"), target, Vec::new()),
		)
	};

	for target in [Target::OnFile, nested.clone(), nearest()] {
		let error = attempt("source-sentry.lock", target.clone()).unwrap_err();
		assert!(
			matches!(
				&error,
				MutateError::InvalidLockfile { path: found, .. }
					if *found == path("source-sentry.lock")
			),
			"{target:?}: {error:?}"
		);
	}

	for target in [Target::OnFile, nested, nearest()] {
		attempt("other/source-sentry.lock", target).unwrap();
	}
}

#[test]
fn other_refusals() {
	let tree = fixture(&[("docs/spec.pdf", "%PDF-1.7\n")]);
	let attempt = |request: &TrackRequest| {
		track(&tree.snapshot, &tree.configs, &tree.inventory, request).unwrap_err()
	};

	// An opaque file cannot carry a declaration.
	let error =
		attempt(&request(local("docs/spec.pdf"), Target::OnFile, Vec::new()));
	assert!(
		matches!(error, MutateError::NotDeclarationCapable { .. }),
		"{error:?}"
	);

	let mut undeclared = request(local("docs/guide.md"), nearest(), Vec::new());
	undeclared.classes = vec![ClassName::new("marketing").unwrap()];
	let error = attempt(&undeclared);
	assert!(
		matches!(error, MutateError::UndeclaredClass { .. }),
		"{error:?}"
	);

	for blank in ["", " \t"] {
		let mut unnamed = request(local("docs/guide.md"), nearest(), Vec::new());
		unnamed.owners = vec!["legal".to_owned(), blank.to_owned()];
		let error = attempt(&unnamed);
		assert!(matches!(error, MutateError::EmptyOwner), "{error:?}");
	}

	for name in ["ops\nforged", "\u{1b}[31mops", "ops\t"] {
		let mut unusable = request(local("docs/guide.md"), nearest(), Vec::new());
		unusable.owners = vec!["équipe 1".to_owned(), name.to_owned()];
		let error = attempt(&unusable);
		assert!(
			matches!(&error, MutateError::InvalidOwner { owner } if owner == name),
			"{error:?}"
		);
	}

	let mut url = request(local("docs/guide.md"), nearest(), Vec::new());
	url.url = Some("https://example.com".to_owned());
	let error = attempt(&url);
	assert!(
		matches!(error, MutateError::UrlNotRemote { .. }),
		"{error:?}"
	);

	let error = attempt(&request(
		remote("abstract:video"),
		Target::OnFile,
		Vec::new(),
	));
	assert!(
		matches!(error, MutateError::TargetMismatch { .. }),
		"{error:?}"
	);

	let error = attempt(&request(local("docs/gone.md"), nearest(), Vec::new()));
	assert!(
		matches!(error, MutateError::DocumentNotFound { .. }),
		"{error:?}"
	);

	let error = attempt(&request(local(REPOSITORY), nearest(), Vec::new()));
	assert!(
		matches!(error, MutateError::NotADocument { .. }),
		"{error:?}"
	);

	let error = attempt(&request(
		remote("abstract:video"),
		Target::Remote {
			project: crate::model::RepoPath::ROOT,
			owner: "../legal".to_owned(),
		},
		Vec::new(),
	));
	assert!(
		matches!(error, MutateError::InvalidOwnerName { .. }),
		"{error:?}"
	);

	let error = attempt(&request(
		remote("abstract:video"),
		Target::Remote {
			project: crate::model::RepoPath::ROOT,
			owner: "Con".to_owned(),
		},
		Vec::new(),
	));
	assert!(
		matches!(&error, MutateError::InvalidOwnerName { owner } if owner == "Con"),
		"{error:?}"
	);
}

/// Cycles are rejected, whichever registration closes them.
#[test]
fn a_registration_that_closes_a_cycle_is_refused() {
	let tree = fixture(&[
		(
			"source-sentry.lock",
			&lockfile(
				&[("docs/a.md", r#"{"sources": [{"path": "guide.md"}]}"#)],
				&[],
			),
		),
		("docs/a.md", "# A\n"),
	]);
	let error = track(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(local("docs/guide.md"), nearest(), vec![source("a.md")]),
	)
	.unwrap_err();
	let MutateError::WouldIntroduce { diagnostics } = &error else {
		panic!("expected a refusal, got {error:?}");
	};
	assert!(
		diagnostics
			.iter()
			.any(|diagnostic| diagnostic.kind == DiagnosticKind::DependencyCycle),
		"{diagnostics:#?}"
	);
}

/// Declared classes replace those of the configuration, and the summary names
/// the ones that the document loses: for a new declaration, and for one that
/// inherited its classes until now. A class that is given again, or that the
/// declaration already replaced, is not lost.
#[test]
fn replaced_inherited_classes_are_named() {
	let dropped = |declared: Option<&str>, given: &[&str]| -> Vec<String> {
		let lock =
			declared.map(|declared| lockfile(&[("guide.md", declared)], &[]));
		let mut files = vec![(
			"docs/source-sentry.yaml",
			"root: true\nclasses: [privacy, internal-docs]\n",
		)];
		if let Some(lock) = &lock {
			files.push(("docs/source-sentry.lock", lock));
		}
		let tree = fixture(&files);
		let request = TrackRequest {
			target: None,
			owners: vec!["platform".to_owned()],
			classes: given
				.iter()
				.map(|class| ClassName::new(class).unwrap())
				.collect(),
			..request(local("docs/guide.md"), nearest(), Vec::new())
		};

		let planned =
			track(&tree.snapshot, &tree.configs, &tree.inventory, &request).unwrap();
		planned
			.summary
			.registered
			.dropped
			.classes
			.iter()
			.map(ToString::to_string)
			.collect()
	};

	for declared in [None, Some("{}")] {
		assert_eq!(dropped(declared, &["internal-docs"]), ["privacy"]);
		assert_eq!(dropped(declared, &["internal-docs", "privacy"]), [""; 0]);
		assert_eq!(dropped(declared, &[]), [""; 0]);
	}
	assert_eq!(
		dropped(Some(r#"{"classes": ["internal-docs"]}"#), &["privacy"]),
		[""; 0]
	);
}

/// Declared owners replace those of the configuration, and the summary names
/// the ones that the document loses, by the rules for classes: for a local
/// document those of its directory, and for a remote one those of its owner's
/// paired config, or of the repository without one.
#[test]
fn replaced_inherited_owners_are_named() {
	let legal = Target::Remote {
		project: crate::model::RepoPath::ROOT,
		owner: "legal".to_owned(),
	};
	let documents = [
		(
			local("docs/guide.md"),
			nearest(),
			"docs/source-sentry.lock",
			"guide.md",
			("docs/source-sentry.yaml", "root: true\n"),
		),
		(
			remote("abstract:video"),
			legal,
			".source-sentry/remotes/legal.lock",
			"abstract:video",
			(".source-sentry/remotes/legal.yaml", ""),
		),
	];

	for (document, target, lock, key, (config, start)) in documents {
		let repository = format!("{BASE}owners: [everyone]\n");
		let own = format!("{start}owners: [Legal, platform, Legal]\n");
		let dropped = |declared: Option<&str>,
		               own: Option<&str>,
		               given: &[&str]| {
			let lockfile = declared.map(|declared| lockfile(&[(key, declared)], &[]));
			let mut files = vec![(REPOSITORY, repository.as_str())];
			files.extend([("src/a.rs", SOURCE), ("docs/guide.md", PLAIN)]);
			files.extend(own.map(|own| (config, own)));
			files.extend(lockfile.as_deref().map(|text| (lock, text)));
			let tree = Tree::new(&files);
			let request = TrackRequest {
				classes: vec![ClassName::new("privacy").unwrap()],
				owners: given.iter().map(ToString::to_string).collect(),
				..request(document.clone(), target.clone(), Vec::new())
			};

			let planned =
				track(&tree.snapshot, &tree.configs, &tree.inventory, &request)
					.unwrap();
			planned.summary.registered.dropped.owners
		};

		let own = Some(own.as_str());
		for declared in [None, Some("{}")] {
			assert_eq!(dropped(declared, own, &["platform"]), ["Legal"]);
			assert_eq!(dropped(declared, own, &["new"]), ["Legal", "platform"]);
			assert_eq!(dropped(declared, own, &["platform", "Legal"]), [""; 0]);
			assert_eq!(dropped(declared, own, &[]), [""; 0]);
			assert_eq!(dropped(declared, None, &["platform"]), ["everyone"]);
		}
		assert_eq!(
			dropped(Some(r#"{"owners": ["platform"]}"#), own, &["new"]),
			[""; 0]
		);
	}
}

/// The refusal of a source that a declaration does not have reads as one
/// sentence, with no stray whitespace.
#[test]
fn an_undeclared_source_is_refused_in_one_sentence() {
	let error = MutateError::SourceNotDeclared {
		document: local("docs/guide.md"),
		declared: ":/missing".to_owned(),
		spellings: Vec::new(),
	};
	assert_eq!(
		error.to_string(),
		"`docs/guide.md` declares no source `:/missing`; `explain` lists the \
		 sources it declares"
	);
}

/// A declared source named twice in one `untrack`, in any spelling, is
/// refused as a repeated source of `track` is, under its declared spelling.
/// Two different sources are both removed, and the others stay in order.
#[test]
fn a_source_is_untracked_once_whatever_its_spelling() {
	let tree = fixture(&[
		("src/b.rs", SOURCE),
		("docs/src/a.rs", SOURCE),
		(
			"docs/source-sentry.lock",
			&lockfile(
				&[(
					"guide.md",
					r#"{"sources": [{"path": "../src/a.rs"}, {"path": "../src/b.rs"}, {"pattern": "src/*.rs"}]}"#,
				)],
				&[],
			),
		),
	]);
	let pattern = || SourceSpec::Pattern("src/*.rs".to_owned());
	let attempt = |sources: Vec<SourceSpec>| {
		let request = UntrackRequest {
			document: local("docs/guide.md"),
			sources,
			at: "2026-11-01T12:00:00Z".parse().unwrap(),
			recorder: None,
		};
		untrack(&tree.snapshot, &tree.inventory, &request)
	};

	for (sources, declared) in [
		(
			vec![source(":/src/a.rs"), source(":/src/a.rs")],
			"../src/a.rs",
		),
		(
			vec![source("../src/a.rs"), pattern(), source("/src/a.rs")],
			"../src/a.rs",
		),
		(vec![pattern(), pattern()], "src/*.rs"),
	] {
		let error = attempt(sources).unwrap_err();
		assert_eq!(
			error.to_string(),
			format!(
				"the source `{declared}` of `docs/guide.md` is named more than \
				 once; name it once"
			)
		);
	}

	let planned = attempt(vec![pattern(), source("/src/a.rs")]).unwrap();
	let spellings = |sources: &[SourceDecl]| -> Vec<String> {
		sources
			.iter()
			.map(|source| source.declared().to_owned())
			.collect()
	};
	assert_eq!(
		spellings(&planned.summary.removed),
		["src/*.rs", "../src/a.rs"]
	);
	assert_eq!(
		spellings(&planned.summary.declaration.sources),
		["../src/b.rs"]
	);
}
