# Changelog

All notable changes to Source Sentry are recorded in this file. The format
follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), and
versions follow [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).
The three crates, `source-sentry`, `source-sentry-core` and
`source-sentry-git`, are released together under one version.

## How this file is written

- Changes that have not been released yet go under `## [Unreleased]`.
- A release turns that heading into `## [<version>] - <YYYY-MM-DD>`, for
  example `## [0.1.0] - 2026-11-20`, and starts a new, empty `Unreleased`
  section above it.
- Within a section, changes are grouped under `### Added`, `### Changed`,
  `### Deprecated`, `### Removed`, `### Fixed` and `### Security`, in that
  order. Empty groups are left out.
- Each change is one bullet point, written for users rather than for
  contributors.

The notes of each release on the Forgejo releases page are taken verbatim from
that version's section, so a release cannot be made without one.

## [Unreleased]

### Added

- `check --all-projects` checks the starting project and every nested
  project under their own rules. It reports each result, totals the
  outcomes and errors, and returns the highest exit code. Use
  `--format json` to get all the reports in one object.
- `changes --base main` shows which documents gain or lose obligations
  and how their rule outcomes change, even when they pass today. Use
  `--rev` to compare two commits and `--format json` for scripts. A base
  with errors is compared as far as it can be read; the errors and what
  could not be compared are listed.
- `review --by-source` groups identical source comparisons and keeps a
  separate answer for each document. In the full screen, use `[` and `]`
  to browse changes and `n` to follow one change across documents.
- `attest --reconfirm` renews the review of every selected file and pattern,
  including unchanged ones. It can be combined with `--reread`.
- `impact --uncited` lists every uncited input from Git or standard input
  alongside the documents affected by the change.
- `review --plain --force` records answers even when a document's text
  changed after its question was asked, saying so for each.
- Local lockfile tombstones can carry an optional `renamed` list. `retire`
  preserves this history so a rename and retirement committed together keep
  the series credit and the drift dates of documents that cite the retired
  path. The schema remains 1. Older readers reject tombstones that contain
  the new field.

### Changed

- `attest` and interactive `review` keep the reviewer and time on unchanged
  files. A pattern gets a new review when a file joins, leaves or changes.
  The preview summarises unchanged files. A review that writes nothing no
  longer counts towards the session total or adds an undo step.
- An empty `check` points to `init`. Without a documentation root, `init`
  suggests a first `track` command and explains how to choose a root.
- `check` groups changed sources with unknown timing by document and
  explains first-parent history once. `explain` and JSON keep every path.
- `impact` shows up to ten uncited paths from Git or standard input by
  default. It groups files in unsearched projects separately.
- Source Sentry refuses an owner lockfile,
  `.source-sentry/remotes/<owner>.lock`, or a paired config whose owner name
  the commands could not write themselves: a name must use ASCII letters,
  digits, `-`, `_` and `.`, and must not start with `.`. Before, any name
  without `@` was read, such as `legal team.lock` or `.hidden.lock`.
- The `source-sentry-core` crate's modules form a strict layering, and the
  items that broke it moved down. `SourceGlob` and `PatternProblem` are in
  `model` instead of `claims`, and `directory` is `model::directory`
  instead of `report::directory`. `model::Position` replaces
  `adapters::Position` and `config::Position`; it has no `Display`, but
  `compact` (`L:C`) and `in_words` (`line L, column C`). Recurrence
  validation, with `ScheduleError` and `Recurrence`, lives in a new
  `schedule` module, and `evaluate::schedule` re-exports it. `Origin` is
  either `BuiltIn` or `Config`, and `Scope::BuiltIn` and
  `Origin::built_in` are gone. `SLUG_SHORT` is removed, since the command
  has no short alias.
- Values whose fields had to agree in the `source-sentry-core` crate are
  now types that cannot disagree. `PlannedWrite` has one `precondition`, a
  `Precondition` that is `Absent` or `Present { expected, read_hash }`,
  in place of `expected` and `read_hash`. `PathSource` carries
  `attestation: Option<Attestation>` in place of `oid` and `reviewed`; the
  written format is unchanged. `Canonical` is `Oid` or `Refused(Refusal)`,
  and `MutateError::NotCanonical` and `ApplyError::Unverifiable` hold the
  `Refusal`. `TrackRequest` names its placement with `target:
  Option<Target>` in place of `target` and `placement_named`.
- Each refusal of the `source-sentry-core` crate's `mutate` module is
  written once and shown through a `RenderContext`, which decides how paths
  and suggested commands read: `MutateError::display` takes one, and
  `Display` uses the repository's own spelling.
- The rules of interactive review are in a new `review` module of the
  `source-sentry-core` crate: which documents a review asks about and in
  what order, when an answer records a reread, how a review narrows to
  picked sources, and the plan that takes an answer back.
- The reviewer that `attest` and `review` record by default is decided by
  `mutate::default_reviewer` in the `source-sentry-core` crate.
  `GitRepository::default_reviewer` in the `source-sentry-git` crate
  becomes `reviewer_names`, which returns the configured names as git
  reads them, and `CommandStyle` and `set_command_style` are gone: advice
  to run a git command is carried as data, and the caller writes it.
- Reports of the `source-sentry-core` crate say which of their fields hold
  paths through a `report::Rebase` trait, which every report type
  implements field by field; `to_project_json` requires it.
  `ImpactReport` now serializes its documents with plain `Serialize` too.
- Configs, presets and frontmatter honour supported explicit YAML scalar
  tags before checking field types. For example, `!!str 123` is text and
  `!!int '2'` is an integer. Fields such as a context's `fallback` check
  the resolved type before looking up the name.
- Bare YAML 1.1 boolean spellings such as `yes` and `off` must be quoted or
  tagged as strings when used as text in configs, presets and frontmatter
  declarations.
- An explicit `grace: null` is refused in a config or declaration. Omit
  `grace` to inherit it, or write a whole number of days.
- Cadence and reread rules enforce the written form of numeric recurrence
  values. `INTERVAL` and `BYMONTH` reject signs, and numeric list values
  must fit their fields' digit limits. For example, `BYMONTH=001` is refused.
- `check --at` and `explain --at` require an RFC 3339 instant with seconds
  and a UTC offset. Fractions longer than nine digits are truncated to
  nanoseconds.
- `explain --context` rejects an unknown context with exit 3 even when the
  subject is a plain source. It still lists citations when available.
- `attest` checks selected source versions and pattern membership again
  before writing, with or without `--expect`. If either changed after the
  preview, it exits 2 and asks you to run it again for a fresh preview.
- `untrack --source` can repair a declaration that names its own lockfile
  as a source, while keeping the other sources and their reviews.
