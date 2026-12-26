# Policy, Impact, and Reporting

Three modules sit downstream of discovery and evaluation in `crates/core/src/`:

- **`policy/`** maps observed facts and classes to ordered outcomes and turns run summaries into CI gate exit codes.
- **`impact.rs`** answers inverse dependency queries ("which tracked documents cite these files?") quickly from declarations and configs alone.
- **`report/`** provides a stable, versioned JSON data-transfer layer with canonical key sorting and boundary project-relative path rebasing.

For user-facing semantics of facts, contexts, and gates, see [`../how-it-works.md`](../how-it-works.md#facts-contexts-and-outcomes). For example JSON payloads, see [`../../structure/report.example.json`](../../structure/report.example.json).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/policy/mod.rs` | Public facade for the four-step policy pipeline (`select_context` → `validate_*` → `judge` → `Summary::exit_code`). |
| `crates/core/src/policy/defaults.rs` | Loads compiled-in versioned default contexts (`DEFAULTS_VERSIONS`, `default_context`) using strict YAML options. |
| `crates/core/defaults/context-v1.yaml` | Version 1 built-in `default` context (`fallback: warn`; `stale`, `upstream-stale`, and `missed` → `notice`). |
| `crates/core/src/policy/select.rs` | Context selection (`select_context`, `ContextOrigin`, `SelectedContext`, `DEFAULT_CONTEXT_NAME`). |
| `crates/core/src/policy/validate.rs` | Validates every rule in a context or scoped rule slice against declared `ClassName`s (`validate_context`, `validate_rules`). |
| `crates/core/src/policy/judge.rs` | Per-fact and per-subject judgment with full rule attribution (`judge`, `Judgement`, `FactJudgement`, `Basis`, `RuleRef`). |
| `crates/core/src/policy/gate.rs` | Gate thresholds (`Threshold::{Warn, Fail}`), `ExitCode`, `Summary` tallies, and `USAGE_EXIT_CODE = 64`. |
| `crates/core/src/policy/error.rs` | Non-downgradable `ErrorKind` (`Configuration`, `Integrity`, `Operational`) and `PolicyError` / `RuleError` / `RuleProblem`. |
| `crates/core/src/impact.rs` | Read-only inverse dependency query (`impact`, `Searched`, `Reach`, `Impact`, `Reached`, `Match`) using `GlobSet` pre-filtering and BFS. |
| `crates/core/src/report/mod.rs` | Report schema constant (`SCHEMA = 1`), `to_json`, and re-exports. |
| `crates/core/src/report/changes.rs` | `ChangesReport` records the base and target revisions, selected context, differing fields, the errors of the base and the parts that they leave uncompared. `FieldValue` distinguishes paths and patterns from literal names when rebasing both sides. |
| `crates/core/src/report/common.rs` | Shared DTOs (`OriginReport`, `LocationReport`, `DiagnosticReport`, `RevisionReport`, `ClockReport`) and formatting helpers (`scope`); directories are written with `model::directory`. |
| `crates/core/src/report/check.rs` | `check --format json` DTOs (`CheckReport`, `GatesReport`, `SummaryReport`, `SubjectReport`, `DocumentReport`, `UnattestedPatternReport`, `SeriesReport`, `UnclaimedReport`). |
| `crates/core/src/report/all_projects.rs` | `AllProjectsReport` uses `Summary::include` to combine outcomes and errors. Each `ProjectCheckReport` adds its project name to the ordinary `CheckReport`. |
| `crates/core/src/report/diff.rs` | `diff --format json` DTOs (`DiffReport`, `DiffSourceReport`, `DiffEntryReport`, `BaselineReport`, `CurrentReport`). |
| `crates/core/src/report/impact.rs` | `impact --format json` DTOs (`ImpactReport`, `ImpactDocumentReport`, `ReachedReport`, `ImpactInputReport`) with per-document project rebasing. |
| `crates/core/src/report/projects.rs` | Boundary project rebasing (`to_project_json`, the `Rebase` trait and its implementation for every report type) from canonical repository paths to project-relative paths. |

## Policy pipeline (`policy/`)

```text
select_context(requested, declared, defaults_version)
        │
        ▼
validate_context (all declared contexts; configs check scoped rules as they load)
        │
        ▼
judge(context, scoped, classes, facts) ──► Judgement (per-fact attribution + max outcome)
        │
        ▼
Summary::exit_code(threshold) ──► ExitCode (Operational 4 > Config/Integrity 3 > Fail 2 > Warn 1 > Pass 0)
```

### Selection and validation

- **`select_context`** always loads `default_context(defaults_version)?` first, ensuring an unsupported `defaults_version` fails even when a repository-declared context is selected.
- `None` or `Some("default")` resolves to `declared["default"]` (`ContextOrigin::Repository`) if present—replacing the built-in context completely—or `ContextOrigin::BuiltIn { version }` otherwise. Any other undeclared name fails with `PolicyError::UnknownContext` rather than falling back.
- **`validate_context` and `validate_rules`** collect every problem in deterministic rule order: `RuleProblem::NoFacts`, `RuleProblem::TargetsFresh`, and `RuleProblem::UndeclaredClass`. Evaluation validates *all* declared contexts (not only the selected one) so broken inactive policy fails immediately. Scoped rules are checked earlier, when their configs load.

### Independent facts and worst-outcome judgment (`judge.rs`)

- Input facts are deduplicated and sorted via `BTreeSet<Fact>`.
- `Fact::Fresh` short-circuits unconditionally to `(Outcome::Pass, Basis::Fresh)`, even if unvalidated rules mention `fresh`.
- For every other fact, `context.rules` (`RuleRef::Context(i)`) are evaluated ahead of `scoped` rules (`RuleRef::Scoped(j)`). A rule matches when `rule.facts.contains(&fact)` and either `rule.classes.is_empty()` or any rule class appears in `classes`.
- The winning rule is chosen by maximum severity (`Outcome::Pass < Notice < Warn < Fail`), breaking ties by earliest rule in input order (repository context rules before directory/remote scoped rules). Every matching `RuleRef` is retained in `FactJudgement::matching` for `explain`.
- If zero rules match, `(context.fallback, Basis::Fallback)` applies. (Because `fallback` applies only when no rule matches, a scoped rule can lower an otherwise-unmatched fact below `fallback`, but can never weaken an already matching repository rule.)
- The subject's final `Judgement::outcome` is the maximum across its facts (or `Outcome::Pass` when no facts exist).

### Non-downgradable errors and gate precedence (`gate.rs`)

`ErrorKind` (`Configuration`, `Integrity`, `Operational`) is kept strictly outside `Fact` and `Outcome`. `Summary::exit_code(threshold)` enforces a fixed urgency hierarchy:

1. `operational_errors > 0` → `ExitCode::Operational` (`4`)
2. `configuration_errors > 0 || integrity_errors > 0` → `ExitCode::ConfigurationOrIntegrity` (`3`)
3. `failures > 0` → `ExitCode::Failure` (`2`)
4. `warnings > 0 && threshold == Threshold::Warn` → `ExitCode::Warning` (`1`)
5. Otherwise → `ExitCode::BelowThreshold` (`0`)

`Outcome::Notice` never exits non-zero under either gate (`Threshold::Warn` for the report gate; `Threshold::Fail` for the continue gate).

> **Why facts are independent rather than mutually exclusive stages.** If becoming `overdue` replaced `stale`, a document could escape a `stale → fail` rule at the exact moment it became more urgent. Judging each fact independently also allows `explain` to report the deciding rule behind every fact cleanly.

> **Why built-in `default` is version-pinned and replaced wholesale.** Pinning `defaults_version` prevents tool upgrades from silently shifting policy, while full replacement lets teams adopting Source Sentry soften defaults (for instance, demoting `unattested` to `notice`) without built-in rules bleeding through.

## Inverse dependency queries (`impact.rs`)

`impact(searched, inputs, reach)` answers which tracked documents cite any path in `inputs` using only discovery `Inventory` and `ConfigSet` slices—**no hashing, no history walks, and no policy evaluation**.

- **Indexing (`Index::new`):**
  - Deduplicates identical claims across inventories by `(document, declared_in, field)`.
  - Keys local documents by `(DocumentId::Local, owner_project)` (appearing at most once across searched projects) and remote documents by `(DocumentId::Remote, inventory.project)`.
  - A document is `sealed = true` only when *every* claim of it is sealed. Live documents index only live claims' sources; sealed records index all claims' sources.
  - Compiles explicit path sources into a `BTreeMap` and pattern sources into `SourceGlob`s plus a combined `GlobSet` pre-filter. The pre-filter reads `?` and each character class as `*`, and passes all paths through for patterns whose braces come with a globstar, an empty arm, or components that need normalizing. Every candidate is confirmed via `SourceGlob::is_match`, which enforces component boundaries and lockfile exclusion. Self-citations are excluded.
- **Traversal:**
  - Depth 1 records `Reached::Direct(matches)` for every input cited directly.
  - When `reach == Reach::Transitive`, BFS (`VecDeque`) expands only **live local** documents; sealed records and remote documents are terminal nodes. First-seen BFS insertion guarantees minimal depth and a single `Reached::Via(RepoPath)` link without diamond-graph explosion.
- **Ordering:** Sorted by `(sealed, depth, project, document)`—live documents first by depth, sealed records last.

> **Why `impact` inspects declarations and patterns rather than current evaluation state.** Evaluating hashes and history would be slow and misleading: a newly created file matching a pattern genuinely impacts a document even before `git add`, and a deleted literal source impacts the document even though it is absent from disk.

## Reporting and boundary path rebasing (`report/`)

All machine-readable JSON reports share `SCHEMA = 1`, `kebab-case` keys, and deterministic alphabetical key ordering via `serde_json::Value` (`BTreeMap` backing):

- **Baseline vs. situational fields:** Core schema keys always serialize (`null` when absent/unknown); situational fields (`awaiting-seal`, `record`, `stale-upstreams`, `due-upstreams`, `unattested`, `unattested-patterns`, `SourceReport::pattern`, `UnclaimedReport::inherit-from`, `DiffSourceReport::reviewed`) use `skip_serializing_if`.
- **`ClockReport` custom serialization:** `Idle` → `null`, `NotStarted` → `"not-started"`, `Started` → `{"commit", "since"}`, `Unknown` → `"unknown"`, `Failed` → `"failed"`.
- **`DiffReport::new` decoupling:** Accepts a `unified: impl Fn(&str, &str) -> String` closure so `crates/core` stays independent of diff-formatting crates. `Unattested` and `Unavailable` baselines diff against `""`; unchanged, binary, or non-canonical entries emit `diff: null`.
- **Boundary project rebasing (`report/projects.rs`).** Core logic uses canonical repository paths (`RepoPath`). `to_project_json` clones the report, calls `Rebase::rebase` with the target project and every project root, and serializes the result using `to_json`. Each implementation destructures its type without `..`, so a new field must be rebased or explicitly bound to `_`.
- **Paths and identities.** `rebase_path` handles file paths, `declared-in`, `inherit-from`, an unclaimed file's `root`, the `stale-upstreams`, `due-upstreams` and `import-chain` arrays, `directory:` scopes, resolved patterns, paths in expectations and local document names. A document's `mode` identifies remote subjects, and in the changes report its `remote` flag does. Without either, a name that parses as a remote identity stays unchanged. User-authored `declared` and `source` spellings, setting values, the `attest` argument array and `not-searched` also retain their original values. Each `LocationReport` uses the project returned by `project_of(roots, file)`.
- **Per-document rebasing in `ImpactReport`:** `ImpactReport::to_json` calls `to_project_json` with `self.start`; `ImpactReport`'s `Rebase` writes the inputs relative to that project and each `ImpactDocumentReport` relative to its own `root`.
- **Multi-project checks.** The CLI rebases `AllProjectsReport` in place to avoid cloning every check. Each entry keeps its repository-relative project name and rebases its contents against that project. Diagnostic locations keep the project that owns the file.

> **Why separate report DTOs and boundary rebasing.** Decoupling serialized JSON contracts from internal core structs keeps the schema stable as internals evolve, guarantees alphabetical key order, and lets core remain 100% repository-root canonical without scattering project-relative path formatting throughout domain logic.

## Modifying this subsystem

- **Never turn an error into a `Fact`:** Configuration, integrity, and operational errors must stay in `ErrorKind` so no context or scoped rule can downgrade them.
- **Keep `DEFAULTS_VERSIONS` immutable:** Never mutate `context-v1.yaml` in ways that shift existing policy semantics; introduce `context-v2.yaml` and register it in `policy/defaults.rs` instead.
- **Keep `GlobSet` paired with `SourceGlob::is_match` in `impact.rs`:** `GlobSet` is a pre-filter only and does not enforce Source Sentry's lockfile exclusion; never expand BFS through sealed or remote documents.
- **Decide each new report field in `report/projects.rs`:** A field added to a report type breaks the build until its `Rebase` implementation rebases it or binds it to `_`. Keep the destructuring patterns free of `..`, and keep user-written `source` spellings and `attest` command arrays untouched. `report/tests/pins.rs` pins the exact JSON of every report kind in nested projects.
- **Rebase each `ImpactDocumentReport` against its own `root`:** Each impacted document may belong to a different nested project.
- **Schema stability:** Renaming/removing JSON keys or changing field semantics requires bumping `report::SCHEMA`.
