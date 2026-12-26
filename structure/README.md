# File formats

Examples of every file that Source Sentry reads or writes. The YAML examples
explain themselves in comments. JSON allows no comments, so the lockfile
formats are explained below.

| File | Where the real file lives |
|---|---|
| `example.yaml` | The frontmatter of a Markdown document |
| `lockfile.example.json` | `<directory>/source-sentry.lock` |
| `remote-lockfile.example.json` | `.source-sentry/remotes/<owner>.lock` |
| `repository-config.example.yaml` | `.source-sentry/source-sentry.yaml` |
| `directory-config.example.yaml` | `<directory>/source-sentry.yaml` |
| `preset.example.yaml` | `.source-sentry/presets/<name>.yaml` |
| `remote-config.example.yaml` | `.source-sentry/remotes/<owner>.yaml` |
| `report.example.json` | The output of `check --format json` |

In YAML files, dates and instants are text. An explicit `!!str` tag is
allowed, for example `dtstart: !!str '2026-11-01'` in a cadence or
`at: !!str '2026-11-01T00:00:00Z'` in a review. Source Sentry rejects
`!!timestamp` in these fields.

Every oid and every name in the examples is made up.

The examples fit together. The directory config imports the preset as
`logs`, so the preset belongs at `.source-sentry/presets/logs.yaml`; it
imports nothing else. The remote config and remote lockfile pair as
`.source-sentry/remotes/legal.yaml` and `legal.lock`. The frontmatter and the
local lockfile show two ways to track a document, and a document uses only
one. To try them, add the documents and sources they name; the made-up oids
then show as stale sources or a broken seal.

## Projects

A tracked `.source-sentry/source-sentry.yaml` marks its containing directory
as a project root. The repository root is always a project, even without
that file. Projects can nest, and each path belongs to its nearest project.
Configs, document scans, roots, series and unclaimed files stop at nested
project boundaries. A project's own `.source-sentry/` supplies its version,
time zone, classes, contexts, presets and remote documents. Enclosing
configs supply no inherited settings.

`check` and `init` cover the project containing the effective starting
directory by default. `check --all-projects` also evaluates nested projects,
requiring the requested context in each. Document commands use the
document's project. `review` traverses
the starting project and its nested projects, each under its own configs;
a project missing the selected context uses its own `default`, announced
at the start of the session. Use `-C <directory>` to change the starting
directory, as in git.

Source spellings have two roots: `/` means the document's project root,
and `:/` means the repository root. Relative declarations start beside
the document. Sources can leave their project, but never the repository.
Remote documents belong to the project containing their owner lockfile,
and use rooted sources. A source document in another project contributes
freshness from its own declarations and schedules, without applying its
contexts.

Projects share settings only through explicit preset imports. An import
`common` resolves first to the project's `.source-sentry/presets/common.yaml`,
then to each enclosing project's preset directory, outwards. The nearest
file wins. Preset patterns are anchored at the importing config.

A preset can contain `define` for classes and contexts, as well as ordinary
settings. Only a project's own `.source-sentry/source-sentry.yaml` may import
a defining preset directly. Directory configs, paired remote configs and
other presets cannot import one. A repeated import of the same file counts
each written definition once. Two distinct definitions of the same class or
context are an error naming both files. One explicit `default` context
replaces the built-in default.

Local declarations must live inside the project containing their document.
After `git mv` across a project boundary, `rename` previews every source
rewrite and effective setting change. A `/` source left outside the new
project becomes `:/`, and reviews are preserved. If a new marker leaves
declarations in an outer lockfile, `check` names a `track --from/--to` repair
command. The destination must define the declaration's explicit classes.
Remote owners in another project can be selected with
`remote:<owner>@<project-directory>`; the directory must be a project root.

JSON subjects and diagnostic locations carry `project`, the repository
path of their project root. The repository project is written `.`. Paths
inside each subject or diagnostic location are relative to that project;
external sources use `../`. Each related diagnostic location identifies
its own project independently. The report schema remains 1.

## Lockfiles

Source Sentry writes lockfiles as JSON, so you should not need to edit them.
They are meant to be easy to read in a pull request, and to merge. A lockfile
uses JSON strings for text and JSON numbers for numbers. Explicit tags are
available only in the YAML formats.

A lockfile has three keys:

- **`documents`**: the documents tracked here. In a lockfile beside your
  files, each document is keyed by its path relative to the lockfile's
  directory.
