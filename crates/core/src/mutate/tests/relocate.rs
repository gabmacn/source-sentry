//! `track --from`.

use super::{
	BASE, REPOSITORY, REVIEW, SOURCE, Tree, attested, local, lockfile, markdown,
	path, remote, seal_of,
};
use crate::adapters::lockfile::LocalLockfile;
use crate::claims::{DiagnosticKind, Mode};
use crate::config::ConfigSet;
use crate::evaluate::settings::SettingOrigin;
use crate::model::DocumentId;
use crate::mutate::{
	CarriedTombstone, MutateError, Placement, Setting, Target, TrackFromRequest,
	track_from,
};
use crate::ports::{BytesHash, PlannedDelete, Snapshot};
use crate::testing::fake_oid;

/// A move of `documents` from `from` to `to`.
fn request(
	documents: &[DocumentId],
	from: Placement,
	to: Target,
) -> TrackFromRequest {
	TrackFromRequest {
		documents: documents.to_vec(),
		from,
		to,
	}
}

/// A local lockfile placement.
fn lockfile_in(directory: &str) -> Placement {
	Placement::Lockfile {
		directory: path(directory),
	}
}

/// The lockfile target, by default.
fn nearest() -> Target {
	Target::Lockfile { directory: None }
}

/// The declaration lines of an attested, reviewed on-file guide. A string
/// continuation would drop the first line's indentation, so each line is
/// written out.
const DECLARATION: &str = concat!(
	"  reviewed:\n",
	"    at: 2026-11-01T00:00:00Z\n",
	"    by: 'Bruno Costa'\n",
	"  classes: ['privacy']\n",
	"  sources:\n",
	"    - path: '/src/a.rs'\n",
	"      oid: 'OID'\n",
	"      reviewed:\n",
	"        at: 2026-11-01T00:00:00Z\n",
	"        by: 'Bruno Costa'\n",
);

/// A tree whose `docs/guide.md` is tracked on-file, attested.
fn on_file() -> Tree {
	let declaration = DECLARATION.replace("OID", &super::oid(SOURCE).to_string());
	Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/guide.md", &markdown(&declaration)),
	])
}

/// A move between modes keeps every attestation and
/// review.
#[test]
fn on_file_to_a_lockfile_and_back() {
	let tree = on_file();
	let document = local("docs/guide.md");
	let original = tree.claim(&document).declaration.clone();
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			std::slice::from_ref(&document),
			Placement::OnFile,
			nearest(),
		),
	)
	.unwrap();
	assert_eq!(planned.plan.writes.len(), 2);
	assert_eq!(planned.plan.deletes, [] as [PlannedDelete; 0]);
	// The created lockfile has no bytes read; the rewritten document has.
	let read = |file: &str| {
		planned
			.plan
			.writes
			.iter()
			.find(|write| write.path == path(file))
			.map(|write| write.precondition.read_hash())
	};
	assert_eq!(read("docs/source-sentry.lock"), Some(None));
	assert_eq!(
		read("docs/guide.md"),
		Some(Some(BytesHash::of(
			&tree.snapshot.read(&path("docs/guide.md")).unwrap()
		)))
	);
	let moved = &planned.summary.moved[0];
	assert!(moved.created);
	assert_eq!(moved.to.file, path("docs/source-sentry.lock"));
	// The directory's defaults are the same, so only origins change.
	assert_eq!(moved.settings.changed, [] as [Setting; 0]);
	assert_eq!(
		moved.settings.after.classes.origin,
		SettingOrigin::Declaration {
			file: path("docs/source-sentry.lock"),
			field: "documents[\"guide.md\"].classes".to_owned(),
		}
	);

	let tree = tree.apply(&planned.plan);
	tree.assert_clean();
	let claim = tree.claim(&document);
	assert_eq!(claim.mode, Mode::LocalLockfile);
	assert_eq!(claim.declaration, original);
	assert_eq!(
		tree.text("docs/guide.md"),
		"---\ntitle: 'Guide'\n---\n# Guide\n\nBody.\n"
	);

	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			std::slice::from_ref(&document),
			lockfile_in("docs"),
			Target::OnFile,
		),
	)
	.unwrap();
	// The lockfile is left empty, so it is deleted.
	let lockfile = path("docs/source-sentry.lock");
	let current = tree.snapshot.read(&lockfile).unwrap();
	assert_eq!(
		planned.plan.deletes,
		[PlannedDelete {
			path: lockfile.clone(),
			expected: fake_oid(&current),
			read_hash: BytesHash::of(&current),
		}]
	);
	let tree = tree.apply(&planned.plan);
	tree.assert_clean();
	assert!(!tree.snapshot.paths().unwrap().contains(&lockfile));
	let claim = tree.claim(&document);
	assert_eq!(claim.mode, Mode::OnFile);
	assert_eq!(claim.declaration, original);
}

