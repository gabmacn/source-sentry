//! Canonical oids of the working tree.

use std::{fmt::Write as _, fs, path::Path};

use sha2::{Digest as _, Sha256};
use source_sentry_core::ports::{
	BackendErrorKind, Canonical, History as _, ObjectId, Refusal, Snapshot as _,
};

use crate::support::{TestRepo, object_id, path};

/// The canonical oid of one working-tree path.
fn canonical(repo: &TestRepo, file: &str) -> Canonical {
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().expect("snapshot");
	let mut oids = snapshot
		.canonical_oids(&[path(file)])
		.expect("canonical oids");
	oids.pop().expect("one oid")
}

/// The canonical pointer of Git LFS content.
fn lfs_pointer(content: &[u8]) -> String {
	let digest = Sha256::digest(content);
	let hex = digest.iter().fold(String::new(), |mut hex, byte| {
		write!(hex, "{byte:02x}").unwrap();
		hex
	});
	format!(
		"version https://git-lfs.github.com/spec/v1\noid sha256:{hex}\nsize {}\n",
		content.len()
	)
}

#[test]
fn crlf_working_copy_matches_the_committed_blob() {
	let repo = TestRepo::init();
	repo.git(&["config", "core.autocrlf", "true"]);
	repo.write(".gitattributes", "* text=auto\n");
	repo.write("doc.md", "line one\nline two\n");
	repo.commit_all("add doc");
	repo.write("doc.md", "line one\r\nline two\r\n");

	let committed = repo.blob_at("HEAD", "doc.md");
	assert_eq!(canonical(&repo, "doc.md"), Canonical::Oid(committed));
	// `read` still returns the working-tree bytes.
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		snapshot.read(&path("doc.md")).unwrap(),
		b"line one\r\nline two\r\n"
	);
}

#[test]
fn read_canonical_undoes_the_crlf_conversion_of_an_edited_file() {
	let repo = TestRepo::init();
	repo.git(&["config", "core.autocrlf", "true"]);
	repo.write(".gitattributes", "* text=auto\nraw.bin -text\n");
	repo.write("doc.md", "line one\nline two\n");
	repo.write("raw.bin", "a\r\nb\r\n");
	repo.commit_all("add files");
	repo.write("doc.md", "line one\r\nline two\r\nline three\r\n");

	let Canonical::Oid(current) = canonical(&repo, "doc.md") else {
		panic!("doc.md has a canonical oid");
	};
	let Canonical::Oid(raw) = canonical(&repo, "raw.bin") else {
		panic!("raw.bin has a canonical oid");
	};
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		snapshot.read_canonical(&path("doc.md"), &current).unwrap(),
		Some(b"line one\nline two\nline three\n".to_vec())
	);
	// A CRLF that the canonical blob itself holds is kept.
	assert_eq!(
		snapshot.read_canonical(&path("raw.bin"), &raw).unwrap(),
		Some(b"a\r\nb\r\n".to_vec())
	);
}

#[test]
fn read_canonical_never_shows_bytes_of_another_encoding() {
	let repo = TestRepo::init();
	repo.write(".gitattributes", "*.txt working-tree-encoding=UTF-16LE\n");
	let utf16 = |text: &str| -> Vec<u8> {
		text.encode_utf16().flat_map(u16::to_le_bytes).collect()
	};
	repo.write("doc.txt", utf16("one\n"));
	repo.commit_all("add doc");
	repo.write("doc.txt", utf16("one\ntwo\n"));

	let Canonical::Oid(current) = canonical(&repo, "doc.txt") else {
		panic!("doc.txt has a canonical oid");
	};
	let read = |repo: &TestRepo| {
		let repository = repo.open();
		let snapshot = repository.working_tree_snapshot().unwrap();
		snapshot.read_canonical(&path("doc.txt"), &current).unwrap()
	};
	// Unstaged, git's canonical form is not in the object database.
	assert_eq!(read(&repo), None);
	// Staged, it is, in UTF-8.
	repo.git(&["add", "doc.txt"]);
	assert_eq!(read(&repo), Some(b"one\ntwo\n".to_vec()));
}

#[test]
fn a_modified_file_gets_a_different_oid() {
	let repo = TestRepo::init();
	repo.write("src/lib.rs", "fn one() {}\n");
	repo.commit_all("add source");
	repo.write("src/lib.rs", "fn two() {}\n");

	let current = canonical(&repo, "src/lib.rs");
	assert_ne!(current, Canonical::Oid(repo.blob_at("HEAD", "src/lib.rs")));
	assert_eq!(current, Canonical::Oid(repo.hash(b"fn two() {}\n")));
}

#[test]
fn lfs_content_and_its_pointer_agree_without_running_lfs() {
	let repo = TestRepo::init();
	let content =
		b"\x00\x01 a binary asset that Git LFS would store\n".repeat(64);
	let pointer = lfs_pointer(&content);
	repo.write(
		".gitattributes",
		"*.bin filter=lfs diff=lfs merge=lfs -text\n",
	);
	repo.write("hydrated.bin", &content);
	repo.write("pointer.bin", &pointer);
	repo.write("empty.bin", "");
	// Setup runs without an LFS driver, so git commits these bytes as they
	// are: the pointer is what a real LFS commit would contain.
	repo.commit_all("add assets");

	let pointer_blob = Canonical::Oid(repo.blob_at("HEAD", "pointer.bin"));
	assert_eq!(canonical(&repo, "pointer.bin"), pointer_blob);
	assert_eq!(canonical(&repo, "hydrated.bin"), pointer_blob);
	assert_eq!(
		canonical(&repo, "empty.bin"),
		Canonical::Oid(repo.hash(b""))
	);
	// The LFS clean filter never ran, so nothing was written for it.
	assert!(!repo.path().join(".git").join("lfs").exists());
}

