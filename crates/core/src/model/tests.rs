//! Tests of the model: paths, object IDs, identities, and the approved
//! formats in `structure/`.

use serde::Deserialize;

use super::*;

fn path(value: &str) -> RepoPath {
	RepoPath::new(value).unwrap()
}

#[test]
fn paths_normalize_lexically() {
	assert_eq!(path("a/./b/../c").as_str(), "a/c");
	assert_eq!(path("a//b/").as_str(), "a/b");
	assert!(path("").is_root());
	assert!(path(".").is_root());
	assert!(path("a/..").is_root());
}

#[test]
fn paths_reject_unportable_spellings() {
	assert!(matches!(
		RepoPath::new("a\\b"),
		Err(PathError::Backslash(_))
	));
	assert!(matches!(
		RepoPath::new("/etc/passwd"),
		Err(PathError::FilesystemAbsolute(_))
	));
	assert!(matches!(
		RepoPath::new("C:/repo"),
		Err(PathError::FilesystemAbsolute(_))
	));
	assert!(matches!(
		RepoPath::new("a/../.."),
		Err(PathError::EscapesRepository(_))
	));
	assert!(matches!(
		RepoPath::new("a\nb"),
		Err(PathError::ControlCharacter(_))
	));
}

#[test]
fn ancestry_compares_components_not_text() {
	assert!(path("docs/a.md").starts_with(&path("docs")));
	assert!(!path("docs-old/a.md").starts_with(&path("docs")));
	assert!(path("docs").starts_with(&RepoPath::ROOT));
	assert_eq!(
		path("docs/a/b.md").strip_prefix(&path("docs")),
		Some("a/b.md")
	);
	assert_eq!(path("docs").strip_prefix(&path("docs")), Some(""));
	assert_eq!(path("docs-old").strip_prefix(&path("docs")), None);
	assert_eq!(path("a/b.md").parent(), Some(path("a")));
	assert_eq!(path("b.md").parent(), Some(RepoPath::ROOT));
	assert_eq!(RepoPath::ROOT.parent(), None);
	assert_eq!(path("a/b.md").file_name(), Some("b.md"));
}

#[test]
fn lockfiles_are_recognised_by_whole_components() {
	for lockfile in [
		"source-sentry.lock",
		"docs/source-sentry.lock",
		".source-sentry/remotes/a.lock",
		"sub/.source-sentry/remotes/a.lock",
	] {
		assert!(path(lockfile).is_lockfile(), "{lockfile}");
	}
	for ordinary in [
		"archive/not.source-sentry/remotes/data.lock",
		"x.source-sentry/remotes/a.lock",
		".source-sentry/my-remotes/a.lock",
		".source-sentry/remotes/deeper/a.lock",
		".source-sentry/remotes/a.yaml",
		"remotes/a.lock",
	] {
		assert!(!path(ordinary).is_lockfile(), "{ordinary}");
	}
}

#[test]
fn source_paths_resolve_against_the_document_or_the_root() {
	let document = path("docs/guides/onboarding.md");
	assert_eq!(
		resolve_source(&document, "/src/lib.rs").unwrap(),
		path("src/lib.rs")
	);
	assert_eq!(
		resolve_source(&document, "flow.svg").unwrap(),
		path("docs/guides/flow.svg")
	);
	assert_eq!(
		resolve_source(&document, "./flow.svg").unwrap(),
		path("docs/guides/flow.svg")
	);
	assert_eq!(
		resolve_source(&document, "../../README.md").unwrap(),
		path("README.md")
	);
	assert!(matches!(
		resolve_source(&document, "../../../outside"),
		Err(PathError::EscapesRepository(_))
	));
	assert!(matches!(
		resolve_source(&document, "//server/share"),
		Err(PathError::FilesystemAbsolute(_))
	));
	assert!(matches!(
		resolve_source(&document, ""),
		Err(PathError::Empty)
	));
}

#[test]
fn remote_sources_must_be_rooted() {
	assert_eq!(resolve_rooted("/src/lib.rs").unwrap(), path("src/lib.rs"));
	assert!(matches!(
		resolve_rooted("src/lib.rs"),
		Err(PathError::NotRooted(_))
	));
}