/// Patterns resolve from the document in frontmatter and in any lockfile, so
/// a move between them keeps two patterns that differ once resolved
/// distinct, even into a lockfile in another directory.
#[test]
fn a_move_never_makes_two_patterns_one() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/src/a.rs", SOURCE),
		(
			"docs/guide.md",
			&markdown(
				"  sources:\n    - pattern: 'src/*.rs'\n    - pattern: '/src/*.rs'\n",
			),
		),
	]);
	tree.assert_clean();
	let document = local("docs/guide.md");
	let patterns = |tree: &Tree| {
		let mut patterns: Vec<String> = tree
			.claim(&document)
			.declaration
			.sources
			.iter()
			.map(|source| source.declared().to_owned())
			.collect();
		patterns.sort_unstable();
		patterns
	};
	assert_eq!(patterns(&tree), ["/src/*.rs", "src/*.rs"]);
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			std::slice::from_ref(&document),
			Placement::OnFile,
			Target::Lockfile {
				directory: Some(path("")),
			},
		),
	)
	.unwrap();
	let tree = tree.apply(&planned.plan);
	tree.assert_clean();
	assert_eq!(tree.claim(&document).mode, Mode::LocalLockfile);
	assert_eq!(patterns(&tree), ["/src/*.rs", "src/*.rs"]);
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			std::slice::from_ref(&document),
			lockfile_in(""),
			Target::OnFile,
		),
	)
	.unwrap();
	let tree = tree.apply(&planned.plan);
	tree.assert_clean();
	assert_eq!(tree.claim(&document).mode, Mode::OnFile);
	assert_eq!(patterns(&tree), ["/src/*.rs", "src/*.rs"]);
}