#[test]
fn lfs_pointers_with_extensions_are_rejected() {
	let repo = TestRepo::init();
	let hex = "4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393";
	repo.write(".gitattributes", "*.bin filter=lfs -text\n");
	repo.write(
		"extended.bin",
		format!(
			"version https://git-lfs.github.com/spec/v1\next-0-foo sha256:{hex}\noid sha256:{hex}\nsize 12345\n"
		),
	);
	repo.commit_all("add pointer with extension");

	assert_eq!(
		canonical(&repo, "extended.bin"),
		Canonical::Refused(Refusal::UnsupportedLfsExtension)
	);
}

#[test]
fn other_filters_are_reported_with_their_origin() {
	let repo = TestRepo::init();
	repo.write(".gitattributes", "# filters\n*.dat filter=other\n");
	repo.write("sub/.gitattributes", "special.dat filter=custom\n");
	repo.write("data.dat", "payload\n");
	repo.write("sub/special.dat", "payload\n");
	repo.write("sub/plain.dat", "payload\n");
	repo.write("local.cfg", "payload\n");
	repo.write(".git/info/attributes", "*.cfg filter=local\n");
	repo.commit_all("add filtered files");

	assert_eq!(
		canonical(&repo, "data.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "other".to_owned(),
			attribute_origin: ".gitattributes:2".to_owned(),
		})
	);
	assert_eq!(
		canonical(&repo, "sub/special.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "custom".to_owned(),
			attribute_origin: "sub/.gitattributes:1".to_owned(),
		})
	);
	assert_eq!(
		canonical(&repo, "sub/plain.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "other".to_owned(),
			attribute_origin: ".gitattributes:2".to_owned(),
		})
	);
	assert_eq!(
		canonical(&repo, "local.cfg"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "local".to_owned(),
			attribute_origin: ".git/info/attributes:1".to_owned(),
		})
	);
}

#[test]
fn batches_keep_the_order_of_the_request() {
	let repo = TestRepo::init();
	repo.write(".gitattributes", "*.dat filter=other\n");
	repo.write("a.txt", "a\n");
	repo.write("b.dat", "b\n");
	repo.write("c.txt", "c\n");
	repo.commit_all("add files");

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	let oids = snapshot
		.canonical_oids(&[
			path("c.txt"),
			path("b.dat"),
			path("a.txt"),
			path("c.txt"),
		])
		.unwrap();
	assert_eq!(oids[0], Canonical::Oid(repo.blob_at("HEAD", "c.txt")));
	assert!(matches!(
		oids[1],
		Canonical::Refused(Refusal::UnsupportedFilter { .. })
	));
	assert_eq!(oids[2], Canonical::Oid(repo.blob_at("HEAD", "a.txt")));
	assert_eq!(oids[3], oids[0]);
}

#[test]
fn symbolic_links_hash_their_target() {
	let repo = TestRepo::init();
	// Links are checked out as plain files holding the target, which works
	// on every platform; git still records them as links (mode 120000).
	repo.git(&["config", "core.symlinks", "false"]);
	repo.write(
		"target.txt",
		"content
",
	);
	repo.write("link", "target.txt");
	let link_blob = repo.git(&["hash-object", "-w", "link"]);
	repo.git(&["add", "target.txt"]);
	repo.git(&[
		"update-index",
		"--add",
		"--cacheinfo",
		&format!("120000,{link_blob},link"),
	]);
	repo.git(&["commit", "--quiet", "--message", "add link"]);
	std::fs::remove_file(repo.path().join("link")).unwrap();
	repo.git(&["checkout", "--", "link"]);
	let link_blob = object_id(&link_blob);

	assert_eq!(canonical(&repo, "link"), Canonical::Oid(link_blob.clone()));
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(snapshot.read(&path("link")).unwrap(), b"target.txt");
	let head = repository.head().unwrap().unwrap();
	assert_eq!(
		repository.blobs_at(&head, &[path("link")]).unwrap(),
		[Some(link_blob)]
	);
}

#[test]
fn paths_outside_the_snapshot_are_errors() {
	let repo = TestRepo::init();
	repo.write("tracked.txt", "tracked\n");
	repo.commit_all("add tracked");
	repo.write("untracked.txt", "untracked\n");

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	let error = snapshot
		.canonical_oids(&[path("untracked.txt")])
		.unwrap_err();
	assert_eq!(error.kind, BackendErrorKind::Io);
	assert!(snapshot.read(&path("untracked.txt")).is_err());
}

#[test]
fn assume_unchanged_does_not_hide_a_change() {
	let repo = TestRepo::init();
	repo.write("config.yaml", "before\n");
	repo.commit_all("add config");
	repo.git(&["update-index", "--assume-unchanged", "config.yaml"]);
	repo.write("config.yaml", "after\n");

	assert_eq!(
		canonical(&repo, "config.yaml"),
		Canonical::Oid(repo.hash(b"after\n"))
	);
}

#[test]
fn an_attribute_change_is_not_hidden_by_the_index() {
	let repo = TestRepo::init();
	repo.write("notes.txt", "one\r\ntwo\r\n");
	repo.commit_all("add notes with CRLF");
	let indexed = repo.blob_at(":0", "notes.txt");
	repo.write(".gitattributes", "*.txt text\n");

	// Under the new attribute git would store LF line endings, so the index
	// oid, computed under the old rules, is no longer canonical.
	let current = canonical(&repo, "notes.txt");
	assert_ne!(current, Canonical::Oid(indexed));
	assert_eq!(current, Canonical::Oid(repo.hash(b"one\ntwo\n")));
}

