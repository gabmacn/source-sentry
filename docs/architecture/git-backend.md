# Git Backend

`source-sentry-git` (`crates/git/`) is the concrete repository adapter for Source Sentry. It implements the pure core's `Snapshot` and `History` ports against real git repositories, computes canonical blob object IDs for working-tree files, and executes `WritePlan` mutations on disk.

For the user-facing rules on what counts as a change and how files are written, see [`../how-it-works.md`](../how-it-works.md#what-counts-as-a-change). For the port traits this crate implements, see [`README.md`](README.md).

## Purity invariants

Two invariants govern every module in `crates/git/`:

1. **No object database writes.** Nothing in this crate writes git objects (no `git hash-object -w`) or mutates `.git/lfs/objects`.
2. **One index mutation point.** Only the write-plan executor touches git's index, and only to mark newly created files intent-to-add (`git add --intent-to-add`). Read-only operations such as `check`, `diff`, `explain`, and `impact` never call `apply`.

## Module map

| File | Responsibility |
|---|---|
| `crates/git/src/lib.rs` | Public API surface: `GitRepository`, `ReviewerNames`, `WorkingTreeSnapshot`, `CommitSnapshot`, `ApplyError`, `CheckedApplyError`, `Unwritable`, `AssumeUnchangedPlaceholder`, `PathCommit`, `PathCommits`. |
| `crates/git/src/repository.rs` | Repository opening (`open`, `open_from_env`), `HEAD` and revision resolution, git configuration queries (including `reviewer_names`, the raw values of `source-sentry.reviewer` and `user.name`), working-tree status helpers, temporary-index detection, and alternate object database attachment. |
| `crates/git/src/discover.rs` | Environment-honouring discovery via `git rev-parse --path-format=absolute` and `git count-objects -v` to resolve `git_dir`, `common_dir`, `objects`, `work_dir`, `prefix`, and `GIT_ALTERNATE_OBJECT_DIRECTORIES`. |
| `crates/git/src/command.rs` | Bound and unbound `git` subprocess execution, common environment settings that disable replacement refs and lazy fetches, concurrent stdin/stdout piping, and Windows long-path diagnostics. |
| `crates/git/src/quote.rs` | Unquotes the C-style quoted strings that git prints. |
| `crates/git/src/ids.rs` | Conversions between `git2::Oid` / `git2::ObjectFormat` and `ObjectId` / `HashAlgorithm`, plus native in-memory blob hashing (`blob_oid`) for SHA-1 and SHA-256. |
| `crates/git/src/error.rs` | `Failure` error wrapper and mapping of `git2` missing-object errors to `BackendErrorKind::MissingObject`. |
| `crates/git/src/advice.rs` | `AssumeUnchangedPlaceholder`, the `BackendError` source whose message advises a git command. It names the command as a core `Suggestion`, which the caller's `RenderContext` spells. |
| `crates/git/src/index.rs` | Index reading via `git ls-files -z --stage -t`, handling sparse/split indexes, skip-worktree entries, gitlinks, symlinks, and unmerged conflict stages. |
| `crates/git/src/presence.rs` | Non-symlink-following filesystem probing (`Probe`, `Presence`), git's answers about Windows junctions (`FollowedLinks`), ancestor directory caching, and cross-platform symlink target encoding. |
| `crates/git/src/snapshot.rs` | `WorkingTreeSnapshot` and `CommitSnapshot` implementations of `Snapshot`, including canonical byte reads and symlink placeholder handling under `core.symlinks=false`, and their construction (`GitRepository::working_tree_snapshot`, `GitRepository::commit_snapshot`). It builds on `repository.rs`, which does not name the snapshot types. |
| `crates/git/src/canonical.rs` | `Canonicalizer` batching working-tree canonical blob ID computation across attributes, Git LFS, EOL checks, `git hash-object`, and `git diff`. |
| `crates/git/src/attributes/mod.rs` | Batched `git check-attr -z --stdin` queries for `filter`, `working-tree-encoding`, `text`, `crlf`, and `ident`. |
| `crates/git/src/attributes/checkout.rs` | Temporary attribute checkout for hashing sources affected by attribute files present only in the index. |
| `crates/git/src/attributes/origin.rs` | Git-compatible `.gitattributes` stack evaluator used to locate the defining line of an unsupported filter or disambiguate reserved filter driver names. |
| `crates/git/src/attributes/wildmatch.rs` | Byte-level port of git's `wildmatch` matcher (`**`, POSIX character classes, bracket ranges, ASCII casefolding) used by `attributes/origin.rs`. |
| `crates/git/src/lfs.rs` | Native streaming Git LFS clean-filter implementation (`clean_file`, `pointer`, `decode`) following the Git LFS 3 client and writing `spec/v1` pointers. |
| `crates/git/src/eol.rs` | Conversion routes and line endings for the kept-CRLF check, via bounded-batch `git ls-files -z --eol` queries (`inspect`), and the check of files with a `working-tree-encoding` (`encoded_crlf_changes`). |
| `crates/git/src/history.rs` | `History` implementation for `GitRepository`: lazy `FirstParentWalk` reading `<common_dir>/shallow`, `blobs_at`, `blobs_in`, `trees_in`, and `blob`. |
| `crates/git/src/log.rs` | Path commit listing (`path_commits`) via `git log -z --literal-pathspecs` for interactive review history views. |
| `crates/git/src/intent.rs` | Pre-checks (`ignored`, `outside_sparse_checkout`) and index mutations (`mark`, `unmark`) for newly created files. |
| `crates/git/src/write.rs` | Five-phase atomic write-plan execution with raw byte-hash verification, staging, re-verification, rollback, and intent-to-add marking. |
| `crates/git/src/write/inspect.rs` | What is on disk at each target, without following symbolic links. |
| `crates/git/src/write/verify.rs` | Checks of every target against the plan, before anything changes and again before each step. |
| `crates/git/src/write/stage.rs` | New contents written beside their targets, and backup names for deletions. |
| `crates/git/src/write/commit.rs` | The commit steps in order, and their rollback when a later one fails. |

## Hybrid `git2` and `git` CLI split

Source Sentry deliberately combines `git2` (vendored libgit2, which reads SHA-1 and SHA-256 repositories) with targeted invocations of the `git` executable:

- **`git2` handles in-process object and graph reads:** `find_blob`, `find_commit`, `find_tree`, `revparse_single`, `head`, `CommitSnapshot` tree traversal, `FirstParentWalk` history traversal, and SHA-1 native blob hashing.
- **The `git` CLI handles working-tree semantics and environment parity:**
  - Repository discovery (`git rev-parse`, `git count-objects -v`).
  - Index reading (`git ls-files -z --stage -t`).
  - Canonical working-tree hashing (`git hash-object --stdin-paths`, `git hash-object --stdin --path=...`, and `git diff --full-index` for converted symlink placeholders).
  - Attribute, EOL, and config evaluation (`git check-attr`, `git ls-files --eol`, `git config`, `git var`).
  - Status, path logs, and intent-to-add operations (`git status`, `git log`, `git check-ignore`, `git sparse-checkout check-rules`, `git add --intent-to-add`, `git rm --cached`).

> **Why.** `git2` makes history walks and committed-tree snapshots fast without spawning subprocesses per commit. However, `git2` does not expose git's full working-tree conversion pipeline (`text=auto`, `ident`, `working-tree-encoding`), cannot open sparse (`sdir`) or split (`link`) indexes, and diverges from `git` on environment variables (`GIT_DIR`, `GIT_WORK_TREE`, `safe.directory`, conditional config includes). Asking `git` directly guarantees that Windows and Linux agree with what `git add` would actually store.

### Subprocess environment discipline

Every bound `git` command constructed by `command::Git` pins the discovered repository environment and strips ambient overrides that could skew results:

- Sets `GIT_DIR`, `GIT_WORK_TREE` (unset for bare repositories), `GIT_NO_LAZY_FETCH=1`, `GIT_NO_REPLACE_OBJECTS=1`, `GIT_OPTIONAL_LOCKS=0`, and `GIT_TERMINAL_PROMPT=0`.
- Removes ambient redirecting variables (`GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`) and pathspec mode variables (`GIT_ICASE_PATHSPECS`, `GIT_GLOB_PATHSPECS`, `GIT_NOGLOB_PATHSPECS`, `GIT_LITERAL_PATHSPECS`), then re-applies only the resolved redirects captured at repository open time.
- Uses `std::thread::scope` to feed `stdin` concurrently while draining `stdout` and `stderr`, preventing OS pipe buffer deadlocks on large batched inputs.

> **Why.** `GIT_NO_REPLACE_OBJECTS=1` keeps local `git replace` refs from altering commit history on one machine while leaving CI unchanged. `GIT_NO_LAZY_FETCH=1` and `GIT_OPTIONAL_LOCKS=0` preserve read-only purity so checks never fetch from remotes or take background index locks.

## Repository opening and object databases

`GitRepository` provides two constructors:

- `GitRepository::open(path)` discovers the containing repository via `git2::Repository::discover` and ignores git environment variables (intended for library callers).
- `GitRepository::open_from_env(start)` runs `discover::locate(start)` via `git rev-parse`, opens the exact `git_dir` in `git2` with `NO_SEARCH | NO_DOTGIT`, verifies that `git_dir` and `common_dir` match canonically (refusing an overridden `GIT_COMMON_DIR` that diverges from the git directory's own `commondir`, which `git2` cannot redirect), and attaches any `GIT_OBJECT_DIRECTORY` and `GIT_ALTERNATE_OBJECT_DIRECTORIES` to a freshly created `git2::Odb` matching the repository's object format.

libgit2 2.0 can open a repository that stores its refs as `reftable`, which Source Sentry does not support, so `open_from_env` reads `extensions.refstorage` after opening and refuses such a repository.

Both SHA-1 and SHA-256 repositories are supported. `ids::algorithm_of_format` reads the repository format (`sha1` or `sha256`), `ids::blob_oid` computes `blob <len>\0<content>` using `sha2::Sha256` for SHA-256 repositories, and `ids::git_oid` refuses cross-algorithm lookups by returning `None` when an `ObjectId`'s algorithm does not match the repository.

## Snapshots

Two concrete types implement `source_sentry_core::ports::Snapshot`:

- **`CommitSnapshot`**: Walks a committed `git2::Tree` into `TreeFile::{Blob, Submodule}`. Every blob is already canonical in the object database; submodules report `Refusal::Submodule` and fail `read`.
- **`WorkingTreeSnapshot`**: Models the working tree layered over git's index (`read_index` via `git ls-files -z --stage -t`).

Key membership and safety rules for `WorkingTreeSnapshot`:

- **Index defines membership.** Untracked files are never snapshot members. Tracked files deleted from disk are absent from `paths()`. Paths flagged `skip-worktree` (`S`) remain present and read their index blob. Intent-to-add files are present and hashed from disk. `Snapshot::read_index` reads what the index holds for a path, also when the file is deleted from disk.
- **Multi-project checks share membership.** `WorkingTreeSnapshot::fix_membership` captures the path list for `check --all-projects` so each project sees the same boundaries. The backend still reads file contents on demand. Other commands keep the usual live presence checks.
- **Unmerged conflict entries.** When a path has multiple index stages, `IndexRecord` keeps the first stage's mode and OID, stores stage 2 ("ours") in `consulted`, and classifies the working-tree entry by what is actually on disk. `Snapshot::is_unmerged` reports such a path.
- **Submodules.** Gitlinks (`0o160000`) appear in `paths()` while their directory exists on disk (`Probe::holds_directory`) and always appear in `CommitSnapshot`. Their canonical status is `Refusal::Submodule`.
- **Symlinks are never followed.** `Probe` uses `fs::symlink_metadata` and caches verified non-symlink ancestor directories. Symlinks are hashed by their target bytes via `blob_oid`, normalizing `\` to `/` on Windows.
- **Junctions are directories where git says so.** The standard library reports a Windows directory junction as a symbolic link, but Git for Windows follows it. For a link to a directory, `git_follows` asks `git check-ignore --no-index` about a path below it, which git refuses only below a symbolic link. `FollowedLinks` keeps the answers for one snapshot. `GitRepository::holds_directory` gives `rename` the same view. Writes do not use `Probe`: they refuse every link, junctions included.
- **Path encoding strictness.** Non-UTF-8 or non-canonical paths in an evaluated snapshot fail with `BackendErrorKind::Git` (exit 4). By contrast, `History::blobs_in` and `History::trees_in` silently skip non-UTF-8 paths in historical commits because past commits cannot be rewritten and could never have contained valid Source Sentry lockfiles.

## Canonicalization pipeline

In `WorkingTreeSnapshot::canonical_oids`, sparse-checkout entries flagged `skip-worktree` have no working-tree file on disk and stand directly on their index OID (`record.oid`). By contrast, `Canonicalizer::regular_files` rehashes ordinary on-disk working-tree regular files in batches rather than reusing their index OIDs:

> **Why index OIDs are not reused for on-disk files.** Treating a clean-looking index entry as proof of unchanged canonical content on disk is unsound: `assume-unchanged` flags, stat-cache races, or edited `.gitattributes` rules can conceal canonical differences. Always rehashing on-disk files eliminates silent false positives, while `skip-worktree` entries fall back to the index OID because sparse checkout intentionally omits them from the working tree.

`git hash-object` does not read the index. For paths affected by an index-only `.gitattributes`, Source Sentry materializes the relevant attribute files in a temporary working tree, with stage 2 supplying absent conflicted attribute files. It preserves the way Git reads attribute blobs and disables clean and process drivers in the temporary checkout. Git hashes the real source bytes against that view and writes neither an object nor an index entry.

```text
working-tree regular files
        │
        ▼
1. git check-attr -z --stdin (filter, working-tree-encoding, text, crlf)
        │
        ├─ filter = "lfs" ──────► native streaming lfs::clean_file
        │                           ├─ PassThrough ──► batch git hash-object (LFS disabled)
        │                           ├─ Extension ────► Refusal::UnsupportedLfsExtension
        │                           └─ Hydrated ─────► check lfs.extension.* config, then
        │                                              blob_oid (or git hash-object --stdin
        │                                              if working-tree-encoding is set)
        │
        ├─ filter = <other> ────► Refusal::UnsupportedFilter (origin via attributes/origin.rs)
        │
        └─ filter = None ───────► check reserved driver names (filter.{set,unset,unspecified}.*)
                                    │
                                    ▼
2. Kept-CRLF pre-filter (eol.rs: route + index CRLF scan + git ls-files -z --eol)
        │
        ├─ kept CRLF conflict ──► Refusal::CrlfInIndex (CrlfInUnmergedIndex if unmerged)
        │
        └─ clean ───────────────► 3. Batched git hash-object --stdin-paths (no -w, LFS disabled)
```

### Native Git LFS handling

Running `git-lfs clean` would write objects into `.git/lfs/objects`, breaking check purity. Instead, `lfs::clean_file` follows the Git LFS 3 reference client (`lfs/gitfilter_clean.go` and `lfs/pointer.go`) and streams files in-process:

- Files under the 1,024-byte pointer cutoff are decoded as Git LFS pointers (accepting `https://git-lfs.github.com/spec/v1` and the legacy alpha/pre-release version URLs accepted by the reference decoder). Valid pointers without extensions (and empty files) pass through to `git hash-object` with `LFS_DRIVER_DISABLED` so standard conversions still apply; pointers with `ext-<n>-<name>` lines report `Refusal::UnsupportedLfsExtension`.
- Hydrated files are streamed through SHA-256 to produce the canonical `spec/v1` pointer (`version https://git-lfs.github.com/spec/v1`, `oid sha256:<hex>`, `size <n>`). If `lfs.extension.*` configuration is active, hashing refuses with `UnsupportedLfsExtension`; otherwise the pointer is hashed directly (or through `git hash-object --stdin --path=...` when `working-tree-encoding` applies).

### Unsupported filters and attribute origins

Any clean filter other than `lfs` is refused as `Refusal::UnsupportedFilter`, because executing arbitrary filter commands during checks can mutate repository state or run untrusted code, and machine-local filter configuration would make checks non-reproducible.

Because `git check-attr` does not report *which* `.gitattributes` file and line defined `filter=<name>`, `attributes/origin.rs` and `attributes/wildmatch.rs` implement a bounded, git-compatible attribute stack evaluator (respecting index fallback for missing/symlinked `.gitattributes`, C-unquoting, and bounded macro expansion up to depth 64 and line length 2048). If the evaluator's result ever disagrees with `git check-attr`, it falls back gracefully to `"origin unknown"` rather than misreporting.

### Kept-CRLF in the index (`CrlfInIndex`)

Under `text=auto` or `core.autocrlf`, `git add` preserves CRLF if the existing index blob already stores CRLF, whereas `git hash-object` ignores the index and normalizes to LF. `Canonicalizer::kept_index_crlf` identifies paths that can use automatic conversion and whose index blob may contain CRLF. For these, `eol::inspect` queries `git ls-files -z --eol` in bounded chunks (`MAX_PATHSPEC_BYTES = 16_000` to stay safely within Windows command-line limits) to get the effective conversion route and line endings. This distinguishes boolean attribute states from literal values with the same `git check-attr` spelling. A disagreement produces a CRLF refusal and advice to renormalize the file.

For a possible disagreement on a path with `working-tree-encoding`, the raw working-tree line endings are insufficient. Git hashes the same bytes with and without automatic line-ending conversion in a scratch repository under the specified encoding. When those hashes agree, the ordinary hash supplies the canonical OID.

### Edited symlink placeholders (`core.symlinks=false`)

On platforms or repositories with `core.symlinks=false`, symlinks are checked out as plain text files containing the target path. Unchanged placeholders whose raw bytes match `record.oid` short-circuit immediately. Edited placeholders that could undergo CRLF auto-conversion are handled via `hash_crlf_placeholders`:

- Under `Route::Autocrlf`: hashed with `-c core.autocrlf=false`.
- Under `Route::Auto` without `ident` or `working-tree-encoding`: hashed raw with `blob_oid`.
- Under `Route::Auto` with `ident` or `working-tree-encoding`: hashed via `git diff --full-index --unified=0` (checking `git ls-files -v` for `assume-unchanged` if the diff is empty).

## History and shallow boundaries

`history.rs` implements `History` for `GitRepository`:

- `first_parent_walk` yields a lazy `FirstParentWalk` iterator over first parents, avoiding eager traversal of deep history.
- Before walking, it loads commit OIDs from `<common_dir>/shallow`.

> **Why `<common_dir>/shallow` is read directly.** `libgit2` exposes shallow graft commits with `parent_count() == 0`, making them indistinguishable from true repository roots. Checking `<common_dir>/shallow` cleanly separates `FirstParent::Shallow` (an operational `shallow-history` condition when an obligation predicate still holds) from `FirstParent::Root`, while genuinely missing parent objects still surface as `BackendErrorKind::MissingObject`.

## Atomic `WritePlan` execution

`GitRepository::apply_checked` and `GitRepository::apply` use the same file-writing path (`write.rs`). It executes a `WritePlan` in five phases:

1. **Verify:** Rejects root or duplicate targets, `skip-worktree` paths, paths inside submodules, symlink index entries, and any symlink or non-file along parent chains or targets. For newly created files (planned as absent and not in the index), `check_markable` refuses temporary commit indexes, paths outside sparse checkout rules, and ignored files, even when an untracked file already exists at the path. Every existing target is verified against *both* its expected canonical OID and its raw `BytesHash`, then re-read to detect mid-verification edits (`ChangedDuringVerification`).
2. **Stage:** Reserves sibling `.bak` placeholders (`create_new(true)`, component name truncated to `STAGED_NAME_BYTES = 64` plus PID and attempt counter) for deletes, creates missing parent directories (tracking them for rollback), and writes + `sync_all()`s sibling `.tmp` files for writes (copying Unix permissions only). If creation finds a symbolic link where verification found a missing directory, staging refuses the write before creating its temporary file. After staging, `apply_checked` gives the command’s validator a fresh working-tree snapshot. A refusal discards the staged files and backup placeholders, then removes the directories created for them.
3. **Commit:** Renames deletes to `.bak` first. Rewrites rename the staged `.tmp`
   over the existing file. Creations hard link the complete `.tmp` to the
   target, record the placement for rollback, then remove the `.tmp` name.
   Before each step, `recheck` validates parents and compares bytes, re-running
   full verification as needed. Permission-only changes update staged
   permissions. Changed bytes fail with `ApplyError::Stale` even if the
   canonical OID stayed identical. A path that appears after the final check
   makes the link fail with a stale-plan error, leaving the new occupant in
   place. Any failure triggers reverse rollback. It stages and flushes the
   original bytes of a rewrite before checking the target again. A deleted
   file is restored by hard linking its `.bak` to the target and removing the
   backup name. If another program occupies the target, rollback leaves the
   occupant in place and names the retained backup in the error chain.
   Creations and restoration of deleted files require hard-link support on the
   target volume. A reported volume limitation produces a specific error.
4. **Mark:** Runs a single `git add --intent-to-add --pathspec-from-file=- --pathspec-file-nul` for all newly created files. If marking fails, any recorded paths are unmarked with `git rm --cached` and full rollback runs (`ApplyError::IntentToAddFailed` or `ApplyError::RollbackFailed`).
5. **Clean up:** Dropping the commit steps removes remaining armed `.bak` files. Newly emptied directories are intentionally left in place.

The caller owns the decision checks, including any canonical content, pattern membership, or required absence it used. The pre-commit check catches changes to those inputs made before the check. A save after the corresponding input has been checked is an ordinary later edit. The backend still checks each write target before placing it.

> **Why raw `BytesHash` is verified alongside canonical OID.** Two byte sequences can hash to the same canonical OID (for instance, differing only in line endings or `$Id$` expansion). Verifying raw bytes prevents Source Sentry from silently overwriting a save made concurrently by another editor.

> **Why intent-to-add for created files.** Untracked files are excluded from snapshots so local runs match CI, yet staging new files outright would override the user's git staging choices. Intent-to-add registers the path in git's index so the next `check` sees it while keeping the content unstaged.

## Modifying this subsystem

- **Never invoke `git` outside `command::Git` (or `command::unbound`).** Direct `std::process::Command` calls risk leaking `GIT_REPLACE_OBJECTS`, pathspec overrides, lazy fetches, or stdin/stdout pipe deadlocks.
- **Always pass `--literal-pathspecs` or `:(literal)`** when forwarding repository paths as pathspecs so glob metacharacters in filenames (such as `a[1].lock`) are never expanded.
- **Respect Windows limits and semantics:**
  - Keep pathspec batches bounded (`MAX_PATHSPEC_BYTES = 16_000`) or pass NUL-delimited paths over stdin.
  - Never assume `core.symlinks=true`; normalize symlink target backslashes to `/` on Windows.
  - Never copy Windows read-only attributes onto temporary staging files; keep temp filename lengths bounded (`STAGED_NAME_BYTES = 64`).
- **Keep conflict stages straight:** Any index-content lookup for a potentially unmerged path must consult `IndexRecord.consulted` (stage 2) rather than `IndexRecord.oid` (first stage).
- **Adding a `Refusal` variant:** Update `canonical.rs`, the core's `mutate::canonical_problem` and the evaluator's diagnostics in `evaluate::run::hashing` together. `ApplyError::Unverifiable` holds a `Refusal` and displays it through `canonical_problem`, so the git crate keeps no wording of its own.
- **Advising a git command:** Never format the command in this crate. Return it as data, a core `Suggestion` carried by the error, so that the CLI writes it to run where the user started (after `-C`, from a subdirectory). `Display` writes it as it runs from the root, through `RecordedPaths`.
- **Keep rules in the core:** This crate reads git's configuration raw. For example, `reviewer_names` returns the last value of each key, blank or not, and the core's `mutate::default_reviewer` decides which name is recorded.
