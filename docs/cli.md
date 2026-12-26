# Command-line interface

This is the reference for each command. For the model behind them and the
reason for each rule, see [`how-it-works.md`](how-it-works.md).

```
source-sentry [-C <path>]... [--color <auto|always|never>] [--quiet] <command>
source-sentry help [<command>]
```

- `-C <path>` runs as if started in that directory, as in git. Relative
  arguments and project selection normally start there. Relative and absolute
  filesystem paths are accepted. Repeat `-C` before or after the command
  to change directories in order. Each relative path starts in the
  directory reached by the previous options. A failed step names its path
  and stops the command, even if a later path is absolute. Without `-C`,
  use the current directory.
  The repository is the one git would use from there; see
  [The repository](#the-repository).
- `--color` defaults to `auto`, which respects `NO_COLOR` and redirected
  output. `--color never` also keeps help and usage errors plain.
- `--quiet` keeps errors and requested output. The JSON of `--format json`,
  the requested completion script and an explicit `--dry-run` plan
  (including an empty plan) go to standard output. On a terminal it also
  keeps the review session and a change's plan with its question.
- `-h` or `--help` describes a command; `-V` or `--version` prints the
  version. Both exit 4 if standard output cannot be written. On a terminal,
  the top-level help opens with the Source Sentry
  mark, drawn in half-block characters; redirected help is plain text, and a
  command's own help never carries it. Where the terminal shows 24-bit
  colour, the mark is shaded with a gradient, one colour for each
  character. Elsewhere, and with `--color never` or `NO_COLOR`, it takes
  the terminal's own foreground. Windows consoles are taken to show 24-bit
  colour; other terminals announce it in `COLORTERM`.

Documents are named by path or by remote identity: `abstract:onboarding-video`,
`google-drive:1a2B3c4D5e6F7g8H9i0J`.

Document arguments, `init` paths, `--lockfile` directories,
`lockfile:<directory>` placements and `-C` are filesystem paths. Relative
paths start in the current directory, as in git. Absolute paths use the
platform's native form: `/home/me/project/docs/guide.md` on Unix, or
`C:\project\docs\guide.md` on Windows. A leading `/` has its filesystem
meaning. `-C` changes the effective starting directory for each relative
argument.

Source spellings, given to `--source` of `track`, `untrack`, `diff` and
`attest`, to `--pattern` of `track` and `untrack`, and the path of `--expect`,
start in the current directory when relative.
`diff` and `attest` select declared patterns through `--source`. These two
and `untrack` also accept a relative pattern by its declared spelling, when
the document declares no such pattern from the current directory.
In source spellings, `/` means the document's
project root and `:/` means the repository root: `/src/a.rs` names
`src/a.rs` inside that project, while `:/src/a.rs` names the repository's
`src/a.rs`. Sources may leave a project, using parents or `:/`, but may never
leave the repository. Remote documents use the project containing their
owner lockfile. Their declarations require rooted sources; relative
command-line input is resolved from the effective starting directory and
stored rooted.

Human output displays paths relative to the effective starting directory,
including diagnostic locations and commands printed for copying. A path
named inside a diagnostic's message, such as the other file of a double
claim, is a repository path, from the repository root, wherever the
command runs. When the
effective starting directory lies outside the working tree, which
`GIT_WORK_TREE` allows, relative paths start at the working tree's root and
are displayed relative to it, as git takes them. Relative document, source,
placement and other repository paths, and project selection, also start at
the working tree's root in that case. Quoted
source declarations retain their spelling. JSON subjects and diagnostic
locations include `project`, the repository path of the project root (`.`
for the repository project), and paths relative to that project. A source
outside its project uses a relative parent path in the report.

A directory containing a tracked `.source-sentry/source-sentry.yaml` starts
a project. The repository root is always a project. The nearest project
owns a path, and enclosing configs do not apply inside a nested project.
Document commands select the document's project; remote identities select
the project containing the effective starting directory. See
[`structure/README.md`](../structure/README.md#projects) for configuration
sharing through explicit preset imports.

### The repository

Source Sentry works on the repository, working tree and index that `git`
would use, started in the same directory with the same environment: it asks
git which they are. Git's variables apply as they do for git:

- `GIT_DIR` and `GIT_WORK_TREE`, and `core.worktree`, choose the repository
  and its working tree. Without them, the repository is searched for upward
  from the effective starting directory, within the limits that
  `GIT_CEILING_DIRECTORIES` and `GIT_DISCOVERY_ACROSS_FILESYSTEM` set.
- `GIT_INDEX_FILE` names the index, whose files are the tracked ones. A
  relative value starts at the working tree's root, as for git's commands
  that read and write the index.
- `GIT_OBJECT_DIRECTORY` and `GIT_ALTERNATE_OBJECT_DIRECTORIES` name the
  object directories that history is read from.
- `GIT_COMMON_DIR` is followed only to the common directory that the git
  directory names itself; another one is refused.
- `GIT_NAMESPACE` changes nothing, as for git's local commands. The global
  pathspec settings, such as `GIT_ICASE_PATHSPECS`, do not affect Source
  Sentry's own git commands.

The commands printed for copying, such as `git add`, therefore reach the
same repository when they are run in the same place and environment.

Source Sentry supports only Git's default `files` ref storage format.
A command that opens a `reftable` repository reports this requirement and
exits 4.

A bare repository needs a working tree from `GIT_WORK_TREE`, even with
`--rev`. A starting directory inside the git directory, a working tree that
does not exist, and a directory where git finds no repository or refuses
one, for example because of `safe.directory`, are refused. Each of these
exits 4, with git's reason where git gives one.

In a `pre-commit` hook, `source-sentry -C <path> check` works on the commit
in progress: the files that git's index for the commit holds are the
tracked ones. Their contents are still read from the working tree, so an
edit that is not staged counts. `git commit -a` and `git commit <paths>`
give the hook a temporary index, which git discards when the commit ends;
there, a command that would create a file is refused before anything is
written, since the file's intent-to-add mark would be lost. A change that
only rewrites files is applied.

## Checking

```
source-sentry check [--all-projects] [--context <name>] [--fail-on <warn|fail>]
                    [--rev <revision>] [--at <instant>] [--no-cache]
                    [--format <human|json>]
```

| Option | Meaning | Default |
|---|---|---|
| `--all-projects` | Also check every project nested in the starting project | off |
| `--context` | The context that decides outcomes | `default` |
| `--fail-on` | The threshold that makes the exit non-zero | `warn` |
| `--rev` | Check a committed snapshot instead of the working tree | the working tree |
| `--at` | The evaluation instant in RFC 3339. Fractions are truncated to nanoseconds. The supported range in UTC is `-000001-12-31T00:01:00Z` (written as `0000-01-01T00:00:00+23:59`) through `9999-12-30T22:00:00.999999999Z`, inclusive. | now |
| `--no-cache` | Reserved: no cache exists yet, so it changes nothing | |
| `--format` | `human`, or `json` with one report or a [combined report](../structure/README.md#the-json-report) | `human` |

By default, `check` evaluates the project containing the effective starting
directory. Human output names any nested projects it left out. Use
`source-sentry -C <project> check` to check one of them.

With `--all-projects`, the starting project comes first, followed by its
descendants in repository path order. Run from the repository root to
include every project. Even an empty repository root gets a result.
For example, if `app` and `app/service` are projects, this checks both
and leaves out their enclosing project and siblings.

```sh
source-sentry -C app check --all-projects --rev HEAD --format json
```

All projects share one evaluation instant, revision and threshold.
`--rev` selects the project markers in that commit. Each project uses
its own configs, including its own definition of the selected context.
An unknown context is a configuration error in that project (exit 3).
A project with invalid configs or a read error still gets a report, and
the check continues with the remaining projects.

The human report ends with totals and the highest project exit code.
With `--format json`, the same totals appear in `summary`, alongside
`exit-code`, both `gates` and a `projects` array. Each entry contains the
ordinary check report plus its repository-relative `project` name.
`--quiet` keeps requested JSON and suppresses routine human output.

A source document in another project contributes its freshness under that
project's own declarations and schedules. Context and scoped-rule errors
belong to checks of that project. The citing check evaluates the cited
document and its dependencies. Its report includes errors in the rest of
that project's configuration, such as an invalid time zone, and errors met
while hashing the document's sources. It includes an unreadable lockfile
when that file could hold the cited declaration, in the document's
directory or a directory above it within its project.

The exit code is:

| Code | When |
|---|---|
| 0 | Nothing reaches the threshold |
| 1 | A subject's outcome is `warn`, and the threshold is `warn` |
| 2 | A subject's outcome is `fail` |
| 3 | A configuration or integrity error |
| 4 | The evaluation could not complete, or its output could not be written |
| 64 | Invalid command-line usage |

A diagnostic of severity `warning`, such as a pattern that matches nothing,
is reported but never changes the exit code. Exit 0 can still accompany
diagnostic warnings or outcomes below the selected threshold; read the
report even when the gate passes.

An empty working-tree check with no documentation roots or diagnostics
points to `init` for setup. This hint appears only in the human report.

Every written cadence and reread schedule is validated when its config or
declaration loads, including unused presets, overridden settings and sealed
records. An invalid one is reported once at its written line as
`invalid-schedule`, a configuration error (exit 3). An invalid start date
points to `dtstart`. When that date prevents a lockfile from loading, the
report also says the lockfile could not be read. A reread schedule in a
series' own schedule is an `invalid-config` error that points to the
config's own `schedule`, and a whole-document reread dated after `--at`, on
a document with a reread schedule, is a `future-reread` configuration error
at its `reviewed` field. Deadlines and series windows are also checked
when the inherited grace, the project's time zone and the relevant clocks are
resolved; a valid cadence can still lack a required future due date.

The report gate and the continue gate are two invocations, which differ only
in `--fail-on`. Both receive the same `--at`, captured once by the CI recipe.

Human output, sketched:

```
Context production · 2026-11-07 19:00 CET (Europe/Berlin) · working tree on 4f3c2a1

fail  docs/privacy.md              overdue (missed review by 2026-11-03 CET)
      db/schema.sql changed in 7d2e9b0, counted from 2026-10-20 CEST
      production: privacy + stale → fail (.source-sentry/source-sentry.yaml:24)
      warning  empty-pattern  docs/source-sentry.lock:31  `/db/legacy/*.sql` matches no tracked file
warn  docs/onboarding.md           unattested since 2026-10-30 CET
note  docs/architecture.md         stale (review by 2026-11-16 CET)
      services/api/src/routes.rs changed in 3b8e1f4, counted from 2026-11-05 CET
note  audits: security-audits      missed the window ending 2026-09-01 CEST

1 failing · 1 warning · 2 notices · 9 passing · exit 2
```

Dates and times are in the project's
[time zone](how-it-works.md#schedules) and name it. The header adds the
zone's IANA name when the zone is not UTC. The JSON report gives instants in
UTC.

The facts are written for people: a fact implied by a more urgent one is
left out, so an overdue document reads `overdue`, not `stale, due,
overdue`, and its date says when the review was asked for. A stale document
that is not due yet says when it will be (`review by`). A document on a
[reread schedule](how-it-works.md#reread-schedules) reads
`reread-due (reread by 2026-12-01 CET)` or
`reread-overdue (missed reread by 2026-12-01 CET)`, with the date of its
reread rather than that of a change. A tracked document that is missing, or
has a source that is missing or cannot be hashed, has no fact at all and
reads `not judged`, beside the error that says why. So does a living
series whose newest entry is missing, and a series whose cadence cannot be
computed. None of them is counted as passing. A missing document has no
deadline either, and the changes of its sources are not listed or dated,
since there is nothing to review. In the same way, a series whose newest
entry is missing has no deadline, and its windows and completions are not
shown until the error is resolved. The JSON report lists every fact, and
its `deadline`, the earliest of a document's change deadlines and its reread
deadline, says which it is with `kind`: `change` or `reread`.

A change is dated by its clock, which counts from the earliest committer
date from that commit to the one checked. A later commit dated earlier, for
example by a skewed clock, therefore moves the date before the change
commit's own.

- **An uncommitted change** has no clock yet, so its deadline starts once it
  is committed. Uncommitted edits never reset a clock that is already
  running. Whether the document is `due` is decided as if the change were
  committed at `--at`; the report gives that deadline as provisional (`if
  committed today`, and `provisional` in JSON), and it never makes the
  document overdue.
- **An attested version missing from the first-parent history** cannot be
  dated: the document is `timing-unknown`, and also stale, due and overdue.
  Its line reads `overdue, timing unknown`: a deadline that its other
  sources set is called missed only once it has passed, and the JSON report
  and `explain` give that deadline either way. When unknown timing is why
  an upstream document is due, the lines naming it under its direct and
  transitive dependants also say `overdue, timing unknown`. A version on a
  merged branch can be absent from the first-parent history. The human
  report explains this once. For each document it groups changed files
  with unknown timing, showing their count and up to two paths. Removals
  and dated changes keep their own lines. Use `explain <document>` or
  `check --format json` for every path and version.
- **A clock up to 24 hours after `--at`** counts from `--at` when deciding
  whether the document is due. One further ahead is a `future-dated` error,
  exit 4, rather than being moved to the evaluation instant.
- **A shallow clone** stops with exit 4 only when a clock needs history the
  clone does not have.
- **Replacement refs** made with `git replace` are not applied: commits are
  read as stored, as `git --no-replace-objects` reads them, so that every
  clone gives the same result. The commits that `h` lists in `review` are
  read the same way.

A diagnostic about a document, such as a missing source, is shown under that
document, which is then listed even when it passes. Other diagnostics follow
the subjects.

A document that waits on an upstream review names the due document and its
review deadline when known, including through an intermediate source.

For a document whose reread is all it needs, `reread-due` or
`reread-overdue` and no other fact, `check` and `explain` show the
`source-sentry attest <document> --reread` command that records the reread.

For an unclaimed series entry with a declared predecessor, `check` and
`explain` show the `source-sentry track <path>` command and the predecessor
whose declaration it would inherit. The JSON unclaimed subject adds
`inherit-from` with that predecessor's project-relative path. Neither appears
while `track` would refuse the entry, for example because another entry has
the same version.

`check` reads the files that git tracks: a new document or config counts
once it is added with `git add`, even if it is not committed. In a working-tree
check, the human report notes files that would count but that git does not
track yet. The note names up to ten paths and gives a count for any remaining
paths. It never changes the exit code.

`explain <document|path|series>` prints each subject it names in full: its
effective settings and where each comes from, its facts, the rules that
matched, the timing evidence and its next deadline. For a document on a
reread schedule, that evidence includes its last reread, or, when it was
never reread, the clock of its declaration, with its reread deadline. A
document claimed twice is explained once per claim, and a series name
defined in several scopes once per scope. It takes the same `--context`,
`--rev` and `--at` as `check`, but it is not a gate: a failing subject still
exits 0. The diagnostics about the subject follow. They include errors that
name its declaration, such as a dependency cycle, and errors about its
sources, such as a file that cannot be hashed or an on-file source document.
For a series, they include a newest entry that is missing or sealed, entries
that share a version, and errors dating its completions.
They also include the errors of its own project that stop it being
judged, such as a `--context` that the project does not declare. An error
among them sets the exit code as it would for `check`: 3, or 4 when, for
example, a clock cannot be dated. Under `--quiet`, only those errors are
printed. Diagnostics of other projects, and those that do not concern the
subject, are left to `check`.

`explain` also shows who cites a file. A local document or an unclaimed file
gets a "Cited by" section: the documents whose sources name it, each with
the source as declared. A file that is no document but that documents cite,
such as `explain src/auth.rs`, is explained as a source, by the same list. A
context named with `--context` must exist in the source's own project.
An unknown context is reported alongside the citations and sets exit 3.
A document that an error keeps out of the evaluation, such as a declaration
that `check` reports as `outside-authority`, is explained by that error,
with the exit code that `check` gives.
If the source's own project has an invalid config, `explain` reports the
configuration error and exits 3. It lists the direct citations it could
read from projects that loaded and names the invalid project as the
reason the search was incomplete.
A directory is no file here either, by the rule of `impact`, so that the two
commands agree on what they look up. Only direct citations are listed;
[`impact`](#impact) follows them further. The citing documents are searched
from where `explain` runs, in that project and the projects nested in it, as
`impact` searches, even when the subject lies in another project: who cites
a file depends on how far one searches, not on the file's own project, and
run from the same place, the two commands then agree. A note names the
projects that were not searched. An unreadable lockfile or config among the
searched projects, which may hide a citing document, sets the exit code to
3, as it does for `impact`. With a valid context, a name that matches
nothing, that no error is about and that no document cites exits 2. The
message names any error in the search, since it may hide a document that
cites the name.

## Comparing documentation policy

```
source-sentry changes --base <revision> [--rev <revision>]
                      [--context <name>] [--format <human|json>]
```

Use `changes` to review what a branch asks of each document. For example,
a project might shorten the grace period for public guides and make
staleness block a production deployment. Even if the guide passes today,
the comparison shows what would happen if its source changed.

```text
$ source-sentry changes --base main --context production
Context production · commit 4f3c2a1 → working tree on 7d2e9b0

changed  docs/guide.md
  grace  7 days → 1 day
  if stale  notice → fail

0 added · 1 changed · 0 removed
```

`--base` names the exact starting commit, branch or tag. By default the
other side is the tracked working tree, including unstaged edits to
tracked files. Add a new file to Git for it to take part. To compare
commits in CI, run `source-sentry changes --base origin/main --rev HEAD`.
The command reads both snapshots directly and leaves the checkout alone.
It does not compute a merge base.

The effective starting directory must select the same project in both
snapshots. Run with `-C` to select another project. The context defaults
to `default` and must exist and be valid on both sides. Each side resolves
its own presets, directory and remote defaults, declarations and scoped
rules.

- A document is identified by its path or remote identity. An unclaimed
  file that becomes tracked is one changed subject. A rename appears as
  a removal and an addition. The totals count subjects, once each.
- The report shows changes to tracking, owners, classes, source paths
  and patterns, grace, cadence and whole-document rereads. The human
  report marks individual path and pattern additions with `+` and
  removals with `-`. Patterns use `/` for the project or `:/` for the
  repository. Sealed records have no active source or review schedule.
- `if stale` gives the outcome for that fact alone. Source Sentry applies
  the same class filters, most severe matching rule and fallback as
  `check`. It compares outcomes for facts applicable on both sides.
  Use `check` for today's facts and overall verdict.
- Project-wide changes to documentation roots and the time zone appear
  once. Series are identified by scope and name. Their settings and
  living head are compared, including the effect of a successor on
  documents awaiting a seal.

Moving an unchanged setting to a preset, reordering owners, classes or
sources, editing prose or source contents, or recording a review leaves
the comparison unchanged. It compares the resolved patterns themselves,
so changes to the files matched by an unchanged pattern do not appear.
Use `diff` to inspect changes since a document's last review.

The base may have errors, so that a branch that repairs them can be
compared. The report lists them as errors of the base:

- An error that leaves a declaration readable, such as `missing-source` or
  `missing-document`, hides nothing. The document is compared as its
  declaration reads, and the missing source counts as one of its sources.
- Otherwise the report names what it could not compare, so that a weakened
  policy does not pass unnoticed. This is a lockfile that cannot be read,
  each document of either side that it may have declared, and each document
  whose own declaration cannot be read, names a source that cannot be
  resolved, or is one of several. No change is reported for these documents.
  An unreadable lockfile may also have declared documents that no longer
  appear at all, so compare the lockfile itself.

`--format json` prints one object with `schema`, `project`, `base`,
`base-errors`, `revision`, `context`, `changes` and `not-compared`. Each
change gives its `kind`
(`added`, `changed` or `removed`), `subject` (`project`, `document` or
`series`) and the differing `fields`. A document has `document` and
`remote`. A series has `scope` and `name`. Each field has `before` and
`after` values with complete lists and `null` for absence. Paths are
relative to the project. `base-errors` lists the errors of the base as
`diagnostics` does in the report of `check`. Each part of `not-compared`
has a `subject`: a `lockfile`, with its path in `lockfile`, or a `document`,
with `document` and `remote`. When `changes` and `not-compared` are both
empty, the effective policy is unchanged for the subjects in this context.

A completed comparison exits 0 regardless of differences and of the errors
of the base. Under `--quiet`, those errors are printed on standard error.
An error in the configuration or the declarations of the target exits 3.
So do a base whose configuration cannot be loaded, a context that is
unavailable or invalid on either side, and different projects, since
nothing can then be compared. The command identifies the affected snapshot
on standard error and omits the comparison. An unreadable revision,
repository or output failure exits 4. Invalid usage exits 64.

## Impact

```
source-sentry impact [<path>...] [-] [-z] [--changed] [--staged] [--uncited]
                     [--rev <revision>] [--format <human|json>]
```

| Option | Meaning |
|---|---|
| `<path>` | A file, relative to the current directory |
| `-` | Also read paths from standard input, one per line, relative to the repository root |
| `-z` | With `-`, paths on standard input are separated by NUL |
| `--changed` | Also take every file that differs from `HEAD` or the index, and every untracked file that is not ignored |
| `--staged` | Also take the files whose staged content differs from `HEAD` |
| `--uncited` | Show all uncited inputs from Git and standard input in the human report |
| `--rev` | Read the declarations of a committed snapshot instead of the working tree |
| `--format` | `human`, or `json` |

`impact` answers the inverse of `check`: if these files change, which
documents describe them? It lists every document whose sources name one of
the files, and every document that cites one of those in turn, however
deep. It reads declarations and configs only: it neither hashes nor reads
history, so its answer does not depend on whether a document is up to date,
and it is not a gate.

The inputs may be combined, and the answer covers all of them. Paths read
from standard input start at the repository root, as git prints them, so
any git command can feed the query:

```
git diff --name-only main... | source-sentry impact -
git diff --name-only -z main... | source-sentry impact - -z
```

A line's trailing carriage return is dropped, as is a byte order mark before
the first line. A name that git quotes, as it quotes unusual names without
`-z`, is refused: pass `-z` to both. Windows PowerShell 5.1 passes a
program's output on as text: it replaces the characters its output encoding
lacks, which nothing after it can detect. When `$OutputEncoding` is UTF-8 it
puts a byte order mark before the output, and after `-z` output it adds a
line ending. With `-z`, `impact` refuses either rather than ignore it, since
the names may have changed. There, run the whole pipe with
`cmd.exe /d /c '…'`, which passes the bytes on unchanged. A byte order mark
alone counts as empty standard input.
`--changed`
lists files as `git status` does, untracked files one by one, and a renamed
file under both its names. `--staged`, for a `pre-commit` hook, reads the
index that git gives the hook, including the temporary index of `git commit
-a`. `--rev` reads a commit's declarations, as `check` and `explain` do, and
cannot be combined with `--changed` or `--staged`. Only positional arguments
are checked for directories. Name the files of a directory when passing them
as arguments. Paths from standard input and git are taken as given.
A directory is one in git's view of the snapshot read, so a submodule, which
git tracks as one entry, is a file. In the working tree, a directory on disk
that git does not track is a directory too. `impact` without any input is a
usage error, so that an empty variable in a script fails loudly.
`--changed` on a clean tree or empty standard input gives an empty answer.

A file matches a document when a source, as declared, names it: a path by
its path, a pattern by its pattern. A file that a pattern would take once
added counts, as does a deleted source, as `check` counts a pattern gaining
or losing a file. A document reached through another names the one it was
reached through: one step, not every route. Sealed records whose sources
match are listed last, as unaffected, since a record never changes; nothing
is reached through them. Remote documents are included. A remote identity
tracked in two projects, a double claim, is listed once for each.

`impact` searches the project containing the effective starting directory
and the projects nested in it, as `review` does. A project outside it may
still cite the files, with `:/` or parents, and a note names each such
project, with up to ten input paths per skipped project. Run `impact` from
an enclosing project to include it. If a project's configs cannot be
loaded, `impact` skips that project, names it, lists its errors and exits 3.

Each document carries what its declarations and configs say: how it is
tracked, a remote document's owner, its classes, its owners, its grace
period, its cadence and its reread schedule. Its current state is not given, since that needs
the full evaluation; `check` and `explain` give it.

Human output, sketched:

```
2 files · working tree on 4f3c2a1

direct  docs/auth.md       lockfile · classes api · owners security
        src/auth.rs, declared as /src/auth*.rs
via     docs/overview.md   on-file
        cites docs/auth.md, 2 steps from a file
sealed  docs/v1/spec.md    lockfile
        src/auth.rs, declared as /src/auth.rs
        a sealed record never changes, so these files do not affect it

No document cites `src/unrelated.rs`.

1 direct · 1 through other documents · 1 sealed record · exit 0
```

The human report lists uncited files named as arguments. For standard
input, `--changed` and `--staged`, it gives a count and up to ten paths.
Use `source-sentry impact --changed --uncited` to see every uncited path
alongside the affected documents. This can help spot a new file extracted
from a source that a document still cites. An uncited file does not change
the exit code.

Files whose own project was skipped appear separately. A partial search
can only report the citations it found in readable declarations. JSON
always includes every input, including those in skipped projects.

The JSON report has `schema`, `project`, `revision`, `documents`, `inputs`,
`not-searched` and `diagnostics`. Each document has `project` and paths
relative to that project, as in the check report, with `document`, `mode`,
`owner`, `declared-in`, `field`, `sealed`, `depth`, `settings` and
`reached`: `{"kind": "direct", "matches": [{"path", "source"}]}` with every
file and declared source that match, or `{"kind": "via", "document"}`. Each
input has `path`, `matched`, and `searched`, which is `false` for a file in
a project that was not searched. The inputs' paths are relative to the
project the query ran in. Projects are the exception: the top-level
`project` and each entry of `not-searched` are repository paths, with `.`
for the repository, as `project` is in the check report.

| Code | When |
|---|---|
| 0 | The query completed, whatever it found |
| 3 | An unreadable lockfile, declaration, source or config may hide a document; the answer lists what could be read |
| 4 | The repository could not be read, or the output could not be written |
| 64 | Invalid command-line usage |

The errors that set exit 3 are those that may hide a document: everything
else leaves the declarations readable. A deleted source in particular,
which `check` reports as a configuration error, does not stop the query,
since asking what a deleted file affects is one of its purposes.

## Reviewing

```
source-sentry diff <document> [--source <path-or-pattern>]... [--format <human|json>]
source-sentry review [<document>...] [--context <name>] [--reviewer <name>]
                     [--by-source] [--plain [--force]] [--all]
source-sentry attest <document> [--source <path-or-pattern>]...
                     [--expect <path@oid|path@absent>]... [--reviewer <name>]
                     [--reconfirm] [--reread] [--dry-run] [--yes]
```

`diff` shows each source's changes since its attestation. The heading counts
each changed file path once. The output ends with the `attest` command line
that binds exactly what was shown, expectations included. It is quoted so
that POSIX shells and PowerShell read it alike;
only a path that holds both an apostrophe and one of `` $ ` \ ! `` or a
double quotation mark is quoted for POSIX shells alone. `diff` exits 0
whether or not anything changed.

- **When the attested version is no longer in the repository,** `diff`
  reports that the baseline is unavailable. It shows any current UTF-8 text
  against an empty baseline. A missing or empty current file has no lines
  to show, and binary content has no line diff. A working-tree file whose
  canonical text cannot be rebuilt is shown once it is staged.
- **A document without sources** is reviewed by rereading it, so its command
  carries `--reread`. A pattern that matches no file and was never attested
  cannot be attested, and it keeps a reviewed document `stale`: correct it,
  or `untrack` it. While such a pattern is selected, `diff` gives no
  `attest` command, which would be refused. To review the other sources
  alone, name them with `--source`.
  Acknowledging the removal of a previously reviewed pattern's last member
  records a new review on the pattern. It then has only the `empty-pattern`
  warning, without becoming `unattested` or regaining its declaration
  deadline. It can still be selected, and `--reconfirm` records its review
  afresh.
- **A source in a merge conflict** cannot be attested until its resolution is
  staged: while git lists a file of the selection as unmerged, `attest` and
  `review` refuse to record it, and `diff` shows its changes without an
  `attest` command. The message prints the `git add` command to run once the
  conflict is resolved.
- **When the declaration cannot be written,** `attest` refuses every review of
  the document, so `diff` gives no command and prints the reason. This happens
  when an unsupported git filter covers the file that holds the declaration:
  the document itself on-file, and otherwise its lockfile.
- **`--source`** selects a path source by the file it resolves to from the
  current directory, from the document's project root with `/`, or from the
  repository root with `:/`. A relative pattern is read from the current
  directory, as `track` reads it, and by its declared spelling only when the
  document declares no such pattern; a rooted one is matched by its `/`- or
  `:/`-rooted form. A value that names a declared path selects that path,
  and is refused, naming both, when it is also the exact declared or rooted
  spelling of a pattern. The plan of `attest` shows each pattern as declared,
  with the rooted form of a relative one.
- **`--expect`** takes a path from the current directory, or a `/`- or
  `:/`-rooted path, followed by `@oid` or `@absent`. Parent components are accepted;
  the last `@` separates the path from its state.
- **`--format json`** prints one object: its `schema`, the `document` and
  `revision`, each of the `sources` with every file's `baseline`,
  `current`, `changed` and `diff`, the `expectations`, and the `attest`
  command as a list of arguments to run from the document's project root,
  named by `project`, or `null` when `diff` gives no command.
  The document uses
  its project-relative path; source and expectation arguments use rooted
  spellings: `/` when the document belongs to the repository's own project,
  and `:/` for every path when it belongs to a nested project.
  A pattern selector keeps its spelling when it selects the same source
  from the project root; otherwise a declared or rooted spelling is used.
  When each of these also names a declared path there, as when a document at
  the project root declares both the path `/src/a.rs` and the pattern
  `src/a.rs`, `attest` is `null` although the human output of the same
  selection gives a command, which runs from the current directory.
  The array omits `-C`
  because its starting directory is explicit. Other paths are relative to
  the document's project.
  Each source also carries its own `reviewed` (`at` and `by`) when present;
  a pattern's review is independent of its files' baselines.

`--reviewer` defaults to `source-sentry.reviewer` in git's configuration when
it is set, and otherwise to git's `user.name`. Set it with
`git config source-sentry.reviewer "<name>"`, at any level git offers, or
from the header of the full-screen review. Each key takes the value git
itself uses; an empty one counts as unset, even when another level sets a
name.

With `attest` you confirm that the document remains accurate in light of
the changes since its previous review. The first review of a file sets its
baseline. Subsequent reviews update only new and changed files. The preview
lists the changes and counts unchanged files, which keep their earlier
reviews. Even those unchanged files must match the full set of `--expect`
arguments when you supply them.

- **`--reconfirm`** records that you checked every selected source again,
  including unchanged files.
- **`--reread`** records that you also reread the whole document. It works
  independently of `--reconfirm`, and you can use both together.

Before applying the shown plan, `attest` checks the selected sources again,
with or without `--expect`. If a selected source's canonical OID or a selected
pattern's membership changed while the plan was awaiting confirmation,
`attest` exits 2, writes nothing, and asks you to run it again for a fresh
preview.

For a living-series entry without a completion marker, `attest` also
rechecks the completion decision and the sources that keep their reviews.
A change to the decision, a retained source's canonical OID, or a retained
pattern's membership also requires a fresh preview.

Select a pattern as a whole. When a member joins, leaves or changes, the
pattern gets a new `reviewed` of its own. Former members are removed.
The remaining files keep their earlier reviews unless their content changed
or you passed `--reconfirm`. Selecting just a path that also matches a
pattern leaves the pattern and its members unchanged.
Unselected sources keep their reviews. A pattern's review counts as evidence
that the document was reviewed, but does not attest new matches or record a
whole-document reread. Member oids still determine source changes, and
stored review timestamps date no deadline, except that a reread schedule
counts from the time stored with the last whole-document reread.

`review` traverses the starting project and every project nested inside it,
using each project's configs. It walks the live documents whose facts
include `stale`, `due`, `overdue`, `reread-due`, `reread-overdue`,
`unattested`, `upstream-stale` or `upstream-due`. A document among them that
is neither due, for a change or for its reread, nor waiting on a due
upstream document is **not due yet**: it can wait for its review day.
The full screen lists it with a `not due` tag; the line mode leaves it out
unless `--all` is given or the document is named. `--context` defaults to
`default` and decides their order. A project lacking that context uses its own `default`,
and the session announces the fallback when it starts. The queue puts the
worst outcome first, then upstream documents before their dependents within
an outcome, then path. Named documents limit the
queue to those that need review. Sealed records are never queued. A
configuration or integrity error refuses the session before its first
question.

### Review by source

Use `source-sentry review --by-source` when a change affects several
documents. Two comparisons match only if the repository path, the full
reviewed object name and the full current object name all agree. Two
guides last reviewed against different versions of the same file get
separate diffs. A file cited directly and through a pattern can share a
comparison.

The queue still puts worse outcomes and upstream documents first. Among
peers, it groups documents by their first changed file in path order and
the versions compared. Documents with no file changes follow their peers.
They still receive any questions about rereads or upstream reviews.

On the **full screen**, a dot marks each queued document that shares the
selected comparison. Use `[` and `]` to move between distinct comparisons
in path order, staying on the same document when it cites the next change.
Press `n` to keep the same diff and scroll position while
moving to the next document that compares those versions. These keys
clear any picks. Moving down the sidebar or recording an answer instead
favours a change you have yet to see. When all the changes fitted on
screen with other documents, the local document opens for reading.
Press `→` to return to the changes.

In **line mode**, `review --plain --by-source` divides the 40 preview
lines among changes still to show. A shared preview names the other
queued documents. Later questions show the versions and refer back to
that preview, including how many lines were omitted. A file whose heading
alone fitted still gets a preview when space permits. Press `d` to open
the complete diff for the current document. In this mode `n` still
leaves the document for another time.

For example, if six recipes share three changes and one also has a fourth,
you answer six questions. The fourth change appears with the recipe it
affects. With nothing picked, `y` covers all the current document's changes.
It cannot approve a second recipe. Each answer checks the versions again,
including shared files. Seeing a shared diff leaves other documents unseen
for bulk confirmation.

### The full screen

Where the terminal shows 24-bit colour and has at least 80 columns and 20
rows, `review` takes over the screen. Elsewhere, and with `--plain`,
`--color never` or `NO_COLOR`, it runs in the line mode below. A nonempty
`NO_COLOR` takes precedence over `--color always` for `review`. Windows
consoles are taken to show 24-bit colour; other terminals announce it in
`COLORTERM`. A session with nothing to review prints its closing alone.

A window made smaller than 80 by 20 during the session shows only a
warning. Until it is large enough again, only `q` and `Ctrl+C` act, and
they quit; every other key, the wheel and a click do nothing, so that
nothing is done out of sight. A held answer and an open box wait as they
were, and are shown again once the window has room.

The screen has four parts:

- **A header** with the reviewer, the context, the number of projects
  traversed and the session's progress.
- **A sidebar** that lists the documents that need review, in queue order,
  with a `not due` tag on those that can wait for their review day and,
  among their facts, the date of that day. Below them is a collapsed list
  of every other document: those reviewed in this
  session first, marked with a tick, then the other live documents, then the
  sealed records. The mark fills the space below while that list is closed:
  a smaller one where the larger has no room, and none where that has none.
- **A pane** for the document under the cursor: its outcome and facts, when a
  source was last reviewed and by whom, its project and the upstream
  documents it waits on. Below these it shows either the changed files with
  the selected file's changes, or the document's own text. From 200 columns
  it shows both, side by side.
- **The question** about that document, in the last rows, with the keys
  that answer it. Below it is a row of buttons for the other actions, and
  a notice is written into the rule above it. A notice longer than a row
  takes more rows from the sidebar and the pane until the next key.

The order is the reviewer's. The queue's order is only where the cursor
starts, and any document may be opened at any time.

| Key | Action |
|---|---|
| `↑` `↓` `Tab` | Move in the list that has the focus; `Shift+Tab` moves back, and `Tab` goes round |
| `→`, `Enter` | From a document, go to its changed files, or to its name when it has none |
| `←`, `Esc` | From the changed files or the name, return to the documents |
| `Enter` | On a changed file or the document's name, show it whole; on the label of the other documents, open or close them |
| `Space` | Pick the row under the cursor, or let go of it; on the label of the other documents, open or close them |
| `Shift+↑`, `Shift+↓` | Pick the range of rows to the next one, besides those already picked |
| `Esc` | Let go of every picked row |
| `o` | Open or close the other documents |
| `↑` | From the first document, enter the header |
| `v` | Swap the pane between the changes and the document |
| `s` | On a document, list every source it declares, changed or not |
| `h` | On a changed file, list the commits that changed it since its review |
| `PgUp` `PgDn` | Scroll the pane by a page |
| Mouse wheel | Scroll the pane under the pointer by three rows; over the sidebar, move the cursor |
| Click | Do what the matching key does: select a document or a changed file, show the document's name whole, open or close the other documents, open a header field, press a key's cap or a button of the last row |
| Drag | Pick the range of rows from where the button went down |
| `y` | Answer that the document is still accurate |
| `r` | Give the same answer and record a whole-document reread |
| `Enter` | Record a held answer; `Esc` or any other key withdraws it |
| `a` | Answer `y` for every due document, after a confirmation that can include those not due yet and, with `r`, the documents it can only record by a reread |
| `u` | List the answers recorded in this session; `u` there takes the newest back |
| `e` | Edit the document in an editor, then evaluate again |
| `?` | Show the keys |
| `q`, `Ctrl+C` | Quit, preserving earlier reviews |

A letter typed with `Ctrl` or `Alt` does nothing, apart from `Ctrl+C`, so
that a shortcut meant for another program is not taken for the letter.
`Ctrl` and `Alt` together still type, as AltGr does on Windows. Any
other key that the screen does not use, such as `F1`, `Home`, `End`,
`Insert` or `Delete`, withdraws a held answer and does nothing else: an
open box stays open. `Shift`, `Ctrl`, `Alt` and the lock keys pressed alone
are not keys in this sense.

The arrow keys and Tab move in the list that has the focus. It starts in the
sidebar, where the row under the cursor is marked in a strong blue. From a
document, `→` or Enter moves the focus to its changed files: the document's
row turns a muted blue, selected but no longer focused, and the selected
file takes the strong one. There, Enter shows the file's whole path, which a
row may have cut. Above the first file is the document's name, which takes
the focus too, and at once when the document has no changed file; Enter
shows it whole. `←` or `Esc` returns the focus to the sidebar. The label of
the other documents is a row of the sidebar too, between the queue and
those documents.

Several rows can be picked to share one answer. A picked row carries a bar
at its left edge. With documents picked, `y` and `r` list them in a
confirmation like that of `a`, with whether each has been seen, and record
them on `y`. A plain `y` leaves out a picked document that needs nothing,
and one that it could only record by a reread: one whose reread is due and
none of whose sources changed, or one without sources. `r` takes every
picked document that is not a sealed record. A `y` given to a single
document still records the reread that such a document takes, and its
question says so. With changed
files picked, `y` and `r` record a review of their sources alone, as
`attest --source` does, and the document stays in the queue while another
source still needs review. The files of a pattern are picked together,
because a pattern is reviewed as a whole. A bracket in the margin joins
them in the list, and a notice names the pattern when picking one file
brings another along. An ordinary click or `Esc` lets
go of what was picked, and so does moving to another document for picked
files.

The pane lists only the files that changed. `s` lists every source of the
document on display in a box, changed or not: each file with what became of
it since its review, which is unchanged, changed, new or removed, and for a
changed file when it came to differ, as `explain` reports it. The files of
a pattern hang under a row for the pattern, which says how many files it
matches and when it was last reviewed and by whom; a source that is a single
path says so on its own row. The arrow keys, `PgUp`, `PgDn` and the wheel
move through the list, and Enter on a changed file goes to its changes. A
narrow screen leaves out the last column, so that the paths keep their room.

`h` lists the commits that changed the selected file since its review,
newest first, each with the date it was committed, in the project's time
zone, its author and the first line of its message. The list starts at the
commit where the file came to differ from its reviewed version, as `explain`
dates it, and takes the commits of a merged branch with it. When the drift clock follows a rename that Source
Sentry recorded, the list follows the source's earlier paths. A first row
says when the working tree changes the file further. A file changed in the
working tree alone has no commit to list. Where the reviewed version cannot be placed in the history, or
the file was never reviewed, its latest commits are listed instead. At most
50 commits are listed.

A range adds to the rows already picked, so that several ranges can follow
one another; going back within a range lets go of its rows alone. With the
mouse, a drag picks a range. Dragging in the other list starts a new range
there. A click or a drag made with `Ctrl` or `Shift`
held does nothing, so that it keeps the meaning a terminal gives it, such as
opening a path or selecting text.

`y` and `r` only hold an answer: nothing is written until Enter. Changing
the set of picked sources, including with a mouse drag, withdraws the held
answer. A recorded review is bound to the source versions shown, exactly
as in the line mode, and a source changed since refuses the write and shows
the document again.
The reviewed document then moves to the other documents, and the cursor to
the next one that needs review. So does a document that still waits on an
upstream one after its review, since reviewing it again would add nothing;
it returns when one of its sources or that upstream document changes. A
document that needs nothing takes `r` but
no `y`; a sealed record can only be read. A document whose reread is due,
and none of whose sources changed, holds a reread on `y` as on `r`, and the
confirmation says so.

Each document is compared once, against the working tree as an evaluation
read it, and stays so while later evaluations find the same evidence for
it. The documents after the cursor in the queue are read while the reviewer
is idle, so that moving between them does not wait; the other documents are
read only as the cursor reaches them, with the next two. A
source edited since is caught when the review is recorded: the write reads
every source again and refuses what changed. The working tree is evaluated
again after every write, every editor visit and every change of context.

A click does what the matching key does, and a second click on the row
already under the cursor acts as Enter does there. A click never records a
held answer, except on the cap of Enter itself. While a box is open, only
the box takes clicks, and a click around it closes it as `Esc` does. The
pointer lightly marks what a click would act on; this depends on the
terminal reporting the pointer's movement, so nothing is shown by it alone,
and every action has its key.

A key acts on what is selected, and does nothing to what is not. `y`,
`r`, `e` and `s` belong to a document, so they need the cursor on one,
whether the focus is on its row, its changed files or its name. `h` belongs
to a changed file, so it needs the focus on one; elsewhere it only says so.
The space bar picks a document or a changed file, and nothing on the
document's name. In the header and on the label of the other documents no
document is selected, although the pane still shows the last one.

Every action can be reached with the mouse as well. Those without a row or
a cap of their own have a button in the last row, and only the buttons that
apply to the selection are there. The keys, quitting, undoing and the other
documents always are, and the pane's swap whenever a document is shown. A
document adds the list of its sources and picking; a changed file adds its
history; and Enter is named after what it does there: go to the document's
files or its name, or show a path or a name whole. A click on a button does
what its key does. Scrolling has no button, because the wheel does it. A
narrow screen leaves out the buttons that do not fit whole, and names the
pane's swap `view` where naming the pane it leads to would cost a button.

Because the screen reads the mouse, selecting text with the mouse needs the
terminal's own modifier, which is Shift in most terminals.

`u` lists the answers recorded in this session that still stand, newest
first, with the time of each and what it covers. `u` in that list takes the
newest answer back: every file the answer wrote holds again what it held
before, the working tree is evaluated again, and the document returns to
the queue. An answer given to several documents at once, with `a` or to
picked rows, is one answer and is taken back whole. Answers are taken back
in order, the newest first, and only within the session that recorded
them; afterwards a review is an ordinary change of the lockfile, which git
can restore. An answer is not taken back when a file it wrote has changed
since: the refusal names the file, and nothing is restored. Nor is an
answer given to several documents at once when another program changed one
of its files between two of its writes, since restoring the file would
erase that change; the refusal says so and names the file.

`a` lists every document that needs review with its outcome and whether its
current comparison has been seen. `y` records the due ones; `i` includes the
documents not due yet, which the list tags. The documents that `a` can only
record by a reread are counted under the question and tagged `left out` in
the list; `r` includes them, each then tagged `reread` and recorded as
reread, and `r` again leaves them out. The arrow keys, `PgUp`, `PgDn`
and the wheel scroll the list; any other key that the screen uses goes
back. A document that cannot be compared is left out. If a source changes
after confirmation, the batch reports the affected review and continues
with other eligible reviews. A document counts as seen
once the cursor stops on it: moved there by a key or a click, or acted on
while it is shown. The wheel over the sidebar passes over documents
without seeing them, and a document read ahead is not seen either.

The confirmations of `a` and of picked rows, batch refusal details, the
reason why an answer was not recorded, a path or a name shown whole, the
list of projects and the answers that `u` lists scroll inside their box when
they do not fit. In these boxes the arrow keys,
`PgUp`, `PgDn` and the wheel scroll, and never close the box. The list of
keys that `?` shows scrolls in the same way on a terminal too short for it;
where it fits, the arrow keys, `PgUp` and `PgDn` close it.

In the header, `←` and `→` select a field and Enter changes it. The
reviewer's name applies to the reviews recorded from then on, and is
remembered for the repository as `source-sentry.reviewer` in its local git
configuration; an empty name forgets it. The context is chosen from those
that the traversed projects declare, and the working tree is evaluated
again under it. The projects are listed. `↓` returns to the documents.

The screen is drawn on the terminal's alternate screen and leaves nothing
behind, so the closing described below is printed after it. `e` hands the
terminal to the editor chain of the line mode, and takes it back when the
editor closes.

### The line mode

A session whose queue is not empty opens with the Source Sentry mark and,
beside it, the version, the licence and the facts of the review ahead: the
reviewer whose name each review will carry, the context, the number of
projects traversed, how many documents need review out of those tracked (out
of those named, when documents were named), and the queue's outcomes, worst
first. `--quiet` leaves the opening out.

Each document shows its place in the queue under a rule, then its name with
its outcome and facts. Each pending file follows with its line counts and
the first seven digits of its old and new object names; the lockfile holds
the full names. Up to 40 diff lines are shown across the document, in
groups. Each group opens with a `path:line` location relative to the current
directory, and each line carries its number, with tabs expanded to stops of
four columns. The display is as wide as the terminal, between 60 and 100
columns.

The session then asks whether the document is still accurate. Type a
one-letter answer and submit it with Enter:

| Answer | Action |
|---|---|
| `n`, or Enter alone | Leave the document as it is |
| `y` | Record the review, bound to the source oids shown |
| `r` | Record the same review and a whole-document reread |
| `a` | Record all remaining due documents after a second confirmation states how many current comparisons have not been shown; with `--all`, the confirmation also offers to include the documents not due yet. It asks separately whether to include the documents it can only record by a reread, each then recorded as reread |
| `d` | Open the complete diff, then return to the prompt |
| `e` | Open the document in an editor, wait for it to close, then evaluate and show it again if it still needs review |
| `q` | Quit, preserving earlier reviews |

For a document without sources, `y` and `r` both record a reread.

In both modes, `y`, `r` and `a` follow the same rules as `attest`. To renew
unchanged source reviews, use `attest --reconfirm`. When a document is
waiting solely on another review, a plain `y` advances without writing a
review or adding an undo step. The closing report still lists any pending
documents.

For a document whose reread is due, `reread-due` or `reread-overdue`:

- With none of its sources changed, `y` records a reread, as `r` does,
  since nothing else is left to confirm.
- With a changed source, `y` records the review of the sources alone, and
  the reread stays due; `r` records both.
- A plain `y` given to several picked documents in the full screen leaves
  out a document whose reread is due and none of whose sources changed,
  even when it also waits on an upstream document, as it leaves out a
  document without sources, and `r` takes both.

The prompt says which applies before the answer. Each accepted review is
written immediately through the same planner and atomic write path as
`attest`. The answer confirms that write; there is no further plan question.

If the local document's text changes after its question was prepared, line
mode explains the refusal and shows the question again so you can answer
for the current document. `review --plain --force` lets the answer stand
despite a text change and reports the change when recording it. The
declaration, source versions and write preconditions still apply.

`a` records a reread only when the reviewer says so, so that no reread is
recorded without the word before the person who confirms it. Its
confirmation names the documents that it can only record by a reread:
those whose reread is due and none of whose sources changed, and those
without sources, which take no other review. The line mode lists each of
them before its question, with its reason and whether it has not been seen
yet; the full screen tags them in its list. It asks whether to include
them, saying that this records that each was reread. Declining leaves them
for answers of their own, and the rest of the batch is recorded as chosen.
When only such documents remain, all of them due or all of them not due
yet, `a` asks about them alone. When it asks which documents first,
declining the rereads records the others it chose, or nothing when there
are none.

After every write and editor visit, the working tree is evaluated again.
Documents that become fresh leave the queue, and documents that become stale
join it with an explanation of what changed during the session. A skipped
document returns only if one of its sources changes. A reviewed document
returns if a later change requires another review.

Bulk confirmation covers the current remaining queue and its source
versions. In line mode, the queue is refreshed before the confirmation.
Every write still rebuilds the queue: newly stale documents
outside the confirmed batch receive individual prompts, documents that no
longer need review drop out, and changed expectations require another
review. When documents were named, newly stale documents outside that
selection appear in the closing summary.

When an item of a confirmed batch fails, both modes name the document and
its error and keep recording the remaining eligible reviews. Line mode
lists the reviews recorded in the batch, the failures, and which documents
were not attempted. The session goes on after an item that was refused only
because something changed, such as a source, and after one whose review
cannot be recorded for a reason that concerns that document alone, as
described under [Both modes](#both-modes). Line mode then asks about the
document again. Any other failure, such as a file that cannot be written,
ends the session after the batch, with its status. A failure that prevents
the batch from continuing, such as a failed rollback, leaves the remaining
answers unattempted. If a rollback fails, the write error explains which
changes could not be undone.

`d` uses `VISUAL`, then `EDITOR`, then git's `core.editor`; without an editor
it tries `GIT_PAGER`, `PAGER` and git's `core.pager`, then plain output. The
full diff is the same display without the line limit; opened in an editor or
a pager, it is a file without colour, 100 columns wide. `e`
uses the editor chain alone and supports local documents. Commands may
include arguments. On Windows they run through `cmd`, which reads
backslashes and `%VARIABLES%` as usual. A command whose program is in single
quotation marks, as in git's own example for Notepad++, is read with the
quoting of git's shell instead; variables such as `$HOME` are not expanded.
A remote document must be edited in its source application.

### Both modes

`review` requires both standard input and standard output to be terminals.
Otherwise it exits 1 and points to `diff` and `attest`. There is no `--yes`.

The document text check applies to source reviews and rereads, including
each answer in a batch. In the full screen a text change opens a confirmation.
Press `y` to record the answer as given, or `Esc` to go back to the changed
document without recording that answer. Use `v` to switch panes. Going back
from a batch leaves its earlier reviews recorded, names the documents that
were not recorded, and returns them to the queue. If the session is quit
while a batch waits for that confirmation, the failures that the batch had
already found are reported after the closing. The session then exits with
the status of the first one that would have ended it after the batch, or
otherwise with that of a document whose review could not be recorded.

If a source changes, the document goes missing, its stored declaration is
edited or removed, or its configuration becomes invalid while its question
is open, the session refreshes the queue and reports that it did not record
the answer. This includes edits to a previous review or reread. If the
refresh fails, the session reports the refused answer along with the refresh
error and exits with that error's status.

If another program saves the same lockfile after `review` has staged its
replacement and before the write, the answer is refused even if the save
only changed another document's entry. The external save is preserved,
the staged replacement is discarded, and the refreshed session asks again.

If the review of one document cannot be recorded, for example because one of
its source patterns has never matched a file, the session shows the reason
and goes on, whether the document was answered on its own or in a batch:
line mode asks about it again, and the full screen stays open, with the
document still in the queue. The error ends the session instead when it
concerns more than that document, as when a file cannot be written or the
repository cannot be read. A session that closes while such an answer is
still not recorded names the document after the closing and exits with the
error's status. When another error ends the session, its message names the
document as well, and the session exits with the status of that other error.

End of input or cancellation quits. Any other completed or quit session exits
0; the closing lists what was recorded and what still needs review. Its mark
is printed at once, with the number of documents remaining shown as being
checked. The working tree is then evaluated once more, so that a change made
outside the session is reported; that number is filled in, and the rest
follows. A terminal too narrow to keep each row of the mark on one line shows
the closing after the evaluation instead, and under `--quiet` the reviews
recorded come first. The closing mirrors the opening: the mark with the
reviewer, the number of reviews recorded, the number of documents remaining
and the session's length beside it, then each recorded review and each
remaining document. The mark of the opening and of the closing is shaded as in
the top-level help. Use `check` as the gate. Review comparisons and questions
remain visible under `--quiet`, which reduces the closing to plain sentences
without the mark.

## Records

```
source-sentry seal <document> [--by <name>] [--dry-run] [--yes]
source-sentry retire <document> [--by <name>] [--dry-run] [--yes]
```

- **`seal`** makes a document a record: it records the document's oid and
  freezes its sources. A record must never change, and is never resealed.
  Only a lockfile entry can be sealed, so an on-file document moves to a
  lockfile first. Remote documents, and the living head of a series, cannot
  be sealed. The command refuses to write if the document's canonical oid
  has changed since the plan was made.
- **`retire`** stops tracking a lockfile entry and leaves a tombstone, which
  keeps a record's seal and a series entry's completion. It also keeps a
  local document's `renamed` list, preserving drift dates and series credit
  when rename and retirement are committed together. A record with a broken
  seal can be retired. When Source Sentry computes a current canonical object
  ID that differs from the seal, the plan shows both IDs. If the comparison
  cannot be made, the plan says why and retirement can still proceed.
  Both messages appear under `--dry-run`. The file itself is not touched.
  A reused path or remote identity may be tracked and retired again, and each
  retirement adds to its tombstone list. Lists are ordered by retirement
  instant, oldest first, with equal instants retaining their order. The living
  head of a series is retired only with its series.

`--by` has the same default as `--reviewer`.

## Tracking

```
source-sentry track <document> [--on-file | --lockfile [<directory>] | --remote <owner>]
                    [--url <url>] [--source <path>]... [--pattern <glob>]...
                    [--class <name>]... [--owner <id>]...
                    [--grace <days>] [--cadence <dtstart> <rrule> | --no-cadence]
                    [--reread <dtstart> <rrule> | --no-reread] [--dry-run] [--yes]
source-sentry track <document>... --from <placement> --to <placement> [--dry-run] [--yes]
source-sentry untrack <document> [--source <path>]... [--pattern <glob>]... [--dry-run] [--yes]
source-sentry rename <old> <new> [--by <name>] [--dry-run] [--yes]
source-sentry init [<path>... | --all] [--class <name>]... [--owner <id>]... [--dry-run] [--yes]
source-sentry migrate [--dry-run] [--yes]
```

- **The default target** of `track` is the nearest lockfile, or a new one in
  the document's directory. A remote identity requires `--remote`. A remote
  identity is tracked in one owner lockfile in the whole repository, so
  `track` refuses one that another project's owner lockfile already holds;
  `--from` and `--to` move it there instead. While an owner lockfile of any
  project cannot be read, `track` registers no remote identity, since that
  lockfile may already hold it, and names the lockfile to correct.
- **`track` on a tracked document** adds to its declaration where it is:
  - new sources, unattested: a reviewed document is stale until they are
    reviewed, and one never reviewed stays unattested;
  - classes and owners it lacks;
  - the grace, cadence, reread schedule or url given.

  Existing reviews are kept. A source already declared is refused, under
  any spelling that resolves to it: `/docs/src/*.rs` repeats `src/*.rs`
  declared in `docs/guide.md`. So are a source inside or naming a
  submodule and a placement option that names another placement. A pattern
  rooted entirely inside a submodule, such as `/vendor/library/**`, is
  refused with exit 2. The message names the submodule because its files
  belong to it and cannot match as sources of the parent repository.
- **`track` on an unclaimed series entry** starts with the newest earlier
  entry, ordered by parsed version, that still has a declaration. A sealed
  predecessor qualifies; a retired entry has no declaration to copy. Both
  series lifecycles use this rule. Without a declared predecessor,
  registration proceeds as usual.

  It copies the declared classes, owners, grace, cadence, reread schedule
  and sources.
  Relative source paths and patterns are re-expressed for the new document's
  directory; `/`-rooted spellings stay unchanged. Attestations, the document's
  `reviewed`, its seal, `completed` and `renamed` are never copied. Options
  add sources, classes and owners, and override grace, cadence or reread
  schedule, as when
  extending a tracked document. Placement follows the usual rules. The plan names the
  predecessor and shows the copied declaration before the options apply.
  A source that cannot be re-expressed or registered refuses the whole plan.
- **`--source` and `--pattern`** name files and globs from the current
  directory, from the document's project root with `/`, or from the
  repository root with `:/`. A relative input is
  stored relative to the document's directory: from the root,
  `track docs/cli.md --source crates/cli/src/cli.rs` writes
  `../crates/cli/src/cli.rs`. A `/`-rooted input is stored as given.
  A pattern is rebased by the literal components before its first glob
  component. Invalid glob syntax, `..` after a glob component, and a stored
  pattern that would have to name a directory whose name contains glob
  metacharacters, which would read as glob syntax, are refused with a usage
  error explaining why they cannot be rebased safely. Directories that the
  stored pattern does not name, such as the document's own directory, may
  contain these characters. A brace alternative that leaves a trailing
  slash or an empty pattern body, or resolves to the repository root,
  gives an invalid-pattern diagnostic (exit 3) for both relative and rooted
  input.
  A remote document's sources are stored with `/` or `:/` because it has
  no directory.
- **`--lockfile <directory>`** names a directory from the current directory,
  or by an absolute filesystem path; the flag alone chooses the nearest
  lockfile.
- **`--cadence`** requires a valid date, written exactly `YYYY-MM-DD`, and a
  recurrence rule. A malformed date is invalid usage (exit 64); a parsed cadence that violates the schedule
  rules, or whose next due date is more than 400 years away or outside the
  calendar, is refused (exit 2). Invalid cadences already written in configs or
  declarations remain configuration errors (exit 3).
- **`--reread`** writes a [reread schedule](how-it-works.md#reread-schedules):
  the dates on which the whole document is due to be reread, whether or not
  its sources change. It takes a start date and a recurrence rule, written
  and validated as `--cadence` takes them. Use it for a document whose
  sources cannot show that it has gone out of date, such as one without
  sources. `--no-reread` writes `reread: null`, which removes an inherited
  reread schedule, as `--no-cadence` writes `cadence: null`.
- **`--class` and `--owner`** replace the classes and the owners that the
  document inherits from the configuration. The plan names each inherited
  class or owner that is dropped; give it with the same option too to keep
  it.
- **`--grace` and `--cadence`** postpone when a stale document is due. Under
  the built-in default context it is a notice until then, and a warning
  from its due day. A cadence batches the reviews of a document that
  describes a whole component; give it at least one day of grace, or a
  change landing on a review day is due that same day. `track` refuses a
  grace period that leads past the end of the calendar, in December 9999.
  Both are policy:
  add them on purpose, never to silence a warning.
- **`--from` and `--to`** move declarations with their reviews and, to
  another lockfile, every tombstone of each moved key. An on-file declaration
  cannot hold tombstones: those of a document that moves on-file stay in
  their lockfile, and join its entry when it moves to a lockfile again. A move between lockfiles must include
  every entry whose nearest lockfile changes, and a lockfile left empty is
  deleted. Only a document read as `md-utf8` moves on-file, and never a record
  or a source of another document. The plan shows any settings that change
  with the move, such as an owner's defaults.
- **`untrack`** removes the declared sources it names. A path is matched by
  the file it resolves to from the current directory, `/` or `:/`. A
  relative pattern is read from the current directory, as `track` reads it,
  and by its declared spelling only when the document declares no such
  pattern; a rooted one is matched by its `/`- or `:/`-rooted form. The plan
  shows each pattern as declared, with the rooted form of a relative one.
  A source named twice, under any spelling, is refused. The other sources
  keep their reviews. A living-series entry can complete when the sources it keeps are
  all attested at their current contents. Before
  applying the plan, `untrack` rechecks the completion decision and the
  retained sources for a living entry that can still complete. If the
  decision, a retained source's canonical OID, or a retained pattern's
  membership changed, it exits 2, writes nothing, and asks for a fresh
  preview. To stop tracking
  a document altogether, `retire` it;
  for an on-file document, delete its `source-sentry` key instead.
- **`rename`** updates Source Sentry's records after you move a document:

  ```sh
  git mv docs/old.md docs/new.md
  source-sentry rename docs/old.md docs/new.md
  ```

  Both arguments are filesystem paths from the current directory, or
  absolute paths. The old file must be absent and have a live declaration;
  the new file must exist, be tracked by git (including intent-to-add), and
  have no independent declaration. Remote identities are refused.

  A lockfile entry moves to the nearest lockfile above the new path, or a
  new lockfile in its directory if none exists. Old tombstones stay where
  they are. An on-file declaration travels with the file; its declaration
  must match the old path's committed frontmatter, so commit an on-file
  declaration before moving it. Relative source paths, patterns and reviewed
  members are re-expressed for the new directory and project. A `/` source
  outside the destination project becomes `:/`; `:/` sources retain their
  repository target. The destination must define every class explicitly
  used by the declaration.

  Every source review, the document's `reviewed`, its seal and `completed`
  are kept. The declaration appends `renamed: [{from, at, by}]`, newest last,
  with the current time and `--by`, which has the same default as
  `--reviewer` (or `null`). `from` uses
  `/docs/old.md` from the destination project's root, or `:/other/old.md`
  from the repository root when the former path is outside that project.
  Project moves also re-express earlier provenance entries and show each
  rewrite in the plan. Evaluation follows earlier identities before each
  rename's introducing commit, keeping obligation clocks and series credit
  before and after committing the move. Informational timestamps never date
  those clocks. Other documents' path sources follow the new path and retain
  their reviews. A reviewed pattern member follows only when the pattern
  also matches the new path. Otherwise the pattern stays unchanged.
  For a live document, `check` reports the membership change. A sealed
  record keeps the reviewed member as historical evidence. A source or member that follows
  keeps its clock, including when the document that cites it is in another
  project. Conflicting destination member
  reviews are refused. A changed sealed record is refused; other content
  changes are reported against the retained review oids by `check`.

  The plan shows every source rewrite, effective setting change and change
  to series membership or version. A completed entry that leaves its series no
  longer counts towards the series' cadence: the window that it completed
  loses its credit, and the plan says so. A rename that would introduce configuration or integrity errors
  is refused. Errors that the document's own sources already had, such as a
  source that is missing because it moved too, do not refuse it: the source
  stays declared, `check` keeps reporting it, and `untrack <new>` can remove
  it afterwards. Neither does an invalid or duplicate version, or a match with
  several series, that the old path had and the new path does not, since the
  rename resolves it. Moving the only entry of a living series out of it requires a
  successor or removal of the series from its config first. Use `--dry-run`
  to preview, or `--yes` to confirm without a terminal, as for other changes.
- **A placement** is written `on-file`, `lockfile:<directory>`,
  `remote:<owner>` or `remote:<owner>@<project-directory>`. Directories are
  filesystem paths resolved from the effective starting directory, or
  absolute paths. An unqualified remote owner belongs to the starting
  project. An explicit remote directory must be a tracked project root
  (the repository root counts); a refusal names the nearest project root.
  An owner's name uses ASCII letters, digits, `-`, `_` and `.`, and does
  not start with `.`. A name that Windows reserves for a device is refused:
  `con`, `prn`, `aux`, `nul`, `com1` to `com9` or `lpt1` to `lpt9`, in any
  case, alone or before a `.`. Plans show resolved projects.

  A local document's declaration must stay in its own project. To move the
  document between projects, use `git mv` followed by `source-sentry rename`.
  Adding a project marker can strand declarations in an outer lockfile;
  `check` names the repair command. Move those declarations with
  `--from lockfile:<outer> --to lockfile:<inner>`, or `--to on-file`.
  The plan re-expresses sources for the new project and shows every changed
  setting; the destination must define the declaration's explicit classes.
  Remote declarations can move between projects' owner lockfiles with the
  qualified placement spelling and the same preview and class checks.
- **`init`** scans the starting project and registers the documents that a
  root's scan finds and nothing
  claims. Without paths it only previews roots, claims and candidates. With
  paths, or `--all`, it registers them as unattested. Candidate paths start
  at the current directory, or are absolute filesystem paths. It never
  creates a root. Without roots, both the preview and `init --all` show how
  to start one. They suggest `track` with an eligible document when possible.
  The suggestion favours a file already in Git, then one under the current
  directory. If only an untracked document is available, the preview shows
  how to add it to Git first.

  For example, `source-sentry track docs/guide.md --source src/settings.py`
  creates a lockfile in `docs/` by default. Run `source-sentry init` again
  to see the other candidates under that root. To choose a different root
  or start without a first document, set `root: true` in the directory's
  `source-sentry.yaml` and add that file to Git.

  If a candidate's nearest lockfile cannot be read, the preview reports that
  error and exits 3. Correct the lockfile to see which documents are unclaimed.

  Series entries inherit as with `track`, using the declarations present
  when the command starts. Classes and owners given to `init` add to the
  copied declaration. The plan shows each predecessor and what is copied.
  Before writing, `init` checks that the planned candidates are still
  unclaimed and eligible.
- **`migrate`** upgrades the starting project's local and owner lockfiles to
  the current schema. Run it separately in each nested project. Schema 1 is
  the only one so far, so it confirms that the project's lockfiles are current
  and refuses an unknown schema or an invalid schema 1 lockfile. It applies
  the same remote owner-name rule as `check`.

### Moving a project directory

When moving a nested project from `old` to `new` in the same repository,
use these steps from the repository root.

1. Stage the destination's `new/.source-sentry/source-sentry.yaml` with
   the configuration the moved declarations need, including their explicit
   classes. Keep the old project marker and declarations discoverable
   during the moves.
2. Create the destination directories. Move each declared local document
   with `git mv`, then use `rename` to move its declaration. Preview the
   plan before applying it.

   ```sh
   git mv -- old/docs/guide.md new/docs/guide.md
   source-sentry rename old/docs/guide.md new/docs/guide.md --dry-run
   source-sentry rename old/docs/guide.md new/docs/guide.md --yes
   ```

3. Move any remote declarations while both projects are still marked.
   This command moves `abstract:demo` between the two `example` owner
   lockfiles.

   ```sh
   source-sentry track abstract:demo --from remote:example@old --to remote:example@new --yes
   ```

   These moves remove old lockfiles they leave empty. `rename` leaves
   local tombstones at their old paths. Keep the old marker and any
   lockfiles with tombstones at their original paths for as long as
   Source Sentry needs to read that retirement history. Otherwise, once
   all live declarations have moved, remove the old marker and any
   remaining lockfiles from their discovery paths. To keep archival
   copies in Git, move them to ordinary filenames such as
   `metadata-archive/old-project.yaml` and `metadata-archive/old-local.json`.
4. Move the remaining files and check the destination and every project
   that cites the moved files. Direct citations to a renamed document
   follow it. Check for patterns that no longer match and references to
   other moved files. Use `untrack` to remove an outdated path or pattern,
   `track` to add its replacement and `attest` to review the new source.
   Stage and commit the moves and metadata changes together, then repeat
   the checks. If you kept the old project for its retirement history,
   check it separately too.

## Shell completions

```
source-sentry completions <bash|zsh|fish|powershell|elvish>
```

`completions` prints the completion script for a shell, generated from the
command line's own definition, so it always matches the binary that printed
it. It needs no repository and changes no file: install the script where the
shell looks for completions, as `source-sentry completions --help` shows for
each shell. It exits 0, 4 when standard output cannot be written, or 64 for
an unknown shell.

The scripts complete commands and options. For document paths, they leave
completion to the shell's own file name completion, where the shell offers
it.

## Confirmation

A command that changes files, except `review`, prints its plan first. On a
terminal it then asks for confirmation; `--yes` skips the question, and
`--dry-run` prints the plan only. Without a terminal and without `--yes`, it
refuses, so CI never changes files silently.
If the plan or confirmation question cannot be written, the command exits
4 before changing any files.

New files are marked intent-to-add in git's index, so the next `check` reads
them; stage their contents with the rest of your change. A tracked file that
was deleted only from the working tree is still in the index, so creating it
again marks nothing.

A command refuses to create a lockfile that was deleted only from the working
tree while git's index still holds entries of it that would be lost. `track`,
`init` and `rename` also refuse to declare a document on file or in another
lockfile while an entry of it stands in such a lockfile. The message names those
documents and prints two commands: `git restore`, which brings the lockfile
back, and `git rm --cached`, which stages its deletion if the entries are
meant to go. A lockfile that `track --from` or `rename`
deleted, because its last entry moved away, can be created again. A lockfile
that is missing in a merge conflict must be resolved and staged first.

A change that git could not record is refused before
anything is written: a new file that git ignores, or a path outside a sparse
checkout, behind a symbolic link or inside a submodule, and any new file
while git commits with a temporary index (see
[The repository](#the-repository)).
On Windows, a change to a file below a directory junction is refused as well.

A dry run includes any ignored new paths, sparse-checkout exclusions and
temporary-index restrictions it finds at preview time. These notes leave
the plan visible and the dry run successful.

These commands exit with:

| Code | When |
|---|---|
| 0 | Applied, nothing to change, or `--dry-run` |
| 1 | Not confirmed: declined, or no terminal and no `--yes` |
| 2 | Refused: the request does not fit the repository |
| 3 | Refused because of a configuration or integrity error |
| 4 | The repository could not be read or written, or the output could not be written |
| 64 | Invalid command-line usage |

The binary is named `source-sentry` only, because `ss` is already the
socket-statistics command on Linux.