/// The experiment that revealed the disagreement: a file committed with CRLF
/// line endings before `text=auto` was added.
#[test]
fn crlf_kept_from_the_index_is_reported() {
	let repo = TestRepo::init();
	repo.write("f.txt", "a\r\nb\r\n");
	repo.commit_all("commit CRLF without attributes");
	repo.write(".gitattributes", "* text=auto\n");
	repo.write("f.txt", "a\r\nb\r\nc\r\n");

	assert_eq!(
		canonical(&repo, "f.txt"),
		Canonical::Refused(Refusal::CrlfInIndex)
	);
	// The disagreement it reports: `git hash-object` converts the line
	// endings, while `git add` keeps the CRLF the index already holds.
	assert_eq!(
		repo.git(&["hash-object", "f.txt"]),
		"de980441c3ab03a8c07dda1ad27b8a11f39deb1e"
	);
	repo.git(&["add", "f.txt"]);
	assert_eq!(
		repo.git(&["rev-parse", ":f.txt"]),
		"b5eff5721aa4f9468960ecd78cd2764deab97b55"
	);
}

#[test]
fn crlf_kept_under_core_autocrlf_is_reported() {
	let repo = TestRepo::init();
	repo.write("f.txt", "a\r\nb\r\n");
	repo.commit_all("commit CRLF without attributes");
	repo.git(&["config", "core.autocrlf", "input"]);

	assert_eq!(
		canonical(&repo, "f.txt"),
		Canonical::Refused(Refusal::CrlfInIndex)
	);
}

#[test]
fn reserved_literal_line_ending_attributes_do_not_override_autocrlf() {
	let repo = TestRepo::init();
	for path in ["set.txt", "unset.txt", "legacy.txt"] {
		repo.write(path, "old\r\n");
	}
	repo.commit_all("commit CRLF without attributes");
	repo.git(&["config", "core.autocrlf", "input"]);
	repo.write(
		".gitattributes",
		"set.txt text=set\nunset.txt text=unset\nlegacy.txt crlf=set\n",
	);

	for path in ["set.txt", "unset.txt", "legacy.txt"] {
		assert_eq!(
			canonical(&repo, path),
			Canonical::Refused(Refusal::CrlfInIndex)
		);
		assert_eq!(repo.added(path), repo.hash(b"old\r\n"));
	}
}

#[test]
fn crlf_in_the_index_alone_is_not_reported() {
	let repo = TestRepo::init();
	repo.write("explicit.txt", "a\r\nb\r\n");
	repo.write("fixed.txt", "a\r\nb\r\n");
	repo.write("plain.txt", "a\r\nb\r\n");
	repo.commit_all("commit CRLF without attributes");
	repo.write(".gitattributes", "explicit.txt text\nfixed.txt text=auto\n");
	// The working copy no longer has CRLF, so both commands store LF.
	repo.write("fixed.txt", "a\nb\n");

	// An explicit `text` converts in both commands.
	assert_eq!(
		canonical(&repo, "explicit.txt"),
		Canonical::Oid(repo.hash(b"a\nb\n"))
	);
	assert_eq!(
		canonical(&repo, "fixed.txt"),
		Canonical::Oid(repo.hash(b"a\nb\n"))
	);
	// Without attributes or `core.autocrlf`, nothing converts.
	assert_eq!(
		canonical(&repo, "plain.txt"),
		Canonical::Oid(repo.blob_at("HEAD", "plain.txt"))
	);
}

#[test]
fn encoded_files_are_judged_by_the_index() {
	let repo = TestRepo::init();
	repo.write("utf16.txt", "a\r\nb\r\n");
	repo.commit_all("commit CRLF without attributes");
	repo.write(
		".gitattributes",
		"utf16.txt text=auto working-tree-encoding=UTF-16LE\n",
	);
	let encoded: Vec<u8> = "a\r\nb\r\nc\r\n"
		.encode_utf16()
		.flat_map(u16::to_le_bytes)
		.collect();
	repo.write("utf16.txt", encoded);

	// `git ls-files --eol` sees UTF-16 as `-text`, yet `git add` would keep
	// the index's CRLF after decoding it.
	assert_eq!(
		canonical(&repo, "utf16.txt"),
		Canonical::Refused(Refusal::CrlfInIndex)
	);
}

#[test]
fn encoded_files_are_refused_only_when_git_would_change_the_decoded_endings() {
	let repo = TestRepo::init();
	let cases = [
		("lf.txt", "only LF\n"),
		("binary.txt", "NUL\0 and CRLF\r\n"),
	];
	for (path, _) in cases {
		repo.write(path, "old\r\n");
	}
	repo.commit_all("commit CRLF without attributes");
	repo.write(
		".gitattributes",
		"*.txt text=auto working-tree-encoding=UTF-16LE\n",
	);

	for (path, text) in cases {
		let encoded: Vec<_> =
			text.encode_utf16().flat_map(u16::to_le_bytes).collect();
		repo.write(path, encoded);
		let current = canonical(&repo, path);
		assert_eq!(current, Canonical::Oid(repo.added(path)));
	}
}

/// Commits `link` as a symbolic link to `target.txt`, checked out as a
/// placeholder under `core.symlinks=false`, and returns its blob.
fn placeholder_link(repo: &TestRepo) -> String {
	placeholder_link_to(repo, b"target.txt")
}

/// Commits `link` as a symbolic link whose target is `target`, checked out as
/// a placeholder under `core.symlinks=false`, and returns its blob.
fn placeholder_link_to(repo: &TestRepo, target: &[u8]) -> String {
	repo.git(&["config", "core.symlinks", "false"]);
	repo.write("target.txt", "content\n");
	repo.write("link", target);
	let link_blob = repo.git(&["hash-object", "-w", "--no-filters", "link"]);
	repo.git(&["add", "target.txt"]);
	repo.git(&[
		"update-index",
		"--add",
		"--cacheinfo",
		&format!("120000,{link_blob},link"),
	]);
	repo.git(&["commit", "--quiet", "--message", "add link"]);
	link_blob
}

