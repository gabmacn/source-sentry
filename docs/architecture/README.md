# Source Sentry Architecture

This directory documents how Source Sentry is built: how the workspace is partitioned into crates, what data flows through each subsystem, which internal invariants must hold, and why the codebase is shaped the way it is.

For user-facing rules and conceptual rationale, see [`../how-it-works.md`](../how-it-works.md). For command usage, see [`../cli.md`](../cli.md). For build commands, code style, and pull request workflow, see [`../../CONTRIBUTING.md`](../../CONTRIBUTING.md).

## Reading map

| Document | Scope | Primary code |
|---|---|---|
| [`README.md`](README.md) *(this file)* | Workspace layout, crate boundaries, pure-core `ports`, `WritePlan`, in-memory fakes, and nested projects. | `Cargo.toml`, `crates/core/src/{lib,ports,testing}.rs` |
| [`model-and-paths.md`](model-and-paths.md) | Canonical paths, dual root spellings (`/` and `:/`), rebasing, OIDs, document identities, declarations, and policy vocabulary. | `crates/core/src/model/` |
| [`adapters.md`](adapters.md) | Strict YAML parsing, frontmatter scanning/round-trip rewriting, and canonical lockfile JSON serialization. | `crates/core/src/adapters/`, `crates/core/src/yaml.rs` |
| [`config-and-projects.md`](config-and-projects.md) | Project discovery, nesting isolation, strict YAML configuration, preset imports, and outside-in setting inheritance. | `crates/core/src/config/` |
| [`claims-and-series.md`](claims-and-series.md) | Snapshot discovery, lockfile authority, double-claim checks, dependency graphs and cycle detection, unclaimed scanning, and versioned series. | `crates/core/src/claims/` |
| [`evaluation.md`](evaluation.md) | Batched canonical hashing, first-parent history walks, suffix-minimum clocks, rename provenance, RFC 5545 recurrences, rereads, series cadences, and cross-project narrowing. | `crates/core/src/evaluate/`, `crates/core/src/schedule.rs`, `crates/core/src/schedule/` |
| [`policy-and-reporting.md`](policy-and-reporting.md) | Independent facts, context selection and judgment, gate exit codes, inverse impact queries, and project-rebased JSON reports. | `crates/core/src/{policy,impact,report}/` |
| [`mutations.md`](mutations.md) | Pure mutation planners, optimistic concurrency (`WritePlan`), round-trip and overlay verification, expectations, seals, tombstones, relocations, renames, and the rules of interactive review. | `crates/core/src/mutate/`, `crates/core/src/review.rs`, `crates/core/src/review/` |
| [`git-backend.md`](git-backend.md) | Hybrid `git2` and `git` CLI architecture, snapshots, canonicalization (LFS, clean filters, CRLF-in-index, symlink placeholders), SHA-1/SHA-256, and atomic `apply`. | `crates/git/src/` |
| [`cli-and-review.md`](cli-and-review.md) | Argument parsing, `-C` workspace path resolution, confirmation flow, exit codes, exhaustive error rendering, and interactive `review` (line mode and full-screen TUI). | `crates/cli/src/` |

## Workspace layout

Source Sentry is a three-crate Cargo workspace (Rust edition 2024, Cargo resolver 3, version-locked across members) with strict workspace-level lints (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `missing_docs = "warn"`, `clippy::pedantic = "warn"`, and targeted restriction lints such as `expect_used`, `panic`, `unreachable`, `allow_attributes`, and `allow_attributes_without_reason`, all enforced with `-D warnings`).

```text
source-sentry (crates/cli)
  ├──► source-sentry-git  (crates/git)  ──► source-sentry-core (crates/core)
  └──► source-sentry-core (crates/core)
```

| Crate | Package | Role |
|---|---|---|
| `crates/core/` | `source-sentry-core` | Pure domain library. Performs no filesystem, process, network, or clock I/O and has no `git2` dependency. |
| `crates/git/` | `source-sentry-git` | Concrete git backend implementing core's `Snapshot` and `History` traits and applying `WritePlan`s atomically. |
| `crates/cli/` | `source-sentry` | Command-line executable wiring arguments, timestamps, reviewer identity, terminal interaction, output formatting, and exit codes. |

> **Why three crates with an I/O-free core.** Isolating domain rules from filesystem I/O and `git2` makes `check`'s read-only guarantee structural: the core literally cannot mutate a repository or spawn a process. It also allows every rule—clocks, schedules, discovery, policy, and mutation planning—to be tested deterministically with in-memory fakes and explicit timestamps.

### Module map of the core boundary