- `review` honours `NO_COLOR` even with `--color always`.
- In a source pattern, a brace alternative that is a whole `**` component
  now matches as the standalone pattern would, including zero directories:
  `input/{**,a}/leaf.rs` also selects `input/leaf.rs` and deeper leaves.
  Empty, `.` and `..` components inside an alternative are resolved as
  they are in a standalone pattern, after the declaration's own base
  directory is chosen, so a leading `/` in an alternative does not change
  that base, and an empty alternative matches as its standalone spelling:
  `{,a}b.txt` selects `b.txt` and `ab.txt`. A declaration is reported as
  invalid when any alternative would be refused written alone: one that
  leaves the repository, puts `..` after a wildcard, names the repository
  root, or leaves an empty pattern, as in `/{,leaf.txt}`. Typed patterns
  get the same invalid-pattern error and exit 3 whether written relative
  or rooted. Existing declarations may match additional files or be
  reported as invalid, and a declaration whose alternative contains a
  bracket class spanning `/` may lose matches.
- A source pattern ending with `/`, also through one of its brace
  alternatives (including an empty one, as in `dir/{,leaf.txt}`), is
  reported as an invalid pattern, also in existing
  declarations, instead of silently selecting the file without the
  slash. Remove the slash to name a file, or use a glob such as
  `dir/**` for the files beneath a directory.
- Under an explicit `!!null` tag, configs, presets and frontmatter accept
  only a conventional null spelling (`null`, `Null`, `NULL`, `~` or
  empty). Files with other text after `!!null` were accepted before and
  are now refused with exit 3.
- Repeated `-C` options apply in order, as in Git, instead of being
  refused, and an error names the step that fails.
- An explicit `--dry-run` prints its plan under `--quiet`, including when
  nothing would change.
- Dry runs add advisory notes for an ignored path, a sparse-checkout
  exclusion or a temporary index that would stop the write, and still
  exit 0.
- Errors for a write target that changed after the preview now tell you to
  run the command again for a fresh preview. The exit status is unchanged.
- Commands that create a file, such as a new lockfile, place it with a
  hard link so that it never replaces another file. On a volume that
  cannot make hard links, such as exFAT, these writes are refused with an
  error naming the limitation.
- Dates and times in human output are shown in the project's time zone and
  always name it, for example `2026-11-07 19:00 CET`. The headers of
  `check` and `explain` add the full name of the zone. JSON, lockfiles and
  frontmatter stay in UTC.
- A tracked document that has been deleted reads `not judged`, shows no
  deadline and is not counted, beside its `missing-document` error. So
  does a series whose cadence cannot be computed, or whose newest entry is
  missing.
- A source pattern that was never reviewed and matches no file keeps a
  reviewed document `stale`, instead of letting it read `fresh`.
- A duplicate version is an error of every entry that has it, in `check`,
  `explain` and the commands that change a declaration.
- `review` exits non-zero when an answer could not be recorded, also when
  the reviewer then quits. It goes on after such an answer and names it at
  the end.
- Commands refuse to recreate a tracked lockfile that was deleted only
  from the working tree, or to declare one of its documents elsewhere, and
  print the `git restore` command. Before, its earlier entries were lost
  silently.
- `attest` and `review` refuse a source that git still lists as unmerged.
- `untrack --pattern`, `diff --source` and `attest --source` read a
  relative pattern from the current directory first, as `track` does, and
  by its declared spelling if that finds nothing. The plan shows which
  pattern was selected.
- Owner names must not contain control characters, such as line breaks and
  tabs, in configs, lockfiles, frontmatter, `track --owner` and `init
  --owner`.
- An owner lockfile or paired config must not be named after a device that
  Windows reserves, such as `con` or `com1`.
- `track` refuses a grace period, cadence or reread schedule whose
  deadline `check` could not compute, and a blank `--url`.
- `track --remote` refuses a new identity while an owner lockfile that may
  already hold it cannot be read, in any project.
- `track` and `rename` refuse to put an on-file document, and `track` a
  new nested lockfile, where the nearest lockfile cannot be read.
- `track --on-file`, and a move to on-file, refuse a UTF-16 or UTF-32
  document instead of corrupting it.
- `init` refuses `--class`, `--owner` and `--yes` without paths or
  `--all`, since it would ignore them.
- An empty `classes:` in a rule and an empty `rules.<context>:` are
  configuration errors. `[]` still means any class.
- A config named `source-sentry.yml`, or a paired config that ends in
  `.yml`, is a configuration error that says to rename it, unless the
  `.yaml` file exists too.
- A merge conflict marker or stray line inside an on-file declaration is
  an `invalid-declaration` error. Before, the sources after it were
  ignored.
- In a source pattern, `?` and a character class match one character
  instead of one byte, so `docs/caf?.md` selects `docs/café.md`. Config
  patterns still match bytes, as git does.
- `impact -` reads the first path correctly behind a byte order mark. With
  `-z`, names after a mark are refused.
- `review` refuses an unusable reviewer name before a line-mode session
  starts, and asks for another in the full screen.
- In the JSON of `diff`, `attest` is `null` when `attest` would refuse the
  selection, and the text prints no command.
- A path typed in another letter case than git tracks is still refused, and
  the message now names the tracked spelling instead of advising `git add`.
- The plans of `track` and `init` name the inherited classes and owners that
  `--class` and `--owner` drop.
- `check --format json` names, under a document's `unattested-patterns`, the
  patterns that match no file and were never reviewed, when they keep the
  document stale.
- `review` goes on after a bulk answer in which one document could not be
  recorded, for example because a source pattern has never matched a file. As
  for a single answer, it exits non-zero if the document is still not
  recorded at the end.
- `check` warns (`empty-pattern`) about a `documents.include` pattern that
  holds a backslash and matches no tracked file, such as `docs\*.md`, and
  suggests the spelling with `/`. Before, it left the documents out
  silently.
- In the `source-sentry-core` crate, the `History` trait gains a required
  method, `trees_in`. `TimeZone` formats every date that people read, and
  `TimeZone::local_time` is gone. `Diagnostic::documents` and
  `Diagnostic::concerns` say whom an error is about. In the
  `source-sentry-git` crate, `PathCommit::committed` is a timestamp and
  replaces `date`.
- `git2` is updated to 0.22, which brings libgit2 2.0, and `serde_json`
  to 1.0.157. Repositories that store refs as `reftable` are still
  refused.

### Fixed

- In the full-screen `review`, a drag from one pick list into the other
  starts a new range. Before, a range begun with Shift+Down in the sidebar
  and continued by a drag over the sources picked the wrong files.
- A write that has to create a directory refuses it when it has become a
  symbolic link since the write was checked, before staging anything
  through it. Before, a temporary file could be written into the link's
  target before the refusal.
- The git commands that find the repository ignore replacement refs, as
  every other git command Source Sentry runs already did.

- Working-tree source hashes use nested Git attributes kept only in the
  index, including the stage-2 version during a merge conflict.
- Line-ending checks use Git's effective conversion rules, including for
  literal attribute values such as `text=set`. They compare encoded files
  after Git decodes them, so an encoded file with no CRLF disagreement can
  be reviewed.