/// Stages `file` with `git add` and returns the oid git stores, checking that
/// the entry is still a symbolic link.
fn added_link(repo: &TestRepo, file: &str) -> ObjectId {
	repo.git(&["add", "--", file]);
	let staged = repo.git(&["ls-files", "--stage", "--", file]);
	let fields: Vec<&str> = staged.split_whitespace().collect();
	assert_eq!(fields.first(), Some(&"120000"), "{staged}");
	object_id(fields[1])
}

/// A placeholder whose bytes are still its link's blob is clean to git, which
/// never converts it: its canonical oid is the index oid, whatever attributes
/// apply, and no filter refuses it.
#[test]
fn unedited_placeholders_keep_the_index_oid_under_any_attributes() {
	for format in ["sha1", "sha256"] {
		for attributes in [
			"",
			"* filter=lfs -text\n",
			"* filter=crypt\n",
			"* text eol=crlf\n",
		] {
			let repo = TestRepo::init_with_format(format);
			let link_blob = object_id(&placeholder_link(&repo));
			repo.write(".gitattributes", attributes);
			repo.commit_all("attributes");

			assert_eq!(
				canonical(&repo, "link"),
				Canonical::Oid(link_blob.clone()),
				"{format} {attributes:?}"
			);
			assert_eq!(added_link(&repo, "link"), link_blob);
		}
	}
}

/// An edited placeholder without attributes is stored by `git add` as its
/// bytes.
#[test]
fn an_edited_placeholder_without_attributes_hashes_its_bytes() {
	let repo = TestRepo::init();
	placeholder_link(&repo);
	repo.write("link", "new-target");

	let hashed = canonical(&repo, "link");
	let added = added_link(&repo, "link");
	assert_eq!(added, repo.hash(b"new-target"));
	assert_eq!(hashed, Canonical::Oid(added));
}

/// An edited placeholder is converted by `git add` as any file is: under
/// `text`, its CRLF line endings are stored as LF.
#[test]
fn an_edited_placeholder_hashes_with_the_text_conversion() {
	for format in ["sha1", "sha256"] {
		let repo = TestRepo::init_with_format(format);
		placeholder_link(&repo);
		repo.write(".gitattributes", "* text\n");
		repo.commit_all("attributes");
		repo.write("link", "line one\r\nline two\r\n");

		let hashed = canonical(&repo, "link");
		let added = added_link(&repo, "link");
		assert_eq!(added, repo.hash(b"line one\nline two\n"), "{format}");
		assert_eq!(hashed, Canonical::Oid(added), "{format}");
	}
}

/// `git add` runs a clean filter on an edited placeholder, so the placeholder
/// is refused exactly as a regular file under the same filter, and the
/// filter never runs.
#[test]
fn an_edited_placeholder_under_a_clean_filter_is_refused() {
	let repo = TestRepo::init();
	placeholder_link(&repo);
	repo.write(".gitattributes", "* filter=upper\n");
	repo.write("plain.txt", "plain\n");
	repo.commit_all("attributes");
	repo.git(&[
		"config",
		"filter.upper.clean",
		"touch filter-ran && tr a-z A-Z",
	]);
	repo.write("link", "edited-target");
	repo.write("plain.txt", "edited\n");

	let refused = Canonical::Refused(Refusal::UnsupportedFilter {
		filter: "upper".to_owned(),
		attribute_origin: ".gitattributes:1".to_owned(),
	});
	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	assert_eq!(
		snapshot
			.canonical_oids(&[path("link"), path("plain.txt")])
			.unwrap(),
		[refused.clone(), refused]
	);
	let ran = repo.path().join("filter-ran");
	assert!(!ran.exists());
	// Git itself runs the filter and stores the target upper-cased.
	assert_eq!(added_link(&repo, "link"), repo.hash(b"EDITED-TARGET"));
	assert!(ran.exists());
}

/// Under "auto" line-ending conversion, `git add` keeps the CRLF line endings
/// that a link's blob already holds, as it does for a regular file's. An
/// edited placeholder there hashes as its bytes, which git stores unchanged.
#[test]
fn an_edited_placeholder_keeps_crlf_its_link_blob_holds() {
	for (attributes, autocrlf) in [("* text=auto\n", "false"), ("", "true")] {
		let repo = TestRepo::init();
		placeholder_link_to(&repo, b"x\r\ny\r\n");
		repo.write(".gitattributes", attributes);
		repo.commit_all("attributes");
		repo.git(&["config", "core.autocrlf", autocrlf]);
		let contents = b"line one\r\nline two\r\n";
		repo.write("link", contents);

		let hashed = canonical(&repo, "link");
		let added = added_link(&repo, "link");
		assert_eq!(added, repo.hash(contents), "{autocrlf}");
		assert_eq!(hashed, Canonical::Oid(added), "{autocrlf}");
	}
}

/// Commits `link` as a placeholder whose link blob holds CRLF, then
/// `attributes` for it, and sets `core.autocrlf`.
fn crlf_placeholder_under(repo: &TestRepo, attributes: &str, autocrlf: &str) {
	placeholder_link_to(repo, b"x\r\ny\r\n");
	repo.write(".gitattributes", format!("link {attributes}\n"));
	repo.git(&["add", ".gitattributes"]);
	repo.git(&["commit", "--quiet", "--message", "attributes"]);
	repo.git(&["config", "core.autocrlf", autocrlf]);
}

