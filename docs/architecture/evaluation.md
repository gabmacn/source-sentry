# Evaluation, Clocks, and Schedules

`crates/core/src/evaluate/` implements the pure evaluation engine behind `check`. Given a `Snapshot`, `History`, `ConfigSet`, `Inventory`, explicit evaluation instant `at`, and optional context name, it batch-hashes sources and records, dates drift and obligations from git first-parent history (following moves and explicit renames), computes change, reread, and series deadlines in IANA time zones, narrows cross-project citations without applying foreign policy contexts, propagates upstream facts, and judges every subject.

For the user-facing rules on clocks, schedules, reread schedules, and series windows, see [`../how-it-works.md`](../how-it-works.md#clocks-and-deadlines).

## Module map

| File | Responsibility |
|---|---|
| `crates/core/src/evaluate/mod.rs` | Public facade exporting `cadence`, `changes`, `clock`, `schedule`, `settings`, and `run`'s entrypoints (`check`, `context_errors`, `unloadable`, `unreadable_project`). |
| `crates/core/src/evaluate/settings.rs` | Merges a document's `Declaration` over `DocumentDefaults` into `EffectiveSettings` with per-field `SettingOrigin` attribution. |
| `crates/core/src/evaluate/schedule.rs` | `EffectiveSchedule`, `Deadline`, `DeadlineKind` (`Change`, `Reread`), `deadline`, and `reread_deadline`, re-exporting `ScheduleError`, `TimeZone`, `written_rules`, `invalid_rules`, and `add_days` from `crate::schedule`. |
| `crates/core/src/evaluate/schedule/recurrence.rs` | Re-exports `Recurrence` and `HORIZON_DAYS` from `crates/core/src/schedule/recurrence.rs` for the evaluation's schedule module. |
| `crates/core/src/schedule.rs` | Recurrence validation below `config` and `claims`: `ScheduleError`, `written_rules`, `invalid_rules`, and `add_days`. Configs and discovery validate every written schedule through it. |
| `crates/core/src/schedule/recurrence.rs` | `Recurrence` wrapping `rrule` (isolating `chrono`), strict date-only RFC 5545 validation, 400-year horizon (`HORIZON_DAYS = 146_097`), and lazy memoized expansion (`Arc<Mutex<Expansion>>`). |
| `crates/core/src/schedule/recurrence/week_numbers.rs` | Week-number selection for yearly rules with a negative `BYWEEKNO`, counted from the end of each week-numbering year. |
| `crates/core/src/schedule/zone.rs` | `TimeZone` wrapping `jiff` with bundled tzdb, exact case-sensitive IANA matching, `local_date`, and DST-safe `start_of_day`. |
| `crates/core/src/evaluate/cadence.rs` | Pure series cadence evaluator: overlapping `(d_{k-1}, d_k + grace]` windows, greedy earliest-window completion credits, and `overdue` vs. `missed` classification. |
| `crates/core/src/evaluate/clock.rs` | First-parent walk engine (`trailing_runs`), suffix-minimum timestamp dating, 24-hour `FUTURE_TOLERANCE`, `BlobLookup` path deduplication, `drift` / `drift_sources`, and `introduced_at`. |
| `crates/core/src/evaluate/run.rs` | Single-project pipeline (`check_within`), `Coverage` (`Project` vs. `Cited`), `unloadable`, `unreadable_project`, `judge_all`, `mark_awaiting_seal`, and unclaimed subject construction. |
| `crates/core/src/evaluate/run/changes.rs` | `Policy::resolve` uses `Scopes`, `series::roles` and `judge` to resolve obligations without clocks or source hashes. `Policy::changes_from` compares canonical subjects, effective settings and conditional outcomes. A target with an error is refused. `Policy::resolve_base` keeps the errors of a base, and `Policy::not_compared_with` names the lockfiles and documents whose policy they hide. |
| `crates/core/src/evaluate/run/projects.rs` | Public `evaluate::check`: transitive cross-project citation discovery, narrowed foreign evaluation, combined dependency graph, cross-project propagation, and final target judgment. |
| `crates/core/src/evaluate/run/model.rs` | Owned evaluation outputs (`Evaluation`, `Subject`, `DocumentSubject`, `LiveDocument`, `RereadClock`, `SourceReport`, `UnattestedPattern`, `Timing`, `RecordCheck`, `SeriesSubject`, `earliest`). |
| `crates/core/src/evaluate/run/scopes.rs` | Context selection and validation (including unimported preset contexts), IANA time zone validation, and per-evaluation `Scopes` + shared `Recurrence` cache. |
| `crates/core/src/evaluate/run/hashing.rs` | Deduplicates live sources and present sealed records into one batched `Snapshot::canonical_oids` call and maps `Canonical` diagnostics. |
| `crates/core/src/evaluate/run/clocks.rs` | Batches all drift queries into one walk (`history::drifts`) and all obligation/completion queries into one walk (`history::starts`), computing provisional deadlines and future-clock clamping. |
| `crates/core/src/evaluate/run/documents.rs` | `DocumentPlan`, the per-claim state between planning and finishing: a checked record, or a live document's pending source clocks and `DeclaredClock` (`Unattested`, `NeverReread`, or `Unneeded`). Re-exports its submodules. |
| `crates/core/src/evaluate/run/documents/plan.rs` | `Planner`: settings and schedule resolution, seal checks, live source classification, and clock requests. |
| `crates/core/src/evaluate/run/documents/lineage.rs` | `Elsewhere`, rename lineage construction for drift searches, and the declaring sites of a document across history (`sites`, `add_former_sites`). |
| `crates/core/src/evaluate/run/documents/finish.rs` | `Finisher`: answered clocks into timings, reread evaluation, and live facts and deadlines. |
| `crates/core/src/evaluate/run/documents/propagate.rs` | Upstream BFS propagation and `Fact::Fresh` assignment (`propagate`). |
| `crates/core/src/evaluate/run/history.rs` | Historical declaration predicates (`starts`, `drifts`), `(ObjectId, SiteKind, path, project)` blob parse cache, lazy per-commit remote owner listing, and conservative unreadable-file handling. |
| `crates/core/src/evaluate/run/history/provenance.rs` | `Provenance`, `Chain`, `Evidence`, `Link`: explicit rename boundary crossing during backwards walks for live documents, retired documents, and renamed cited sources. |
| `crates/core/src/evaluate/run/series.rs` | Series lifecycle checks (`MissingHead`, `SealedHead`), `awaiting-seal` marking, the planned cadence (`PlannedCadence`: none, invalid, or valid with its pending completions), multi-incarnation completion occurrence counting, and `next_deadline`. |

## Top-level evaluation pipeline

```text
evaluate::check(snapshot, history, configs, inventory, at, context)
  │
  ├─ 1. discover_cited(): fixed-point discovery of transitively cited foreign projects
  │      ├─ ConfigSet::load_cited() for each foreign project needed for citations or lineage
  │      │    • configuration errors in that project (e.g., a malformed preset) are
  │      │      reported when at least one current source cites the project
  │      └─ discover() on each loaded foreign project; collect cited document closure
  ├─ 2. Build Elsewhere index (target + all loaded foreign projects, for rename lineages)
  ├─ 3. check_within(target, Coverage::Project(context)):
  │      ├─ select & validate context (plus unimported presets) and IANA time zone
  │      ├─ hashing::hash()        ──► 1 batched Snapshot::canonical_oids call
  │      ├─ Planner + series_plans ──► collect clock Requests
  │      ├─ Requests::answer()     ──► at most 2 first-parent history walks (drifts + starts)
  │      ├─ Finisher               ──► timings, deadlines, rereads, own facts
  │      ├─ propagate() (intra-project) ─► mark_awaiting_seal() ─► series::finish() ─► unclaimed
  │      └─ sort/dedup diagnostics ─► judge_all()
  ├─ 4. Append `unloaded` foreign configuration errors; then for each loaded foreign
  │     project with cited documents, run document-level filtering & evaluation:
  │      └─ check_within(narrowed(foreign), Coverage::Cited(&cited_docs)):
  │           • no foreign context selected/validated, no rereads evaluated
  │           • series checked for awaiting-seal and the head only (no cadence clocks)
  │           • discovery diagnostics filtered by `concerns()`: only diagnostics
  │             about cited docs or unreadable ancestor lockfiles of cited docs are kept
  └─ 5. Cross-project finish:
         ├─ recompute combined dependency graph (detecting cross-project cycles / OnFileSource)
         ├─ propagate() over target + foreign subjects
         ├─ split foreign subjects into Evaluation::cited (never judged)
         └─ sort/dedup diagnostics ─► final judge_all() on target subjects
```

## Clocks and first-parent history walks

### Suffix-minimum dating (`clock.rs`)

`trailing_runs` walks `history.first_parent_walk(from)` **once** for a batch of predicates:

- Maintains `suffix_minimum = min(committer_time)` across all commits from `from` through the current commit.
- Deduplicates all active predicates' paths into one `History::blobs_at(commit, &paths)` call via `BlobLookup`, rebuilding `BlobLookup` whenever a predicate finishes.
- Each predicate stops on its first `false` commit, or at the commit where `RunPredicate::ends_at` completes its run; the entire walk ends as soon as no predicate remains active.

Outcome mapping per predicate:

| Walk result | For drift (`drifts`) | For obligations (`starts`) |
|---|---|---|
| False at `from` (`Run::Empty`) | `Drift::NotStarted` (uncommitted change) | `ObligationStart::NotStarted` (uncommitted) |
| Bounded at commit `C` (`Run::Bounded`) | `ClockStart { commit: C, timestamp: suffix_minimum }` | `ClockStart { commit: C, timestamp: suffix_minimum }` |
| Held to `FirstParent::Root` (`Run::ToRoot`) | `Drift::TimingUnknown` (attested OID never in history → immediate `timing-unknown`, `stale`, `due`, `overdue`) | `ClockStart` at root commit |
| Held to `FirstParent::Shallow` | `Err(ShallowHistory)` (operational exit `4`) | `Err(ShallowHistory)` (operational exit `4`) |

> **Why suffix-minimum dating with a 24-hour tolerance.** A commit cannot have landed later than a commit after it, so the suffix minimum automatically corrects an earlier future-dated commit as soon as a properly dated commit follows. A 24-hour `FUTURE_TOLERANCE` absorbs clock skew between a committer and a lagging CI runner; anything beyond 24 hours fails with `FutureDated` (exit `4`) rather than silently postponing deadlines.

Within that 24-hour tolerance (`start > at`), `ClockContext::clamped` clamps `due_from` to `min(deadline(at).due_from, deadline(start).due_from)` while leaving `overdue_from` un-clamped.

> **Why future-within-tolerance clocks clamp `due_from`.** Without clamping, a slightly future-dated commit on an unscheduled document would remain a notice on the pull request that introduced it and turn into a warning hours later on an unrelated pull request.

### Provenance across moves, lockfiles, and renames (`run/history.rs`, `provenance.rs`)

Every project evaluation executes at most **two** history walks: `drifts` (drifted path sources, drifted pattern matches, and removed pattern members) and `starts` (unattested declarations, unattested sources, patterns that match no file, newly added pattern matches, never-reread declarations, series completion markers, and the introduction of each drifted source or removed member, searched no further back than its drift).

To ensure moves and renames never reset clocks:

- **Mode and lockfile moves (`Site::former`):** Local documents inspect their current declaration site plus frontmatter (even if the adapter changed) and every ancestor directory's `source-sentry.lock`. Remote documents inspect their current owner lockfile first and lazily call `History::blobs_in` across projects' `.source-sentry/remotes/` directories only on commits the current lockfile does not settle. Where no current project settles such a commit either, they also read the owner lockfiles of former projects, whose markers were since removed. Those are found with `History::trees_in`, by searching that commit's tree for project markers; a directory whose tree ID is unchanged since the last search is not read again. A former project counts only at commits that hold its marker. Historical lookup also reads earlier owner lockfiles with names that current discovery refuses, so renaming one to meet the current rule preserves existing clocks.
- **Explicit rename lineage (`Provenance`):** `Declaration::renamed` chains are resolved into `Vec<Link>` (`from: RepoPath`), held in a `Chain`: `Unknown` before any chain is known, `Original` while the walk is still at the query's own identity (whose batched blobs still apply), and `Crossed` once it has followed a boundary. On each commit, if readable declarations no longer start with the chain's remaining links (meaning the latest rename marker did not yet exist), the walk pops the last link, switches to `link.from`, rebuilds candidate sites for the earlier path, and re-evaluates the **same commit** in a loop (handling multiple renames squashed into one commit or `A → B → A` cycles).
- **Rename lineage after retirement:** For completion dates, the query starts with the chain in that completion's tombstone. A source drift query can use a chain shared by all tombstones at the retired path. A matching historical tombstone or live declaration keeps that chain in effect. Without a stored chain to use, `Provenance` starts with an `Unknown` chain and adopts it from the historical live declaration.
- **Renamed cited sources (`Followed` + `Elsewhere`):** `Planner::lineage` looks up a drifted source path in both the current inventory and `Elsewhere` (all discovered foreign projects) so renaming or retiring a cited document never resets downstream drift clocks.
- **Patterns without files:** A pattern that matches no file and has neither members nor a review has no `SourceReport`, which always names a file. It becomes an `UnattestedPattern`, which makes a reviewed document `stale`. Its clock, `Condition::PatternSource`, starts where the pattern was declared, as an unattested path source's does. A reviewed pattern without files is not one, so an acknowledged removal stays `fresh`.
- **Pattern matching across history:** `Condition::Pattern` compiles historical patterns via `SourceGlob::compile_project`. It checks the canonical `rooted()` form and whether the glob matches the member's historical path, and `PatternMembership` says how the member is followed across edits of the glob. An unattested member (`New`) requires the file to exist in that commit. It also counts from an earlier glob that matched the file without recording it, unless the declaration still has that glob as a source of its own. A reviewed member (`Recorded`) counts wherever a historical pattern carries the same review, and can also match the current glob when the file is missing and the historical declaration still records that member. When a glob edit excludes a reviewed member (`Excluded`), the retained review links it to historical patterns. The drift walk considers both historical exclusion and the blob comparison, and the obligation walk bounds the start to when the member was recorded.

#### Conservative unreadable-file invariant

When an authoritative historical file (a current site or, after crossing a rename, the earlier path's own frontmatter or the nearest existing lockfile above it) fails to parse, `evidence.unreadable = true`:

- **Obligations and drifted sources** treat `unreadable` as `true` (moving the clock *earlier*, never granting extra grace).
- **Completions (`Sealed`, `Completed`)** treat `unreadable` as `false` (never crediting a completion earlier than provable).
- **Rename boundaries** are never crossed while `evidence.unreadable` is true.

## Schedules, time zones, provisional clocks, and rereads

### Time zones and DST (`schedule/zone.rs`)

`TimeZone` wraps `jiff::tz::TimeZone` against `TimeZoneDatabase::bundled()` with strict case-sensitive IANA name lookup so Windows and Linux always agree. `start_of_day(date)` handles DST edge cases explicitly:

- `Unambiguous`: midnight at the single offset.
- `Fold` (fall-back): the earlier midnight (`before`).
- `Gap` (spring-forward across midnight, or a skipped calendar day such as `Pacific/Apia` on 2011-12-30): the first instant at or after midnight following the transition.

The `display_*` methods write instants and dates for people in the project's zone and always name it (`2026-11-07 19:00 CET`, or `UTC-03` where the database has only an offset). Human output and messages use them rather than formatting a `Timestamp` or a `Date` themselves; `TimeZone::for_display` falls back to UTC when the configured name is invalid. `Evaluation::cited_display_zone` gives the zone of a cited document's own project.

### Recurrences (`crates/core/src/schedule/recurrence.rs`)

`Recurrence` enforces date-only RFC 5545 rules independently of `rrule` crate leniencies—rejecting `RRULE:` prefixes, time-of-day parts, `COUNT`, `UNTIL`, `BYWEEKDAY`, `INTERVAL=0`, `BYMONTHDAY` with `WEEKLY`, lone `BYSETPOS`, mixed plain/numbered `BYDAY`, and numbered weekdays outside `-4..=5` (`MONTHLY`) or `-52..=53` (`YEARLY`). It verifies `dtstart` itself is an occurrence of the rule. The maximum `INTERVAL` is 65,535, and each search is bounded by `HORIZON_DAYS = 146_097` (400 Gregorian years). Crossing `9999-12-31` yields `ScheduleError::OutOfRange` (operational exit `4`), while no occurrence within the horizon yields `ScheduleError::NoOccurrence` (configuration exit `3`).

`Scopes::cadences` shares one `Recurrence` (backed by a lazy `Arc<Mutex<Expansion>>`) across every schedule with the same `(dtstart, rrule)`.

### Change deadlines vs. provisional deadlines

- With `grace == 0` and no `cadence`: `due_from = start`, `overdue_from = start` (due and overdue immediately once committed).
- Otherwise: `earliest = local_date(start) + grace`; `due = cadence.next_on_or_after(earliest)` (or `earliest` without cadence); `due_from = start_of_day(due)`; `overdue_from = start_of_day(due + 1)`.
- Uncommitted changes (`Answer::NotStarted`) compute a **provisional** deadline from `at` (`provisional: true`). Provisional deadlines can trigger `due` / `reread-due`, but **never** `overdue` / `reread-overdue`.

> **Why provisional deadlines can be `due` but never `overdue`.** Without provisional clocks, an unscheduled document modified in the working tree would only emit `stale` (a notice) until committed, hiding immediate obligations during pre-commit checks. Never promoting a provisional clock to `overdue` avoids treating uncommitted work as already past a deadline.

### Reread schedules (`reread_deadline`, `Finisher::reread`)

- Applies to live documents in the target project (`Coverage::Project`) that have `schedule.reread` set, are not missing and are not `awaiting-seal`.
- Base instant is `declaration.reviewed.at` if ever reread, else the declaration's `Condition::Declared` clock (clamped to `at` if committed, provisional `at` if uncommitted). Stored `reviewed.at > at` is a `FutureReread` configuration error.
- Due date is the first occurrence strictly after `local_date(base)` (`next_on_or_after(local_date(base) + 1)`). Grace does not apply.
- Produces `Fact::RereadDue` and `Fact::RereadOverdue`, which **never** propagate to downstream documents.

> **Why reread schedules use separate facts and stored `reviewed.at`.** A reread schedule measures recency rather than source drift; separating it from `cadence` ensures adding a source later never silently changes a schedule's meaning, and keeping its facts separate prevents a pending reread from marking downstream documents `upstream-stale` when no content changed.

## Series cadences and lifecycle (`cadence.rs`, `run/series.rs`)

- **Lifecycle:** In a `Living` series, the newest member is `head` (must be present and unsealed, else `MissingHead` / `SealedHead`; without a present head the series is unjudgeable and its cadence is not evaluated); all earlier claimed members that are not sealed receive `Fact::AwaitingSeal`. In a `RecordsOnly` series, all claimed unsealed members receive `Fact::AwaitingSeal`.
- **Completion credits (`cadence::evaluate`):** Windows are $(-\infty, d_0 + \text{grace}]$ for window 0 and $(d_{k-1}, d_k + \text{grace}]$ for $k > 0$, closing when `today > last_day`. Committed completion markers (`seal` for `RecordsOnly`, `completed` for `Living`) are sorted stably by timestamp, deduplicated per entry identity (using `(RepoPath, incarnation_index)` so reused paths earn credit for each incarnation), and greedily credited to the **earliest** uncredited containing window.
- **`overdue` vs. `missed`:** The series is `overdue` when the newest closed window is uncredited and no completion landed after its `last_day`. All earlier uncredited closed windows (and the newest closed window once a later entry completes) become `missed`.

## Upstream propagation and `Fact::Fresh`

`documents::propagate` performs BFS over reversed dependency edges (terminating cleanly even in cycles):

- `Stale`, `Overdue`, `Unattested`, `TimingUnknown`, `UpstreamStale` → spread `Fact::UpstreamStale`.
- `Due`, `UpstreamDue` → spread `Fact::UpstreamDue` (which also implies `UpstreamStale`).
- `RereadDue`, `RereadOverdue`, and `AwaitingSeal` do **not** propagate.
- A live document receives `Fact::Fresh` if and only if its fact set is empty, its file is not missing (`Presence::Missing`), and none of its sources are `Missing` or `Unhashable`.

## Modifying this subsystem

- **Preserve the at-most-two-walks invariant:** Route all drift queries through `Requests::drift` and all obligation/completion queries through `Requests::start`. Never introduce per-document `History` loops.
- **Preserve the order of `propagate` and `mark_awaiting_seal`:** `propagate` runs *before* `mark_awaiting_seal` in `check_within`, allowing an unsealed series predecessor whose sources are fresh to carry both `Fact::Fresh` and `Fact::AwaitingSeal`. In `projects::check`, the second cross-project `propagate` strips `Fact::Fresh` if a foreign upstream is stale/due without wrongly re-adding `Fact::Fresh` to `awaiting-seal` documents.
- **Keep pattern clocks canonical:** `Condition::Pattern` compares compiled `SourceGlob::rooted()` strings so respellings and renames do not break pattern history matching. An edit that changes the rooted form must not restart the clock of a member that still matches, nor give an earlier date to a member that only the edited glob includes.
- **Treat removed pattern members as drift, not obligations:** Deleted and excluded members must use `Requests::drift` so removal neither resets an earlier drift clock nor masks `TimingUnknown`.
- **Keep unattested document clocks exclusive:** While `is_unattested` is true (`DeclaredClock::Unattested`), individual unattested sources and added pattern matches intentionally receive no separate clock slot; the document's declaration clock governs until the first review.
- **Preserve multi-incarnation series accounting:** Keep both `occurrence` counting in `series::completion_queries` and `(RepoPath, index)` keys in `series::windows` so retired-and-recreated paths earn distinct completion credits.
- **Always use `TimeZone::start_of_day` and `add_days`:** Never convert dates to timestamps with fixed offsets, and keep `ScheduleError::OutOfRange` mapped to `DiagnosticKind::DateOutOfRange` (`Operational`, exit `4`) rather than `InvalidSchedule` (`Configuration`, exit `3`).
- **Maintain `Evaluation::cited` isolation:** Foreign cited subjects must never enter `Evaluation::subjects` and must never be judged under either project's context.