- The CRLF repair commands target the selected repository, including with
  `-C`, and stage only the named file even if its name contains Git pathspec
  characters. For an unresolved merge, the advice shows how to stage the
  resolution before renormalising it.
- The advice for an unsupported clean filter in `diff` names the command
  `source-sentry check --rev HEAD`, which reads committed blobs.
- Repeated imports of the same preset count each written class or context
  definition once. Separate definitions of the same name still conflict.
- Preset diagnostics show the import chain for a broken preset or missing
  import. When several import cycles share presets, the diagnostic shows
  one example per group and warns that other cycles may remain.
- Type errors in context rules name the fields as written. For settings
  that take a fixed set of names, the advice lists valid names when the
  supplied value has the wrong scalar type.
- An invalid context in a project loaded only for a citation stays out of
  the citing project's gate. Errors in the cited project's settings that
  govern discovery or evaluation still apply.
- An invalid IANA time zone is reported before planning a write or
  explaining a document.
- A move validates policy contexts in every project it writes and reports
  pre-existing configuration problems as such.
- Write plans refuse new dependency cycles across projects and new
  cross-project citations of on-file documents, including when a rename or
  a move of the declaration would introduce them.
- Config patterns follow Git's matching rules for runs of three or more
  stars that form a whole path component and for escaped trailing slashes.
  Character classes in config and source patterns stay within a single
  path component.
- Case-collision warnings describe the possible filesystem collision found
  by comparing names in Unicode lowercase.
- Frontmatter declarations can be read and updated after sibling keys
  with YAML anchors or tags. Declaration-like text inside multiline
  siblings stays part of those values even when unrelated YAML is invalid.
  Blank lines that contribute to a scalar's value are preserved.
- `check` and `migrate` diagnose bare `.lock` and `.yaml` files directly in
  a project's `.source-sentry/remotes/` directory as having an empty owner
  name.
- Local lockfiles reject owner lockfiles as document keys.
- Lockfile diagnostics report a missing or unsupported schema before
  checking schema-specific fields, and identify unknown fields whose
  values are arrays. `migrate` diagnoses duplicate schema keys regardless
  of their order.
- `migrate` names an invalid owner lockfile and exits 3. It also validates
  the cadence and reread schedules written in local and owner lockfiles.
- `attest`, `seal` and `retire` report an unreadable local lockfile when
  it prevents them from finding the document's declaration. Adoption
  previews also point out unreadable lockfiles before suggesting
  registration.
- The suggested `track --from/--to` command for a stranded declaration
  points to the nearest lockfile with authority over the document.
- Commands that need a remote document's declaration point to the project
  where it is already tracked.
- `track` identifies the submodule containing a requested source, including
  when a source pattern's literal directory prefix confines it to the
  submodule.
- `init` and `track` announce a new documentation root only when the plan
  creates one.
- The working-tree `check` lists untracked documents with on-file
  declarations even outside documentation roots. Its staging advice for
  untracked metadata covers only files Source Sentry uses.
- `untrack`'s usage error explains how to stop tracking a lockfile document
  with `retire` or an on-file document by removing its `source-sentry` key.
- `rename` accepts a directory at the former file's path, or a file where
  the former path's parent directory stood.
- `rename` honours the old path's configured adapter when reading a
  committed on-file declaration.
- The `rename` preview explains that a sealed record keeps its reviewed
  pattern member as historical evidence when the renamed file moves out of
  the pattern.
- `seal` refuses to write if the record's canonical content changed after
  the plan was made.
- When a present record's current object ID differs from its seal, `retire`
  shows both IDs in the plan, including in a dry run.
- `init` rechecks adoption candidates after confirmation and refuses the
  plan if a candidate gained a declaration or ceased to be eligible.
- Write commands stop before changing files if the plan or confirmation
  question cannot be shown.
- Help and version requests exit 4 if the requested text cannot be written.
- A source's drift clock starts no earlier than the commit that introduced
  the source or pattern membership.
- Before the first commit, drift has unknown timing when the attested
  version is absent from history.
- An unattested citation keeps its original introduction date when the
  cited document is renamed, including across projects. Citing documents
  also keep their drift dates when a retired source is tracked again.
- A reviewed pattern member keeps its earlier drift date when it moves out
  of the pattern after a rename, including when the removed member is the
  only source from another project.
- Removing a pending source with `untrack` can complete a living-series
  entry when the sources it keeps are attested at their current contents.
- `check` and `explain` advise how to obtain full Git history when a
  required object is missing.
- The human output of `attest` and the last reread shown by `explain`
  display review times in the configured project time zone.
- Yearly schedules with negative `BYWEEKNO` count from the end of the
  week-numbering year to which the week belongs, including weeks that span
  New Year.
- Weekly `BYSETPOS` applies to the full week containing `dtstart` before
  the schedule discards dates earlier than its start.
- Invalid schedule start dates are reported as `invalid-schedule` at the
  written `dtstart` field. A reread deadline outside the supported calendar
  points to the reread schedule.
- A `future-reread` error is reported even for a document cited from another
  project. For historical checks, the advice explains how to select an
  earlier snapshot with `--rev` or an evaluation instant at or after the
  recorded reread with `--at`.
- Documents with missing or unhashable sources receive no judgement even
  if other sources are due. Human `check` reports show them as `not judged`
  and list unjudged records with their seal errors.
- For each document waiting on upstream review, the human `check` report
  names each due upstream document once and gives its deadline when known,
  even when several citation paths lead to it.
- `check` shows the `attest --reread` command when a reread is all a document
  needs, even under a context that gives the document a passing outcome.
- `explain` reports dependency cycles and invalid citations of on-file
  documents for each participating document.
- `explain` reports errors that prevent a series completion from being
  dated, with the same error exit code as `check`.
- `explain` says there are no source files to show when a declared pattern
  has no members.
- The heading of `diff` counts each changed file once, even when several
  sources name it.
- When `diff` cannot read the attested version, it shows any current text
  against an empty baseline and explains when the current file is missing,
  empty or binary.
- `review` presents a document again when a pattern gains a member just
  after the review was written. It also refreshes the comparison if an
  unreviewed pattern loses its last member before confirmation.
- For documents with the same outcome, `review` presents upstream documents
  first across project boundaries, including when only a reread is due.
- When a line-mode `review` batch fails, it names the document where it
  stopped and counts the reviews it already recorded.
- The full-screen `review` distinguishes an exhausted queue from finished
  work when a document still needs attention, such as a scheduled reread.
- `review` refuses an answer if the file changes before it can save the
  exact bytes needed to take the answer back.
- The full-screen `review` history includes merges that brought in source
  changes and follows a renamed source through its recorded former paths.
- Bash completes subcommand options again. PowerShell and Elvish complete
  them after global options such as `-C` and after a document path.
- A failed `-C` names the directory you asked to change to.
- Help for `--quiet` describes the errors, requested output and terminal
  interactions it keeps.
- Help for `rename` explains that a filesystem move followed by `git add -N`
  meets its tracked-path requirement.