/// Where `git add` keeps the CRLF a link's blob holds, it still applies
/// `working-tree-encoding` and `ident` to an edited placeholder, so the
/// placeholder hashes as git stores it after those conversions.
#[test]
fn an_edited_placeholder_keeping_crlf_takes_its_other_conversions() {
	let utf16: Vec<u8> = "new\r\ntarget\r\n"
		.encode_utf16()
		.flat_map(u16::to_le_bytes)
		.collect();
	let conversions: [(&str, &[u8], &[u8]); 2] = [
		(
			"working-tree-encoding=UTF-16LE",
			&utf16,
			b"new\r\ntarget\r\n",
		),
		(
			"ident",
			b"$Id: expanded-value $\r\nnew-target\r\n",
			b"$Id$\r\nnew-target\r\n",
		),
	];
	for (route, autocrlf) in [("text=auto ", "false"), ("", "true")] {
		for (attribute, contents, stored) in conversions {
			let repo = TestRepo::init();
			crlf_placeholder_under(&repo, &format!("{route}{attribute}"), autocrlf);
			repo.write("link", contents);

			let hashed = canonical(&repo, "link");
			let added = added_link(&repo, "link");
			let case = format!("{route}{attribute}, autocrlf={autocrlf}");
			assert_eq!(added, repo.hash(stored), "{case}");
			assert_eq!(hashed, Canonical::Oid(added), "{case}");
		}
	}
}

/// When git does not compare an edited placeholder with its index entry,
/// because it is marked `assume-unchanged`, the conversions `git add` would
/// apply cannot be computed. The check stops with an error that names the
/// file and the mark, rather than reporting CRLF in the index, whose advice
/// would normalise the link's blob.
#[test]
fn an_assume_unchanged_placeholder_git_must_convert_is_an_error() {
	let repo = TestRepo::init();
	crlf_placeholder_under(&repo, "text=auto ident", "false");
	repo.git(&["update-index", "--assume-unchanged", "link"]);
	repo.write("link", b"$Id: expanded-value $\r\nnew-target\r\n");

	let repository = repo.open();
	let snapshot = repository.working_tree_snapshot().unwrap();
	let error = snapshot.canonical_oids(&[path("link")]).unwrap_err();
	assert_eq!(error.kind, BackendErrorKind::Git);
	assert_eq!(
		error.source.to_string(),
		"`link` is an edited placeholder of a symbolic link that is marked \
		 assume-unchanged, so git does not compare it with the index, and \
		 what `git add` would store for it cannot be computed; clear the mark \
		 with `git update-index --no-assume-unchanged -- link` and check again"
	);
}

/// An edited placeholder that `git add` would convert back to its link's
/// blob shows no difference in `git diff`; its canonical oid is that blob.
#[test]
fn an_edited_placeholder_converting_to_its_link_blob_keeps_it() {
	let repo = TestRepo::init();
	let link_blob = placeholder_link_to(&repo, b"$Id$\r\nnew-target\r\n");
	repo.write(".gitattributes", "link text=auto ident\n");
	repo.git(&["add", ".gitattributes"]);
	repo.git(&["commit", "--quiet", "--message", "attributes"]);
	repo.write("link", b"$Id: expanded-value $\r\nnew-target\r\n");

	let hashed = canonical(&repo, "link");
	let added = added_link(&repo, "link");
	assert_eq!(added, object_id(&link_blob));
	assert_eq!(hashed, Canonical::Oid(added));
}

/// A regular file in place of a tracked link hashes as `git add` would store
/// it, with its usual conversions. Where the checkout holds real links, git
/// adds it as a regular file; under `core.symlinks=false` it is an edited
/// placeholder, which stays a link.
#[test]
fn a_regular_file_replacing_a_link_is_hashed_as_git_adds_it() {
	for (symlinks, mode) in [("true", "100644"), ("false", "120000")] {
		let repo = TestRepo::init();
		let link_blob = placeholder_link(&repo);
		repo.write(".gitattributes", "link text\n");
		repo.commit_all("attributes");
		repo.git(&["config", "core.symlinks", symlinks]);
		repo.write("link", b"line one\r\nline two\r\n");
		assert_eq!(
			repo.git(&["ls-files", "--stage", "--", "link"]),
			format!("120000 {link_blob} 0\tlink"),
			"{symlinks}"
		);

		let hashed = canonical(&repo, "link");
		repo.git(&["add", "--", "link"]);
		let staged = repo.git(&["ls-files", "--stage", "--", "link"]);
		let added = repo.blob_at("", "link");
		assert!(staged.starts_with(&format!("{mode} ")), "{staged}");
		assert_eq!(added, repo.hash(b"line one\nline two\n"), "{symlinks}");
		assert_eq!(hashed, Canonical::Oid(added), "{symlinks}");
	}
}

/// Commits attributes that normalise `source.txt`'s line endings, under
/// `core.symlinks=symlinks`, for a fixture that puts it in a conflict.
fn conflict_fixture(symlinks: &str) -> TestRepo {
	let repo = TestRepo::init();
	repo.git(&["config", "core.symlinks", symlinks]);
	repo.write(".gitattributes", "source.txt text\n");
	repo.commit_all("attributes");
	repo
}

/// A source in a merge conflict is classified by the file on disk, whatever
/// the kinds of its stages: a regular file in place of stages that are
/// links and regular files is hashed as `git add` stores it, with its
/// conversions, under either `core.symlinks`.
#[test]
fn a_conflicted_regular_file_beside_link_stages_is_hashed_as_git_adds_it() {
	let contents = b"same\r\nbytes\r\n";
	for symlinks in ["true", "false"] {
		for link_stages in [&[1_u8, 3][..], &[2]] {
			let repo = conflict_fixture(symlinks);
			let blob = repo.write_blob(contents);
			let other = repo.write_blob(b"other\r\n");
			let mode = |stage: u8| {
				if link_stages.contains(&stage) {
					"120000"
				} else {
					"100644"
				}
			};
			repo.conflict(
				"source.txt",
				&[
					(1, mode(1), &blob),
					(2, mode(2), &blob),
					(3, mode(3), &other),
				],
			);
			repo.write("source.txt", contents);

			let hashed = canonical(&repo, "source.txt");
			let added = repo.added("source.txt");
			let case = format!("core.symlinks={symlinks}, links {link_stages:?}");
			assert_eq!(added, repo.hash(b"same\nbytes\n"), "{case}");
			assert_eq!(hashed, Canonical::Oid(added), "{case}");
		}
	}
}

