# CLI and Interactive Review

`source-sentry` (`crates/cli/`) is the command-line executable. It parses arguments, resolves `-C` and repository-relative paths, binds `source-sentry-core` to `source-sentry-git`, maps results to exit codes, formats human and JSON output, confirms mutations, and drives both the line-mode and full-screen interactive `review` sessions.

For user-facing command documentation, see [`../cli.md`](../cli.md). For workspace architecture and crate boundaries, see [`README.md`](README.md).

## Module map

### Top-level infrastructure

| File | Responsibility |
|---|---|
| `crates/cli/src/main.rs` | Process entrypoint, `clap` parsing (injecting the terminal emblem on TTY top-level help), color initialization, command dispatch, error rendering, and stdout flush verification (`output::finish`). |
| `crates/cli/src/cli.rs` | `clap` argument definitions (`Cli`, `Command`, shared flag groups) and order-preserving `--source` / `--pattern` extraction (`Cli::from_matches`, `ordered_sources`). |
| `crates/cli/src/commands.rs` | Central command dispatch (`run`), project scope adjustment for document-targeted commands, loading a command's configs and inventory (`load`, `load_project`) after refusing its project's invalid contexts (`valid_contexts`), second-truncated timestamps (`now`), and reviewer name fallback (`person`, and `default_reviewer`, which applies the core's `mutate::default_reviewer` to the names `GitRepository::reviewer_names` reads). |
| `crates/cli/src/workspace.rs` | `Workspace` wrapper managing `-C`, canonical vs. display roots (`root` / `root_shown`), effective working directory (`current`), project discovery (`projects`), lexical path normalization, and display formatting, including the git commands that hints advise (`git_command`) and where a diagnostic points (`location`). |
| `crates/cli/src/workspace/sources.rs` | Source specifier rebasing (`source_spec`), typed source selection (`selection`, `selection_from`), pattern spelling helpers, removals, and `--expect` parsing/display. |
| `crates/cli/src/output.rs` | Global color state (`set_color`, `full_colour`), `Printer`, `--quiet`-immune data output (`data`), `stderr` errors (`error`), styling helpers, and the `FAILED_WRITE` exit-code latch. |
| `crates/cli/src/quote.rs` | Cross-shell quoting (`shell_word`) for the commands that hints print for copying; it uses no other module, so every layer can quote. |
| `crates/cli/src/mark.rs` | Half-block terminal emblem (`MARK`, `SMALL`) and 24-bit RGB gradient shading (`Gradient`, `dressed`, `shaded`). |
| `crates/cli/src/describe.rs` | Shared human phrasing for subjects, facts, deadlines, source changes, deciding rules, config origins, and hints across `check`, `explain`, and `review`. |
| `crates/cli/src/exit.rs` | Exit code constants (`0`, `1`, `2`, `3`, `4`, `64`), `Failure`, `refusal_code`, error chaining, and `ApplyError` formatting. |
| `crates/cli/src/exit/render.rs` | Workspace-relative rendering of `ConfigError`, `Diagnostic`, `Refusal` problems, and a backend error's sources: `cause` writes the command an `AssumeUnchangedPlaceholder` advises through the workspace's `RenderContext`. |
| `crates/cli/src/exit/render/mutation.rs` | `WorkspaceContext`: the `RenderContext` that shows the core's mutation messages with workspace-relative paths and commands. |

### Command handlers (`crates/cli/src/commands/`)

| File | Responsibility |
|---|---|
| `apply.rs` | Shared mutation plan preview, `--dry-run` / `--yes` / `--quiet` precedence, interactive confirmation (`ask`), `GitRepository::apply_checked`, and intent-to-add follow-up hints. |
| `changes.rs` | Loads the exact base commit and target independently. Rejects a change of project, labels failures by snapshot and renders each changed subject with its effective policy differences. Errors of the base are listed with what they hide, and only those of the target stop the comparison. |
| `check.rs` | Policy gate evaluation, human and JSON report output (including JSON emission on unloadable configs), setup hints, untracked-file notes, nested-project notices, and diagnostic deduplication. Only the human report groups changes with unknown timing. |
| `check/projects.rs` | `check --all-projects` selects roots from the requested snapshot and calls the same evaluator for each at one instant. A local read failure produces a `project-read-failed` diagnostic. The command continues and returns the highest project exit code. |
| `explain.rs` | Deep inspection of a document, unclaimed file, series, or cited source file, including effective setting origins, clocks, cadence windows, rule judgments, and `Cited by` traversal. |
| `impact.rs` | Multi-project direct and transitive citation queries, stdin / `-z` NUL-delimited path parsing (with PowerShell text-pipe corruption detection), uncited inputs and partial-failure reporting. Only inputs whose project was searched enter the uncited list. |
| `diff.rs` | Unified diff rendering via `similar`, shared diff inputs for `review` (`versions`), round-trip selector disambiguation (`command_selector`), and copy-pasteable `attest` command generation. |
| `attest.rs` | Plans and applies `AttestRequest` (`--source`, `--expect`, `--reviewer`, `--reconfirm`, `--reread`). Preview and replay use the same `AttestMode`. The preview summarises unchanged files while both checks bind every selected file. |
| `records.rs` | `seal` and `retire` commands (`SealRequest`, `RetireRequest`). |
| `track.rs` | Document registration (`track`), placement relocation (`track --from --to`), and schedule parsing. |
| `untrack.rs` | Selective source/pattern removal (`UntrackRequest`). |
| `rename.rs` | Post-`git mv` declaration updates (`RenameRequest`) with case-exact disk verification (`find_exactly`). |
| `moved.rs` | What moving a document changes, as `rename` and `track --from` both preview it: the effective settings that change (`settings_preview`) and the rewritten sources and reviewed members (`source_changes`). |
| `init.rs` | Adoption preview and candidate registration (`init`), with fresh discovery to recheck the approved plan before applying it. Without roots, `Inventory::first_root_document` supplies an example for `track` outside the registration plan. |
| `migrate.rs` | Schema validation and lockfile migration (`migrate`). |
| `completions.rs` | Buffered shell completion generation via `clap_complete` (requires no repository). |

### Interactive review (`crates/cli/src/commands/review/`)

| File | Responsibility |
|---|---|
| `mod.rs` | Entrypoint (`require_terminal`, `run`), shared review data types (`Answer`, `View`, `Batch`, `BulkReread`, `Bulk`), and the `Interface` trait decoupling session logic from terminal I/O. |
| `state.rs` | Multi-project evaluation state (`State`), fatal diagnostic gating, and each live document's facts as people read them beside the core's reading of it (`Document`); the display of a `Key` (`Named`). The ordering and suppression rules it calls live in the core's `review` module. |
| `session.rs` | Stateful review engine (`Session`): expectation-bound immediate writes, cascade re-evaluation (`reload`), checkpoint bookkeeping, bulk batch assembly, session undo (`Step`, `undo`, applying the core's restoring plan), and line-mode loop. |
| `terminal.rs` | Line-mode `Interface` implementation built on `inquire`, respecting `--color` and mapping Ctrl-C / Esc / EOF to clean exit. |
| `render.rs` | Line-mode document and diff formatting (`PREVIEW_LINES = 40`, `Paint::{Styled, Plain}`). |
| `by_source.rs` | Groups queued source reports by repository path and both full object IDs. The same key identifies a displayed file, including an addition or removal. |
| `screen/app/browser.rs` | Navigates those groups and shares rendered diff rows among open documents. Each document retains its own comparison and expectations. |
| `changes.rs` | Shared diff row model (`Entry`, `Row`) and grapheme-cell-aware tab expansion (`TAB_STOP = 4`). |
| `banner.rs`, `opening.rs`, `closing.rs` | Emblem banner, opening summary, and two-part closing summary (`Part::Known` followed by in-place `Remaining` update after final evaluation). |
| `external.rs` | Editor (`VISUAL`, `EDITOR`, `core.editor`) and pager (`GIT_PAGER`, `PAGER`, `core.pager`) resolution and safe cross-platform command execution. |
| `screen.rs` | Full-screen `ratatui` + `crossterm` event loop, terminal setup/teardown (`take_over`, `hand_back`), panic mouse release, idle prefetching, and editor hand-off. |
| `screen/app.rs` | Pure, terminal-free TUI state machine (`App`): multi-select picking, two-step armed answers, diff caching, source commit history, undo log, modal overlays, what it keeps of the screen as drawn (`Drawing`), and the rows the changes and the document scroll through (`pane_rows`). |
| `screen/app/` | State and handlers for input, picks, the sidebar, the selected document and its sources, modal overlays, and recording and undoing answers. |
| `screen/draw.rs` | Cell-grid renderer: hit-target recording, hover states, and modal dialogs. It reads the state, and the state never uses it. |
| `screen/draw/` | Drawing routines for the header, sidebar, document and changes pane, confirmation questions, and modal overlays. |
| `screen/geometry.rs` | The layout both the renderer and the state measure with: `MINIMUM = (80, 20)`, `SIDEBAR = 30`, `WIDE = 200` side-by-side layout, the pane's sides and margins, and the changes and the document wrapped into rows. |
| `screen/text.rs` | Grapheme-aware text measuring in grid cells: widths, cutting to fit, and wrapping. |

## Standard command lifecycle

```text
argv ─► main::parse (clap) ─► output::set_color & Printer
                                    │
         ┌──────────────────────────┴───────────────────────────┐
         ▼ (no repo needed)                                     ▼
   completions                                          Workspace::open_current(-C)
                                                                │
                                                  set scope (project / document)
                                                                │
                                                  load configs + snapshot + core
                                                                │
                                     ┌──────────────────────────┴──────────────────────┐
                                     ▼ (read-only)                                     ▼ (mutation)
                     check / changes / diff / explain / impact                 apply::confirm_checked
                                                                                       │
                                                                      dry-run? ─► yes? ─► TTY confirm?
                                                                                       │
                                                                               GitRepository::apply_checked
                                                                                       │
                                                                          output::finish(exit_code)
```

### Workspace path resolution

`Workspace` separates canonical containment from user-facing display:

- `root` is canonicalized (`\\?\` on Windows) so repository-containment checks work reliably across symlinks and mount points; `root_shown` keeps git's un-prefixed path for diagnostics and external editors.
- `repo_path` joins relative arguments against `current` (honouring `-C`), lexically normalizes `.` and `..`, and strips the canonical root prefix via `repository_relative`. Only ancestors up to `root` are canonicalized; components *inside* the repository remain strictly lexical so symlinks and case-only renames retain their exact git spelling.
- `source_path` resolves leading `/` against the document's project root and `:/` against the repository root, refusing `//`.
- `parse_document` treats only the four recognized remote prefixes (`abstract:`, `google-drive:`, `canva:`, `miro:`) as `DocumentArg::Remote`, keeping Windows drive letters (`C:\...`) and colon-containing filenames as paths. A leading `./` forces a local path; `Workspace::document_argument` automatically prepends `./` when printing a path that starts with `-` or looks like a remote identity.

### Exit codes and output safety

| Code | Constant | `check` | Mutation commands | `changes` / `impact` / `explain` / `diff` / `review` |
|---|---|---|---|---|
| `0` | `SUCCESS` | Below `--fail-on` | Applied, no-op, or `--dry-run` | Completed (or quit in `review`) |
| `1` | `NOT_CONFIRMED` | `warn` outcome (at `--fail-on warn`) | Declined or non-TTY without `--yes` | Non-TTY in `review` |
| `2` | `REFUSED` | `fail` outcome | Domain refusal (`MutateError`) | Unmatched target (`explain`), domain refusal (`diff`), or startup refusal or refused answer (`review`) |
| `3` | `CONFIGURATION` | Config or integrity error | Config or integrity error | Config/integrity error (`impact` still prints partial results) |
| `4` | `OPERATIONAL` | Operational or write failure | Operational, `ApplyError`, or write failure | Operational or write failure |
| `64` | `USAGE` | Invalid CLI usage | Invalid CLI usage | Invalid CLI usage |

> **Why usage errors exit `64` rather than `clap`'s default `2`.** Exit `2` denotes policy failure in `check` and domain refusal in mutation commands. Reusing `2` for flag typos would cause CI scripts to misclassify invocation mistakes as failing checks.

> **Why stdout write failures override the exit code with `4`.** If a pipe breaks or a disk fills while writing a JSON report, returning exit `0` would silently mask truncated output. `output::FAILED_WRITE` latches the first write error and `output::finish` flushes `stdout` before exiting, forcing exit `4` whenever output was lost.

### Confirmation and `--quiet` precedence

`apply::confirm_checked` enforces a strict decision order:

1. Empty plan: print the result unless `--quiet`, then exit `0`. An
   explicit `--dry-run` prints even an empty plan under `--quiet`.
2. `--dry-run`: print the plan on stdout even under `--quiet` and exit
   `0` (takes precedence over `--yes`).
3. `--yes`: print the plan unless `--quiet`, then apply.
4. Interactive confirmation: require `stdin.is_terminal()` (otherwise exit `1`), print the plan (routing it to `stderr` under `--quiet`, and repeating it there when only `stdout` is redirected, so a user is never asked to confirm blind), prompt `Apply these changes? [y/N]` on `stderr`, and apply only on `y` or `yes`.

The command checks that the plan was written and flushed before asking for confirmation or applying the change. A failed write or flush of the question also stops the command with exit 4. Once staging succeeds, the command checks the inputs its approval depended on using a fresh snapshot. If those inputs changed, the staged files are discarded and the command exits 4 with a fresh-preview instruction. Existing confirmation-time refusals keep their own exit codes.

`output::data` ignores `--quiet` so structured outputs (such as `--format json`) remain intact; `output::error` always writes to `stderr`.

### Round-trip `diff` to `attest` binding

`diff` constructs an exact copy-pasteable `attest` command with `--expect` entries bound to the OIDs shown. Before emitting `--source <selector>`, `command_selector` verifies the selector round-trips cleanly through `Workspace::selection_from` (injecting `./` if needed so a path is never misparsed as a pattern of the same spelling). The selector is resolved from the directory where the command is meant to run, because `Workspace::selected_pattern`, which `untrack` shares, reads a relative pattern from there before it tries the declared spelling. `quote::shell_word` quotes arguments safely for both POSIX shells and PowerShell. In JSON mode, the emitted `attest` argument list is anchored to the document's project root using `/` or `:/` paths. When `attest` would refuse a selected source as it stands (`SourceDiff::is_refused`: an unrecorded empty pattern, or a source with an unmerged file), or when `attest` cannot write the file that holds the declaration (`recording_refusal`), `diff` emits no command, and the JSON `attest` is `null`. It is also `null` when `command_selector` finds no spelling that selects a pattern from the project root: a pattern without wildcards can be selected from a subdirectory by its declared spelling, while at the root each of its spellings also names a declared path to the same file, which `selected_source` refuses as ambiguous. The human command starts in the current directory, where the typed selector itself always qualifies.

## Interactive review architecture

`source-sentry review` shares one stateful engine (`Session` + `State`) across two user interfaces. The rules that engine applies live in the core's `review` module (`crates/core/src/review/`, see [`mutations.md`](mutations.md#interactive-review-rules-review)): the queue and its order, when a review records a reread, what a recorded or skipped answer suppresses, what a review of picked sources binds, and how an answer is taken back. The CLI keeps the interaction: prompts, the line mode's questions, the full screen, and every message.

- **Full-screen TUI (`screen.rs`, `screen/app.rs`, `screen/draw.rs`)**: Used by default when 24-bit color is available (`output::full_colour()` — disabled by `--color=never` or `NO_COLOR`), `--plain` is not set, and the terminal is at least `80×20`.
- **Line mode (`terminal.rs`, `render.rs`)**: Fallback using `inquire` prompts when `--plain` is passed, color is restricted, or the terminal is below `80×20`.

> **Why `Session`, `State`, and `App` perform no terminal I/O.** Separating session state (`session.rs`, `state.rs`) and full-screen UI state (`screen/app.rs`) behind the `Interface` trait and pure `App` methods lets automated tests exercise cascades, undo, batch confirmation, resize guards, mouse hits, and concurrent-edit races deterministically without PTYs.

### Multi-project queue and cascade re-evaluation

- `State::load_with` evaluates the starting project and every nested project, returning both `State` and the `WorkingTreeSnapshot` used to produce it. Any fatal diagnostic across those projects stops `review` before entering the session.
- `State::queue` calls `review::queue`, which orders pending documents by worst `Outcome` first, then topologically upstream-before-downstream within equal outcomes (refusing a cycle), and finally by path. Line mode queues due documents by default (`--all` includes pending non-due ones); full-screen displays all pending documents and labels non-due items `not due`.
- With `--by-source`, `review::queue_by_source` changes the last tie-break. Each interface rebuilds the comparison groups from the eligible queue after evaluation. Line mode remembers printed previews and their omitted line counts. The screen remembers fully visible comparisons when the reviewer acts on the document. Neither cache can mark another document seen for a batch, narrow a selection or authorise a write.
- Every review action (`y` or `r`) retains the declaration and its placement from the inventory it compared. Before planning the answer, the session checks that the declaration still matches, including previous reviews and rereads. It calls `mutate::attest` with `expectations: Some(compared.expectations)` and writes immediately through `GitRepository::apply_checked`. The validator checks the approved comparison per source, the planned write and any series completion. Batch writes also check the current eligibility of each approved item before it commits. An outdated answer refreshes the session. Undo checks that the written files still match the answer by bytes and the restore plan by canonical identity.

> **Why `review` writes immediately and exits `0` on completion or quit, unless an answer could not be recorded.** Interactive review is a human workflow rather than a CI gate. Persisting each confirmed answer immediately ensures Ctrl-C, quitting, or a crash never loses completed reviews, while the in-session undo log provides safe local reversal.

- If the planner refuses an answer for its document alone (`Written::Refused`), such as a pattern that matches nothing and was never attested, the session shows the reason and continues, for a single answer and within a batch. `Session` keeps the answer until a later one records what it covered; `Session::finish` returns the answers still kept as a failure after the closing, so the exit code reports them. A failed write (`Written::ItemFailed`) ends the session, after the other items when it happens in a batch. `Session::with_unrecorded` adds the answers still kept to the message of any error that ends it, whose exit code stands.
- **Reviewer check:** `Session::new` refuses an invalid `--reviewer` as `attest` does, through `check_reviewer`. For an invalid name from git's configuration, line mode refuses to start. The full screen opens, because its header can change the name, and holds no answer (`App::refuses_reviewer`) until the name is usable.
- If a source changed between rendering and confirmation (`ExpectationMismatch`), the write is refused (`Written::Changed`), state reloads, and the updated diff is presented.
- After every write or external editor session (`e`), `Session::reload` re-evaluates all traversed projects so downstream cascades appear immediately with explanatory `reasons`.

### Checkpoints, seen tracking, and reread protection

- If a validated answer produces an empty write plan, both interfaces advance without counting a review or adding an undo step. A document waiting only on an upstream review can still receive a session checkpoint so the same question does not repeat.
- **Checkpoints:** Line-mode skip (`n`) records `Checkpoint::Skipped(stamp)`, suppressing the document until a direct source changes. A whole-document review that remains pending (for example, while waiting on an upstream document) records `Checkpoint::reviewed`, pinned to the bound expectation OIDs—never freshly re-read OIDs—so a concurrent edit between write and reload still re-queues the document.
- **Seen tracking:** `Seen` records the expectations, baselines, declaration and local document text behind the question. Background prefetching and sidebar wheel-scrolling do not mark documents seen. Partial reviews or edits to the text, sources or declaration invalidate seen status so bulk approval (`a`) accurately reports unseen counts.
- **Document text:** The comparison supplies the same local bytes that the full screen can display. Review checks those bytes before staging and again before commit. Line mode can accept text changes with `--force`. The full screen asks for approval of the changed text while keeping the original answer and selection.
- **Reread isolation:** Bulk `Batch` partitions documents that can only be cleared by `--reread` (the core's `review::reread_only`, `RereadOnly::{Due, NoSources}`) so rereads are never silently recorded alongside source attestations without explicit confirmation.
- **Batch diagnostics:** The queue is still evaluated after each write. A confirmed batch defers errors outside the current item's document, project-wide settings and upstream dependencies. Each item with valid evidence and eligibility can record even when another item fails. The batch names each failure and reports remaining deferred errors after its writes. `BatchProblems::ends_session` separates the failures that end the session from planner refusals and changed evidence, after which it continues. When the session ends, the batch leaves the refusals to `Session::with_unrecorded`, so that each is named once.

### Session undo

Each applied write records pre- and post-write file bytes in a `Step`, through the core's `review::Restore::capture`. Batch actions merge steps via `Session::join` (`Restore::then`), flagging any path modified externally between writes as interleaved. Pressing `u` in the log overlay refuses an interleaved answer before reading the repository, then asks `Restore::plan` for a verified rollback `WritePlan` that checks current disk bytes against `after`, and applies it, refusing if a file was edited externally.

### Full-screen responsiveness and terminal safety

- **Caching and idle prefetching:** `App` compares documents against the current evaluation's `WorkingTreeSnapshot`, caches `Rc<Shown>` entries across reloads whenever stamp, outcome, facts, declaration, placement, and file text are unchanged, and prefetches upcoming documents inside `events()` whenever `event::poll(Duration::ZERO)` reports idle. Writes always open a fresh snapshot and enforce expectations.
- **Undersized terminal guard:** When the terminal shrinks below `80×20`, `App` (through `layout.fits`) blocks all input except `q` and `Ctrl-C` while preserving armed answers and modal overlays. Any unrecognized key (`Key::Other`) withdraws an armed answer without acting.
- **Terminal teardown guarantees:** `take_over`, `hand_back` (used around external editor launches), and `release_mouse_on_panic` guarantee raw mode, alternate screen, and mouse capture are restored on normal exit, errors, editor hand-off, and panics.
- **Two-part closing (`closing.rs`):** Immediately after leaving the alternate screen, `review` prints `Part::Known` (emblem, recorded counts, and `checking…`) if it fits the terminal's width, then runs a final `Session::refresh()` so external edits and cascades are reported truthfully. It then moves the cursor up to overwrite the `Remaining` line in place before printing `Part::Evaluated`. If `Part::Known` did not fit, the whole closing is printed after the refresh. Under `--quiet`, each part is printed plainly and nothing is overwritten.

## Notable design choices

- **One set of mutation messages (`exit/render/mutation.rs`).** Core mutation errors carry repository-root-relative `RepoPath`s, whereas CLI users expect paths relative to their working directory (and `-C`). The core writes each message once against a `RenderContext`; the CLI's `WorkspaceContext` supplies workspace-relative paths and commands, so a message cannot drift between the two. The core's match over `MutateError` has no wildcard, so a new variant fails to compile until its message is written.
- **Case-exact disk check in `rename` (`find_exactly`).** On case-insensitive filesystems (Windows and macOS), `Path::exists()` reports true for both the old and new spelling during a case-only `git mv`. Walking `fs::read_dir` and comparing exact `OsStr` component names distinguishes genuine renames from unmoved files.
- **PowerShell pipe guard in `impact -z`.** Windows PowerShell 5.1 converts piped native-command stdout into text lines and appends `\r\n`. `parse_paths` rejects a trailing line ending after the final NUL byte with a specific diagnostic rather than silently corrupting filenames. With `$OutputEncoding` set to UTF-8, the same shell also starts the stream with a byte order mark: line input drops one leading mark, `-z` refuses it when names follow, and the mark alone is empty input.
- **Safe external editor/pager invocation (`external.rs`).** File paths are never interpolated into shell command strings: Unix passes the path as `$1` to `sh -c`, and Windows passes it via `SOURCE_SENTRY_REVIEW_FILE` to `cmd /D /V:OFF /S /C`. A Windows command whose program is in single quotation marks, the form git documents for `core.editor`, is requoted for `cmd` first (`for_cmd`); every other command reaches `cmd` as written. Temporary pager files close their handles (`into_temp_path()`) before launching so Windows file locks do not block the viewer.

## Modifying this subsystem

- **Adding a CLI command:** Define `*Args` and the `Command` variant in `cli.rs` (the `clap` `debug_assert()` test catches conflicting flags), route scoping and dispatch in `commands.rs`, implement the handler under `crates/cli/src/commands/`, and use `apply::confirm_checked` for any file mutation.
- **Adding a `MutateError` variant:** Update both `exit::refusal_code` (exit `2`, `3`, or `4`) and the exhaustive match in `MutateError::display` (`crates/core/src/mutate/error.rs`).
- **Adding order-sensitive paired flags:** `clap` derive does not preserve relative interleaving between two distinct repeated flags; follow the `Cli::from_matches` + `ordered_sources` pattern used for `--source` and `--pattern`.
- **Extending full-screen `review`:**
  - Keep `screen/app.rs` and `session.rs` completely free of terminal/crossterm/inquire calls.
  - Translate keys in `screen::translate` (preserving Windows `KeyEventKind::Release` filtering and `AltGr` = `Ctrl+Alt` handling), respect `layout.fits`, register hit regions (`Target`) in `screen/draw.rs`, and update `keys_box` and `Overlay::scrolls` for any scrollable overlay.
  - Measure and wrap text using grapheme cell widths (`changes::expand_tabs`, `text::graphemes`), never byte lengths or `.chars().count()`.
  - Gate 24-bit ANSI styling behind `output::full_colour()`.
- **Printing paths and commands:** Always format user-facing paths with `Workspace::display_path` and `root_shown` (never canonicalized `root`), and quote shell arguments with `quote::shell_word`.