- The README explains that full-screen `review` marks pending documents
  whose review day is still ahead. Line mode offers them with `--all` or
  when you name them explicitly.
- The command reference explains that `migrate` covers local and owner
  lockfiles in the starting project and runs separately in nested projects.
- The command reference explains that `impact` checks positional arguments
  for directories and takes paths from standard input and Git as given.
  The agent skill describes `impact`'s partial result and exit 3 when an
  error can hide a document.
- The configuration guide explains how presets supply classes and contexts
  and which settings a lockfile declaration can hold.
- The lockfile documentation clarifies that live declarations in owner
  lockfiles can contain an empty `renamed` list.
- The schedule guide documents the maximum `INTERVAL` of 65,535 and the
  400-year search for the next occurrence.
- The JSON report guide explains that configuration, integrity and operational
  errors fail both gates. The example gives the correct field and repair
  advice for an empty source pattern.
- A pattern member removed by narrowing the pattern in a commit is dated
  from that commit, and earlier drift is kept, instead of staying
  provisionally fresh.
- Writes that would add a document to an existing dependency cycle are
  refused, and the refusal shows a cycle containing the new citation.
- `explain` reports a dependency cycle for every document that takes part in
  it, not only for those on the shortest cycle shown.
- A configuration error in a project consulted only for the history of a
  removed pattern member no longer fails the citing project's check.
- The human report names a due upstream document and its known deadline even
  when the citation between them cannot be judged.
- Bash completion offers the intended command's options when an earlier
  argument, such as a directory given to `-C`, has a command's name.
- A bare `.source-sentry/remotes/.lock` or `.yaml` is refused as a key in a
  local lockfile, consistent with its treatment as an owner file with an
  empty name.
- Help and usage errors are plain under `--color never`.
- A wrong `dtstart` value is reported as `invalid-schedule` however it is
  written, including bare numbers and Boolean spellings.

- `check` reports a remote identity whose live entry and tombstones, or
  whose tombstones, are in owner lockfiles of different projects.
- An `--at` value outside the supported range gets its own usage error
  naming the supported UTC bounds, instead of being called invalid
  RFC 3339. The command reference documents the range.
- `check` says an upstream document is `overdue, timing unknown` on a
  dependant's line when that is why it is due, instead of showing a future
  date taken from another source.
- `explain` on a plain source whose project config is invalid also lists
  the direct citations it could read from other projects and names the
  project that made the search incomplete. The error and exit 3 are
  unchanged.
- When a bulk answer fails in line-mode `review`, the output names the
  reviews in that batch that were recorded, those that failed and those
  not attempted.
- In full-screen `review`, a held answer is withdrawn whenever the selected
  sources change, including by a drag that starts on a blank area.
- Retirement plans, including dry runs, explain why a record could not be
  compared with its seal, and still let you retire it.
- In a repository that stores refs as `reftable`, commands say that only
  Git's default `files` ref storage is supported, instead of showing the
  Git library's message.
- Rollback no longer overwrites an edit saved while it prepares to restore
  a rewritten file.
- Creating a file, or putting back a deleted file during rollback, never
  replaces a file that another program created at that path meanwhile.
  The command exits 4 and asks for a fresh preview, also when a directory
  has appeared there, or names the backup that holds the original bytes.
- `attest` and `untrack` ask for a fresh preview if a living-series entry's
  completion decision or retained source state changes during
  confirmation, instead of recording a completion that no longer holds.
- The command reference documents that `check`'s note on files outside
  Git's index names up to ten paths and counts the rest, explains how to
  move a whole project directory, and states that YAML dates are text
  (`!!str` is allowed, `!!timestamp` is not).
- `init`, `track` (also with `--from`), `untrack`, `rename`, `retire`,
  `seal`, `attest` and `review` check again, just before writing, the facts
  their approved plan relied on, such as a pattern's members, a source's
  content or a path that had to be free. If one has changed, they write
  nothing, exit 4 and ask for a fresh preview; interactive `review`
  refreshes instead, also when the question's declaration or its existing
  review was edited or removed, or a source, the document or the
  configuration changed, meanwhile. The checks that `init`, `attest` and
  `untrack` already made right after confirmation run first and keep their
  exit 2. An edit that does not affect the plan, such as an equivalent
  configuration change, is accepted.
- `review` refuses an undo whose written file no longer matches the answer
  it would restore, and keeps the answer, instead of ending the session.
- `review` no longer silently records an answer for a document whose text
  changed after its question was shown: line mode refuses the answer and
  asks again (or records it under `--force`), and full-screen mode asks
  whether to record it anyway or go back to read the document.
- When an item of a bulk `review` answer fails, both modes name the
  failing document and continue recording the remaining eligible reviews.
- `review` documents that a save to the lockfile by another program just
  before the write makes it ask the question again.
- Editing a source pattern no longer restarts the clocks of members it
  still matches.
- Adding or removing a nested project's marker no longer restarts the
  clocks of documents whose sources were respelled to name the same files,
  nor the clock of a remote document.
- A quote or bracket left unclosed in another frontmatter key no longer
  hides the declaration below it. A lone carriage return above the
  declaration no longer makes it unreadable.
- A lockfile that starts with a UTF-8 byte order mark can be read. A
  command that rewrites it leaves the mark out.
- `check` and `explain` warn when a UTF-16 or UTF-32 document holds a
  declaration, which is read only in UTF-8.
- On Windows, tracked files below a directory junction are read, as git
  reads them. Before, they counted as absent, and `check` could pass
  without judging anything.
- A project whose directory name holds glob characters, such as `pkg[1]`,
  recognises its own patterns, and `rename` keeps the files that they
  match. JSON reports show patterns with `..` inside braces in full.
- `impact` and `explain` report a lockfile or declaration that cannot be
  read because of an invalid start date.
- `explain` shows the error when a deadline cannot be computed, the errors
  of a series' own entries, and the errors that keep a document out of the
  evaluation, with the exit code that `check` gives.
- `explain` shows `Facts none` for a series with nothing wrong, and marks
  its retired entries.
- A grace period that leads past the calendar is reported where it is
  written, for each document that declares one.
- `check` and `explain` no longer suggest a `track` command that would be
  refused, nor renaming a retired file that is gone.
- The advice for a value that starts with `*` or `!`, a blank `--reviewer`
  or `--by`, and a pattern that matches nothing can now be followed as
  printed.
- `rename` accepts a document with an invalid or duplicate version, or a
  match with several series, when the rename resolves it. It no longer
  refuses because of a source that was already missing or a dependency
  cycle that already existed.
- The plan of `rename` says when a completed entry leaves its series and
  its window loses the credit.
- `rename` suggests `git mv` only when git would accept it, and names a
  lockfile that cannot be read.
- `track --from` moves a document's tombstones into the local lockfile
  that it joins, also from on-file.
- `untrack` says that a source is named more than once, instead of
  claiming that it is not declared.
- Failed writes name files relative to the current directory, and dry runs
  state every unwritable target.