/// Moving every entry of a nested lockfile to its parent
/// merges it, with its tombstones, and deletes it.
#[test]
fn merging_a_nested_lockfile_into_its_parent() {
	let first =
		format!(r#"{{"retired": {REVIEW}, "seal": {}}}"#, seal_of("old\n"));
	let second =
		format!(r#"{{"retired": {REVIEW}, "seal": {}}}"#, seal_of("later\n"));
	let tombstone = format!("{first}, {second}");
	let a = format!(r#"{{"sources": [{}]}}"#, attested("/src/a.rs", SOURCE));
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/a.md", "# A\n"),
		("docs/b.md", "# B\n"),
		("docs/x.md", "# X\n"),
		("other/c.md", "# C\n"),
		(
			"source-sentry.lock",
			&lockfile(&[("other/c.md", "{}")], &[]),
		),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("a.md", &a), ("b.md", "{}")], &[("old.md", &tombstone)]),
		),
	]);
	let parent = Target::Lockfile {
		directory: Some(path("")),
	};
	let attempt = |documents: &[DocumentId], from: Placement| {
		track_from(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(documents, from, parent.clone()),
		)
	};

	// Moving one entry would leave the other behind the nested lockfile.
	let error = attempt(&[local("docs/a.md")], lockfile_in("docs")).unwrap_err();
	let MutateError::StrandedEntries {
		lockfile,
		directory,
		documents,
	} = &error
	else {
		panic!("expected a refusal, got {error:?}");
	};
	assert_eq!(lockfile, &path("docs/source-sentry.lock"));
	assert_eq!(directory, &path("docs"));
	assert_eq!(documents, &[local("docs/b.md")]);

	let both = [local("docs/a.md"), local("docs/b.md")];
	let planned = attempt(&both, lockfile_in("docs")).unwrap();
	let nested = path("docs/source-sentry.lock");
	let current = tree.snapshot.read(&nested).unwrap();
	assert_eq!(
		planned.plan.deletes,
		[PlannedDelete {
			path: nested.clone(),
			expected: fake_oid(&current),
			read_hash: BytesHash::of(&current),
		}]
	);
	let [write] = planned.plan.writes.as_slice() else {
		panic!("expected one write");
	};
	assert_eq!(write.path, path("source-sentry.lock"));
	assert_eq!(
		planned.summary.carried,
		[CarriedTombstone {
			document: local("docs/old.md"),
			from: nested.clone(),
			to: path("source-sentry.lock"),
		}]
	);

	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert!(!after.snapshot.paths().unwrap().contains(&nested));
	for document in &both {
		let claim = after.claim(document);
		assert_eq!(claim.declared_in, path("source-sentry.lock"));
		assert_eq!(claim.declaration, tree.claim(document).declaration);
	}
	let bytes = after.snapshot.read(&path("source-sentry.lock")).unwrap();
	let merged = LocalLockfile::parse(&path(""), &bytes).unwrap();
	let tombstones = &merged.retired[&path("docs/old.md")];
	assert_eq!(tombstones.len(), 2);
	assert_eq!(
		serde_json::to_value(&tombstones[0]).unwrap(),
		serde_json::from_str::<serde_json::Value>(&first).unwrap()
	);
	assert_eq!(
		serde_json::to_value(&tombstones[1]).unwrap(),
		serde_json::from_str::<serde_json::Value>(&second).unwrap()
	);
	assert!(merged.documents.contains_key(&path("other/c.md")));
}

/// A lockfile in between that the change does not empty keeps its
/// authority.
#[test]
fn a_nearer_lockfile_that_stays_is_refused() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/a.md", "# A\n"),
		("docs/guide.md", &markdown("  classes: ['privacy']\n")),
		("source-sentry.lock", &lockfile(&[], &[])),
		("docs/source-sentry.lock", &lockfile(&[("a.md", "{}")], &[])),
	]);
	let error = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			&[local("docs/guide.md")],
			Placement::OnFile,
			Target::Lockfile {
				directory: Some(path("")),
			},
		),
	)
	.unwrap_err();
	assert!(
		matches!(error, MutateError::NearerLockfile { .. }),
		"{error:?}"
	);
}

/// Splitting a lockfile moves every entry the new one
/// takes over, and carries the tombstones below it.
#[test]
fn splitting_a_lockfile_moves_entries_and_tombstones() {
	let first =
		format!(r#"{{"retired": {REVIEW}, "seal": {}}}"#, seal_of("old\n"));
	let second =
		format!(r#"{{"retired": {REVIEW}, "seal": {}}}"#, seal_of("later\n"));
	let tombstone = format!("{first}, {second}");
	let a = format!(r#"{{"sources": [{}]}}"#, attested("/src/a.rs", SOURCE));
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		("docs/a.md", "# A\n"),
		("docs/b.md", "# B\n"),
		("other/c.md", "# C\n"),
		(
			"source-sentry.lock",
			&lockfile(
				&[("docs/a.md", &a), ("docs/b.md", "{}"), ("other/c.md", "{}")],
				&[("docs/old.md", &tombstone)],
			),
		),
	]);
	let to = Target::Lockfile {
		directory: Some(path("docs")),
	};

	let error = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(&[local("docs/a.md")], lockfile_in(""), to.clone()),
	)
	.unwrap_err();
	let MutateError::StrandedEntries { documents, .. } = &error else {
		panic!("expected a refusal, got {error:?}");
	};
	assert_eq!(documents, &[local("docs/b.md")]);

	let both = [local("docs/a.md"), local("docs/b.md")];
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(&both, lockfile_in(""), to),
	)
	.unwrap();
	assert_eq!(planned.summary.carried.len(), 1);
	assert_eq!(planned.summary.carried[0].document, local("docs/old.md"));
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(
		after.claim(&local("docs/a.md")).declaration,
		tree.claim(&local("docs/a.md")).declaration
	);
	assert_eq!(
		after.claim(&local("other/c.md")).declared_in,
		path("source-sentry.lock")
	);
	let bytes = after
		.snapshot
		.read(&path("docs/source-sentry.lock"))
		.unwrap();
	let nested = LocalLockfile::parse(&path("docs"), &bytes).unwrap();
	let tombstones = &nested.retired[&path("docs/old.md")];
	assert_eq!(tombstones.len(), 2);
	assert_eq!(
		serde_json::to_value(&tombstones[0]).unwrap(),
		serde_json::from_str::<serde_json::Value>(&first).unwrap()
	);
	assert_eq!(
		serde_json::to_value(&tombstones[1]).unwrap(),
		serde_json::from_str::<serde_json::Value>(&second).unwrap()
	);
}

