//! Commands that messages suggest run as printed, pasted into the shell the
//! user started in, including after `-C` and for names that begin with `-`.

use crate::support::TestRepo;

/// The command quoted in backticks in `text` that begins with `start`.
fn quoted<'a>(text: &'a str, start: &str) -> &'a str {
	let begin = text
		.find(&format!("`{start}"))
		.unwrap_or_else(|| panic!("no `{start}...` command in:\n{text}"))
		+ 1;
	let end = text[begin..]
		.find('`')
		.unwrap_or_else(|| panic!("unterminated command in:\n{text}"));
	&text[begin..begin + end]
}

/// The recovery hint of `rename` names the paths after `--`, and repeats
/// `-C`, so that it moves the file from the directory the user is in.
#[test]
fn the_rename_hint_moves_the_file_where_it_was_run() {
	for (directory, repo_argument, old, new, expected) in [
		(
			".",
			None,
			"docs/guide.md",
			"docs/new.md",
			"git mv -- docs/guide.md docs/new.md",
		),
		(
			"src",
			Some(".."),
			"docs/guide.md",
			"docs/new.md",
			"git -C .. mv -- docs/guide.md docs/new.md",
		),
		(
			"docs",
			None,
			"./-old.md",
			"new.md",
			"git mv -- '-old.md' new.md",
		),
	] {
		let repo = TestRepo::init();
		repo.write("docs/-old.md", "# Old\n");
		let document = if old.ends_with("-old.md") {
			"docs/-old.md"
		} else {
			"docs/guide.md"
		};
		repo.run(&["track", document, "--yes"]).expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");
		let mut args = Vec::new();
		if let Some(repo_argument) = repo_argument {
			args.extend(["-C", repo_argument]);
		}
		args.extend(["rename", old, new, "--yes"]);
		let refused = repo.run_in(directory, &args);
		refused.expect_code(2);
		let command = quoted(&refused.stderr, "git ");
		assert_eq!(command, expected, "{}", refused.stderr);

		repo.run_shell_in(directory, command).expect_code(0);
		repo.run_in(directory, &args).expect_code(0);
		assert!(repo.exists("docs/new.md"), "{document} was not moved");
		assert!(!repo.exists(document), "{document} still exists");
	}
}

/// Sealing an on-file document is refused with the complete `track`
/// command that moves it into the lockfile that would hold it: a new one
/// in its directory, or the nearest existing one.
#[test]
fn the_on_file_seal_refusal_suggests_a_complete_move() {
	for (existing, expected) in [
		(
			None,
			"source-sentry -C .. track docs/guide.md --from on-file --to \
			 lockfile:docs",
		),
		(
			Some("src/a.rs"),
			"source-sentry -C .. track docs/guide.md --from on-file --to \
			 lockfile:.",
		),
	] {
		let repo = TestRepo::init();
		if let Some(existing) = existing {
			repo
				.run(&["track", existing, "--lockfile", ".", "--yes"])
				.expect_code(0);
		}
		repo
			.run(&["track", "docs/guide.md", "--on-file", "--yes"])
			.expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");
		let seal = ["-C", "..", "seal", "docs/guide.md", "--yes"];
		let refused = repo.run_in("src", &seal);
		refused.expect_code(2);
		let command = quoted(&refused.stderr, "source-sentry ");
		assert_eq!(command, expected, "{}", refused.stderr);

		repo
			.run_shell_in("src", &format!("{command} --yes"))
			.expect_code(0);
		repo.commit_at("2026-10-02T10:00:00Z");
		repo.run_in("src", &seal).expect_code(0);
	}
}

/// The advice for a file that the index holds with CRLF line endings
/// renormalizes that file, also when it is outside the current directory
/// and when `-C` was given.
#[test]
fn the_renormalize_advice_names_the_file() {
	for (directory, repo_argument, expected) in [
		(
			"docs",
			None,
			"git --literal-pathspecs add --renormalize -- ../src/a.rs",
		),
		(
			"src",
			Some("../docs"),
			"git -C ../docs --literal-pathspecs add --renormalize -- ../src/a.rs",
		),
	] {
		let repo = TestRepo::init();
		repo.write("src/a.rs", "fn a() {}\r\n");
		repo
			.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
			.expect_code(0);
		repo.commit_at("2026-10-01T10:00:00Z");
		// Committed with CRLF before `text=auto`, and then edited: `git add`
		// would keep the CRLF that the index holds.
		repo.write(".gitattributes", "* text=auto\n");
		std::fs::write(repo.path().join("src/a.rs"), "fn a() {}\r\nfn b() {}\r\n")
			.unwrap();
		let mut args = Vec::new();
		if let Some(repo_argument) = repo_argument {
			args.extend(["-C", repo_argument]);
		}
		args.extend(["attest", "guide.md", "--yes"]);
		let refused = repo.run_in(directory, &args);
		refused.expect_code(4);
		let command = quoted(&refused.stderr, "git ");
		assert_eq!(command, expected, "{}", refused.stderr);

		repo.run_shell_in(directory, command).expect_code(0);
		repo.run_in(directory, &args).expect_code(0);
	}
}

