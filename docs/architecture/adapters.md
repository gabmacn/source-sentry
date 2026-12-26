# Storage Adapters and Strict YAML

`crates/core/src/adapters/` and `crates/core/src/yaml.rs` handle all parsing, validation, and deterministic serialization of on-file frontmatter declarations and JSON lockfiles. Every function in this subsystem is pure byte-in / byte-out (`&[u8]` → `Result<..., Error>` / `Result<Vec<u8>, Error>`), keeping `crates/core` completely free of filesystem and git I/O. Every failure here is a configuration or data error rather than an operational error.

For user-facing rules on tracking modes, frontmatter, and lockfiles, see [`../how-it-works.md`](../how-it-works.md#where-declarations-live). For the shared model structs parsed here, see [`model-and-paths.md`](model-and-paths.md).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/yaml.rs` | Shared strict `serde_saphyr` options (`strict_options`), strict numeric/schedule wrappers (`WholeNumber`, `StrictSchedule`, `WHOLE_NUMBER`), single-pass YAML/JSON line-and-column extraction (`field_lines`, `field_lines_with`), and the text helpers that configs and frontmatter share: `quote` (single-quoted scalars for corrections) and `scalar_at` / `tagged_scalar` (the scalar written at a parser position). |
| `crates/core/src/adapters/mod.rs` | Public facade defining `Adapter` (`MdUtf8`, `Opaque`), `Adapter::read_declaration`, and re-exports of `DeclarationError`, `Site`, `frontmatter`, and `lockfile`. |
| `crates/core/src/adapters/declaration.rs` | Unified declaration deserialization (`RawDeclaration`, `Source`) and site-aware semantic validation (`validate`, `validate_retired`, `Scope`, `Site`, `DeclarationError`, `FieldPath`). |
| `crates/core/src/adapters/frontmatter/mod.rs` | Orchestrates frontmatter reading (`read`, `read_in_project`), field-line extraction (`field_lines`), surgical rewriting (`write`, `write_renamed`, `write_in_projects`), and diagnostic formatting (`FrontmatterError`, `yaml_error`). |
| `crates/core/src/adapters/frontmatter/scan.rs` | Raw byte-level frontmatter and block scanner (`locate`, `frontmatter`, `Located`, `Eol`, `Yaml`): UTF-8 BOM, `---`/`...` delimiters, per-entry continuation tracking, quoted-key unescaping, and exact block-end trimming. |
| `crates/core/src/adapters/frontmatter/whole.rs` | Lenient whole-frontmatter YAML mapping parser (`parse`, `Whole`, `Node`) resolving aliases and capturing sibling key-value pairs for cross-checking and post-write integrity verification. |
| `crates/core/src/adapters/frontmatter/emit.rs` | Deterministic house-style YAML emitter (`block`, `quote`, `Out`) for rewriting the `source-sentry` frontmatter block. |
| `crates/core/src/adapters/lockfile/mod.rs` | Versioned canonical JSON lockfiles (`SCHEMA = 1`, `LocalLockfile`, `RemoteLockfile`, `LockfileError`, `KeyError`), parsing (`parse`, `parse_in_project`), tombstone validation, and deterministic serialization (`to_bytes`, `to_bytes_in_project`). |
| `crates/core/src/adapters/lockfile/shape.rs` | Pre-pass JSON structural validator (`check`, `Walk`, `Role`, `Problem`) rejecting duplicate object keys at any nesting level and arrays placed where objects are expected. |

## Strict YAML foundation (`yaml.rs`)

`yaml::strict_options()` configures `serde_saphyr::Options` consistently for both frontmatter declarations and YAML configuration files:

- `strict_booleans: true` (rejects YAML 1.1 `yes`/`no`/`on`/`off`).
- `reject_unsupported_tags: true` (rejects custom `!tags` rather than silently discarding them).
- `merge_keys: MergeKeyPolicy::Error` (forbids `<<` merges).
- `duplicate_keys: DuplicateKeyPolicy::Error`.
- Single-document parsing (rejects multi-document streams).
- Frontmatter declarations and configs use `strict_scalar_options()`, which sets `no_schema = true` so bare numbers and booleans cannot silently coerce into strings. After a successful strict decode, `legacy_boolean_check()` checks for bare YAML 1.1 booleans in text fields.
- `WholeNumber(u32)` requires a nonnegative integer within the range of a `u32`. `StrictSchedule(Schedule)` reads a mapping and uses `WholeNumber` for `grace` when that key is present. In YAML, `!!int '2'` resolves to an integer, while `'2'` resolves to text. Lockfiles use JSON.
- `field_lines` and `field_lines_with` parse YAML (or JSON, as a YAML subset) once into a spanned tree to produce a `BTreeMap<String, (u64, u64)>` of 1-based line and column coordinates for diagnostics.

## Adapters and unified declaration validation (`adapters/mod.rs`, `declaration.rs`)

`Adapter` distinguishes formats solely by declaration capability:

- `Adapter::MdUtf8`: reads and writes on-file `source-sentry` YAML frontmatter.
- `Adapter::Opaque`: permits lockfile tracking only (used by default for PDFs and non-prose files).

> **Why adapters model declaration capability rather than file formats.** Formats such as PDF are conventionally replaced wholesale by a fresh export, which would erase embedded metadata or invalidate signatures; tracking them in a lockfile survives replacement. Making this an adapter policy rather than a hard-coded extension check keeps configuration flexible.

Both frontmatter and lockfiles deserialize through `RawDeclaration` and `Source` (a custom deserializer that emits exact field-level errors instead of serde's opaque untagged-enum failures), then call `RawDeclaration::validate` to construct and check a declaration. Writers check constructed declarations with `declaration::validate`. Both lockfile readers and writers check tombstones with `validate_retired`:

- **Site restrictions (`NotAllowed`):** `seal` is allowed only in `LocalLockfile`; `url` only in `RemoteLockfile`; `completed` and non-empty `renamed` lists are forbidden in `RemoteLockfile` declarations. Remote tombstones forbid `seal`, `completed` and `renamed`. In local tombstones `renamed` follows the live declaration's path validation.
- **Rename paths (`InvalidRename`):** Every `renamed[*].from` must start with `/` or `:/`, use canonical components, stay inside the repository, and never name a lockfile.
- **Owners (`BlankOwner`, `InvalidOwner`):** Rejects owner names that are empty, only whitespace or contain a control character. `model::OwnerProblem` holds this rule, which configs and the `--owner` option of `track` and `init` share.
- **Path sources (`Unpaired`, `Path`, `Duplicate`):** `oid` and `reviewed` must appear together or not at all; `path` must resolve via `model::resolve_project_source`; no two path sources may resolve to the same `RepoPath`.
- **Pattern sources (`Path`, `Duplicate`):** Remote patterns must start with `/` or `:/`; no two patterns may compile to the same rooted glob (via `model::SourceGlob::compile_project`); every `member.path` must resolve without duplicates inside the pattern.

## Frontmatter read and surgical rewrite pipeline (`adapters/frontmatter/`)

Frontmatter processing uses a **hybrid two-view strategy**: a raw byte-level line scanner (`scan.rs`) cross-checked against a lenient whole-frontmatter YAML parser (`whole.rs`).

```text
raw file bytes (&[u8])
        │
        ├─► whole::parse  ──► lenient YAML mapping (resolves aliases, records sibling (Node, Node) pairs & key lines)
        │
        └─► scan::locate  ──► raw byte scan (BOM, ---/..., quoted keys, per-entry continuation tracking)
                │
                ▼
         cross-check:
           • whole found 1 key  ─► scan must classify that exact line as Key(true) (else Ambiguous)
           • whole found 2+     ─► DuplicateKey
           • whole unavailable  ─► standalone scan (rejects duplicates, Unlocatable explicit/other lines, a key InsideValue that an unclosed quote or bracket may have opened, and a block with an UnclearEnd, such as a merge conflict marker)
                │
                ▼
         isolated parse of `source-sentry` block alone (strict_options + no_schema + anchor budget count)
                │
                ▼
         write_in_projects:
           • parse existing block first (never overwrite an unreadable declaration)
           • unchanged declaration? ─► return original bytes untouched (preserves internal comments)
           • otherwise splice emit::block() in place, preserving all sibling bytes, body, BOM, and EOLs
           • if whole parsed before ─► re-parse written bytes & assert after.others == before.others (else BreaksYaml)
```

Key guarantees of this design:

- **Other tools' keys stay untouched.** `scan.rs` operates directly on `&[u8]`, allowing non-UTF-8 sibling keys, custom YAML tags, or non-strict syntax in unrelated frontmatter keys without failing reads or mutating a single byte outside `block`.
- **Per-entry continuation isolation (`mark_continuations`).** Multi-line quoted scalars and flow collections are evaluated per top-level entry independently: a syntax error in a sibling key cannot swallow lines and hide `source-sentry`.
- **Anchor safety.** Parsing the isolated `source-sentry` block counts defined YAML anchors via `with_budget_report`. If whole-frontmatter parsing was unavailable and the block defines anchors, writing refuses with `BreaksYaml` because it cannot prove no sibling key aliases them. When whole-frontmatter parsing succeeded, post-write verification proves `after.others == before.others` (with floats compared by `f64::to_bits()`).
- **Exact block boundary (`block_end`).** Captures indented comments belonging to the declaration. After the last line of content, column-0 comments and everything after them belong to what follows. Trailing blank lines that contribute to a YAML scalar value belong to the declaration. Removing the last key leaves the empty `---` delimiters intact.
- **Insertion rules:** Refuses TOML frontmatter (`+++`), non-mapping frontmatter and a document that starts as UTF-16 or UTF-32 text does (`CannotInsert`); inserts fresh `---` delimiters after an optional UTF-8 BOM using the file's detected line ending (default LF).
- **Wide text is recognized, not read (`holds_wide_declaration`).** Only UTF-8 bytes are read as a declaration. UTF-16 and UTF-32 text is decoded only to say whether it holds one, so that discovery can warn about a declaration that does not count.
- **House-style emission (`emit.rs`):** Emits `source-sentry: {}` for an empty declaration; fixed field order (`reviewed`, `completed`, `renamed`, `classes`, `owners`, `schedule`, `sources`); 2-space indentation; flow sequences for `classes` and `owners`; single-quoted strings unless control characters or Unicode line/BOM characters require double-quoted escapes.

> **Why hybrid scanning + whole-YAML cross-checking instead of full YAML re-serialization.** Parsing and re-serializing the entire frontmatter would destroy sibling keys' formatting, comments, ordering, and line endings, and would break whenever another static-site generator puts custom YAML in frontmatter. Conversely, a line scanner alone could misidentify `source-sentry:` inside a multi-line value or break an alias referenced by another key. Cross-checking both yields byte-for-byte preservation alongside strict safety.

## Lockfile read and write pipeline (`adapters/lockfile/`)

Lockfiles use deterministic pretty-printed JSON (`SCHEMA = 1`) with relative keys for `LocalLockfile` and identity keys for `RemoteLockfile`.

1. **Early schema check (`check_schema`):** Reads the `schema` value with a map visitor that skips the other fields. For an unsupported schema, a syntax and duplicate-key check precedes the `UnsupportedSchema` error.
2. **Structural pre-pass (`shape::check`):** Walks raw JSON via `DeserializeSeed` and calls `deserializer.end()` to reject trailing bytes. Rejects duplicate object keys at every depth (`DuplicateKey`) and arrays where schema 1 requires an object. The typed parser reports unknown fields regardless of their values.
3. **Typed deserialization (`RawLockfile`):** Deserializes with `deny_unknown_fields` and `serde_path_to_error`. `RawTombstones` validates non-emptiness and chronological `retired.at` ordering (oldest first) inside its `Visitor` so errors report exact JSON positions.
4. **Key and declaration validation:** Local keys must be relative, canonical, non-empty and non-escaping (`local_key`). Lockfiles and bare `.yaml` files directly in `.source-sentry/remotes/` are refused as local keys. Remote keys must parse as `RemoteIdentity`. A key may coexist in both `documents` and `retired` (supporting path reuse after retirement).
5. **Canonical write (`to_bytes_in_project`):** Re-validates every key, declaration, and tombstone list so written output is guaranteed to parse back. `canonical_order` sorts `sources` by `declared()` (path before pattern on tie) and each pattern's `members` by `path`, while preserving caller order for `classes`, `owners`, and tombstones. `BTreeMap` backing guarantees alphabetical keys at every level with `serde_json::to_string_pretty` plus a trailing `\n`.

> **Why `shape::check` runs before `serde_json` typed deserialization.** Standard `serde_json` silently accepts duplicate keys (keeping the last—dangerous after a merge conflict) and serde's derived struct deserializers accept JSON arrays positionally in place of objects. The pre-pass closes both gaps.

## Modifying this subsystem

- **Adding a field to `Declaration` or `Retired`:**
  1. For a declaration field, update `RawDeclaration` and its conversion in `RawDeclaration::validate` in `adapters/declaration.rs`.
  2. Enforce declaration site restrictions in `validate_fields`, which readers and writers share. For a tombstone field, check its site restrictions in `validate_retired`.
  3. Emit the field deterministically in `adapters/frontmatter/emit.rs`.
  4. **If the field holds an object, or an array of objects, add its key to `Walk::child_role` in `adapters/lockfile/shape.rs`**—otherwise `shape::check` accepts an array written in place of that object.
- **Maintain strict YAML options everywhere:** Build parser options from `yaml::strict_options()` (plus `no_schema = true` when scalar typing matters) and use `WholeNumber` / `StrictSchedule` for integer fields.
- **Preserve frontmatter safety invariants:**
  - Never overwrite an unreadable existing frontmatter declaration.
  - Keep `scan.rs` operating on `&[u8]` and keep `mark_continuations` per-entry.
  - Preserve `(previous_project, previous)` vs. `(project, document)` separation during renames and cross-project moves.
  - Keep 1-based line arithmetic consistent (opening `---` is line 1; body index `i` is line `i + 2`; `whole.rs` counts the `\n` before a span's byte offset and adds `2`, since `serde_saphyr` also counts a lone `\r` as a line break).
- **Preserve lockfile write-side guarantees:** Always re-validate inside `to_bytes_in_project`, and do not sort `classes`, `owners`, or `retired` tombstones.
- **Keep `adapters` below `config` and `claims`:** `adapters/declaration.rs` compiles patterns with `model::SourceGlob::compile_project`, and the frontmatter adapter quotes values and reads scalars back with `yaml::quote` and `yaml::scalar_at`, because `config` and `claims` both build on `adapters`. Errors carry `model::Position`, printed with `Position::in_words` (`line L, column C`).