/// Moving an entry to the nearest lockfile fixes its authority.
#[test]
fn an_entry_outside_its_authority_moves_to_the_nearest_lockfile() {
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/a.md", "# A\n"),
		("source-sentry.lock", &lockfile(&[("docs/a.md", "{}")], &[])),
		("docs/source-sentry.lock", &lockfile(&[], &[])),
	]);
	assert!(tree.inventory.has_errors());
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(&[local("docs/a.md")], lockfile_in(""), nearest()),
	)
	.unwrap();
	assert!(!planned.summary.moved[0].created);
	// The root's lockfile is left empty, so it is deleted.
	assert_eq!(planned.plan.deletes.len(), 1);
	assert_eq!(planned.plan.deletes[0].path, path("source-sentry.lock"));
	tree.apply(&planned.plan).assert_clean();
}

/// The tombstones of a document tracked on-file join its entry when it moves
/// to a lockfile, wherever they were left, also in the lockfile of an outer
/// project. A move to on-file leaves them in the lockfile that holds them,
/// since the declaration cannot.
#[test]
fn tombstones_follow_an_on_file_document_into_a_lockfile() {
	let tombstone =
		format!(r#"{{"retired": {REVIEW}, "seal": {}}}"#, seal_of("old\n"));
	let left = lockfile(&[], &[("app/docs/a.md", &tombstone)]);
	let declared = markdown("  sources: []\n");
	let document = local("app/docs/a.md");
	let move_to = |tree: &Tree, from: Placement, to: Target| {
		track_from(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(std::slice::from_ref(&document), from, to),
		)
	};

	for outer_project in [false, true] {
		let mut files = vec![
			(REPOSITORY, BASE),
			("app/docs/a.md", declared.as_str()),
			("app/docs/b.md", "# B\n"),
			("source-sentry.lock", &left),
		];
		let nested = lockfile(&[("docs/b.md", "{}")], &[]);
		files.push(("app/source-sentry.lock", &nested));
		if outer_project {
			files.push(("app/.source-sentry/source-sentry.yaml", BASE));
		}
		let mut tree = Tree::new(&files);
		if outer_project {
			tree.configs =
				ConfigSet::load_project(&tree.snapshot, &path("app")).unwrap();
			tree.inventory = tree.project("app");
		}
		assert!(tree.inventory.has_errors(), "{outer_project}");

		let planned = move_to(&tree, Placement::OnFile, nearest()).unwrap();

		assert_eq!(
			planned.summary.carried,
			[CarriedTombstone {
				document: document.clone(),
				from: path("source-sentry.lock"),
				to: path("app/source-sentry.lock"),
			}]
		);
		let after = tree.apply(&planned.plan);
		after.assert_clean();
		let inventory = after.project(if outer_project { "app" } else { "" });
		assert!(!inventory.has_errors(), "{:#?}", inventory.diagnostics);
		assert_eq!(inventory.tombstones.len(), 1);
		assert_eq!(
			inventory.tombstones[0].lockfile,
			path("app/source-sentry.lock")
		);
	}

	let entry =
		lockfile(&[("app/docs/a.md", "{}")], &[("app/docs/a.md", &tombstone)]);
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("app/docs/a.md", "---\ntitle: 'A'\n---\n# A\n"),
		("source-sentry.lock", &entry),
	]);
	let planned = move_to(&tree, lockfile_in(""), Target::OnFile).unwrap();
	assert_eq!(planned.summary.carried, []);
	let after = tree.apply(&planned.plan);
	after.assert_clean();
	assert_eq!(
		after.inventory.tombstones[0].lockfile,
		path("source-sentry.lock")
	);
}