/// A regular file in place of a conflicted submodule is hashed as `git add`
/// stores it.
#[test]
fn a_conflicted_regular_file_beside_submodule_stages_is_hashed_as_git_adds_it()
{
	let repo = conflict_fixture("false");
	let commit = repo.git(&["rev-parse", "HEAD"]);
	let contents = b"same\r\nbytes\r\n";
	let blob = repo.write_blob(contents);
	repo.conflict(
		"source.txt",
		&[
			(1, "160000", &commit),
			(2, "100644", &blob),
			(3, "160000", &commit),
		],
	);
	repo.write("source.txt", contents);

	let hashed = canonical(&repo, "source.txt");
	let added = repo.added("source.txt");
	assert_eq!(added, repo.hash(b"same\nbytes\n"));
	assert_eq!(hashed, Canonical::Oid(added));
}

/// An ordinary content conflict is hashed as `git add` stores the file on
/// disk, conflict markers included.
#[test]
fn a_content_conflict_is_hashed_as_git_adds_it() {
	let repo = conflict_fixture("false");
	let base = repo.write_blob(b"base\r\n");
	let ours = repo.write_blob(b"ours\r\n");
	let theirs = repo.write_blob(b"theirs\r\n");
	repo.conflict(
		"source.txt",
		&[
			(1, "100644", &base),
			(2, "100644", &ours),
			(3, "100644", &theirs),
		],
	);
	let contents =
		b"<<<<<<< ours\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> theirs\r\n";
	repo.write("source.txt", contents);

	let hashed = canonical(&repo, "source.txt");
	let added = repo.added("source.txt");
	assert_eq!(
		added,
		repo.hash(b"<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n")
	);
	assert_eq!(hashed, Canonical::Oid(added));
}

/// Puts `source.txt` under `text=auto` in a merge conflict with `stages`,
/// each a stage number, a mode and its blob's contents, and writes a CRLF
/// file on disk. Returns the repository, the file's canonical value, and the
/// blob `git add` then stores.
fn auto_conflict(
	stages: &[(u8, &str, &[u8])],
) -> (TestRepo, Canonical, ObjectId) {
	let repo = TestRepo::init();
	repo.git(&["config", "core.symlinks", "false"]);
	repo.write(".gitattributes", "source.txt text=auto\n");
	repo.commit_all("attributes");
	let ids: Vec<String> = stages
		.iter()
		.map(|(_, _, contents)| repo.write_blob(contents))
		.collect();
	let entries: Vec<(u8, &str, &str)> = stages
		.iter()
		.zip(&ids)
		.map(|(&(stage, mode, _), id)| (stage, mode, id.as_str()))
		.collect();
	repo.conflict("source.txt", &entries);
	repo.write("source.txt", b"c\r\n");
	let hashed = canonical(&repo, "source.txt");
	let added = repo.added("source.txt");
	(repo, hashed, added)
}

/// Checks that `git add` converted the CRLF file of [`auto_conflict`], and
/// that its canonical value is the blob git stored.
fn assert_converted((repo, hashed, added): (TestRepo, Canonical, ObjectId)) {
	assert_eq!(added, repo.hash(b"c\n"));
	assert_eq!(hashed, Canonical::Oid(added));
}

/// Checks that `git add` kept the CRLF of the file of [`auto_conflict`],
/// which is then reported as CRLF held in the index.
fn assert_crlf_kept((repo, hashed, added): (TestRepo, Canonical, ObjectId)) {
	assert_eq!(added, repo.hash(b"c\r\n"));
	assert_eq!(hashed, Canonical::Refused(Refusal::CrlfInUnmergedIndex));
}

/// Under "auto" conversion, `git add` keeps the CRLF of a path in a merge
/// conflict only when stage 2 holds it: CRLF in the base alone is
/// converted.
#[test]
fn a_conflict_with_crlf_in_stage_1_only_is_converted() {
	assert_converted(auto_conflict(&[
		(1, "100644", b"a\r\n"),
		(2, "100644", b"a\n"),
		(3, "100644", b"b\n"),
	]));
}

/// Under "auto" conversion, `git add` keeps the CRLF that stage 2 of a path
/// in a merge conflict holds, so the file is reported as holding CRLF in the
/// index.
#[test]
fn a_conflict_with_crlf_in_stage_2_only_is_reported() {
	assert_crlf_kept(auto_conflict(&[
		(1, "100644", b"a\n"),
		(2, "100644", b"a\r\n"),
		(3, "100644", b"b\n"),
	]));
}

/// Stage 2 decides even when it is a link: `git add` keeps the CRLF its blob
/// holds.
#[test]
fn a_conflict_with_crlf_in_a_link_in_stage_2_is_reported() {
	assert_crlf_kept(auto_conflict(&[
		(1, "100644", b"a\n"),
		(2, "120000", b"a\r\n"),
		(3, "100644", b"b\n"),
	]));
}

/// Under "auto" conversion, CRLF in the other side of a merge conflict alone
/// is converted.
#[test]
fn a_conflict_with_crlf_in_stage_3_only_is_converted() {
	assert_converted(auto_conflict(&[
		(1, "100644", b"a\n"),
		(2, "100644", b"a\n"),
		(3, "100644", b"b\r\n"),
	]));
}

