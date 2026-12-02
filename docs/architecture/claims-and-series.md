# Claims, Discovery, and Series

`crates/core/src/claims/` implements snapshot discovery: turning a `Snapshot` and an already-loaded `ConfigSet` into a deterministic, canonically sorted `Inventory` of lockfiles, claims, tombstones, cross-project remote claims, document dependencies, unclaimed files, versioned series memberships, and diagnostics.

Discovery is strictly read-only and shallow: it reads only tracked path lists (`Snapshot::paths`) and file contents (`Snapshot::read`) for lockfiles and declaration-capable documents. It **never** hashes blobs (`Snapshot::canonical_oids`) and **never** walks git history (`History`). Discovery problems never abort execution—every problem becomes a `Diagnostic` in `Inventory::diagnostics`; only a `BackendError` aborts with exit `4`.

For user-facing rules on declarations, patterns, series, and discovery, see [`../how-it-works.md`](../how-it-works.md#where-declarations-live).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/claims/mod.rs` | Public entrypoints `discover<S: Snapshot>` and `outside_the_index`, `Outside`, per-directory `DirectorySettings` memoization cache, and own-file guards. |
| `crates/core/src/claims/inventory.rs` | Discovery output data model (`Inventory`, `LockfileInfo`, `Claim`, `ResolvedSource`, `Tombstone`, `Dependency`, `Unclaimed`, `SeriesMembers`, `SeriesMember`, `MemberState`, `Presence`, `Mode`) plus `Inventory::extend` and `nearest_lockfile`. |
| `crates/core/src/claims/read.rs` | Reads owned local lockfiles, project remote owner lockfiles (direct `.source-sentry/remotes/<owner>.lock` children, refusing with `InvalidLockfile` any owner name that `model::is_owner_name` rejects), and on-file declarations from all tracked files with a declaration-capable adapter. |
| `crates/core/src/claims/stranded.rs` | Reads enclosing outer projects' local lockfiles to detect declarations and tombstones left behind after introducing a nested project. |
| `crates/core/src/claims/elsewhere.rs` | Reads remote owner lockfiles of all *other* projects to enforce repository-wide remote identity uniqueness. |
| `crates/core/src/claims/validate.rs` | Checks double claims (intra-project and cross-project remotes), shared remote tombstones, nearest-ancestor lockfile authority, missing documents/records, undeclared classes, and eager schedule validation. |
| `crates/core/src/claims/sources.rs` | Resolves path and pattern sources against all tracked repository paths, expands live patterns, freezes sealed records, and flags missing/invalid/lockfile/self sources and empty patterns. |
| `crates/core/src/claims/graph.rs` | Builds `Vec<Dependency>` edges to lockfile-tracked upstream documents, reports `OnFileSource`, and detects dependency cycles using iterative Kosaraju SCC + shortest-cycle BFS. |
| `crates/core/src/claims/unclaimed.rs` | Scans owned tracked paths under documentation roots (`configs.root_of`), reporting eligible files (`include` minus `ignore`) that carry no claim. |
| `crates/core/src/claims/series.rs` | Collects all configured series, matches candidate paths (`Present`, `Missing`, `Retired`), parses versions, flags overlaps/invalid/duplicate versions, and sorts members by `(version, path)`. |
| `crates/core/src/claims/version.rs` | Value-based `Version` parsing and ordering (`Integer`, `Dotted` with trailing-zero normalization, and strict `Date`). |
| `crates/core/src/claims/case.rs` | Detects case-insensitive sibling collisions across owned tracked paths and their ancestor directories (`CaseCollision` warning). |
| `crates/core/src/claims/diagnostic.rs` | Shared `Diagnostic`, `DiagnosticKind` (stable kebab-case codes with fixed severities), `Severity`, and `Location` used by both discovery and evaluation. |

## Discovery pipeline

```text
Snapshot + ConfigSet
  │
  ├─► snapshot.paths() ─► tracked (all repo paths) + owned (configs.owns)
  ├─► read::lockfiles  ─► owned local lockfiles + project remote owner lockfiles
  ├─► read::on_file    ─► all owned declaration-capable files (ignoring `ignore` rules)
  ├─► stranded::read   ─► enclosing outer projects' local lockfiles for owned paths
  ├─► elsewhere::read  ─► other projects' remote owner lockfiles (identities only)
  ├─► sort claims & tombstones
  ├─► validate         ─► double claims, authority, missing docs/records, classes, schedules
  ├─► sources::resolve ─► resolve paths/patterns against ALL tracked paths; expand live patterns
  ├─► graph            ─► upstream dependencies, OnFileSource, Kosaraju cycle detection
  ├─► unclaimed::scan  ─► owned eligible files under documentation roots without any claim
  ├─► series           ─► match configured series, parse & sort versions
  ├─► case::collisions ─► sibling case-folding collisions on owned paths and ancestor dirs
  ├─► sort & dedup diagnostics
  └─► populate Unclaimed::inherit_from via Inventory::predecessor
        │
        ▼
    Inventory
```

Notice the scope boundary: `sources::resolve` resolves against `tracked` (the **entire repository**), permitting cross-project source citations (`:/...` or `../...`), while `on_file`, `unclaimed`, `series`, and `case::collisions` inspect only `owned` paths inside the evaluated project.

## Core abstractions and algorithms

### Canonical `Inventory` invariants

Every collection in `Inventory` is deterministically sorted so repeated discoveries of the same snapshot are value-equal:

- `lockfiles`: sorted by `path`, including unparsable lockfiles with `parsed: false` so mutations never overwrite corrupt files.
- `claims`: sorted by `(document, declared_in, field)`. All claims of a double-claimed document are retained.
- `tombstones`: sorted by `(document, lockfile)` in both discovery and merged inventories. Entries sharing that key keep their stored order.
- `elsewhere`: `BTreeMap<DocumentId, BTreeSet<Location>>` of remote identities claimed in other projects.
- `dependencies`: sorted, deduplicated `(dependent, upstream)` pairs; sealed records emit no edges.
- `unclaimed`: sorted by `path`, with `inherit_from` populated from the newest strictly earlier live (or sealed) series predecessor.
- `series`: ordered by `(Scope, name)`, with the anchor breaking ties across projects. Members are sorted by `(Version, RepoPath)`.
- `diagnostics`: sorted by `(&location, kind, &message, &document)` and deduplicated.

`Inventory::extend` merges inventories across projects for cross-project operations, deduplicating stranded entries and removing merged claims from `elsewhere`.

### Lockfile authority and stranded entries

`inventory::nearest_lockfile` enforces subtree ownership: a local lockfile at `<dir>/source-sentry.lock` governs `<dir>` strictly (`path != dir && path.starts_with(dir)`), excluding subtrees of deeper local lockfiles. The deepest matching lockfile wins. The same rule governs both live claims and tombstones.

When a nested project is introduced beneath an enclosing project, `stranded::read` inspects enclosing local lockfiles so entries belonging to the nested project are not silently dropped; `validate::authority` then flags them as `OutsideAuthority`. Parse errors in enclosing lockfiles are propagated because an unreadable outer lockfile could conceal stranded entries.

### Source glob compilation (`SourceGlob`, `model/glob.rs`)

`SourceGlob` and `PatternProblem` live in `crates/core/src/model/glob.rs`, below `adapters` and `claims`, which both compile patterns with them.

`SourceGlob::compile_project` resolves relative, `/` (project-rooted), and `:/` (repo-rooted) patterns:

- Rejects empty patterns, control characters, backslashes, drive/UNC spellings, relative patterns on remote documents, escapes above repository root, `..` after a wildcard, and root-only patterns.
- Separates base directory components (`Component::Base`) from authored pattern components (`Component::Authored`). Any glob metacharacter (`* ? [ ] { }`) inside a base directory name is escaped into a single-character class (`[*]`, etc.) so literal directory names never gain unintended glob meaning.
- Extracts the literal directory `prefix` before the first wildcard for fast prefix rejection in `is_match`, compiles with `globset::GlobBuilder` (`literal_separator(true)`, `backslash_escape(false)`), and excludes Source Sentry lockfiles unconditionally (`!path.is_lockfile()`).
- Two patterns match the same set of paths when their canonical `rooted()` forms (`"/{glob}"`) match.

### Dependency graph and cycle detection (`graph.rs`)

For each non-sealed claim's current source paths (explicit paths plus current pattern matches), skipping self-edges (already reported as `SelfDependency`):

- If the upstream path is lockfile-tracked, an edge `(dependent, upstream)` is recorded.
- If the upstream path has an on-file declaration, `OnFileSource` is emitted once per `(dependent, upstream)` pair, pointing at the upstream's frontmatter declaration with the dependent's source field attached as `related`.
- Strongly connected components are computed with an **iterative Kosaraju** algorithm (avoiding stack overflow on deep chains). For each SCC with at least two nodes, BFS starting from the smallest `DocumentId` finds one shortest directed cycle; if the SCC contains more internal edges than the cycle's length, the diagnostic notes that additional cycles may remain.

### Versioned series and value ordering (`series.rs`, `version.rs`)

- Candidate paths are gathered across `Present` tracked files (regardless of `include`/`ignore` eligibility), `Missing` lockfile claims, and `Retired` tombstones, keeping highest priority in `Present > Missing > Retired` order.
- `Version` parses and orders by value rather than text:
  - `Integer`: arbitrary-precision ASCII digits (`Number`) stripping leading zeros (ordered by length, then lexicographically—no integer overflow).
  - `Dotted`: sequences of `Number` with trailing zero components stripped (`0.3 == 0.3.0`, canonical zero `"0"`), preventing disguised duplicates.
  - `Date`: strict `YYYY-MM-DD` `jiff::civil::Date`.
- `Inventory::predecessor` resolves `Unclaimed::inherit_from` to the newest strictly earlier member (`earlier.version < member.version`) that holds a live or sealed claim (tombstones do not provide inheritance).

### Diagnostic severities

| `Severity` | `ErrorKind` | Effect on `check` exit code | Examples |
|---|---|---|---|
| `Warning` | `None` | Never changes exit code on its own | `EmptyPattern`, `CaseCollision` |
| `Configuration` | `Configuration` | Exit `3` (non-downgradeable) | `InvalidLockfile`, `MissingDocument`, `MissingSource`, `OnFileSource`, `DependencyCycle`, `OutsideAuthority`, `InvalidSchedule` |
| `Integrity` | `Integrity` | Exit `3` (non-downgradeable) | `DoubleClaim`, `MissingRecord`, `BrokenSeal` |
| `Operational` | `Operational` | Exit `4` (non-downgradeable) | `UnsupportedFilter`, `UnsupportedLfsExtension`, `CrlfInIndex`, `ShallowHistory`, `FutureDated`, `DateOutOfRange` |

## Design rationale

- **Why `OnFileSource` is forbidden.** Attesting an on-file document rewrites its frontmatter and changes its blob OID. If another document cited it as a source, reviewing the upstream document would immediately invalidate the downstream document. Requiring cited documents to use lockfile tracking decouples review metadata from document content.
- **Why on-file discovery ignores `ignore` rules and series ignore eligibility.** `documents.ignore` controls whether an *unclaimed* file is flagged. Allowing ignores to hide an existing declaration would silently turn off validation, and hiding a newer series file would silently treat an older predecessor as the living head.
- **Why sealed records freeze sources.** A sealed record is an immutable historical artifact. Expanding its patterns or flagging deleted sources would create permanent errors as the codebase moves on.
- **Why lockfiles are excluded from `SourceGlob` and rejected by `LockfileSource`.** Every review rewrites its lockfile; citing a lockfile would make a document invalidate itself on every attestation.
- **Why remote uniqueness reads other projects lightly (`elsewhere.rs`).** Remote identities have no filesystem path to anchor project ownership, so one identity may live in only one owner lockfile across the whole repository. Reading only identities from other projects enforces global uniqueness without leaking unrelated parse errors from other projects.
- **Why one shortest cycle per SCC.** Enumerating all elementary cycles in a dense graph is exponential. Anchoring one shortest cycle at the SCC's smallest `DocumentId` keeps diagnostics deterministic and runtime bounded while noting if extra edges remain.
- **Why `EmptyPattern` and `CaseCollision` are warnings rather than errors.** Making an empty pattern fatal would block attesting the deletion of a pattern's last file; case collisions are cross-platform hazards rather than broken invariants.
- **Why unparsed lockfiles leave no claims and keep `parsed: false`.** Rather than guessing partial state, discovery flags the parse error, lets mutations refuse to overwrite the corrupt file, and surfaces any resulting unclaimed files.

## Modifying this subsystem

- **Keep discovery free of hashing and history.** Never call `Snapshot::canonical_oids` or touch `History` inside `crates/core/src/claims/`. Canonicalization errors belong in `evaluate::run::hashing`.
- **Keep `claims` sorted before `validate`.** `double_claims` relies on `chunk_by` over claims pre-sorted by `document`.
- **Preserve deterministic sorting in `Inventory` and `Inventory::extend`.** Every collection must maintain its sort/dedup invariants, and `extend` must strip newly merged claims from `elsewhere`.
- **Never concatenate base directories into raw glob strings.** Always go through `SourceGlob`'s `Component::Base` escaping so directory names containing glob characters match literally.
- **Resolve claiming projects via `project_of(projects, &claim.declared_in)`.** Do not assume every claim in an `Inventory` belongs to `configs.project()`—stranded claims and merged inventories span projects.
- **Set `.about(document)` and `.with_related(...)` on diagnostics.** Cross-project evaluation narrowing relies on these fields to decide whether a foreign diagnostic concerns a cited document.
- **Note the `MissingDocument` vs. `MissingRecord` split:** A missing unsealed document is `Configuration` (`MissingDocument`), whereas a missing sealed record is `Integrity` (`MissingRecord`). A tombstone excuses a deletion only after the live entry is removed from `documents`.
- **Keep `claims` above `adapters` and `config`:** `claims` calls `adapters` to parse declarations and lockfiles and reads `ConfigSet`; what both sides need, such as `SourceGlob`, `directory` and schedule validation, lives in `model` or `schedule`.
