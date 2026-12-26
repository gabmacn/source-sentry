# Data Model and Paths

`crates/core/src/model/` sits at the bottom of `source-sentry-core`'s module graph. It defines Source Sentry's owned domain value types, canonical path normalization and rebasing rules, algorithm-tagged object IDs, document identities, declaration and lockfile wire structures, and policy vocabulary.

For user-facing path spelling rules, see [`../how-it-works.md`](../how-it-works.md#paths). For how declarations and lockfiles are parsed, validated for placement, and serialized, see [`adapters.md`](adapters.md).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/model/mod.rs` | Module declarations and flat re-exports of all model types, error enums, and path helpers. |
| `crates/core/src/model/path.rs` | Canonical `RepoPath`, `PathError`, source resolution (`resolve_source`, `resolve_project_source`, `resolve_rooted`), and `directory`, which writes a directory as its path or `.` for the root. |
| `crates/core/src/model/glob.rs` | Pattern sources (`SourceGlob`, `PatternProblem`): resolved, compiled and expanded over tracked paths. |
| `crates/core/src/model/glob/alternatives.rs` | Brace alternatives of a pattern source: parsing, normalizing and matching, with `..` resolved in `alternatives/parents.rs` and respelling in `alternatives/spelling.rs`. |
| `crates/core/src/model/position.rs` | `Position`, a 1-based line and column, with two printed forms: `compact` (`L:C`, after a file name) and `in_words` (`line L, column C`). |
| `crates/core/src/model/display.rs` | `PathDisplay` lets callers choose how a message renders paths and document identities. `RecordedPaths` uses the repository's spelling. |
| `crates/core/src/model/owner.rs` | The remote owner-name rule (`is_owner_name`, `OWNER_NAME_RULE`): ASCII letters, digits, `-`, `_` and `.`, not starting with `.`, and not a name that Windows reserves for a device. Also `OwnerProblem`, why an owner identifier is refused. |
| `crates/core/src/model/rebase.rs` | Re-expressing relative path and pattern spellings across directories (`rebase_path`, `rebase_pattern`, `RebaseError`). |
| `crates/core/src/model/oid.rs` | Algorithm-tagged git IDs (`HashAlgorithm`, `ObjectId`, `CommitId`, `OidError`). |
| `crates/core/src/model/identity.rs` | Local and remote document identities (`DocumentId`, `RemoteIdentity`, `Service`, `IdentityError`). |
| `crates/core/src/model/declaration.rs` | Shared declaration and lockfile data model (`Declaration`, `Lockfile`, `SourceDecl`, `PathSource`, `PatternSource`, `Member`, `Review`, `Rename`, `Seal`, `Schedule`, `CadenceSetting`, `Cadence`, `Retired`, `whole_second`, `parse_date`). |
| `crates/core/src/model/rules.rs` | Policy vocabulary (`Fact`, `Outcome`, `ClassName`, `ClassNameError`, `Context`, `Rule`). |
| `crates/core/src/model/series.rs` | Series enums (`Lifecycle`, `VersionKind`). |

## Core abstractions and invariants

All model types **own their data** (`String`, `Vec`, `BTreeMap`) rather than borrowing parse buffers.

> **Why owned types everywhere.** Model values move freely across snapshots, historical parse caches, dependency graphs, evaluation outputs, and write plans. Owning data eliminates lifetime contagion across the core pipeline.

### Canonical paths (`path.rs`)

`RepoPath(String)` enforces a single canonical spelling for every repository path:

- Uses `/` separators exclusively; rejects `\`, ASCII/Unicode control characters, Windows drive prefixes (`[A-Za-z]:`), and UNC paths (`//`).
- Contains no empty components, no `.` or `..` segments, and no leading or trailing `/`.
- Never climbs above the repository root; `RepoPath::ROOT` is the empty string `""` (displayed as `"/"`).
- `starts_with` is strictly **component-wise**, so `docs` is never treated as an ancestor of `docs-old/guide.md`.
- `is_lockfile` matches `source-sentry.lock` at any depth and direct `*.lock` files inside `.source-sentry/remotes/`.

Because normalization is canonical, `RepoPath` equality is exact repository-location equality—the invariant on which double-claim detection and dependency graphs rely.

#### Dual-root source resolution

`resolve_project_source(project, document, declared)` resolves the three source path spellings:

| Spelling | Base | Allowed for remote docs? |
|---|---|---|
| `:/<path>` | Repository root (`RepoPath::ROOT`) | Yes |
| `/<path>` | Declaring document's `project` root (`//` rejected as `FilesystemAbsolute`) | Yes |
| `<path>`, `./<path>`, `../<path>` | Declaring document's parent directory (`document.parent()`) | No (`PathError::NotRooted`) |

Relative paths may climb outside their project via `..`, because citing a source claims no ownership over it, but can never escape the repository root (`PathError::EscapesRepository`).

> **Why `/` means project root and `:/` means repository root.** Following git's `:/` pathspec convention makes cross-project references explicit while keeping `/` self-contained inside a nested project so the project exports without rewriting its own rooted sources.

### Path and pattern rebasing (`rebase.rs`)

When a document moves or is renamed, relative source spellings must be re-expressed from `from` to `to` while preserving rooted forms:

- `rebase_path(declared, from, to)` leaves `/` and `:/` spellings untouched, resolves relative paths against `from`, and expresses them relative to `to`. `protect_relative` prepends `./` whenever the first relative component resembles a Windows drive prefix (`<ASCII-letter>:`) so the rebased spelling remains valid.
- `rebase_pattern(declared, from, to)` leaves `/` and `:/` spellings untouched and splits relative patterns at the first component containing glob metacharacters (`* ? [ ] { }`). It validates paths and glob syntax and uses the declaration compiler to resolve parents in brace alternatives from `from` and to reject an alternative that omits the entire body. If re-expressing the prefix would introduce a directory name containing glob metacharacters, rebasing refuses with `RebaseError::PatternDirectory`.

> **Why rebasing refuses `PatternDirectory` and `ParentAfterWildcard`.** Emitting a literal directory name containing `[` or `*` into a glob string would silently change what the pattern matches. Refusing preserves exact match semantics; moving within the same directory or climbing past the directory via `..` avoids spelling it and succeeds.

### Object and commit IDs (`oid.rs`)

- `HashAlgorithm` enumerates `Sha1` (`"sha1"`, 40 hex chars) and `Sha256` (`"sha256"`, 64 hex chars).
- `ObjectId` keeps private `{ algorithm, hex }` fields, always stored as lowercase hex of exact length `algorithm.hex_len()` and serialized as `<algorithm>:<hex>`.
- `CommitId(pub ObjectId)` distinguishes commit IDs from blob OIDs at the type level.

> **Why OIDs carry their algorithm prefix.** Storing `sha1:` or `sha256:` explicitly allows one binary and one lockfile schema to support both git object formats unambiguously without guessing by string length.

### Document identities (`identity.rs`)

- `DocumentId` is either `Local(RepoPath)` or `Remote(RemoteIdentity)`.
- `RemoteIdentity` is either `Abstract(String)` (`abstract:<id>`) or `Service { service: Service, file_id: String }` (`canva:<id>`, `google-drive:<id>`, `miro:<id>`).
- Remote IDs must be non-empty and contain only ASCII alphanumerics plus `-`, `_`, and `.`. Abstract and service identities never collide even if their raw ID substrings match.

### Declarations and lockfiles (`declaration.rs`)

The declaration and lockfile wire types use kebab-case keys and reject unknown fields. Their fields are written in alphabetical order. `PathSource` uses `WrittenPathSource` to serialize its internal attestation as separate `oid` and `reviewed` keys.

Key structural invariants:

- **Unified `Declaration`:** Both frontmatter declarations and lockfile entries deserialize into `Declaration`. Format-specific rules (such as forbidding `seal` in frontmatter, restricting `url` to remotes, or forbidding non-empty `renamed` lists, `seal` and `completed` in remote lockfiles) are enforced by `adapters` rather than duplicating the struct.
- **Mandatory `by` keys:** `Review`, `Rename`, and `Seal` deserialize `by: Option<String>` with `#[serde(deserialize_with = "required")]`. An omitted `by` key is a parse error; unknown reviewers must be written explicitly as `by: null`.
- **Second-precision timestamps:** `Review::new` truncates `at: Timestamp` to whole seconds via `whole_second` using `RoundMode::Floor` (handling pre-1970 timestamps accurately).
- **Three-state `CadenceSetting`:** Distinguishes omitted (`#[default] Inherit`, skipped on serialize), explicit `null` (`Remove`, clearing an inherited cadence or reread schedule), and `Set(Cadence)`.
  > **Why a three-state enum instead of `Option<Cadence>`.** A plain `Option` cannot distinguish "not specified here, inherit from parent config" from "explicitly clear the inherited schedule with `null`".
- **Strict date-only `dtstart` (`parse_date`):** Accepts strictly 10-byte `YYYY-MM-DD`, rejecting time-of-day, time zones, signs, compact `YYYYMMDD`, and >4-digit years so the file format never drifts with parser leniency.
- **Untagged `SourceDecl`:** `Path(PathSource)` and `Pattern(PatternSource)` rely on disjoint required keys (`path` and `pattern`) combined with `deny_unknown_fields`. A `PathSource` carries an `Option<Attestation>` that holds the OID and review together. The file format writes those as sibling `oid` and `reviewed` keys. `PatternSource::reviewed` is tracked independently of `members` so removing the last matching file can still be attested without rewriting whole-document `Declaration::reviewed`.
- **`Lockfile` raw keys:** `Lockfile { documents: BTreeMap<String, Declaration>, retired: BTreeMap<String, Vec<Retired>>, schema: u32 }` keeps keys as raw strings (lockfile-relative paths for local lockfiles, identity strings for remote lockfiles) for `adapters` to parse and validate in context. Local `Retired` tombstones preserve `seal`, `completed`, and any `renamed` list.

### Policy vocabulary and series (`rules.rs`, `series.rs`)

- **`Fact`** (`Copy`, `Ord`, `kebab-case`): `Fresh`, `Stale`, `Due`, `Overdue`, `RereadDue`, `RereadOverdue`, `Unattested`, `Unclaimed`, `UpstreamStale`, `UpstreamDue`, `TimingUnknown`, `Missed`, `AwaitingSeal`.
- **`Outcome`** (`Copy`, `Ord`, `kebab-case`): `Pass < Notice < Warn < Fail`. The derived `Ord` directly encodes severity precedence used by policy judgment and gates.
- **`ClassName(String)`**: Enforces lowercase ASCII kebab-case (`[a-z0-9]+(-[a-z0-9]+)*`).
- **`Context { fallback: Outcome, rules: Vec<Rule> }`** and **`Rule { classes: Vec<ClassName>, facts: Vec<Fact>, outcome: Outcome }`** (empty `classes` matches every class).
- **`Lifecycle`**: `Living` | `RecordsOnly`; **`VersionKind`**: `Integer` | `Dotted` | `Date`.

## Interactions with other modules

The dependencies of `model` are `std`, `serde`, `jiff`, `globset`, `regex`, `thiserror`, and the root constants in `crates/core/src/lib.rs`.

- `ports` re-exports `RepoPath`, `ObjectId`, `CommitId`, and `HashAlgorithm` so `source-sentry-git` and `source-sentry` share exact canonical types.
- `adapters` deserializes frontmatter and lockfiles into `Declaration` / `Lockfile` and enforces cross-field and placement invariants.
- `config` composes `ClassName`, `Context`, `Rule`, `Schedule`, `Lifecycle`, and `VersionKind` into loaded project and directory configurations.
- `mutate` uses `rebase_path`, `rebase_pattern`, and `Review::new` when relocating or renaming documents.
- `adapters`, `claims`, `impact`, `evaluate`, and `mutate` compile pattern sources with `SourceGlob`; `adapters` and `config` locate errors with `Position`.
- Discovery, `config`, and `mutate` apply one owner-name rule, `is_owner_name`, to owner lockfiles, paired configs, and the lockfiles the commands write.

## Modifying this subsystem

- **Keep wire fields in alphabetical order in `declaration.rs`.** This preserves deterministic lockfile key order.
- **Preserve `#[serde(rename_all = "kebab-case", deny_unknown_fields)]`** on all declaration, lockfile, and rule structs so typos always fail loudly.
- **Preserve serde attributes on special fields:**
  - Every `CadenceSetting` field needs `#[serde(default, skip_serializing_if = "CadenceSetting::is_inherit")]`.
  - Every `by` field needs `#[serde(deserialize_with = "required")]`.
- **Never reorder `Outcome` variants.** Policy judgment relies on derived `Ord` (`Pass < Notice < Warn < Fail`).
- **Never bypass validating constructors** (`RepoPath::new`, `ObjectId::new`, `ClassName::new`) by exposing mutable inner strings.
- **Keep `model` vs. `adapters` boundaries clean:** Syntax invariants of individual values belong in `model`; cross-field and placement invariants (e.g., `oid` paired with `reviewed`, `seal` forbidden in frontmatter, `url` restricted to remotes) belong in `adapters`.
- **Keep rebasing synchronized:** Changes to forbidden path prefixes in `path.rs` must stay aligned with `protect_relative` in `rebase.rs`, and the glob metacharacter list must stay aligned with `globset` settings.
- **Extension points:**
  - Adding a `Fact`: update `Fact`, `Fact::name`, evaluation logic, default policy contexts, and report serialization.
  - Adding a remote `Service`: update `Service`, `Service::ALL` and `Service::name`; `RemoteIdentity::from_str` follows from `ALL`.
  - Adding a `Declaration` field: insert alphabetically, make optional fields skip default on serialize, enforce placement rules in `adapters`, and check lockfile schema compatibility.