/// A transfer between owners previews the defaults that change,
/// and keeps the entry's tombstone with it.
#[test]
fn between_owners_with_a_preview() {
	let tombstone = format!(r#"{{"retired": {REVIEW}}}"#);
	let entry = r#"{"sources": [{"path": "/src/a.rs"}]}"#;
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("src/a.rs", SOURCE),
		(
			".source-sentry/remotes/legal.yaml",
			"schedule:\n  grace: 14\n",
		),
		(
			".source-sentry/remotes/legal.lock",
			&lockfile(
				&[("abstract:video", entry)],
				&[("abstract:video", &tombstone)],
			),
		),
	]);
	let document = remote("abstract:video");
	let planned = track_from(
		&tree.snapshot,
		&tree.configs,
		&tree.inventory,
		&request(
			std::slice::from_ref(&document),
			Placement::Remote {
				project: crate::model::RepoPath::ROOT,
				owner: "legal".to_owned(),
			},
			Target::Remote {
				project: crate::model::RepoPath::ROOT,
				owner: "marketing".to_owned(),
			},
		),
	)
	.unwrap();
	let moved = &planned.summary.moved[0];
	assert_eq!(moved.settings.changed, [Setting::Grace]);
	assert_eq!(moved.settings.before.grace.value, 14);
	assert_eq!(moved.settings.after.grace.value, 0);
	assert_eq!(moved.settings.after.grace.origin, SettingOrigin::BuiltIn);
	assert_eq!(planned.summary.carried.len(), 1);
	// The entry and its tombstone both leave, so legal's lockfile is deleted
	// and its paired config stays.
	assert_eq!(planned.plan.deletes.len(), 1);
	assert_eq!(
		planned.plan.deletes[0].path,
		path(".source-sentry/remotes/legal.lock")
	);

	let after = tree.apply(&planned.plan);
	after.assert_clean();
	let claim = after.claim(&document);
	assert_eq!(
		claim.mode,
		Mode::RemoteLockfile {
			owner: "marketing".to_owned(),
		}
	);
	assert_eq!(after.inventory.tombstones.len(), 1);
	assert_eq!(
		after.inventory.tombstones[0].lockfile,
		path(".source-sentry/remotes/marketing.lock")
	);
}

/// A move to an owner in another project leaves one claim in the
/// repository, so neither project reports a double claim. A document that
/// two projects already track is refused, as any other double claim is.
#[test]
fn between_projects_one_claim_remains() {
	let files = [
		(REPOSITORY, BASE),
		("app/.source-sentry/source-sentry.yaml", BASE),
		(
			".source-sentry/remotes/legal.lock",
			&lockfile(&[("abstract:video", "{}")], &[]),
		),
	];
	let tree = Tree::new(&files);
	let document = remote("abstract:video");
	let from = Placement::Remote {
		project: crate::model::RepoPath::ROOT,
		owner: "legal".to_owned(),
	};
	let to = Target::Remote {
		project: path("app"),
		owner: "team".to_owned(),
	};
	let move_it = |tree: &Tree| {
		track_from(
			&tree.snapshot,
			&tree.configs,
			&tree.inventory,
			&request(std::slice::from_ref(&document), from.clone(), to.clone()),
		)
	};
	let after = tree.apply(&move_it(&tree).unwrap().plan);
	after.assert_clean();
	assert_eq!(after.inventory.claims_of(&document).count(), 0);
	let app = after.project("app");
	assert!(!app.has_errors(), "{:#?}", app.diagnostics);
	assert_eq!(app.claims_of(&document).count(), 1);

	let mut doubled = files.to_vec();
	let entry = lockfile(&[("abstract:video", "{}")], &[]);
	doubled.push(("app/.source-sentry/remotes/sales.lock", &entry));
	let tree = Tree::new(&doubled);
	let error = move_it(&tree).unwrap_err();
	let MutateError::DocumentHasErrors { diagnostics, .. } = &error else {
		panic!("expected a refusal of a double claim, got {error:?}");
	};
	assert!(
		diagnostics
			.iter()
			.all(|diagnostic| diagnostic.kind == DiagnosticKind::DoubleClaim),
		"{diagnostics:#?}"
	);
}