- A refused change says that git ignores a new path, also when a file
  already exists there. Commands no longer say that they mark a file
  intent-to-add when git's index already holds it.
- Printed `git add` commands no longer stage other files when a path
  contains pattern characters. The advice to complete a shallow clone
  repeats the `-C` options, and printed words that begin with `=` are
  quoted, since zsh would replace them.
- The confirmation shows the plan on the terminal when only standard
  output is redirected.
- Control characters in owner and reviewer names, series patterns, urls
  and refused names are shown escaped, so they cannot imitate other
  output.
- Tables stay aligned beside names with wide characters.
- `review` shows review and commit times in the project's time zone, and
  lists the latest commits of a file that was never reviewed. The commits
  it lists no longer depend on the user's `git log` settings.
- `review` says when a pattern matches no file, and which project tracks a
  document that it cannot reach.
- On Windows, `review` starts an editor or pager whose path is in single
  quotation marks.
- The full-screen `review` shows long questions, notices and reviewer
  names whole, and its `?` box scrolls on a short terminal.
- When the terminal fails during the full-screen `review`, the reviews
  already recorded are still listed.
- In the full-screen `review`, going back from a batch because a document's
  text changed names the documents that were not recorded. Quitting at that
  question reports the failures that the batch had already found and exits
  non-zero.
- `diff --format json` no longer fails when a pattern selected from a
  subdirectory names the same file as a declared path. It shows the pattern,
  with `attest` as `null`.
- Bash completes option values that are file names with spaces or glob
  characters, and continues into directories.

## [0.2.0] - 2026-11-22

### Added

- `impact` lists the documents that describe given files: those whose
  sources name them, and those that cite those documents in turn, with
  sealed records listed as unaffected. It takes paths, `-` for paths on
  standard input (`-z` for NUL-separated ones), `--changed`, `--staged` and
  `--rev`, and writes text or JSON (`--format json`). It reads declarations
  only, searches the starting project and its nested projects, says which
  projects it did not search, and is not a gate.
- `explain` shows the documents that cite a file. A document or unclaimed
  file gains a "Cited by" section, and a file that is no document but that
  documents cite is explained as a source rather than refused.
- Reread schedules: `schedule.reread`, written as `cadence` is, gives the
  dates on which a whole document is due to be reread, so that a document
  whose sources cannot change, such as one without sources, no longer
  passes forever. It may be set wherever a schedule may, except in a
  series' own schedule, and is inherited; `reread: null` removes it. A
  document is due on the first date after its last reread, or after its
  declaration when it was never reread, and overdue from the next day,
  with no grace. Only `attest --reread`, or an answer in `review` that
  records a reread, resets it.
- The facts `reread-due` and `reread-overdue`, which the built-in `default`
  context warns on. They never spread to the documents that cite a
  document, and never make it `due`, `overdue` or `stale`.
- `track --reread <dtstart> <rrule>` writes a reread schedule, and
  `track --no-reread` writes `reread: null`, which removes an inherited one.
- In `review`, `y` records a reread for a document whose reread is due and
  whose sources did not change. The confirmation of `a` names the
  documents it can only record by a reread, those and the documents without
  sources, and records them, each as reread, only when the reviewer
  includes them: `r` in the full screen, or a question of its own in the
  line mode.
- `check` and `explain` print `attest <document> --reread` for a document
  whose reread is all it needs, and `explain` shows its last reread and its
  reread deadline.
- The JSON report gives the reread schedule among a document's `settings`,
  in the check report as in the impact report, and says with
  `"kind": "change"` or `"kind": "reread"` what the `deadline` asks for.
- The configuration error `future-reread`, for a whole-document reread
  dated after the check on a document with a reread schedule, since it
  would postpone the next reread.
- Lockfiles and frontmatter that use `reread` keep schema 1. Source Sentry
  0.1.0 refuses such a file as having an unknown field.

### Changed

- A document with a source that is missing or cannot be hashed is no longer
  `fresh`. It has no fact at all, as a sealed record that cannot be checked
  already had, beside the error that says why, and `check` and `explain`
  show it as `not judged`. The exit code is unchanged: the error decides it.
- The plan of `track` on a document that is already tracked now reads
  `Extend the declaration of <document> … With new sources unattested, it
  will read:`, followed by the whole declaration, existing sources
  included, instead of `Add to the declaration of <document>`, which made
  the existing sources look new.
- In `review`, neither `a` nor a plain `y` given to several picked
  documents records a document without sources any longer, since recording
  such a document records that it was reread whole: `a` records it only
  when the reviewer includes the rereads in its confirmation, and `r` takes
  picked ones. A `y` given to a single document still records the reread,
  and the full screen's question for it now says so.
- Dates and instants are now read and written with `jiff` instead of
  `chrono`, which has been declared unmaintained (RUSTSEC-2026-0543).
  Every instant Source Sentry has written reads back as before, unless its
  year is negative, but hand-written instants in lockfiles, frontmatter
  and `check --at` follow `jiff`'s rules. They may now use an offset
  without a colon (`+0100`), a comma before the fraction, no seconds
  (`2026-11-16T23:46Z`), or a bracketed time zone after the offset
  (`2026-11-16T23:46:37Z[Europe/Madrid]`), where the offset alone decides
  the instant. They may no longer have more than nine fractional digits,
  spaces around the value, `UTC` in place of an offset, or a signed year
  of fewer than six digits, such as `-0001`. A leap second, `23:59:60`, is
  read as `23:59:59`.
- An instant with a fraction of a second is written without trailing zeros,
  `2026-11-16T23:46:37.01Z` rather than `2026-11-16T23:46:37.010Z`, in
  lockfiles, JSON reports and frontmatter. Source Sentry records whole
  seconds, so only instants written by hand are affected.
- The messages for sealing a record that is already sealed, and for a clock
  whose commit is dated in the future, write instants as
  `2026-11-16T23:46:37Z`, as files do, rather than
  `2026-11-16 23:46:37 UTC`.
- A cadence's `dtstart`, in a config, in frontmatter or in a lockfile, and
  the start date of `track --cadence`, must be written exactly
  `YYYY-MM-DD`. Single-digit months and days, as in `2026-1-8`, and a sign,
  as in `+2026-12-01`, are no longer read. A value with a time of day, such
  as `2026-12-01T10:00:00`, is refused rather than cut down to its date.
- Dates must fall within the years -9999 to 9999, and instants within
  `-009999-01-02T01:59:59Z` to `9999-12-30T22:00:00Z`. A commit dated
  outside that range is an error, and a cadence whose next due date would
  fall after 31 December 9999 is a `date-out-of-range` error, where it used
  to suggest a start date that could not be written.