#[test]
fn object_ids_carry_their_algorithm() {
	let sha1: ObjectId = "sha1:1234567890ABCDEF1234567890abcdef12345678"
		.parse()
		.unwrap();
	assert_eq!(sha1.algorithm(), HashAlgorithm::Sha1);
	assert_eq!(
		sha1.to_string(),
		"sha1:1234567890abcdef1234567890abcdef12345678"
	);
	let sha256 = format!("sha256:{}", "a".repeat(64));
	assert_eq!(
		sha256.parse::<ObjectId>().unwrap().algorithm(),
		HashAlgorithm::Sha256
	);
	assert!(matches!(
		"1234".parse::<ObjectId>(),
		Err(OidError::MissingAlgorithm(_))
	));
	assert!(matches!(
		"md5:1234".parse::<ObjectId>(),
		Err(OidError::UnknownAlgorithm(_))
	));
	assert!(matches!(
		"sha1:1234".parse::<ObjectId>(),
		Err(OidError::BadHex { expected: 40, .. })
	));
}

#[test]
fn remote_identities_keep_their_namespaces_apart() {
	let drive: RemoteIdentity = "google-drive:1a2B3c".parse().unwrap();
	let named: RemoteIdentity = "abstract:1a2B3c".parse().unwrap();
	assert_ne!(drive, named);
	assert_eq!(drive.to_string(), "google-drive:1a2B3c");
	assert!(matches!(
		"youtube:abc".parse::<RemoteIdentity>(),
		Err(IdentityError::UnknownKind(_))
	));
	assert!(matches!(
		"abstract:has space".parse::<RemoteIdentity>(),
		Err(IdentityError::BadId(_))
	));
	assert!(matches!(
		"abstract".parse::<RemoteIdentity>(),
		Err(IdentityError::MissingKind(_))
	));
}

#[test]
fn class_names_are_kebab_case() {
	assert!(ClassName::new("internal-docs").is_ok());
	assert!(ClassName::new("Privacy").is_err());
	assert!(ClassName::new("a--b").is_err());
	assert!(ClassName::new("").is_err());
}

#[test]
fn outcomes_order_by_severity() {
	assert!(Outcome::Pass < Outcome::Notice);
	assert!(Outcome::Notice < Outcome::Warn);
	assert!(Outcome::Warn < Outcome::Fail);
}

/// The approved lockfile examples must round-trip byte for byte through the
/// model, which is what makes lockfiles deterministic.
#[test]
fn lockfile_examples_round_trip() {
	for example in [
		include_str!("../../../../structure/lockfile.example.json"),
		include_str!("../../../../structure/remote-lockfile.example.json"),
	] {
		let example = example.replace("\r\n", "\n");
		let lockfile: Lockfile = serde_json::from_str(&example).unwrap();
		let written = serde_json::to_string_pretty(&lockfile).unwrap() + "\n";
		assert_eq!(written, example);
	}
}

/// The approved on-file example must parse under the strict YAML options.
#[test]
fn frontmatter_example_parses() {
	#[derive(Deserialize)]
	struct Frontmatter {
		#[serde(rename = "source-sentry")]
		declaration: Declaration,
	}

	let options = serde_saphyr::options! {
		strict_booleans: true,
		reject_unsupported_tags: true,
	};
	let example = include_str!("../../../../structure/example.yaml");
	let parsed: Frontmatter =
		serde_saphyr::from_str_with_options(example, options).unwrap();
	let declaration = parsed.declaration;
	assert_eq!(declaration.sources.len(), 3);
	assert_eq!(
		declaration.reviewed.unwrap().by.as_deref(),
		Some("Ana Ribeiro (Legal)")
	);
	match &declaration.sources[2] {
		SourceDecl::Pattern(pattern) => {
			assert_eq!(pattern.pattern, "/db/migrations/*.sql");
			assert_eq!(pattern.members[0].reviewed.by, None);
		}
		SourceDecl::Path(_) => panic!("the third source is a pattern"),
	}
}

#[test]
fn dates_are_read_only_as_yyyy_mm_dd() {
	assert_eq!(
		parse_date("2026-12-01"),
		Some(jiff::civil::date(2026, 12, 1))
	);
	assert_eq!(parse_date("0001-01-01"), Some(jiff::civil::date(1, 1, 1)));
	for text in [
		"2026-12-01T10:00:00",
		"2026-12-01T10:00:00+01:00[Europe/Madrid]",
		"20261201",
		"2026-1-8",
		"+2026-12-01",
		"-000001-01-01",
		"2026-02-30",
		" 2026-12-01",
		"2026-12-01 ",
	] {
		assert_eq!(parse_date(text), None, "{text}");
	}
}

#[test]
fn a_cadence_start_is_read_only_as_yyyy_mm_dd() {
	let cadence = |dtstart: &str| {
		serde_json::from_value::<Cadence>(serde_json::json!({
			"dtstart": dtstart,
			"rrule": "FREQ=DAILY",
		}))
	};
	assert_eq!(
		cadence("2026-12-01").unwrap().dtstart,
		jiff::civil::date(2026, 12, 1)
	);
	let error = cadence("2026-12-01T10:00:00").unwrap_err();
	assert!(
		error
			.to_string()
			.contains("`2026-12-01T10:00:00` is not a date written YYYY-MM-DD"),
		"{error}"
	);
}