- **`retired`**: documents that were deliberately removed. Each key holds a
  non-empty list of tombstones, oldest first by `retired.at`, even when there
  is only one. Equal instants retain their written order. A record keeps its
  seal here, so its removal stays visible, and an entry of a `living` series
  keeps its `completed`, so each window it credited stays credited. A
  local tombstone can also carry the document's `renamed` list.
- **`schema`**: the version of the lockfile format.

Unknown fields and duplicate object keys are errors. Local document keys
must already be canonical: no leading or trailing `/`, `.`, `..` or empty
components. A key cannot name a file called `source-sentry.lock`, an owner
lockfile, or a bare `.source-sentry/remotes/.yaml`. Only the nearest ancestor
lockfile may list or retire a document. A retired path may be reused, so a key
may appear in both `documents` and `retired`. Retiring it again adds another
tombstone, keeping every earlier seal, completion and rename list. Empty
tombstone lists and lists outside chronological order are errors. The
schema remains 1.

Each document has the same fields as a declaration in frontmatter
(`example.yaml`), plus **`seal`**: `at`, `by` and `oid`. A sealed document is
a record, which must never change.

A review, seal or rename entry must include `by`; use `null` when nobody
can be identified. This also applies to completion and retirement entries.

A declaration's `schedule` may carry **`reread`**, a reread schedule written
as `cadence` is, in a lockfile as in frontmatter. The schema remains 1,
since only files that use it change; Source Sentry 0.1.0 refuses such a
file as having an unknown field.

**`completed`**, also allowed in frontmatter, holds `at` and `by` for a
living-series entry's first transition to having all required sources
attested. Removing a source can complete the entry if the retained sources
are already attested at their current contents. The preset example
explains how committed completion and seal markers credit series windows.

**`renamed`**, also allowed in frontmatter, is an optional list of explicit
former document paths, newest rename last. Each entry has `from`, `at` and
`by`; `by` is a name or `null`. In `from`, `/docs/old.md` starts at the
current declaration's project root, and `:/other/docs/old.md` names a former
path outside that project from the repository root. Components are canonical,
without `.` or `..`. Project moves re-express every earlier entry as well as
sources, preserving the targets. The list follows command order, even when
the recorded timestamps move backwards. The schema remains 1.

A local tombstone's optional **`renamed`** uses the same list and path
rules as a live declaration. The field preserves source drift dates and
series credit when the rename and retirement are committed together. When
the field is absent, history still looks for the rename list in the former
live declaration. Moving a tombstone to another project's lockfile
re-expresses the list relative to the receiving project. Older readers
without this field reject tombstones that carry it. The schema remains 1.

Evaluation follows each former identity only before the commit introducing
its rename marker. Obligation clocks, seals and living-series completion
credits retain their original history, including before a rename is
committed. Stored timestamps never date these clocks. Unreadable historical
declarations can only advance an obligation's deadline; they grant no credit.
Project-rooted provenance also resolves in an exported project's history.

Each pattern source may carry **`reviewed`**, with `at` and `by`, as well as
its members' reviews. A file joining, leaving or changing updates the
pattern's review. Departed members are removed. Only new and changed files
receive a new reviewer and time. A pattern therefore keeps evidence of a
review even after its final member leaves. This review alone says nothing
about a whole-document reread or the contents of a future match.

`attest --reconfirm` renews every selected path, pattern and current member.
Select whole paths or patterns. Selecting a path alone leaves any pattern
that also covers it untouched. Older lockfiles may omit the pattern's own
review. Their member reviews still count, and an ordinary attestation with
no changes leaves the pattern as it was. The schema remains 1. Frontmatter
uses the same optional field.

Keys are sorted alphabetically and every value sits on its own line, so two
people's changes rarely touch the same lines.

## Series registration

Series patterns group files by parsed version, as `preset.example.yaml`
shows. A registered successor stores an ordinary declaration with its
inherited settings and re-expressed sources. It starts without source
attestations, pattern reviews or members, `reviewed`, `seal`, `completed`
or `renamed`; there is no inheritance link in the file format.

