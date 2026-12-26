# Mutations and Write Plans

`crates/core/src/mutate/` implements every state-changing operation (`attest`, `seal`, `retire`, `track`, `track --from`, `untrack`, `rename`, `init`, `migrate`) plus the read-only `diff` helper that shares source selection with `attest`.

Every mutation function in `crates/core` is a **pure planner**: it reads a `Snapshot` (plus `History` for `diff` and `rename`) and an `Inventory`, validates preconditions, computes any target file bytes in memory, verifies planned writes, and returns `Planned<Summary> { plan: WritePlan, summary }`. Once the command has approval, `GitRepository::apply_checked` stages the original plan. Before committing, the command validates the decision with a fresh snapshot. The check binds the relevant declarations, source membership, canonical values and required absences the planner used. A save after the corresponding input is checked is an ordinary later edit.

`crates/core/src/review.rs` and `crates/core/src/review/` hold the rules of interactive review, which decide what a `review` session presents and records through `attest`; see [Interactive review rules](#interactive-review-rules-review). The prompts, keys and screens stay in the CLI ([`cli-and-review.md`](cli-and-review.md#interactive-review-architecture)).

For user-facing mutation rules and confirmation semantics, see [`../how-it-works.md`](../how-it-works.md#what-changes-files). For how `WritePlan`s are executed atomically on disk, see [`git-backend.md`](git-backend.md#atomic-writeplan-execution).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/mutate/mod.rs` | Public facade, `Planned<T>`, and write-plan contract documentation. |
| `crates/core/src/mutate/repo.rs` | Shared `Repo` reader, `Placement`, `Placed` (a document with its placement, admitting only an on-file local document or a `LockfileEntry::{Local, Remote}`), `checked_reviewer` (rejecting blank names, control chars, and `@`), `default_reviewer` (`source-sentry.reviewer` before `user.name`, a blank value counting as unset), and lockfile path helpers, which check owner names with `model::is_owner_name`. |
| `crates/core/src/mutate/edits.rs` | In-memory `Edits` accumulator (`Loaded<T>`, `Fate`, and `Frontmatter`, whose `Carried` edit keeps the former path of frontmatter that travelled with its file): serializes, round-trip parses, drops unchanged files, marks newly emptied lockfiles for deletion, attaches each write's `Precondition` (absent, or present with its expected OID and `BytesHash`), and emits `WritePlan`. |
| `crates/core/src/mutate/lost.rs` | Refuses to create a lockfile that the snapshot lacks while git's index holds entries there that no declaration, rename chain or tombstone accounts for (`LockfileDeleted`), or lists it as unmerged (`LockfileUnmerged`). `Edits::finish` calls it for every lockfile it creates. Registration and `rename` also refuse to declare a document elsewhere while its entry stands in such a lockfile (`refuse_lost_document`). |
| `crates/core/src/mutate/verify.rs` | Post-plan verification (`Overlay<'a, S>` implementing `Snapshot`, `verify`): reloads configs and re-runs discovery across every touched project, and checks dependencies across project boundaries. A newly introduced fatal diagnostic refuses the plan. |
| `crates/core/src/mutate/error.rs` | Exhaustive, actionable refusal enum `MutateError` and expectation `Mismatch`, each message written once against a `RenderContext` (`error/context.rs`) that decides how paths and suggested commands are shown. |
| `crates/core/src/mutate/expectation.rs` | Reviewer approval bindings (`Expectation::{Present, Absent}`, `FromStr`, `Expectation::describe`, `compare`). |
| `crates/core/src/mutate/select.rs` | Shared source selection and observation (`Selection`, `Observed`, `SourceState`, `select`, `observe`) used by both `diff` and `attest`. Each selected name is a `Name`: given by a person, matching a source of either kind by its declared or rooted spelling, or declared, matching its exact spelling and kind alone. |
| `crates/core/src/mutate/diff.rs` | Read-only comparison of selected sources against attested baselines (`DocumentDiff`, `SourceDiff`, `EntryDiff`, `Baseline`, `Current`, `diff`). |
| `crates/core/src/mutate/attest.rs` | Records reviews of changes or explicit reconfirmations, whole-document rereads and one-time living-series completion (`attest`, `attest_with_mode`, `AttestMode`, `AttestRequest`, `AttestSummary`). |
| `crates/core/src/mutate/seal.rs` | Explicitly seals a local lockfile document into an immutable record (`seal`, `SealRequest`, `SealSummary`). |
| `crates/core/src/mutate/retire.rs` | Removes a local or remote lockfile entry and appends a sorted tombstone (`retire`, `RetireRequest`, `RetireSummary`). |
| `crates/core/src/mutate/declare.rs` | How a command spells a new source (`SourceSpec`), and the checks every new source passes, whether named on the command line or inherited by a series entry (`sources`, `resolved_pattern`). |
| `crates/core/src/mutate/track.rs` | The `track` entry point and its public types (`track`, `TrackRequest`, `Target`, `Registered`, `CarriedTombstone`). Re-exports the helpers its submodules share with `track --from`, `init`, and `rename`. |
| `crates/core/src/mutate/track/register.rs` | Resolves a request to a new registration or an extension, registers unclaimed documents, and confirms the result against rediscovery (`register`, `confirm`, `rediscovered`, `on_file_allowed`). |
| `crates/core/src/mutate/track/extend.rs` | Extends an existing claim in place, adding sources once and merging settings (`extend`, `add`). |
| `crates/core/src/mutate/track/lockfiles.rs` | Chooses the lockfile that lists a document and enforces lockfile split/merge rules, carrying tombstones (`lockfile_directory`, `prepare_lockfile`). |
| `crates/core/src/mutate/track/schedule.rs` | Refuses a requested grace period, cadence or reread schedule whose deadline cannot be computed (`deadlines_computable`). |
| `crates/core/src/mutate/track/declaration.rs` | Builds the unattested declaration a request describes, validating its sources through `declare::sources` (`declaration`). |
| `crates/core/src/mutate/succession.rs` | Inherits explicit settings and rebased sources from an earlier series member during registration (`inherit`, `Inherited`). |
| `crates/core/src/mutate/untrack.rs` | Selectively removes declared sources or patterns in place (`untrack`, `UntrackRequest`, `UntrackSummary`). |
| `crates/core/src/mutate/relocate.rs` | Moves claims across tracking modes, lockfiles, and remote owners (`track_from`), computing the settings preview and configuration changes. |
| `crates/core/src/mutate/rename.rs` | Updates declarations, provenance, and cross-project dependents after `git mv` (`rename`, `RenameRequest`, `RenameSummary`). |
| `crates/core/src/mutate/rename/sources.rs` | Rebases moved document sources/members/provenance and rewrites dependent claims across all projects (`rebase`, `update`). Collects the source errors that the document had before the rename (`moved`). |
| `crates/core/src/mutate/rename/validate.rs` | Pre-rename path checks (`paths`) and post-verification seal and living-series head integrity checks (`integrity`). |
| `crates/core/src/mutate/settings.rs` | Effective settings before and after a move (`SettingsPreview`, `Setting`), their comparison (`preview`), and destination project class validation (`validate_classes`). |
| `crates/core/src/mutate/settings/configuration.rs` | Normalized value comparison of project, directory, and remote configuration across relocations and renames (`ConfigurationChange`). It reads the project-wide values through `ConfigSet::project_settings` and destructures every settings type without `..`. |
| `crates/core/src/mutate/init.rs` | Adoption preview (`init_preview`) and atomic batch registration (`init`). |
| `crates/core/src/mutate/migrate.rs` | Raw-JSON schema detection (`schema_of`), validation, and migration entrypoint (`migrate`), which refuses an owner lockfile whose name discovery refuses. |

## Common planning pipeline

Mutating commands that edit files follow a common six-stage pattern with command-specific steps:

```text
1. Repo::new (+ checked_reviewer for actor-recording commands: attest, seal, retire, rename, and untrack when it completes a series entry)
        │
2. Preconditions & narrow TOLERATED fatal-diagnostic gate
        │
3. Domain edits in memory (Edits)
        │
4. Edits::finish ─► serialize ─► round-trip parse ─► drop no-ops ─► batch canonical_oids + BytesHash ─► WritePlan
        │
5. verify::verify ─► Overlay<'a, S> ─► reload ConfigSet + discover starting & touched projects ─► refuse higher fatal counts
        │
6. Command-specific post-checks (rediscovered placement, non-empty new patterns, rename integrity)
        │
        ▼
   Planned<Summary>
```

Not every command runs every step:

- Commands that record no actor (`track`, `track_from`, `init`, and `untrack` unless it completes a living-series entry) skip `checked_reviewer` while still using `Edits` and `verify::verify`.
- `migrate` currently validates schema 1 lockfiles through the adapters and checks discovery's diagnostics for their written schedules. It returns an empty `WritePlan` without invoking `Edits` or `verify::verify`.

### Narrow `TOLERATED` diagnostic gating

Commands refuse to mutate a document that carries fatal diagnostics (`repo.refuse_errors(doc, TOLERATED)`), tolerating only the narrow set of diagnostics that the command itself is designed to resolve or carry:

- `attest` / `diff`: `MissingSource` (still refused if that missing source is selected).
- `seal` / `track` (new & extend): none.
- `untrack`: `MissingSource`, `InvalidSourcePath`, `LockfileSource`, `InvalidPattern`, `SelfDependency`, `DependencyCycle`.
- `retire`: `MissingDocument`, `MissingRecord`, `MissingSource`, `InvalidSourcePath`, `InvalidPattern`, `SelfDependency`, `UndeclaredClass`, `DependencyCycle`.
- `relocate` (`track_from`): `OutsideAuthority`, `OnFileSource`, `MissingSource`, `InvalidPattern`, `SelfDependency`, `UndeclaredClass`, `DependencyCycle`.
- `rename`: `MissingDocument`, `MissingRecord`, and the errors of the document's own sources that `untrack` can resolve once the rename is recorded (`MissingSource`, `LockfileSource`, `InvalidPattern`, `SelfDependency`, `DependencyCycle`), plus the series errors of the old path (`InvalidVersion`, `SeriesOverlap`, `DuplicateVersion`), which a rename can resolve. `validate::integrity` refuses those that the new path has.

### Round-trip and overlay verification (`edits.rs`, `verify.rs`)

- **Round-trip parsing (`Edits::finish`):** Every serialized lockfile is immediately parsed again and compared with the complete canonical lockfile, including all declaration and tombstone values. Rewritten frontmatter is parsed again with `frontmatter::read_in_project` and checked for exact `Declaration` equality. A mismatch aborts with `MutateError::RoundTrip`.
- **Automatic lockfile deletion:** An existing lockfile transitioned to empty (`documents.is_empty() && retired.is_empty()`) becomes a `PlannedDelete`. A pre-existing empty lockfile (`original == current`) is left untouched (`Fate::Keep`), and a newly created empty lockfile is never emitted.
- **Dual optimistic locks:** Existing targets attach both their canonical git `ObjectId` (failing with `MutateError::NotCanonical` if non-canonical) and raw `BytesHash`.
- **Overlay re-discovery (`verify::verify`):** Wraps `repo.snapshot` in `Overlay<'a, S>` (applying planned writes and hiding planned deletes), reloads and validates the configs, and re-runs `claims::discover` on the starting project and each project touched by a planned write or deletion. It also builds dependency graphs for the original and planned snapshots from the claims of all readable projects. For projects outside the plan, it reads the settings needed for source discovery and uses their claims for the graph. To detect regressions, `introduced(before, after)` counts fatal diagnostics per key `(DiagnosticKind, Option<DocumentId>, Option<RepoPath>)` and refuses any excess in `after` with `MutateError::WouldIntroduce`. The key for document diagnostics follows the document across placement changes. A duplicate version is compared by its files instead, because the document it concerns can change when one file leaves the group. `verify_renamed` also follows the renamed document from its old path to its new one in dependency edges, and adds the edges of the patterns that match its old path, which discovery no longer finds once the file has moved. It does not count that document's source errors: `rename::sources::moved` resolves each source at both paths, and an error that the source did not have at the old path is introduced. A moved on-file declaration is already discovered at the new path, so the inventory alone cannot tell the two apart.

> The combined dependency graph catches newly introduced cycles and on-file sources across project boundaries. Evaluation-only invariants such as broken seals or living-series heads after an on-file rename are enforced by command-specific post-checks such as `rename::validate::integrity`.

A plan introduces a dependency cycle when it adds an edge whose two documents can reach each other after the write. The refusal shows a cycle containing that edge, including when the documents already belonged to a cyclic group.

## Command-specific mechanics and invariants

### `diff` and `attest` (shared selection and expectations)

- Both `diff` and `attest` share `select::observe`, ensuring identical `--source` selection semantics and identical expectation lists.
- Expectations format as `<path>@<oid>` (`Expectation::Present`) or `<path>@absent` (`Expectation::Absent`) and parse via `rsplit_once('@')` so paths containing `@` remain valid. When a file disappears from one pattern yet remains present in another selected source, `Expectation::describe` emits `Present`.
- `attest` checks supplied expectations strictly (`Mismatch::{Unexpected, Differs, Repeated}`). Without `--expect`, it binds the current working-tree selection and reports the bound expectations in `AttestSummary`.
- `attest` uses `AttestMode::Changes`. Compare each file with the oid recorded under **that declaration**. Overlapping sources can have distinct baselines for the same path. Unchanged files keep their reviews. A pattern gets a new review when its membership or a member's oid changes. `attest_with_mode` also accepts `AttestMode::Reconfirm` to renew every selected review. Both modes return the full selection for validation, even when the write plan is empty.
- Pattern sources carry their own `reviewed` timestamp alongside per-member reviews so removing a pattern's last file can be acknowledged without falsely setting whole-document `declaration.reviewed` (which only `--reread` updates). Unrecorded empty patterns are refused (`EmptyPattern`), and so is a selection with a file that git lists as unmerged (`UnmergedSources`). `SourceDiff::is_refused` describes both, so that `diff` prints no `attest` command for them. `recording_refusal` says when `attest` cannot write the file that holds the declaration (`NotCanonical`), for which `diff` prints no command either.
- **Living-series completion (`attest::CompletionCheck`):** Set once (`declaration.completed = Some(review)`) and never recomputed when a local member of a `Lifecycle::Living` series has all sources resolved and every unselected source is fresh.

### `seal` and `retire`

- `seal` requires a local lockfile entry (refusing remotes, on-file declarations, already-sealed records, any fatal diagnostic, and the living head of a `Living` series) and stores `Seal { at, by, oid }` with the document's canonical OID. Once sealed, `attest`, `diff`, `track` (extend), and `untrack` all refuse with `MutateError::Sealed`.
- `retire` moves a local or remote lockfile entry into `retired[key]` (refusing on-file declarations and living heads). A tombstone keeps seals and living-series completions, and a local tombstone also carries any `renamed` list. `insert_tombstone` maintains non-decreasing `retired.at` order via `partition_point` so repeated path reuse stays ordered even if system clocks move backwards. The document file itself is never deleted.
- When a present record's canonical OID differs from its seal, `RetireSummary` carries the current OID so the CLI can show both IDs in the plan before applying or previewing the retirement.

### `track`, `succession`, `init`, and `relocate` (`track --from`)

- **Extend vs. register (`track`):** `TrackRequest::target` is `None` when the caller names no placement. `register` resolves each request once: it extends an existing single claim in place when the request adds sources/classes/owners/schedule/url and its target is `None` or names the claim's placement; otherwise it registers at the target (by default the nearest local lockfile), and an existing claim refuses with `AlreadyClaimed`.
- **Lockfile splits and merges (`prepare_lockfile`):** Creating a nested lockfile refuses with `StrandedEntries` unless every parent-lockfile entry beneath that directory is moved together, and automatically carries descendant tombstones (`carry_tombstones`, refusing `TombstoneConflict`). Merging a nested lockfile upward requires moving all its entries together, carries its tombstones upward, and deletes the emptied nested lockfile.
- **Series succession (`succession::inherit`):** Registering a new member of a series with an earlier declared predecessor (including a sealed record) copies explicit `classes`, `owners`, `schedule`, and rebased `sources` while stripping all reviews, seals, and completion markers, then layers explicit CLI options on top.
- **Batch adoption (`init`):** Feeds all candidates from `init_preview` through `track::register` into a single `Edits` and single `verify` pass; any single refused candidate aborts the entire plan.
- **Relocation (`track_from`):** Atomically moves one or more claims between modes, lockfiles, and remote owners (across projects for remotes). Validates destination classes (`DestinationClass`), rebases sources/provenance across projects, computes both `SettingsPreview` and normalized `ConfigurationChange`s, carries split/merge tombstones and those of each document that moves to a lockfile, from whichever local lockfile holds them (a move to on-file leaves them in place), and refuses moving a record on-file (`RecordToOnFile`).

### `rename` (`rename.rs`, `rename/sources.rs`, `rename/validate.rs`)

- Runs after the file has moved. The old file must be absent from the snapshot and the new file must be present and tracked by Git. Either `git mv` or a filesystem move followed by `git add -N` satisfies this requirement. Loads **all** repository projects (`all_projects`) so cross-project dependents are updated in the same atomic plan.
- **Explicit `HEAD` provenance for on-file declarations:** Because the file already moved before `rename` runs, `origin` reads `old`'s committed frontmatter at `HEAD` via `history.blobs_at` and `history.blob` when its adapter carries declarations. The arrived frontmatter at `new` must match it identically, and `new` must have no independent declaration at `HEAD`.
- Appends `Rename { at, by, from }`, rebases the moved document's own sources/members/provenance, and updates every dependent across all projects:
  - Matching path sources are rewritten preserving `:/`, `/`, or relative spelling style.
  - Reviewed pattern members are rewritten if the pattern still matches `new`. If `new` already has a review in that pattern, the command refuses with `RenameMemberConflict`. An unmatched member stays in the declaration. The preview identifies it as `UnmatchedPattern` for live documents and `UnmatchedSealedPattern` for sealed records.
- Lockfile tombstones at `old` remain at `old`.
- **Post-verify integrity (`validate::integrity`):** Refuses other errors that the destination already had, such as a duplicate version, with `DocumentHasErrors`. Verifies sealed records still match `new`'s canonical OID (`BrokenSeal`) and ensures no `Living` series is left headless, with a missing head, or with a sealed head (`MissingHead` / `SealedHead`).

### `migrate`

Reads `schema` from raw JSON (`schema_of`) before full adapter parsing. If that value cannot select the current schema, migration checks for duplicate keys before reporting `UnknownSchema` or `UnreadableSchema`. It validates schema 1 lockfiles and returns an empty `WritePlan` with `SchemaReport`. An owner lockfile whose name breaks `model::is_owner_name` is refused with `InvalidOwnerLockfileName` before it is read.

## Interactive review rules (`review`)

`crates/core/src/review/` holds the rules that a `review` session applies, so that the CLI's line mode and full screen, and any other frontend, share one implementation. It performs no I/O: it reads evaluations, comparisons and a `Snapshot`, and its only change to the repository is a `WritePlan` that the frontend applies.

| File | Responsibility |
|---|---|
| `crates/core/src/review.rs` | Module documentation and the public facade. |
| `crates/core/src/review/queue.rs` | `Key` qualifies a document by project. `live` collects each live document’s outcome, eligibility, reread state, evidence and ancestors. `close` completes ancestors across projects. `queue` orders by outcome, dependency and document key. `queue_by_source` places the first changed path and its two versions ahead of the document key. Both report `Cycle` when no order exists and apply `Checkpoint::{Skipped, Reviewed}` suppression. The module also provides `outcomes` and `changed_sources`. |
| `crates/core/src/review/answer.rs` | What an answer records: `yes_rereads` (a plain yes rereads when the reread is due and no compared source changed), `records_reread` (a document without sources always records a reread), `reread_only` and `RereadOnly::{Due, NoSources}`, `takes` (which documents an answer given to several at once records), and the checkpoint rules `Checkpoint::reviewed` (bound to the review's expectations, not to a later reading) and `Checkpoint::stands`. |
| `crates/core/src/review/partial.rs` | A review of some sources alone: `selection` names the picked sources by their declared spelling and kind, and `narrowed` restricts the displayed comparison to them, deriving its expectations through `Expectation::describe` exactly as `diff` of that selection would. |
| `crates/core/src/review/undo.rs` | Taking an answer back: `Restore::capture` keeps each written file's contents before and after, `Restore::then` joins the writes of an answer given to several documents and marks files changed in between as interleaved, and `Restore::plan` builds the restoring `WritePlan`, refusing (`Unrestorable::Changed`) a file that is no longer as the answer left it, that the answer created, or that has no canonical oid. |

- **What the frontend keeps.** Facts as people read them, the reasons shown when a document returns, the confirmation of an answer given to every document (`Batch`), the closing summary, and applying plans (including mapping `ApplyError::Stale` to a refusal) stay in the CLI.
- **Bulk eligibility checks.** Before each write of an answer given to several documents, the line mode records a document only while it still qualifies for the queue (`eligible`), and the full screen only while it still takes the answer (`takes`). Each mode uses its own rule again in the pre-commit validator. A due-only approval also requires the item to remain due.

## Design rationale

- **Why pure planners + `WritePlan`:** Keeps `crates/core` deterministic and I/O-free (timestamps and actor names are explicit arguments), allows dry-run and interactive confirmation before touching disk, and ensures partial edits never occur on refusal.
- **Why `HEAD`-backed provenance instead of heuristic rename detection:** Git similarity detection can misattribute declarations across hand edits or empty files; verifying that an arrived on-file declaration matches `HEAD` at `old` proves exact lineage.
- **Why actor names reject `@`:** Lockfiles and frontmatter are permanent and may be published; excluding email addresses prevents personal addresses from leaking into history while still recording a reviewer distinct from the git commit author.
- **Why `rename` validates seal and series-head integrity separately after `verify`:** Discovery (`verify`) never hashes files against seals and cannot always tell if an on-file living head moved out of its series before discovery ran; `validate::integrity` closes both gaps.

## Modifying this subsystem

- **Keep planned edits behind `Edits::finish` and `verify::verify`.** Every command that writes or deletes files must go through round-trip parsing and overlay re-discovery before returning `Planned` (only read-only validators such as schema-1 `migrate` return an empty `WritePlan` directly).
- **Never read wall-clock time or git config inside `mutate`.** Pass `Timestamp` (truncated via `Review::new` / `whole_second`) and `Option<String>` actors explicitly and validate every actor through `checked_reviewer`.
- **Keep `diff` and `attest` sharing `select::observe`** so expectation generation and verification never diverge.
- **Audit `TOLERATED` lists when adding a `DiagnosticKind`:** Check `attest.rs`, `diff.rs`, `retire.rs`, `untrack.rs`, `relocate.rs`, `rename.rs`, and `verify::key`.
- **Place every new setting in `settings.rs` or `settings/configuration.rs`:** `preview` destructures `EffectiveSettings`, `ConfigSet::project_settings` destructures `ConfigSet`, and `configuration.rs` destructures `ProjectSettings`, `DirectorySettings`, `RemoteSettings`, `Series` and the definitions inside them, all without `..`. A new field breaks the build until it is compared or bound to `_`, so `track --from` and `rename` previews report every configuration delta. `mutate/tests/configuration.rs` pins each change's name and values.
- **Dependencies between `mutate`'s files run one way:** `track` calls `succession::inherit`, and both validate new sources through `declare`; `relocate` uses `rename::sources::rebase`, and both build previews from `settings`. What two sibling files share sits in a third file below both. The exception is `error`: `MutateError` carries `Expectation`, `Placement` and `Target`, while the files that define them return it.
- **Keep `rename::sources::rebase` for cross-project moves:** Never manually rewrite source strings without preserving `:/`, `/`, and relative conventions.
- **Remember `Overlay::canonical_oids` intentionally errors on planned files:** Planned bytes have no git canonical OID until written by the backend; compute any required OIDs from `repo.snapshot` before overlaying.