| File | Responsibility |
|---|---|
| `Cargo.toml` | Workspace members, shared package metadata, annotated dependency list (each with a comment naming its job), and workspace lint configuration. |
| `crates/core/src/lib.rs` | Product and repository-layout constants (`CONFIG_NAME`, `LOCKFILE_NAME`, `DIR_NAME`, `PRESETS_DIR_NAME`, `REMOTES_DIR_NAME`, `CACHE_DIR_NAME`) and top-level module declarations. |
| `crates/core/src/ports.rs` | Repository read traits (`Snapshot`, `History`), boundary enums (`Revision`, `Canonical`, `Refusal`, `FirstParent`, `BackendError`), and mutation output types (`WritePlan`, `PlannedWrite`, `PlannedDelete`, `Precondition`, `BytesHash`). |
| `crates/core/src/testing.rs` | In-memory `FakeSnapshot` and `FakeHistory` implementations (gated behind `#[cfg(any(test, feature = "testing"))]`) used across workspace tests. |

## Core pipeline

Every command flows through the same layered pipeline inside `crates/core`:

```text
Snapshot + History + explicit Timestamp / Reviewer
  │
  ├─► config    (discover projects, parse strict YAML, resolve preset imports)
  ├─► adapters  (parse frontmatter declarations and JSON lockfiles)
  ├─► claims    (discover inventory, authority, sources, dependency graph, series)
  │
  ├─► evaluate  (batch hash, walk history clocks, compute deadlines, narrow cited projects)
  │     └─► policy  (select/validate context, judge facts, compute gate exit codes)
  │           └─► report  (versioned, sorted, project-rebased JSON DTOs)
  │
  ├─► impact    (fast declaration/pattern inverse dependency BFS)
  │
  └─► mutate    (plan edits ─► round-trip parse ─► overlay re-discover ─► WritePlan)
                    └─► GitRepository::apply (verify OID + BytesHash ─► rename or hard link ─► intent-to-add)
```

### Module layering

The pipeline above is the order of work. The order of dependencies between the core's modules is a strict layering, with no module cycles. From lowest to highest:

1. `model`, with the leaf modules beside it: `yaml` (strict YAML options and text helpers), `schedule` (recurrence validation, `TimeZone` and `ScheduleError`), `graph` (walks over the document and preset graphs), `ports`, and `testing`;
2. `policy`;
3. `adapters`;
4. `config`;
5. `claims`;
6. `evaluate`;
7. `impact`;
8. `mutate`;
9. `report`;
10. `review`, which reads evaluations and comparisons and plans through `mutate`, and which no other module uses.

A module uses only modules below it, through `use crate::...` paths and doc links alike. When a module needs a type from a module above it, the type belongs lower: this is why `Position`, `SourceGlob`, `directory` and the owner-name rule live in `model`, why `quote` and `scalar_at` live in `yaml`, and why recurrence validation and `TimeZone` live in `schedule` rather than in `evaluate::schedule`. Tests follow the same order, so a test that needs discovery lives with `claims`, not with `config`.

## Ports: `Snapshot`, `History`, and `WritePlan`

The core communicates with the outside world strictly through `crates/core/src/ports.rs`.

### Read ports (`Snapshot` and `History`)

- **`Snapshot`** represents either the working tree (`Revision::WorkingTree { head }`) or a committed tree (`Revision::Commit(CommitId)`):
  - `paths()` returns all tracked `RepoPath`s in sorted order.
  - `read(path)` returns snapshot bytes; `read_canonical(path, canonical)` returns canonical bytes when reproducible (e.g., undoing CRLF conversion or reading staged objects for clean diffs), or `None` when not reproducible (such as an unstaged `working-tree-encoding`).
  - `canonical_oids(paths)` batches canonical blob OID computation in input order, returning `Canonical` per path: `Oid(ObjectId)`, or `Refused(Refusal)` with a structured non-hashable condition (`UnsupportedFilter`, `UnsupportedLfsExtension`, `CrlfInIndex`, `CrlfInUnmergedIndex`, `Submodule`).
- **`History`** exposes first-parent commit history lazily:
  - `first_parent_walk(start)` returns `impl Iterator<Item = Result<Commit, BackendError>> + '_`, where each `Commit` carries `id`, `committer_time`, and `first_parent: FirstParent::{Commit, Root, Shallow}`.
  - `blobs_at(commit, paths)` batches historical blob OID lookups in input order.
  - `blobs_in(commit, directory)` lists direct blob children of a directory in a single commit (skipping subdirectories, gitlinks, and non-UTF-8 filenames).
  - `trees_in(commit, directory)` lists the direct subdirectories the same way, with their tree OIDs, so a caller can pass over a subtree it has already seen.
  - `blob(id)` reads raw historical blob bytes (`None` when absent from the ODB).
- **`BackendError`** wraps operational failures (`Io`, `Git`, `MissingObject`, `GitExecutable`) that always force exit code `4` and can never be downgraded by policy.

> **Why ports expose git primitives rather than domain queries.** Keeping domain rules—newest matching blob, suffix-minimum committer dates, 24-hour tolerance, shallow-boundary handling, and rename provenance—inside `core` ensures a single authoritative implementation. If the backend answered domain queries, every test fake would have to reimplement domain logic.