#[test]
fn renormalize_advice_does_not_stage_a_pathspec_match() {
	let repo = TestRepo::init();
	let source = "src/config[1].txt";
	let sibling = "src/config1.txt";
	repo.write(source, "old\r\n");
	repo.write(sibling, "old\r\n");
	repo
		.run(&[
			"track",
			"docs/guide.md",
			"--source",
			"/src/config[1].txt",
			"--yes",
		])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	std::fs::write(repo.path().join(".gitattributes"), "src/*.txt text=auto\n")
		.unwrap();
	std::fs::write(repo.path().join(source), "new\r\n").unwrap();
	std::fs::write(repo.path().join(sibling), "also edited\r\n").unwrap();

	let args = ["diff", "docs/guide.md"];
	let refused = repo.run(&args);
	refused.expect_code(4);
	repo
		.run_shell_in(".", quoted(&refused.stderr, "git "))
		.expect_code(0);

	assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), source);
	repo.run(&args).expect_code(0);
}

#[test]
fn check_renormalization_advice_uses_the_repository_selected_by_c() {
	let repo = TestRepo::init();
	repo.write("src/a.rs", "old\r\n");
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	std::fs::write(repo.path().join(".gitattributes"), "* text=auto\n").unwrap();
	std::fs::write(repo.path().join("src/a.rs"), "edited\r\n").unwrap();
	let other = repo.path().join("other");
	std::fs::create_dir(&other).unwrap();
	repo
		.git_at(&other, &["init", "--quiet"], &[])
		.expect_code(0);

	let args = ["-C", "..", "check"];
	let refused = repo.run_in("other", &args);
	refused.expect_code(4);
	let command = quoted(&refused.stdout, "git -C ");
	assert_eq!(
		command,
		"git -C .. --literal-pathspecs add --renormalize -- src/a.rs"
	);

	let json = repo.run_in("other", &["-C", "..", "check", "--format", "json"]);
	json.expect_code(4);
	assert!(json.stdout.contains(command));

	repo.run_shell_in("other", command).expect_code(0);
	assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "src/a.rs");
	repo.run_in("other", &args).expect_code(1);
}

#[test]
fn crlf_advice_stages_a_conflict_resolution_before_renormalizing() {
	let repo = TestRepo::init();
	repo.write("src/a.rs", "ours\r\n");
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");

	let ours = repo.git(&["rev-parse", ":src/a.rs"]);
	let base = repo.git_input(&["hash-object", "-w", "--stdin"], "base\r\n");
	let theirs = repo.git_input(&["hash-object", "-w", "--stdin"], "theirs\r\n");
	let zero = "0".repeat(ours.len());
	repo.git_input(
		&["update-index", "--index-info"],
		&format!(
			"0 {zero}\tsrc/a.rs\n100644 {base} 1\tsrc/a.rs\n\
			 100644 {ours} 2\tsrc/a.rs\n100644 {theirs} 3\tsrc/a.rs\n"
		),
	);
	std::fs::write(repo.path().join(".gitattributes"), "* text=auto\n").unwrap();
	std::fs::write(repo.path().join("src/a.rs"), "resolved\r\n").unwrap();

	let refused = repo.run(&["diff", "docs/guide.md"]);
	refused.expect_code(4);
	let stage = "git --literal-pathspecs add -- src/a.rs";
	let renormalize = "git --literal-pathspecs add --renormalize -- src/a.rs";
	let steps =
		format!("stage the resolution with `{stage}`, then run `{renormalize}`");
	assert!(refused.stderr.contains(&steps), "{}", refused.stderr);
	let check = repo.run(&["check"]);
	check.expect_code(4);
	assert!(check.stdout.contains(&steps), "{}", check.stdout);

	repo.run_shell_in(".", stage).expect_code(0);
	repo.run_shell_in(".", renormalize).expect_code(0);
	assert_eq!(
		repo.git(&["rev-parse", ":src/a.rs"]),
		repo.git_input(&["hash-object", "--stdin"], "resolved\n")
	);
	repo.run(&["diff", "docs/guide.md"]).expect_code(0);
}