- The `source-sentry-core` and `source-sentry-git` crates use
  `jiff::Timestamp` and `jiff::civil::Date` in their interfaces instead of
  `chrono`'s `DateTime<Utc>` and `NaiveDate`. `TimeZone::local_date` and
  `TimeZone::to_local` no longer return a `Result`, `to_local` returns a
  `jiff::Zoned`, and `HORIZON_DAYS` is a `u32`. `model::parse_date` reads a
  `YYYY-MM-DD` date, and `model::whole_second` drops the fraction of a
  second from an instant.
- The `source-sentry-core` crate's interface grows with reread schedules,
  which breaks code that builds these values or matches them exhaustively:
  `Schedule` has a `reread` field, as do `DocumentDefaults`,
  `EffectiveSettings` and `report::SettingsReport`; `Deadline` has a
  `kind`, a `DeadlineKind`, and `report::DeadlineReport` a `kind` too;
  `LiveDocument` has a `reread`, a `RereadClock` with its `RereadBase`;
  `Fact` gains `RereadDue` and `RereadOverdue`, `DiagnosticKind` gains
  `FutureReread`, `ConfigErrorKind` gains `RereadInSeries`, and
  `mutate::Setting` gains `Reread`. It adds `schedule::reread_deadline`,
  `schedule::written_rules` and `schedule::invalid_rules`,
  `LiveDocument::change_deadline`, `LiveDocument::change_deadlines`,
  `LiveDocument::reread_deadline` and `Timing::deadline`, and
  `evaluate::SourceReport` has a `declared` field, the source as its
  declaration writes it. It also gains the
  `impact` module, with `impact::impact`, and the `report::ImpactReport`
  shapes that `impact --format json` writes.
- A cadence's rule no longer accepts `BYWEEKDAY`, a synonym of `BYDAY`
  that RFC 5545 does not have. A rule that uses it is a configuration
  error whose message says to write `BYDAY`; the occurrences are the
  same.
- Configs, presets and declarations in frontmatter refuse a bare number or
  boolean where text belongs, such as `owners: [123]`, and a quoted number
  or boolean where one belongs, such as `grace: '2'` or `root: 'true'`,
  instead of converting it silently. The message says how to quote the
  value.
- A review, completion, seal or rename entry that leaves out `by` is refused
  as malformed instead of being read as `by: null`. The value may still be
  `null`.
- A cadence's numbered `BYDAY` days are limited to -4 to 5 with
  `FREQ=MONTHLY` and to -52 to 53 with `FREQ=YEARLY`, as before, but the
  limits are now Source Sentry's own and documented, and a rule outside them
  is refused with Source Sentry's own message instead of the recurrence
  library's.
- While the window is too small for the full screen of `review`, only `q`
  and `Ctrl+C` act; other keys, the wheel and clicks no longer record or
  open anything unseen, and a held answer or an open box is still there when
  the window grows.
- In the full screen of `review`, a key it does not use, such as F1, Home or
  Delete, withdraws a held answer, as any other key does, instead of leaving
  it to be recorded by a later Enter.
- The list of this session's answers that `u` opens in `review` shows every
  answer that still stands, not just the newest ten, and scrolls inside its
  box with the arrow keys, Page Up, Page Down and the wheel, as the
  confirmations do.
- `Evaluation` in the `source-sentry-core` crate has a public field,
  `cited`, holding the documents of other projects that the evaluated
  documents cite, and a method, `upstream_subjects_of`.
- The `History` trait of the `source-sentry-core` crate replaces
  `files_ever_in`, which walked the whole history, with `blobs_in`, which
  lists the files of one directory in one commit with their blob IDs. The
  `source-sentry-git` crate adds `GitRepository::open_from_env`, which finds
  the repository as git does; `GitRepository::open` still ignores the
  environment.
- `check` reports a remote identity that owner lockfiles of two projects
  track at once as `double-claim`, in each of the projects, and `track`
  refuses to track an identity that another project already tracks. Moving
  it between projects with `track --from/--to` is unaffected.
- A `renamed` list in a remote owner lockfile is refused
  (`invalid-lockfile`), as `seal` and `completed` are.
- `Inventory` in the `source-sentry-core` crate has a public field,
  `elsewhere`, holding the remote identities that other projects' owner
  lockfiles track.