> **Why `History::first_parent_walk` is generic (RPITIT) rather than object-safe.** Returning `impl Iterator` avoids boxing and heap allocation per history walk; core entrypoints accept generic `S: Snapshot, H: History` instead of trait objects.

> **Why `blobs_in` and `trees_in` are scoped to one commit rather than scanning whole history.** Remote owner lockfile moves are traced lazily commit-by-commit only as far back as an active clock requires, preventing ancient corrupt objects or non-UTF-8 paths in unreachable history from breaking checks.

### Mutation contract (`WritePlan`)

Mutations return a `WritePlan { writes: Vec<PlannedWrite>, deletes: Vec<PlannedDelete> }` with two key invariants:

1. A path never appears in both `writes` and `deletes`.
2. Every existing target is bound to its expected canonical `ObjectId` and its raw pre-conversion `BytesHash` (SHA-256 of the exact bytes read). A `PlannedWrite` carries those values in `Precondition::Present`, and a `PlannedDelete` carries them directly. A write that creates a file uses `Precondition::Absent` and requires the path to be absent at apply time.

> **Why `WritePlan` verifies both canonical OID and raw `BytesHash`.** Checking canonical OID alone would allow a mutation to silently overwrite a concurrent edit whose bytes differ only in line endings or keyword expansion. Dual verification protects concurrent saves while keeping core completely free of filesystem locking.

### In-memory fakes (`crates/core/src/testing.rs`)

`FakeSnapshot` and `FakeHistory` (exposed to `crates/git` and `crates/cli` integration tests via the `source-sentry-core/testing` Cargo feature) model real git edge cases faithfully:

- `fake_oid(bytes)` derives deterministic SHA-1-shaped OIDs from SHA-256 so `FakeSnapshot` and `FakeHistory` agree on unchanged content.
- `FakeHistory::make_shallow_at` halts `first_parent_walk` with `FirstParent::Shallow` while leaving available blobs readable through `blobs_at`. `forget_blob` simulates a missing object.
- `FakeSnapshot` supports `missing` blobs (still present in `paths()` and `canonical_oids()` while failing `read()` with `MissingObject`) and per-path `Canonical` overrides (simulating unsupported filters, submodules, and `CrlfInIndex`).

## Nested projects architecture

Source Sentry supports multiple projects inside one repository (such as a monorepo whose products are also exported standalone):

- Any directory containing a tracked `.source-sentry/source-sentry.yaml` is a **project root**; the repository root is always a project root even without that file.
- Projects nest, and every repository path belongs to its nearest enclosing project.
- **No implicit cross-project inheritance.** A nested project inherits no settings from enclosing projects. Sharing is explicit through preset imports, resolved from the project's `.source-sentry/presets/` outward through enclosing projects' `.source-sentry/presets/`.
- **Command scoping follows ownership.** `check`, `changes` and `init` cover the starting project by default. Document commands (`diff`, `attest`, `track`, `untrack`, `rename`, `seal`, `retire`) operate in the document's owning project. `check --all-projects`, `review` and `impact` traverse the starting project and its nested projects.
- **Cross-project source citations:** When a document cites a document in another project, `check` loads that foreign project's configuration first—so configuration errors in the foreign project (such as a malformed preset) still surface and fail the check. Once loaded, `check` narrows discovery diagnostics and evaluation to the cited document and its transitive dependency closure, never applying the foreign project's policy contexts and never reporting faults in unrelated documents of that project.

> **Why explicit preset imports instead of cross-project inheritance.** Implicit inheritance would cause policy to arrive silently from outside a project and break whenever a nested project is exported into its own repository. Explicit imports make shared policy visible and mechanical to bundle during export.

## Modifying the workspace architecture

- **Preserve core purity:** Never introduce filesystem access, subprocess execution, `git2`, or system clock reads into `crates/core`. Pass external state through `Snapshot`, `History`, or explicit function parameters.
- **Keep port methods primitive and batched:** Prefer batched lookups (`canonical_oids`, `blobs_at`) over per-path calls. Place non-port git helpers (such as reviewer config lookup or `git log` queries) directly on `GitRepository`.
- **Keep `Canonical` distinct from `BackendError`:** Path-level canonicalization conditions that should surface as diagnostics belong in `Canonical`; reserve `BackendError` for operational failures that force exit `4`.
- **Update both backend and fakes together:** Any change to `Snapshot` or `History` must be implemented in `crates/git` and mirrored in `crates/core/src/testing.rs`.
- **Respect workspace conventions:** Annotate every new dependency in root `Cargo.toml` with a comment stating its role; keep all three crates' versions synchronized; never use `unsafe`, `.unwrap()`, or unreasoned `#[allow]` attributes (use narrowly scoped `#[expect(..., reason = "...")]` when justified).
- **Quarantine `chrono`:** Time-zone math uses `jiff` (with `tzdb-bundle-always` so Windows and Linux agree independently of OS tzdata). `chrono` is strictly isolated inside `crates/core/src/schedule/recurrence.rs` and its `week_numbers.rs` to bridge `rrule`.
