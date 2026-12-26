# Configuration and Projects

`crates/core/src/config/` discovers project boundaries, parses and strictly validates project configuration and presets, checks cross-file declarations and import graphs, and produces an infallible `ConfigSet` whose resolved settings carry complete `Origin` provenance. When a project is loaded only to evaluate a citation, its context definitions and scoped rules are consumed as YAML without applying the policy schema.

For user-facing configuration rules, inheritance, and nested projects, see [`../how-it-works.md`](../how-it-works.md#configuration). For example configuration files, see [`../../structure/README.md`](../../structure/README.md).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/config/mod.rs` | Public facade and constants (`IMPLICIT_VERSION = 1`, `SUPPORTED_VERSIONS = &[1]`, `DEFAULT_TIME_ZONE = "UTC"`, `DEFAULT_CONTEXT = "default"`, `MAX_IMPORT_DEPTH = 32`, `MAX_EXPANDED_IMPORTS = 4096`, `BUILT_IN_DOCUMENT_TYPES`). |
| `crates/core/src/config/projects.rs` | Project boundary discovery (`project_roots`) and nearest-enclosing ownership lookup (`project_of`). `owns` answers for one project and rejects paths outside it first, which keeps a check of many projects fast. |
| `crates/core/src/config/error.rs` | Structured error types (`LoadError::{Backend, Invalid}`, `ConfigError`, `ConfigErrorKind`, with positions as `model::Position` printed `L:C` by `Position::compact`) carrying file, position, setting path, import chain, and remediation hints. |
| `crates/core/src/config/diagnose.rs` | Strict YAML deserialization (`deserialize`), `serde_path_to_error` setting rendering with `Spanned` `"value"` stripping (`render_setting`), source-text scalar extraction (through `yaml::scalar_at` and `yaml::tagged_scalar`), and actionable correction synthesis. |
| `crates/core/src/config/parse.rs` | Single-file parsing and validation (`parse`, `ConfigKind`, `Parsed`, `Located<T>`, `Define`, `Documents`, `SeriesDefinition`, `AdapterMapping`, `RuleMap`, `Converter`) using spanned raw serde shapes (`RawFile`, `Field<T>`, `Item<T>`, `StrictBool`, `StrictString`). |
| `crates/core/src/config/pattern.rs` | Compiles gitignore-style `PathPattern`s (translating character classes and literal braces to `globset`) and whole-path anchored `SeriesPattern` regexes (`VERSION_GROUP = "version"`). |
| `crates/core/src/config/load.rs` | Multi-file snapshot loading (`ConfigSet::load`, `ConfigSet::load_project`), path discovery (`discover`), eager/lazy reading (`Files::read`), cross-file declaration checking (`Declarations`), iterative cycle detection (`report_cycles`), bounded import expansion (`expand`), and paired-config import enforcement (`check_paired_imports`). |
| `crates/core/src/config/load/sharing.rs` | Outward cross-project preset lookup (`find_presets`), project definition assembly (`definitions`), defining-preset import-site and duplicate-definition validation (`validate`), and collection of unimported defining presets (`unimported`). |
| `crates/core/src/config/resolve.rs` | Infallible resolution queries on `ConfigSet` (`settings`, `remote_settings`, `root_status`, `root_of`, `nested_roots`, `is_eligible`, `adapter`, `owns`, `is_declared_context`, `series_cadence_position`) and resolved types (`DirectorySettings`, `RemoteSettings`, `Origin` (`BuiltIn` or `Config(ConfigOrigin)`), `Resolved<T>`, `Scope`). |

## Project discovery and configuration kinds

### Project boundaries (`projects.rs`)

- `project_roots(paths)` always contains `RepoPath::ROOT` plus every directory that holds a tracked `.source-sentry/source-sentry.yaml`.
- `project_of(roots, path)` returns the deepest root (maximum component count) that is a component-wise prefix of `path`. Every tracked path belongs to exactly one project.

### The four `ConfigKind`s (`parse.rs`)

| `ConfigKind` | Path pattern | Allowed keys |
|---|---|---|
| `Repository` *(displayed as "project config")* | `<project>/.source-sentry/source-sentry.yaml` | `version` *(required)*, `time-zone`, `define`, plus `imports`, `classes`, `owners`, `schedule`, `documents`, `rules`, `series`. |
| `Directory` | `<dir>/source-sentry.yaml` (outside `.source-sentry/`) | `root`, `inherit`, plus `imports`, `classes`, `owners`, `schedule`, `documents`, `rules`, `series`. |
| `Preset` | `<project>/.source-sentry/presets/<name>.yaml` (subfolders allowed) | `define`, plus `imports`, `classes`, `owners`, `schedule`, `documents`, `rules`, `series` (forbids `version`, `time-zone`, `root`, `inherit`). |
| `Paired` | `<project>/.source-sentry/remotes/<owner>.yaml` (direct children; the owner name must pass `model::is_owner_name`: ASCII letters, digits, `-`, `_` and `.`, not starting with `.`, and not a name that Windows reserves for a device, such as `con` or `com1`) | **Only** `imports`, `classes`, `owners`, `schedule`—both directly and transitively through imported presets. |

## Loading and validation pipeline (`load.rs`, `sharing.rs`, `parse.rs`)

```text
ConfigSet::load_project(snapshot, start)
  │
  ├─ 1. project_roots(paths) ─► project = project_of(&projects, start) ─► filter owned paths
  ├─ 2. discover(owned)      ─► project config, own_presets (+ .yml misnames), remotes, directories, lockfiles
  ├─ 3. sharing::find_presets─► walk enclosing projects innermost-to-outermost (nearer project wins)
  ├─ 4. Files::read          ─► eagerly parse project config, ALL own_presets, directories, remotes;
  │                             lazily load ONLY enclosing-project presets referenced transitively by imports
  ├─ 5. sharing::definitions & sharing::validate:
  │      • only project config may import a preset containing `define` (DefinitionImport)
  │      • no class or context may be defined twice across defining imports + project config (DuplicateDefinition)
  ├─ 6. Declarations::check  ─► verify every class & context reference is declared (`default` always declared)
  ├─ 7. check_imports        ─► missing presets (with .yml hint) + one cycle per strongly connected group
  ├─ 8. expand               ─► depth-first expansion preserving repetitions (MAX_IMPORT_DEPTH=32, MAX_EXPANDED_IMPORTS=4096)
  ├─ 9. check_paired_imports ─► forbid documents/rules/series in presets imported by paired remote configs
  └─10. Any errors? ─► sort by (file, position), dedup, return Err(LoadError::Invalid)
        Else        ─► infallible ConfigSet (including unimported defining presets for policy validation)
```

Project loading validates an explicit time-zone name against the bundled IANA database. Gate reports defer that check to evaluation so they can report the facts that do not require deadlines.

### Single-file parsing (`diagnose.rs` + `parse.rs`)

Every YAML config file passes through:

1. UTF-8 validation (`NotUtf8`).
2. `diagnose::deserialize::<RawFile>` using `yaml::strict_options()` + `no_schema = true` wrapped in `serde_path_to_error`.
   - **Spanned-shape invariant:** Every field in `RawFile`, `RawDefine`, `RawDocuments`, `RawAdapter`, and `RawSeries` is wrapped in `Field<T>` (`Absent | Null(Position) | Value(Located<T>)`) and every map value / sequence element in `Item<T>` (`Spanned<T>`), stopping at unspanned values (`Schedule`, enums). `RawContext` and `RawRule` span only their `rules` and `classes`; `fallback`, `facts`, `outcome` and the single classes of a rule have no position of their own. `diagnose::render_setting` strips the synthetic `"value"` path segment introduced by `serde_saphyr::Spanned`.
   - Type wrappers check the scalar type resolved by YAML, including supported explicit tags. Without a tag, a quoted scalar is text and a bare number or boolean has its own type.
3. Semantic conversion (`Converter`):
   - Rejects keys forbidden for `ConfigKind` (`ForbiddenSetting`) and explicit empty/`null` values (`EmptyValue`, while allowing an empty file and `cadence: null` / `reread: null`).
   - Validates kebab-case names (`ClassName::new`) for classes, contexts, and series, rejects owners that are blank or contain a control character, and validates import names (`check_import`: no `.yaml`/`.yml`, no leading `/`, no `\`, no `.`/`..`).
   - **Eagerly validates every written schedule** via `schedule::invalid_rules` (`InvalidSchedule`) and rejects any non-`Inherit` `reread` inside a series' own schedule (`RereadInSeries`).
   - Rejects `Fact::Fresh` (`FreshRule`) and empty `facts` (`NoFacts`) on scoped rules.
   - Compiles every `PathPattern` and `SeriesPattern`.

### Pattern compilation (`pattern.rs`)

- **`PathPattern`** implements case-sensitive, gitignore-style globs anchored at `anchor: RepoPath`:
  - Leading `!` (negation) is allowed only in `documents.ignore`; leading `#` is rejected; `\!` and `\#` escape literals; unescaped trailing spaces are trimmed.
  - Leading or interior `/` anchors to `anchor`; otherwise prepends `**/`. An unescaped trailing `/` sets `directory_only`. An escaped trailing `/` matches no path.
  - `translate` escapes `{` and `}` so braces remain literal, writes runs of two or more unescaped stars as `**`, and translates `[...]` character classes (including backslash escapes inside classes and all 12 ASCII POSIX classes) into `globset`'s escape-less grammar. It rejects unknown POSIX class names and reversed ranges like `[c-a]`.
  - Config and source patterns share a matcher that excludes `/` from character classes as well as from `*` and `?`.
  - `matches(path)` strips `anchor` and tests the relative path and its ancestor directories. A directory-only pattern tests only the ancestors.
- **`SeriesPattern`** compiles `source` first for clean error diagnostics, then `^(?:{source})$` anchored at `Series::anchor`, requiring a named `version` capture group.

## Effective resolution and roots (`resolve.rs`)

Because all validation completes during loading, every query on `ConfigSet` is **infallible**:

### Outside-in resolution (`ConfigSet::settings(directory)`)

1. Starts from built-in defaults (`*.md` → `MdUtf8`, `*.txt` → `MdUtf8`, `*.pdf` → `Opaque`, empty ignores).
2. Applies `Scope::Repository` (project config's expanded imports, then project config itself; anchored at `self.project`).
3. Walks `lineage(directory)` from project root down to `directory`, **truncating at the deepest directory config with `inherit: false`** (cutting earlier directory configs and their imports while keeping built-ins and the project config). Each remaining directory config applies its expanded imports, then itself, anchored at its directory.

Merge rules per setting:

| Setting | Merge rule |
|---|---|
| `classes`, `owners` | Replaced wholesale by the last config setting them. |
| `schedule.grace` | Resolved independently: omitting it inherits the previous value; supplying a whole number overrides it (no explicit `null` removal state). |
| `schedule.cadence`, `schedule.reread` | Each resolved independently via three-state `CadenceSetting`: omitted (`Inherit`) keeps the previous value, explicit `null` (`Remove`) clears an inherited schedule, and a supplied rule (`Set`) replaces it. |
| `documents.include` | Replaced wholesale by the last config setting it (anchored at the consuming config's anchor). |
| `documents.ignore` | **Accumulates**; `eligibility()` takes the last matching pattern (`rev().find(...)`), so `!` exceptions can re-include files inside an excluded directory. |
| `documents.adapters` | **Accumulates** after built-ins; `adapter()` takes the last matching mapping (`rev().find(...)`). |
| `rules` | **Accumulates** per context name, preserving each `Resolved<Rule>`'s `Origin`. |
| `series` | Keyed by `(scope, name)`: later definitions in the same scope replace earlier ones; distinct scopes coexist sorted by `(scope, name)`. |

`ConfigSet::remote_settings(owner)` applies the project config (with its imports and scoped `rules`) followed by the owner's paired config (with its imports).

### Documentation roots

`root_status(dir)` follows strict priority: `Explicit(bool)` > `Lockfile` (`true`) > `DirectoryConfig` (`false`) > `NotRoot` (`false`). Neither `root` nor `inherit` is ever inherited by child directories. `root_of(path)` walks upward inside `self.owns(path)` to the nearest root, and `nested_roots(root)` returns direct child roots where scans stop.

## Design rationale

- **Why upfront full validation produces an infallible `ConfigSet`.** Validating all owned configs, all owned presets (even unused ones), all written schedules, and the entire import graph at load time ensures broken configuration never lies dormant until a specific document happens to trigger it.
- **Why enclosing-project presets load lazily while own presets load eagerly.** A nested project should never break because of an unrelated broken preset sitting in an enclosing parent project that it does not import, whereas a project's own presets are part of that project's policy surface and must always be valid.
- **Why only the project config may import `define`-bearing presets.** Restricting `define` imports to `.source-sentry/source-sentry.yaml` keeps one authoritative definition site per project while still permitting shared classes and contexts across projects in a monorepo.
- **Why `inherit: false` keeps built-ins and the project config.** A subdirectory should be able to opt out of accumulated ancestor directory policies cleanly without losing project-wide defaults or lockfile authority.
- **Why `documents.include` replaces while `ignore` and `adapters` accumulate.** Replacing `include` lets a directory switch cleanly to a specialized set of extensions (such as YAML examples), while accumulating `ignore` and `adapters` with last-match-wins lets subdirectories narrow or refine broader rules. Allowing `!` exceptions to re-include files inside ignored directories intentionally departs from git's directory-pruning behaviour for ergonomic overrides.
- **Why import expansion preserves repetitions and enforces depth/count bounds.** Preserving listed order and repeated imports keeps last-wins semantics predictable. Bounding depth (`MAX_IMPORT_DEPTH = 32`) and expanded count (`MAX_EXPANDED_IMPORTS = 4096`) prevents exponential diamond blowups. The cycle check walks the graph iteratively so it can report one cycle per strongly connected group even in deep preset chains.
- **Why unknown POSIX classes and reversed ranges are rejected in `PathPattern`.** Where git silently matches nothing or a literal character, failing loudly turns subtle pattern typos into actionable diagnostics.

## Modifying this subsystem

- **Preserve the `Spanned` / `render_setting` invariant:** Wrap every new field in `RawFile` or a nested raw struct that needs a position in `Field<T>`, and every such map value or sequence element in `Item<T>`. Nothing below an unspanned value may be spanned. Breaking this breaks `diagnose::render_setting`'s `"value"` stripping.
- **Checklist for adding a top-level config key:**
  1. Add it to `TOP_LEVEL_KEYS`, `ConfigKind::allows`, and `ConfigKind::belongs_elsewhere` in `parse.rs`.
  2. Add it to `RawFile`, `Parsed`, and `Converter::file` in `parse.rs`.
  3. If forbidden in paired remote configs, also add it to `check_paired_imports` in `load.rs` so presets cannot smuggle it into a paired config.
  4. Apply it in `DirectorySettings::apply` (and `RemoteSettings` if applicable) in `resolve.rs` with full `Origin`.
- **Maintain nested-project isolation:**
  - Always gate paths with `project_of(&projects, path) == project` or `ConfigSet::owns`.
  - Anchor project-config patterns and series at `self.project`, never hard-coded `RepoPath::ROOT`.
  - Keep `unimported_definitions` populated for unused local presets with `define` so `evaluate` still validates their contexts.
- **Keep `report_cycles` iterative and `Node::imports` undeduplicated.**
- **Keep `PathPattern::translate` tested when upgrading `globset`:** `globset` does not interpret backslash escapes inside `[...]` and treats unescaped `{...}` as alternation; `translate` bridges those differences explicitly.