See [`docs/cli.md`](../docs/cli.md#tracking) for predecessor selection,
registration options and the behaviour of `track` and `init`.

## Remote lockfiles

A remote lockfile tracks documents that live outside the repository. There is
one per owner, beside an optional config of the same name that sets defaults
for its documents. The owner name in `<owner>.lock` and `<owner>.yaml` uses
ASCII letters, digits, `-`, `_` and `.`, with a letter, digit, `-` or `_`
first. It cannot be a name that Windows reserves for a device: `con`, `prn`,
`aux`, `nul`, `com1` to `com9` or `lpt1` to `lpt9`, in any case, alone or
before a `.`.
In the project's `.source-sentry/remotes/` directory, a bare `.lock`
or `.yaml` is an owner file with an invalid empty name. The format matches
a local lockfile, with these differences:

- **Keys are identities rather than paths.** `google-drive:<file-id>`,
  `canva:<design-id>` and `miro:<board-id>` name a file on a supported
  service. `abstract:<name>` names anything else, such as a video, under a
  name you choose.
- **`url`** may be added to any document, for convenience. It never changes
  the document's identity.
- **`retired` keys hold the same non-empty, ordered lists of tombstones.**
- **An identity's live entry and tombstones belong in one owner lockfile
  across the repository.** Two live entries are a `double-claim`. If an
  identity has a tombstone in one owner lockfile and an entry or tombstone
  in another, `check` reports `retired-in-another-lockfile`. The diagnostics
  appear in each project concerned. A move between owners carries the live
  entry and its tombstones to the destination lockfile together.
- **`seal` and `completed` are forbidden**, including in every tombstone:
  remote documents cannot be records or series members.
- **Non-empty `renamed` lists are forbidden in live declarations.** Owner
  tombstones forbid the field entirely. `rename` refuses remote identities,
  and a move between owners keeps the identity.

Sources of remote documents must start with `/` or `:/`, because a remote
document has no directory to be relative to.

## The JSON report

`check --format json` prints one JSON object, also when the configs are
invalid. A failure before evaluation, such as a revision that does not
resolve, and invalid command-line usage print an error instead, with no JSON.
The object's keys are sorted, as in lockfiles, and `schema` versions the
format for tools that read it, such as CI jobs.

`check --all-projects --format json` wraps the individual reports in a
single object. Its `project` names the starting project. Its `projects`
array lists that project and its descendants in repository path order.
Each entry has the fields below plus a repository-relative `project` name
(`.` for the repository), even if the project has no subjects.

The combined object has its own `schema`, the shared `at`, `revision` and
`threshold`, the highest `exit-code`, and both `gates`. A gate passes only
if every project passes it. The combined `summary` adds each project's
outcomes and errors. A diagnostic that affects two checks counts in both.
If a project cannot be read, its report has a `project-read-failed`
operational error at the project root and an empty `subjects` array.

Each individual report follows the same format as `check --format json`.

- **`at`, `revision`, `context` and `threshold`** say what was evaluated, and
  how. `exit-code` gives the result at that threshold, and `gates` gives
  both gates' answers. Configuration, integrity and operational errors
  fail both gates. A failing outcome also fails both gates, and a warning
  outcome fails the report gate.
- Each subject and diagnostic location includes **`project`**, the repository
  path of its project root (`.` for the repository root). Paths in that
  subject or location are relative to its project, with `../` for sources
  outside it.
- **`subjects`** are the things judged: `document`, `unclaimed` and `series`.
  Each subject has:
  - its `facts`;
  - its `outcome`;
  - a `judgement` per fact, whose `rule` is `null` for the context's fallback
    or for `fresh`, which always passes;
  - for documents, the effective `settings`, each with its origin: `cadence`,
    `classes`, `grace`, `owners` and `reread`, the reread schedule; the
    `sources` with their state and clock; and the next `deadline`, the
    earliest of the document's change deadlines and its reread deadline:
    the `due` day (`null` when due at once), `due-from` and `overdue-from`,
    the instants it becomes due and overdue, `kind`, which is `change` for
    the review of a change and `reread` for a reread of the whole document,
    and `provisional`, true when it dates a change or a declaration that
    exists only in the working tree as if committed at `at`; such a
    deadline moves once the change is committed.
- **`origin`** is one of three kinds:
  - `config`: a file, line, import chain and scope. The scope is `repository`,
    `directory:<path>` or `remote:<owner>`, written like `track`'s placements;
  - `declaration`: a file and field;
  - `built-in`.
- **`diagnostics`** have a `severity` (`warning`, `configuration-error`,
  `integrity-error` or `operational-error`), a stable `code`, a `message` and
  a `location`; `related` lists other involved locations, sorted.

Other JSON variants:

- An unjudged subject has `judgement: null` and `outcome: null`, and
  `summary` counts it under no outcome.
- Unclaimed series entries add `inherit-from`, the project-relative path of the
  newest earlier entry with a live declaration that registration would
  copy. The field is omitted when there is no such predecessor, or while an
  error would refuse the registration. Human
  `check` and `explain` output also name the `source-sentry track <path>`
  command to register the entry.
- Documents may add `record` (seal check), `awaiting-seal` (series reference),
  `stale-upstreams` (direct upstream documents that need review),
  `due-upstreams` (those of them that are due, or wait on one that is),
  `unattested` (review clock) or `unattested-patterns` (the patterns that
  match no file and were never reviewed, when they keep the document
  `stale`). Each of these patterns has `declared`, its spelling in the
  declaration, `pattern` and `clock`.
  Pattern members add `pattern`. Every `pattern` is resolved against its
  project's root.
- A clock is `{commit, since}` when started, `null` when idle, `"not-started"`
  for working-tree-only changes, `"unknown"` when the attested oid never
  appears in history, or `"failed"` when dating fails.
- `revision` is `{kind: "commit", commit: <oid>}` for a committed snapshot;
  a working tree uses `{kind: "working-tree", head: <oid or null>}`.

When a config cannot be loaded, nothing is evaluated: the report has
`context: null`, an empty `subjects` array and an `invalid-config` diagnostic
for each config error, except invalid cadences and reread schedules, which use
`invalid-schedule`.
Its location names the config, so its message says only what is wrong. The
exit code is 3.

## Diagnostic codes

Each code has a fixed severity. Warnings do not affect the exit code;
configuration and integrity errors exit 3, and operational errors exit 4.
Context rules cannot downgrade errors.

| Code | Severity | Meaning |
|---|---|---|
| `invalid-lockfile` | configuration-error | Lockfile cannot be read. |
| `invalid-declaration` | configuration-error | On-file declaration cannot be read. |
| `unread-declaration` | warning | An on-file declaration is in UTF-16 or UTF-32 text, which is not read, and nothing else declares the document. |
| `double-claim` | integrity-error | A document has multiple declarations. |
| `retired-in-another-lockfile` | configuration-error | Remote retirement conflicts across owners. |
| `outside-authority` | configuration-error | A nearer lockfile owns the path. |
| `missing-document` | configuration-error | A listed document is absent. |
| `missing-record` | integrity-error | A sealed record is absent without retirement. |
| `undeclared-class` | configuration-error | A class is not declared. |
| `invalid-source-path` | configuration-error | A source or member path cannot resolve. |
| `lockfile-source` | configuration-error | A path source names a Source Sentry lockfile; recording reviews rewrites it. |
| `missing-source` | configuration-error | An explicit live source is absent. |
| `invalid-pattern` | configuration-error | A source pattern cannot compile or resolve. |
| `self-dependency` | configuration-error | A document names itself as a source. |
| `empty-pattern` | warning | A source pattern, or a `documents.include` pattern that holds a backslash, matches no tracked path. |
| `on-file-source` | configuration-error | A source document needs lockfile tracking. |
| `dependency-cycle` | configuration-error | Document dependencies form a cycle. |
| `series-overlap` | configuration-error | A file matches multiple series. |
| `duplicate-version` | configuration-error | Series entries share a parsed version. |
| `invalid-version` | configuration-error | A series version does not parse. |
| `case-collision` | warning | Tracked sibling names have the same Unicode lowercase spelling and may collide on a case-insensitive filesystem. |
| `invalid-config` | configuration-error | Config loading failed. |
| `unknown-context` | configuration-error | The requested context is not declared. |
| `invalid-context` | configuration-error | A declared context has invalid rules. |
| `unsupported-defaults-version` | configuration-error | This build lacks the pinned default policy. |
| `broken-defaults` | configuration-error | The built-in default context is unreadable. |
| `invalid-time-zone` | configuration-error | The time zone is not an IANA name. |
| `invalid-schedule` | configuration-error | A cadence or reread schedule is invalid or has no required due date. |
| `future-reread` | configuration-error | A whole-document reread is dated after the evaluation, on a document with a reread schedule. |
| `submodule` | configuration-error | A source is an unsupported submodule. |
| `sealed-head` | configuration-error | The newest living-series entry is sealed. |
| `missing-head` | configuration-error | The newest living entry is missing or retired. |
| `broken-seal` | integrity-error | A record differs from its seal. |
| `unsupported-filter` | operational-error | An external clean or process filter applies. |
| `unsupported-lfs-extension` | operational-error | An LFS pointer uses unsupported extensions. |
| `crlf-in-index` | operational-error | Indexed CRLF conflicts with normalisation. |
| `shallow-history` | operational-error | A clock search reaches shallow history. |
| `future-dated` | operational-error | A clock exceeds the future-date tolerance. |
| `date-out-of-range` | operational-error | A calculation leaves the supported calendar. |
| `project-read-failed` | operational-error | `check --all-projects` could not read a project's files or history. |