#[test]
fn diff_names_the_command_that_can_check_a_commit_behind_a_filter() {
	let repo = TestRepo::init();
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/a.rs", "--yes"])
		.expect_code(0);
	repo
		.run(&["attest", "docs/guide.md", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-01T10:00:00Z");
	repo.write("src/.gitattributes", "a.rs filter=demo\n");

	let refused = repo.run_in("src", &["-C", "..", "diff", "docs/guide.md"]);
	refused.expect_code(4);
	assert!(
		refused
			.stderr
			.contains("unsupported clean filter demo (src/.gitattributes:1)")
	);
	let command = quoted(&refused.stderr, "source-sentry ");
	assert_eq!(command, "source-sentry -C .. check --rev HEAD");
	repo.run_shell_in("src", command).expect_code(0);
}

/// A file that git does not track, in the way of a file the plan creates,
/// is named by a `git add` that works where the command was run.
#[test]
fn the_untracked_file_hint_adds_it_where_it_was_run() {
	let repo = TestRepo::init();
	std::fs::write(repo.path().join("docs/source-sentry.lock"), "{}\n").unwrap();
	let refused =
		repo.run_in("src", &["-C", "..", "track", "docs/guide.md", "--yes"]);
	refused.expect_code(4);
	let command = quoted(&refused.stderr, "git ");
	assert_eq!(
		command, "git -C .. add -- docs/source-sentry.lock",
		"{}",
		refused.stderr
	);
	repo.run_shell_in("src", command).expect_code(0);
	assert_eq!(
		repo.git(&["ls-files", "docs/source-sentry.lock"]),
		"docs/source-sentry.lock"
	);
}

/// The advice to clear the assume-unchanged mark that keeps git from
/// comparing an edited placeholder of a symbolic link repeats `-C` and
/// names the path from the directory git starts in, so that it runs as
/// printed.
#[test]
fn the_assume_unchanged_advice_runs_where_it_was_printed() {
	let repo = TestRepo::init();
	repo.git(&["config", "core.symlinks", "false"]);
	repo.write("src/target.txt", "content\n");
	let link = repo.path().join("src/link");
	std::fs::write(&link, "x\r\ny\r\n").unwrap();
	let blob = repo.git(&["hash-object", "-w", "--no-filters", "src/link"]);
	repo.git(&[
		"update-index",
		"--add",
		"--cacheinfo",
		&format!("120000,{blob},src/link"),
	]);
	repo.write(".gitattributes", "src/link text=auto ident\n");
	repo.commit_at("2026-10-01T10:00:00Z");
	repo
		.run(&["track", "docs/guide.md", "--source", "/src/link", "--yes"])
		.expect_code(0);
	repo.commit_at("2026-10-02T10:00:00Z");
	repo.git(&["update-index", "--assume-unchanged", "src/link"]);
	std::fs::write(&link, "$Id: expanded-value $\r\nnew-target\r\n").unwrap();

	let check = ["-C", "../docs", "check", "--at", crate::support::AT];
	let refused = repo.run_in("src", &check);
	refused.expect_code(4);
	let message = "error: the repository backend failed (the repository could \
	               not be read): `src/link` is an edited placeholder of a \
	               symbolic link that is marked assume-unchanged, so git does \
	               not compare it with the index, and what `git add` would \
	               store for it cannot be computed; clear the mark with `git -C \
	               ../docs update-index --no-assume-unchanged -- ../src/link` \
	               and check again\n";
	assert_eq!(refused.stderr, message);
	// A planner that reads the file stops with the same advice.
	let attest =
		repo.run_in("src", &["-C", "../docs", "attest", "guide.md", "--yes"]);
	attest.expect_code(4);
	assert_eq!(attest.stderr, message);
	let command = quoted(&refused.stderr, "git -C");
	assert_eq!(
		command, "git -C ../docs update-index --no-assume-unchanged -- ../src/link",
		"{}",
		refused.stderr
	);
	repo.run_shell_in("src", command).expect_code(0);
	assert_ne!(repo.run_in("src", &check).code, 4);
}

/// A command refused because the document is declared outside its project
/// gives the advice that `check` gives, once: a `track` command that runs
/// where it was printed, whether or not the project has a lockfile to
/// receive the declaration.
#[test]
fn a_refused_mutation_suggests_moving_a_stranded_declaration() {
	for receives in [false, true] {
		let repo = TestRepo::init();
		let document = "p/my docs/it's guide.md";
		repo.write(document, "# Guide\n");
		repo
			.run(&["track", document, "--lockfile", ".", "--yes"])
			.expect_code(0);
		repo.write("p/.source-sentry/source-sentry.yaml", "version: 1\n");
		if receives {
			repo.write(
				"p/source-sentry.lock",
				"{\"schema\":1,\"documents\":{},\"retired\":{}}",
			);
		}
		repo.commit_at("2026-10-01T10:00:00Z");

		let attest = [
			"-C",
			"../p",
			"attest",
			"my docs/it's guide.md",
			"--reread",
			"--yes",
		];
		let refused = repo.run_in("src", &attest);
		refused.expect_code(3);
		assert_eq!(
			refused
				.stderr
				.matches("is declared outside its project")
				.count(),
			1,
			"{}",
			refused.stderr
		);
		let command = quoted(&refused.stderr, "source-sentry ");
		let check = ["-C", "../p", "check", "--at", crate::support::AT];
		let report = repo.run_in("src", &check);
		assert_eq!(command, quoted(&report.stdout, "source-sentry "));

		repo
			.run_shell_in("src", &format!("{command} --yes"))
			.expect_code(0);
		repo.run_in("src", &attest).expect_code(0);
	}
}

/// The advice for a shallow clone names the command that completes the
/// clone `-C` selected, from the directory the user is in, both when a clock
/// reaches the boundary and when an object is missing.
#[test]
fn the_shallow_clone_advice_reaches_the_repository_selected_by_c() {
	let origin = TestRepo::init();
	origin.reviewed_guide();
	origin.write("src/a.rs", "fn changed() {}\n");
	origin.commit_at("2026-10-03T10:00:00Z");
	origin.write("notes.md", "# Notes\n");
	origin.commit_at("2026-10-04T10:00:00Z");
	let outer = origin.outer();
	let from = origin.path().to_string_lossy().replace('\\', "/");
	let url = format!("file:///{}", from.trim_start_matches('/'));
	origin
		.git_at(
			outer,
			&["clone", "--quiet", "--depth=1", &url, "shallow clone"],
			&[],
		)
		.expect_code(0);
	let expected = "git -C 'shallow clone' fetch --unshallow";
	let at = crate::support::AT;
	let check = ["-C", "shallow clone", "check", "--at", at];

	let refused = origin.run_at(outer, &check, &[]);
	refused.expect_code(4);
	assert_eq!(quoted(&refused.stdout, "git "), expected);
	let explain = ["-C", "shallow clone", "explain", "docs/guide.md"];
	let explained =
		origin.run_at(outer, &[&explain[..], &["--at", at]].concat(), &[]);
	let printed = format!("{}{}", explained.stdout, explained.stderr);
	assert_eq!(quoted(&printed, "git "), expected);
	let json =
		origin.run_at(outer, &[&check[..], &["--format", "json"]].concat(), &[]);
	json.expect_code(4);
	assert!(json.stdout.contains(expected), "{}", json.stdout);

	// Without the record of its boundary, the clone lacks an object.
	let boundary = outer.join("shallow clone/.git/shallow");
	let recorded = std::fs::read(&boundary).unwrap();
	std::fs::remove_file(&boundary).unwrap();
	let missing = origin.run_at(outer, &check, &[]);
	missing.expect_code(4);
	assert_eq!(quoted(&missing.stderr, "git "), expected);
	std::fs::write(&boundary, recorded).unwrap();

	origin.run_shell_at(outer, expected, &[]).expect_code(0);
	assert!(!boundary.exists());
	assert_ne!(origin.run_at(outer, &check, &[]).code, 4);
}

/// A lockfile deleted only from the working tree is not created again while
/// that would lose entries, and its documents are not declared elsewhere. The
/// refusal prints the command that restores it and the one that stages its
/// deletion; after either, the command runs.
#[test]
fn the_advice_for_a_deleted_lockfile_runs_where_printed() {
	let printed = [
		"git -C .. restore -- docs/source-sentry.lock",
		"git -C .. rm --cached -- docs/source-sentry.lock",
	];
	for (command, kept) in printed.into_iter().zip([true, false]) {
		let repo = TestRepo::init();
		repo.reviewed_guide();
		repo.write("docs/other.md", "# Other\n");
		repo.write("docs/source-sentry.yaml", "root: true\n");
		repo.commit_at("2026-10-03T10:00:00Z");
		std::fs::remove_file(repo.path().join("docs/source-sentry.lock")).unwrap();
		let track = ["-C", "..", "track", "docs/other.md", "--yes"];

		for args in [
			&track[..],
			&["-C", "..", "track", "docs/other.md", "--dry-run"],
			&["-C", "..", "init", "--all", "--yes"],
			&["-C", "..", "track", "docs/guide.md", "--on-file", "--yes"],
		] {
			let refused = repo.run_in("src", args);
			refused.expect_code(2);
			assert!(refused.stderr.contains("`docs/guide.md`"), "{refused:?}");
			for command in printed {
				assert!(refused.stderr.contains(&format!("`{command}`")));
			}
			assert!(!repo.exists("docs/source-sentry.lock"));
		}

		repo.run_shell_in("src", command).expect_code(0);
		repo.run_in("src", &track).expect_code(0);
		let lockfile = repo.read("docs/source-sentry.lock");
		assert!(lockfile.contains("other.md"), "{lockfile}");
		assert_eq!(lockfile.contains("guide.md"), kept, "{lockfile}");
	}
}