#[test]
fn a_spelling_that_breaks_several_rules_reports_the_first() {
	assert_eq!(forbidden("C:\\a\tb"), Some(Forbidden::ControlCharacter));
	assert_eq!(forbidden("C:\\ab"), Some(Forbidden::Backslash));
	assert_eq!(forbidden("C:/ab"), Some(Forbidden::FilesystemAbsolute));
	assert_eq!(forbidden("//server/share"), None);
	assert_eq!(forbidden("a/b"), None);
}

#[test]
fn segments_leave_out_empty_and_current_components() {
	assert_eq!(
		segments("/a/./b//../c/").collect::<Vec<_>>(),
		[
			Segment::Name("a"),
			Segment::Name("b"),
			Segment::Parent,
			Segment::Name("c"),
		]
	);
	assert_eq!(segments("").count(), 0);
	assert_eq!(segments("./.").count(), 0);
}

#[test]
fn glob_syntax_is_found_anywhere_in_the_text() {
	for text in ["*.md", "a?", "[ab]", "x]", "{a,b}", "y}"] {
		assert!(has_glob(text), "{text}");
	}
	assert!(!has_glob("plain/name.md"));
}

#[test]
fn a_path_source_writes_its_attestation_as_two_keys() {
	let oid: ObjectId = "sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709"
		.parse()
		.unwrap();
	let attested = PathSource {
		path: "a.rs".to_owned(),
		attestation: Some(Attestation {
			oid,
			reviewed: Review::new("2026-11-07T00:00:00Z".parse().unwrap(), None),
		}),
	};
	let unattested = PathSource {
		path: "b.rs".to_owned(),
		attestation: None,
	};

	let attested_json = r#"{"oid":"sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709","path":"a.rs","reviewed":{"at":"2026-11-07T00:00:00Z","by":null}}"#;
	let unattested_json = r#"{"path":"b.rs"}"#;
	assert_eq!(serde_json::to_string(&attested).unwrap(), attested_json);
	assert_eq!(serde_json::to_string(&unattested).unwrap(), unattested_json);

	assert_eq!(
		serde_json::from_str::<PathSource>(attested_json).unwrap(),
		attested
	);
	assert_eq!(
		serde_json::from_str::<PathSource>(unattested_json).unwrap(),
		unattested
	);
}

#[test]
fn a_path_source_with_half_an_attestation_is_refused() {
	let error = serde_json::from_str::<PathSource>(
		r#"{"path":"a.rs","reviewed":{"at":"2026-11-07T00:00:00Z","by":null}}"#,
	)
	.unwrap_err();
	assert_eq!(
		error.to_string(),
		"a path source has `reviewed` but no `oid`; an attested source carries \
		 both, and an unattested one neither"
	);
	assert_eq!(
		PathSource::from_written(
			"a.rs".to_owned(),
			Some(
				"sha1:da39a3ee5e6b4b0d3255bfef95601890afd80709"
					.parse()
					.unwrap()
			),
			None,
		),
		Err(UnpairedAttestation {
			present: "oid",
			missing: "reviewed",
		})
	);
}

#[test]
fn positions_print_compactly_or_in_words() {
	let position = Position { line: 3, column: 7 };
	assert_eq!(position.compact(), "3:7");
	assert_eq!(position.in_words(), "line 3, column 7");
}

#[test]
fn owner_names_are_portable_file_names() {
	for owner in ["legal", "Legal-Team_2.0", "a.b", "7"] {
		assert!(is_owner_name(owner), "{owner}");
	}
	for owner in [
		"",
		"legal team",
		"über",
		".hidden",
		"team@other",
		"a/b",
		"a\\b",
	] {
		assert!(!is_owner_name(owner), "{owner}");
	}
}

/// Git for Windows refuses a path whose name Windows reserves for a device,
/// alone or before a `.`, so such an owner could not be checked out there.
#[test]
fn owner_names_are_not_windows_device_names() {
	for owner in [
		"con", "CON", "Prn", "aux", "NUL", "com1", "COM9", "lpt1", "Lpt9", "con.a",
		"nul.lock", "aux.",
	] {
		assert!(!is_owner_name(owner), "{owner}");
	}

	for owner in [
		"com0",
		"lpt0",
		"com10",
		"lpt",
		"conx",
		"con-a",
		"con_a",
		"a.con",
		"legal.nul",
	] {
		assert!(is_owner_name(owner), "{owner}");
	}
}