- Source Sentry uses the repository, working tree and index that git would
  use from the same directory and environment, so `GIT_DIR`,
  `GIT_WORK_TREE`, `core.worktree`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`
  and `GIT_ALTERNATE_OBJECT_DIRECTORIES` apply, and a printed `git add`
  stages the file in the repository that was changed.
- Started outside the working tree that `GIT_WORK_TREE` names, relative
  paths start at the working tree's root and are shown from it, as git takes
  them, so printed `git` and `source-sentry` commands run as printed.
- In a `pre-commit` hook, `check` counts the files of the commit in progress
  as tracked, and a command that would create a file under `git commit -a`
  or `git commit <paths>` is refused, since its intent-to-add mark would be
  lost.
- A starting directory inside the git directory, and a `GIT_COMMON_DIR`
  other than the repository's own, are refused with exit 4.
- `-C` refuses a path that is not a directory, as git does, instead of
  running from the directory that contains the file.
- `explain` shows under each subject the errors of its project that stop it
  being judged, such as an unknown `--context`, and exits 3 for them as
  `check` does, instead of exiting 0 with "not judged".
- Replacement refs made with `git replace` are not applied anywhere: the
  commit list of the review screen reads commits as stored, as the clocks
  always did, so every clone gives the same result.

### Fixed

- A relative source pattern now matches files in its document's own
  directory even when that directory's name contains `*`, `?`, `[`, `]`, `{`
  or `}`. Before, the name was read as glob syntax, so the pattern matched
  other directories or was rejected as invalid.
- A `.lock` file is no longer taken for an owner lockfile merely because its
  directory's path ends in `.source-sentry/remotes`, as in
  `archive/not.source-sentry/remotes/data.lock`. It can be a source and is
  matched by patterns.
- A `.source-sentry/remotes/<owner>.lock` file in a directory that is not a
  project root is no longer read as an owner lockfile of the enclosing
  project.
- A nested project's check now reports an enclosing lockfile that cannot be
  read, instead of passing without knowing whether declarations were
  stranded there.
- Diagnostics about a whole declaration, such as `missing-document` and
  `double-claim`, now give the line where the declaration begins.
- A preset that defines a context with an empty `facts` list is now an
  `invalid-context` configuration error even when no config imports it.
- A multi-line quoted or flow value in a document's frontmatter keeps track
  of its own lines when a later value is left unclosed, so a `source-sentry:`
  line inside a multi-line title is no longer mistaken for the declaration
  and rewritten.
- `rename` no longer lets you move the only entry of a `living` series out
  of the series, which left the series with no head while `check` still
  passed. It refuses, as `retire` does, and asks for a successor or for the
  series to be removed from its config first.
- `check` is fast again for series and documents on a cadence that started
  long ago, or that has a long backlog of missed windows. It no longer
  recomputes the cadence from its start for every search, or compares every
  entry and window with every other.
- In a nested project's JSON report, a source pattern outside the project is
  written `../src/*.txt` instead of `/../src/*.txt`, and a local path spelled
  like a remote identity, such as `abstract:guide`, is made relative to the
  project.
- Commands that messages suggest now run when pasted into the shell you
  started in. `rename`'s `git mv`, the `git add --renormalize` advice for
  CRLF line endings and the `track --from` advice of the on-file `seal`
  refusal honour `-C`, name their files after `--`, and carry every
  required argument.
- `diff --format json` writes an `attest` array that selects exactly the
  source it showed when run from the document's project root. Before, the
  array could be refused as ambiguous, and in a nested project the command
  could fail outright. `diff --help` now names that directory correctly.
- A file saved by another program while a write is being applied now fails
  the write and is kept, instead of being overwritten, even when only its
  line endings or the text inside `$Id$` changed. The same holds for a file
  saved after the command planned its changes, for example while it waited
  for confirmation. A short window right before the replacement remains.
- A write that fails part-way no longer undoes a file that another program
  saved after the write had changed it. The file is kept, and the failure
  names it.
- A directory above a file that becomes a symbolic link while a write is
  applied now fails the write. On Unix, a permission change made during a
  write is kept.
- A regular file that replaces a tracked symbolic link is now hashed as git
  would add it. Where git checks symbolic links out as placeholder files
  (`core.symlinks=false`, the Git for Windows default), an edited
  placeholder is hashed as `git add` stores it: line endings are converted
  under `text`, `working-tree-encoding` and `ident` are applied, and a clean
  filter is refused as for any file. An unedited placeholder keeps the oid
  the index holds. An edited placeholder marked `assume-unchanged`, which
  git does not compare, stops `check` with exit 4 and the command that
  clears the mark.
- A source in a merge conflict is classified by the file on disk. A regular
  file beside a link or submodule stage is hashed as `git add` stores it
  and is no longer reported missing, and CRLF kept in the index is
  reported exactly when `git add` would keep it.
- `check` now evaluates only the cited document of another project and what
  it depends on. It reports that project's configuration errors and the
  errors met while hashing the cited document's sources, which were
  dropped before, and a fault in an unrelated document of that project no
  longer stops the check.
- A document that cites a renamed document, in its own project or another,
  now keeps its drift clock, deadline and facts across the rename, instead
  of losing the date or moving it later. It keeps them after the renamed
  document is retired, too.
- A document that is overdue because a change could not be dated no longer
  calls the future deadline of its other sources missed. Its line reads
  `overdue, timing unknown` until that deadline has passed.
- Config patterns such as `documents.ignore` now read braces literally, as
  `.gitignore` does. `{a,b}` alternation is for source patterns only.
- Character classes in config patterns read escapes as `.gitignore` does:
  `[\]{]x.md` ignores `]x.md` and `{x.md`, and `\]` no longer closes a
  class.
- Config patterns read named classes such as `[[:alpha:]]`, and a hyphen
  after a range as in `[a-c-e]`, as `.gitignore` does. A class name git
  does not know, such as `[[:word:]]`, is a configuration error.
- A config pattern that ends in an escaped space followed by unescaped
  spaces keeps the escaped space, as `.gitignore` does, instead of failing
  with "dangling '\'".
- In a nested project, an unknown `--context` is reported against that
  project's own config, not the enclosing repository's, and messages about
  contexts and settings name "the project's config".
- Messages call `.source-sentry/source-sentry.yaml` a "project config",
  where they said "repository config", and name the scope of a setting or
  a series "the project", where they said "the repository". The recipes
  and their guide use the same words. The JSON value `repository` is
  unchanged.
- An invalid context now stops every command that works in its project
  with exit 3, as `check` reports it. Before, `track`, `attest` and the
  other commands that write went on, and so did `explain` and `diff`.
- A declaration that holds one pattern under two spellings, such as
  `src/*.rs` and `/docs/src/*.rs` in `docs/guide.md`, is refused as one
  holding two spellings of one path is, and `track` refuses to add such a
  second spelling. Before, a command that named the second spelling
  changed the first.
- In a nested project, sources declared in a document's frontmatter are
  checked for repeats from the project's root, as lockfile entries are.
  Before, `/src/a.rs` and `:/src/a.rs` were refused as one file, and two
  spellings of one file were accepted.
- Moving a frontmatter declaration to a lockfile, or removing one of its
  sources, no longer deletes the comments between it and the next key.
- `rename`, series successors and `--pattern` keep a relative pattern in a
  directory whose name contains glob characters, such as `docs/[draft]`.
  Only a pattern that would have to spell such a directory is refused.
- An empty `source-sentry.reviewer` or `user.name` in git's configuration
  now hides a name set at a broader level, as git itself reads it. Before,
  the broader name signed the review.
- `untrack` says "1 source remains" when one source is left.
- Attesting one source of a living series entry no longer completes the
  entry while a declared pattern that matches nothing has never been
  reviewed.
- A declaration that defines a YAML anchor is no longer rewritten when
  another frontmatter key is malformed. The write is refused instead of
  leaving a dangling alias.
- Preset imports may nest at most 32 deep and expand to at most 4,096
  presets per config. A longer chain is a configuration error instead of a
  crash, and a multiplying chain no longer exhausts memory.
- A command whose output cannot be written, such as a JSON report piped to
  a reader that has exited, now exits 4 and says why on standard error,
  instead of exiting with its ordinary status.
- The `dependency-cycle` diagnostic says when other cycles may remain among
  the same documents.
- `check` and `explain` no longer print the same `outside-authority` advice
  twice for one declaration. The summary still counts each failure.
- The install guide says that the moon `check` task covers the project at
  the workspace root, and that nested projects are checked with
  `source-sentry -C <project> check`.
- A file whose filter driver the attribute files cannot rule out is now
  refused as an unsupported filter, so the driver never runs. This holds
  when the global, system or `info/attributes` file is a symbolic link,
  which git follows, and when an attributes file cannot be read.
- Files whose names are close to the file system's 255-character limit can
  now be written and deleted.
- Reading history reports an unreadable tree as an error instead of treating
  the directory as absent, and an author name containing control characters
  no longer spills into the commit subject.
- The full-screen review records only what it showed:
  - a review of picked sources is refused when one of them changed on disk
    after its changes were shown, and the new changes are shown;
  - a document is read again when its text, or a stored review of one of its
    sources, changed outside the screen;
  - dragging onto another document's row withdraws an answer held with `y`
    or `r`, instead of recording it for that document on Enter;
  - leaving the header shows the document the cursor returns to, so the next
    answer is recorded for the highlighted document.
- In a full-screen review started for named documents, a picked document
  from the other documents that the confirmation listed is now recorded,
  instead of the batch reporting "Recorded 0 reviews."
- When one write of an answer given to several documents fails, the
  full-screen review says how many reviews were recorded and which document
  was not, and prints its closing before it ends.
- In the full-screen review, a reviewer name typed in the header is checked
  before it is remembered, so an email address is refused there and not at
  the next review.
- In the full-screen review, the mouse wheel over the sidebar ends a range of
  picked rows, and a drag made with Shift or Control held is left to the
  terminal, as such a click is.
- When the full-screen review finds nothing to review, its closing follows a
  final evaluation, so a change made meanwhile is reported.
- The full-screen review no longer cuts off the end of rows of wide
  characters, such as CJK text, and a line too long to fit in the pane can
  be scrolled to its end.
- In the full-screen review, the facts at the top of the pane no longer draw
  over the sidebar, and very long facts no longer crash the screen; they are
  cut with an ellipsis.
- In the full-screen review, the confirmation of `a` or of picked documents,
  a path or name shown whole, and the projects box scroll when they hold
  more than fits, so every document, character and project can be read. The
  arrow keys, Page Up, Page Down and the wheel scroll these boxes instead of
  closing them.
- `install.sh` quotes the install directory in the `fish_add_path` line it
  prints, so a directory containing a space is passed as one argument.
- The recipes' guide protects the installed Forgejo workflow file, every
  `.source-sentry/` directory including those of nested projects, and
  GitLab's own CODEOWNERS file in its CODEOWNERS examples.
- `migrate` refuses a schema 1 lockfile that is invalid, with exit 3,
  instead of reporting it current.
- `check` reports a declaration that cannot be read on a document another
  project cites, instead of treating that document as an untracked source.
- `check` reports an unreadable lockfile in another project when it lies in
  the directory of a document it cites, or in one above it, since that
  lockfile could hold the document's declaration. Unreadable lockfiles
  elsewhere in that project are still left to that project's own check.
- `check` reports a duplicate version in another project's series, or
  another diagnostic of that project, whichever of the documents it names is
  cited, not only when the first in path order is.
- The human report of `check` names the deadline of a due source document in
  another project, instead of saying that it "waits on a document that is
  due".
- Taking back an answer given to several documents no longer erases a change
  that another program made to their lockfile while the answer was being
  written. The answer is kept, and the refusal says that another program
  changed the file and names it.
- `review` no longer leaves the terminal on the alternate screen in raw mode
  when it cannot take the terminal over whole, for example when the mouse
  cannot be read.
- `review` expands a tab that follows a wide character, such as an
  ideograph, or a combining mark to the right tab stop.
- The confirmations of `review` count a document's comparison as unseen when
  its reviewed version changed outside the session since it was shown.
- `GIT_ICASE_PATHSPECS` and git's other global pathspec settings no longer
  make Source Sentry's git commands fail.
- `review -C <path>` opens the document in the editor by its full path, so
  the editor gets the right file, and reads the editor and pager settings
  from the repository in use.
- The advice to clear an assume-unchanged mark, and to renormalise a file
  whose index holds CRLF, repeats `-C` and names the file from where the
  command was run.
- A remote document's clock no longer reads history older than it needs, so
  a partial clone (`--filter=tree:0`) or an object database missing an old
  commit or tree no longer stops `check` with exit 4 when recent commits
  settle the clock, and checks of remote documents no longer read every
  commit back to the root.
- Moving a remote document to an owner in another project (`track --from
  remote:a --to remote:b@other`) no longer restarts its clocks.
- In the line mode of `review`, a source changed just after a review was
  recorded, before the session evaluated again, no longer passes unasked
  when the document still waits on an upstream document; the document is
  shown again.
- In the full-screen review, a document reviewed whole that still waits on
  an upstream document moves to the other documents, as the guide says,
  instead of staying in the queue to be reviewed again. It returns when its
  sources or that upstream document change.
- An `invalid-config` or `invalid-schedule` diagnostic no longer repeats
  the config's path and position at the start of its message, after the
  location that names them. Run from a nested project, the repeated path
  was relative to the repository rather than to the current directory, so
  it did not lead to the file.
- `explain --quiet` prints the errors that set its exit code on standard
  error, as `check --quiet` does, instead of exiting 3 or 4 with no output.
- `explain` shows the error about a source that cannot be hashed, such as
  one behind an unsupported clean filter, under each document that names
  the source, and exits 4 as `check` does, instead of leaving it out and
  exiting 0.
- `explain` and `check` name a pattern source as it is declared, such as
  `/src/*.rs`, instead of as resolved from the repository root, which in a
  nested project read as `/nested/src/*.rs`, a path that names another
  directory.
- The refusal of `untrack` for a source that a document does not declare
  no longer carries two stray tab characters.
- A plan that fails while writing, deleting or adding files to git's index
  says once, not twice, that nothing was changed.

## [0.1.0] - 2026-11-14

### Added

- The README walks through Source Sentry in five minutes, with real output,
  on a public example repository.

### Changed

- 0.1.0 is the first release. Source Sentry itself behaves as in
  0.1.0-rc.3; the other changes are to its documentation.
- The GitHub Actions and Forgejo Actions recipes have run on real CI. The
  GitLab CI and Woodpecker recipes are released untested, and their headers
  say so.
- The install guide's commands and `cargo install` no longer name a version:
  they install the latest release.

### Fixed

- The Forgejo Actions recipe is copied to `.forgejo/workflows/source-sentry.yml`.
  Its guide named `source-sentry.yaml`, which Source Sentry reads as a
  directory config, so every gate stopped with exit 3.

## [0.1.0-rc.3] - 2026-11-14

### Added

- `source-sentry completions <shell>` prints shell completions for bash, zsh,
  fish, PowerShell and elvish.
- Install scripts for Linux, macOS and Windows, in `install/`, that verify
  the release archive against `SHA256SUMS` before installing the binary, and
  never change `PATH` or shell configuration.
- `cargo binstall --registry gmn source-sentry` installs the release binary
  instead of compiling the crate.
- A proto plugin that installs a version pinned per repository, and a moon
  project whose `check` and `review` tasks install Source Sentry through it.
- Each release is also published, with the same files, on the GitHub
  mirror's releases page.

## [0.1.0-rc.2] - 2026-11-14

### Added

- The first release candidate of Source Sentry: the `source-sentry` command
  and the `source-sentry-core` and `source-sentry-git` libraries.
- Due dates. A stale document is `due` from the first instant of its review
  day, set by its grace period and cadence, and `upstream-due` when a
  document it uses as a source is due. The built-in default context gives a
  stale document a notice until it is due, and warns from then on, so a
  cadence gathers the changes of many commits into one review. A document
  without a schedule is due as soon as it is stale.
- An uncommitted change is judged as if committed at the instant of the
  check to decide whether its document is due, and its deadline is reported
  as provisional.
- `review` lets documents that are not due yet wait for their review day:
  the full screen lists them with a `not due` tag, the line mode asks about
  them only with `--all`, and `a` includes them only on request.
- CI recipes for GitHub Actions, GitLab CI, Forgejo Actions and Woodpecker,
  whose scheduled runs notify on a document's review day.
- An Agent Skill that teaches coding agents to keep documentation current
  with Source Sentry's commands, including when to give a document a
  cadence.