/// A merge conflict without a stage 2 keeps no CRLF from the index, even
/// when the other stages hold it.
#[test]
fn a_conflict_without_stage_2_is_converted() {
	assert_converted(auto_conflict(&[
		(1, "100644", b"a\r\n"),
		(3, "100644", b"b\r\n"),
	]));
}

/// Git reads a `.gitattributes` in a merge conflict that is missing from the
/// working tree from its stage 2, so the line that sets a refused filter is
/// found there.
#[test]
fn a_filter_set_in_stage_2_of_a_conflicted_attribute_file_is_located() {
	let repo = TestRepo::init();
	repo.write("f.dat", "payload\n");
	repo.commit_all("add a file");
	let [one, two, three] = [
		"f.dat filter=one\n",
		"f.dat filter=crypt\n",
		"f.dat filter=three\n",
	]
	.map(|line| repo.write_blob(line.as_bytes()));
	repo.conflict(
		".gitattributes",
		&[
			(1, "100644", &one),
			(2, "100644", &two),
			(3, "100644", &three),
		],
	);
	assert!(!repo.path().join(".gitattributes").exists());

	assert_eq!(
		canonical(&repo, "f.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "crypt".to_owned(),
			attribute_origin: ".gitattributes:1".to_owned(),
		})
	);
}

#[test]
fn hash_uses_nested_attributes_from_the_index_when_the_file_is_missing() {
	let repo = TestRepo::init();
	let paths = [
		"one/index/a.txt",
		"one/plain.txt",
		"one/conflict/b.txt",
		"one/disk/c.txt",
	];
	for path in paths {
		repo.write(path, b"$Id$\n");
	}
	repo.commit_all("commit LF sources");

	repo.write("one/.gitattributes", b"*.txt text eol=crlf\n");
	repo.git(&["config", "core.attributesFile", "globals"]);
	repo.write("globals", b"*.txt ident\n");
	let binary = repo.write_blob(b"*.txt -text\n");
	let text = repo.write_blob(b"*.txt text\n");
	repo.git(&[
		"update-index",
		"--add",
		"--cacheinfo",
		&format!("100644,{binary},one/index/.gitattributes"),
	]);
	repo.conflict(
		"one/conflict/.gitattributes",
		&[
			(1, "100644", &text),
			(2, "100644", &binary),
			(3, "100644", &text),
		],
	);
	repo.write("one/disk/.gitattributes", b"*.txt -text\n");
	for path in paths {
		repo.write(path, b"$Id: checkout $\r\n");
	}

	let index = repo.path().join(".git/index");
	let index_before = std::fs::read(&index).unwrap();
	let ids = {
		let opened = repo.open();
		let snapshot = opened.working_tree_snapshot().unwrap();
		snapshot.canonical_oids(&paths.map(path)).unwrap()
	};
	assert_eq!(std::fs::read(index).unwrap(), index_before);
	assert!(!repo.path().join("one/index/.gitattributes").exists());
	assert!(!repo.path().join("one/conflict/.gitattributes").exists());

	for (path, id) in paths.into_iter().zip(ids) {
		let expected = if path == "one/plain.txt" {
			b"$Id$\n".as_slice()
		} else {
			b"$Id$\r\n"
		};
		let added = repo.added(path);
		assert_eq!(added, repo.hash(expected));
		assert_eq!(id, Canonical::Oid(added), "{path}");
	}
}

#[test]
fn attribute_checkout_preserves_how_git_reads_a_blob() {
	let repo = TestRepo::init();
	let cases = [
		("bom", b"\xef\xbb\xbf*.txt -text filter=stop\n".as_slice()),
		("embedded-nul", b"*.txt text\0\n*.txt -text filter=stop\n"),
	];
	for (directory, _) in cases {
		repo.write(&format!("{directory}/file.txt"), b"old\n");
	}
	repo.commit_all("commit sources");
	repo.write(".gitattributes", b"*.txt text\n");
	repo.git(&["config", "filter.stop.clean", "exit 87"]);
	repo.git(&["config", "filter.stop.required", "true"]);

	for (directory, rules) in cases {
		let id = repo.write_blob(rules);
		repo.git(&[
			"update-index",
			"--add",
			"--cacheinfo",
			&format!("100644,{id},{directory}/.gitattributes"),
		]);
		let file = format!("{directory}/file.txt");
		repo.write(&file, b"edited\r\n");
		let current = canonical(&repo, &file);
		let staged = repo.added(&file);
		assert_eq!(staged, repo.hash(b"edited\n"));
		assert_eq!(current, Canonical::Oid(staged));
	}
}

/// When the attribute files nest macros deeper than they are read, nothing
/// shows whether a driver named like an attribute state applies: the file is
/// refused, and the driver never runs.
#[test]
fn a_driver_hidden_beyond_the_macro_depth_limit_is_refused() {
	let repo = TestRepo::init();
	let mut lines: Vec<String> = (0..64)
		.map(|level| format!("[attr]m{level} m{}", level + 1))
		.collect();
	lines.push("[attr]m64 filter=set".to_owned());
	lines.push("src.dat m0\n".to_owned());
	repo.write(".gitattributes", lines.join("\n"));
	repo.write("src.dat", "payload\n");
	repo.commit_all("add a deep macro chain");
	repo.git(&[
		"config",
		"filter.set.clean",
		"echo ran >> filter-marker; cat",
	]);
	assert_eq!(
		repo.git(&["check-attr", "filter", "--", "src.dat"]),
		"src.dat: filter: set"
	);

	assert_eq!(
		canonical(&repo, "src.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "set".to_owned(),
			attribute_origin: "origin unknown".to_owned(),
		})
	);
	assert!(!repo.path().join("filter-marker").exists());
}