#[test]
fn refusals() {
	let entry = format!(r#"{{"seal": {}}}"#, seal_of("# A\n"));
	let tree = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/a.md", "# A\n"),
		(
			"docs/source-sentry.lock",
			&lockfile(&[("a.md", &entry)], &[]),
		),
	]);
	let attempt = |request: &TrackFromRequest| {
		track_from(&tree.snapshot, &tree.configs, &tree.inventory, request)
			.unwrap_err()
	};
	let document = local("docs/a.md");

	// Records are lockfile-only.
	let error = attempt(&request(
		std::slice::from_ref(&document),
		lockfile_in("docs"),
		Target::OnFile,
	));
	assert!(
		matches!(error, MutateError::RecordToOnFile { .. }),
		"{error:?}"
	);

	let error = attempt(&request(
		std::slice::from_ref(&document),
		Placement::OnFile,
		nearest(),
	));
	assert!(
		matches!(error, MutateError::WrongOrigin { .. }),
		"{error:?}"
	);

	let error = attempt(&request(
		std::slice::from_ref(&document),
		lockfile_in("docs"),
		nearest(),
	));
	assert!(
		matches!(error, MutateError::SamePlacement { .. }),
		"{error:?}"
	);

	let error = attempt(&request(&[], lockfile_in("docs"), nearest()));
	assert!(matches!(error, MutateError::NothingToMove), "{error:?}");

	let error = attempt(&request(
		&[document.clone(), document],
		lockfile_in("docs"),
		nearest(),
	));
	assert!(
		matches!(error, MutateError::RepeatedDocument { .. }),
		"{error:?}"
	);
}

/// An unreadable lockfile may list the moved document, or other entries that
/// a new nested lockfile would take over, so neither move is planned.
#[test]
fn an_unreadable_nearest_lockfile_refuses_a_move() {
	let refused = |tree: &Tree, request: &TrackFromRequest, broken: &str| {
		let error =
			track_from(&tree.snapshot, &tree.configs, &tree.inventory, request)
				.unwrap_err();
		assert!(
			matches!(
				&error,
				MutateError::InvalidLockfile { path: found, .. }
					if *found == path(broken)
			),
			"{error:?}"
		);
	};
	let broken = "{\n<<<<<<< HEAD\n";
	let document = [local("docs/guide.md")];

	let split = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/guide.md", &markdown("  sources: []\n")),
		("source-sentry.lock", broken),
	]);
	let to = Target::Lockfile {
		directory: Some(path("docs")),
	};
	refused(
		&split,
		&request(&document, Placement::OnFile, to),
		"source-sentry.lock",
	);

	let outer = Tree::new(&[
		(REPOSITORY, BASE),
		("docs/guide.md", "# Guide\n"),
		(
			"source-sentry.lock",
			&lockfile(&[("docs/guide.md", "{}")], &[]),
		),
		("docs/source-sentry.lock", broken),
	]);
	refused(
		&outer,
		&request(&document, lockfile_in(""), Target::OnFile),
		"docs/source-sentry.lock",
	);
}