/// Makes `link` a symbolic link to the file `target`, or returns `false`
/// when this system or account cannot create one.
fn file_link(target: &Path, link: &Path) -> bool {
	#[cfg(unix)]
	let made = std::os::unix::fs::symlink(target, link);
	#[cfg(windows)]
	let made = std::os::windows::fs::symlink_file(target, link);
	made.is_ok()
}

/// A repository holding `src.dat`, with a configured clean driver named
/// `unspecified` that leaves `filter-marker` behind when it runs.
fn repo_with_unspecified_driver() -> TestRepo {
	let repo = TestRepo::init();
	repo.write("src.dat", "payload\n");
	repo.commit_all("add a file");
	repo.git(&[
		"config",
		"filter.unspecified.clean",
		"echo ran >> filter-marker; cat",
	]);
	repo
}

/// Git follows a symbolic link to the global attribute file and to
/// `$GIT_DIR/info/attributes`, so a driver named `unspecified` assigned
/// there is refused, as from a regular file, and never runs.
#[test]
fn attribute_files_reached_through_a_link_are_read() {
	for case in ["regular global", "linked global", "linked info"] {
		let repo = repo_with_unspecified_driver();
		let outside = tempfile::tempdir().unwrap();
		let real = outside.path().join("attributes");
		fs::write(&real, "src.dat filter=unspecified\n").unwrap();
		let link = outside.path().join("attributes-link");
		let attributes_file = match case {
			"regular global" => Some(&real),
			"linked global" => file_link(&real, &link).then_some(&link),
			_ => {
				let info = repo.path().join(".git/info/attributes");
				fs::create_dir_all(info.parent().unwrap()).unwrap();
				file_link(&real, &info).then_some(&real)
			}
		};
		let Some(attributes_file) = attributes_file else {
			eprintln!("{case}: skipped, symbolic links cannot be created here");
			continue;
		};
		if case != "linked info" {
			repo.git(&[
				"config",
				"core.attributesFile",
				attributes_file.to_str().unwrap(),
			]);
		}
		assert_eq!(
			repo.git(&["check-attr", "filter", "--", "src.dat"]),
			"src.dat: filter: unspecified",
			"{case}"
		);

		let Canonical::Refused(Refusal::UnsupportedFilter {
			filter,
			attribute_origin,
		}) = canonical(&repo, "src.dat")
		else {
			panic!("{case}: not refused");
		};
		assert_eq!(filter, "unspecified", "{case}");
		let file = match case {
			"regular global" => "attributes:1",
			"linked global" => "attributes-link:1",
			_ => "info/attributes:1",
		};
		assert!(
			attribute_origin.ends_with(file),
			"{case}: {attribute_origin}"
		);
		assert!(!repo.path().join("filter-marker").exists(), "{case}");
	}
}

/// An attribute file that exists but cannot be read may assign the driver:
/// the file is refused with an unknown origin, and the driver never runs.
#[test]
fn an_unreadable_attribute_file_leaves_a_driver_unruled_out() {
	let repo = repo_with_unspecified_driver();
	fs::create_dir_all(repo.path().join(".git/info/attributes")).unwrap();
	assert_eq!(
		repo.git(&["check-attr", "filter", "--", "src.dat"]),
		"src.dat: filter: unspecified"
	);

	assert_eq!(
		canonical(&repo, "src.dat"),
		Canonical::Refused(Refusal::UnsupportedFilter {
			filter: "unspecified".to_owned(),
			attribute_origin: "origin unknown".to_owned(),
		})
	);
	assert!(!repo.path().join("filter-marker").exists());
}

/// Git refuses a `.gitattributes` link in the working tree, so the line it
/// points to assigns nothing, and the file is hashed without a filter.
#[test]
fn a_gitattributes_link_in_the_working_tree_is_not_read() {
	let repo = repo_with_unspecified_driver();
	let outside = tempfile::tempdir().unwrap();
	let real = outside.path().join("attributes");
	fs::write(&real, "src.dat filter=unspecified\n").unwrap();
	if !file_link(&real, &repo.path().join(".gitattributes")) {
		eprintln!("skipped: symbolic links cannot be created here");
		return;
	}
	assert_eq!(
		repo.git(&["check-attr", "filter", "--", "src.dat"]),
		"src.dat: filter: unspecified"
	);

	assert_eq!(
		canonical(&repo, "src.dat"),
		Canonical::Oid(repo.hash(b"payload\n"))
	);
	assert!(!repo.path().join("filter-marker").exists());
}

#[test]
fn drivers_named_like_attribute_states_are_refused_when_configured() {
	for word in ["set", "unset", "unspecified"] {
		let repo = TestRepo::init();
		repo.write(".gitattributes", format!("*.dat filter={word}\n"));
		repo.write("data.dat", "payload\n");
		repo.write("plain.txt", "payload\n");
		repo.commit_all("add files");
		// Without a configured driver, git runs no filter.
		assert!(
			matches!(canonical(&repo, "data.dat"), Canonical::Oid(_)),
			"{word}"
		);

		repo.git(&["config", &format!("filter.{word}.clean"), "tr a-z A-Z"]);
		assert_eq!(
			canonical(&repo, "data.dat"),
			Canonical::Refused(Refusal::UnsupportedFilter {
				filter: word.to_owned(),
				attribute_origin: ".gitattributes:1".to_owned(),
			}),
			"{word}"
		);
		// A path without the attribute is untouched, even with a driver named
		// `unspecified`, the word git also prints for no filter at all.
		let plain = canonical(&repo, "plain.txt");
		assert!(matches!(plain, Canonical::Oid(_)), "{word}: {plain:?}");
	}
}
