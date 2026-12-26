# How Source Sentry works

This document explains what Source Sentry is, the model behind it, and why
its rules are what they are. Each section states a rule and then the reason
for it. For the commands, see [`cli.md`](cli.md); for the internal codebase
architecture, [`architecture/`](architecture/README.md); for the file formats,
[`../structure/`](../structure/README.md); for CI,
[`../recipes/`](../recipes/README.md); for coding agents,
[`../skills/source-sentry/`](../skills/source-sentry/SKILL.md).

## What it is for

Documentation describes code, and code changes. Nothing tells the author of a
change that a page somewhere now describes something that no longer exists.
Source Sentry makes that link explicit. Each document declares the files it
describes, its **sources**. When a source changes, the document is **stale**
until someone reads the change, corrects the document if needed, and records
that review.

It keeps two kinds of writing apart:

- **Documentation** must follow its sources: a README, a privacy policy that
  describes the data a schema retains, a tutorial.
- **Records** must not change once written: an audit, a decision, the
  findings of a test run. A record is protected by a **seal**.

Source Sentry does not read meaning. It cannot tell whether a document is
right. It tells which documents a change may have made wrong, gives each a
deadline, and records that a named reviewer looked at exact versions of the
sources. It protects against accidents, such as a forgotten page or an
edited record. Protection against intent is the job of code review and
branch protection; see [Trust](#trust).

## The model in brief

1. A **declaration** names a document's sources, and optionally its classes,
   owners and schedule.
2. A **review** records, for each source, the exact version the document was
   confirmed against, with when and by whom.
3. `check` compares every source with its reviewed version and derives
   **facts** about each document, such as `stale` or `overdue`.
4. A **context**, chosen by whoever runs `check`, maps facts to **outcomes**:
   `pass`, `notice`, `warn` or `fail`.
5. A **gate** turns the outcomes into an exit code that CI can act on.

Facts describe the repository and depend on nothing else. Outcomes are
policy, and depend on the context. The same stale privacy policy can warn on
a development branch and block a production deploy.

## Reviews

**A review covers sources, one by one.** Each source of a document stores the
version it was reviewed at and its own `reviewed`, with `at` and `by`.
Reviewing one source says nothing about the others.

> **Why.** A review is a claim, and it should claim only what was read. A
> date per source records the confirmation against that source, so a
> reviewer who checked one change does not vouch for another.

**A review is bound to exact versions.** `diff` shows what changed in each
source since its review and prints the `attest` command that records the
review, with one `--expect` per file shown. `attest` refuses if any of them
has changed since.

> **Why.** Exact expectations keep an unread change from slipping into
> someone else's approval. They also let the reviewer be someone who does
> not use git: a developer can send the output of `diff` to a legal or
> marketing colleague, and record their approval against exactly what they
> were shown.

**A review confirms that the document still describes what changed.**
The first review of a file sets its baseline. Thereafter, `attest` and
interactive `review` update the reviewer and time only for new or changed
files. Use `attest --reconfirm` when you checked every selected source again.

> **Why.** If Ana reviewed a guide against two files and Bruno later
> checked a change to just one, the review of the other file is still Ana's.

**Without expectations, `attest` records the working tree as it is,** and
says what it recorded.

> **Why.** A developer who reviews their own change reviewed the working
> tree in front of them.

**A review records working-tree content, not a commit.** The source change,
the document's correction and the review can be committed together.

> **Why.** Recording a commit would need two commits for every change: one
> to create the version, and one to say it was reviewed.

**Rereading the whole document is a separate claim.** The document's own
`reviewed` means that all of it was reread. Only `attest --reread`, with or
without `--reconfirm`, or an answer in `review` that records a reread sets
it. A document without sources can only be reviewed this way. A
[reread schedule](#reread-schedules) puts a deadline on this claim.

> **Why.** "I checked the document against this change" and "I read the
> whole document again" are different statements, and a reader of the
> history should be able to tell them apart.

**Tracking a document records no review.** A document is `unattested` while
nothing about it has ever been reviewed. Once any review exists, a source
that was never reviewed makes the document `stale` instead.

> **Why.** Registration is not reading. If tracking a document marked it as
> reviewed, the first check would pass over text that nobody had compared
> with its sources.

**A review names a person, never an address, and takes its time from the
clock.** `by` is a name, from `--reviewer`, or from git's configuration, or
`null` when none is known. A name that contains `@` is refused. `at` is the
moment `attest` ran, in UTC, to the second; there is no option to set it.

> **Why.** Lockfiles are permanent and may be published, so email addresses
> stay out of them, and `null` says "unknown" without borrowing a real name.
> The reviewer is recorded separately from the commit's author because they
> may differ: the developer who enters a legal colleague's approval is not
> the reviewer. Times are kept to the second because, in a large team, a
> day holds many reviews. Backdating is not offered, because a review
> entered today was entered today.

**Names and stored times are information, not evidence.** They do not
authenticate anyone, and they date no deadline but one: a
[reread schedule](#reread-schedules) counts from the time stored with the
last reread. Every other deadline comes from the repository's history; see
[Clocks](#clocks-and-deadlines).

## What counts as a change

**A source has changed when its content has, as git would store it.** Git's
own conversions apply, line endings included. A change that is reverted
makes the document fresh again.

> **Why.** Windows and Linux must agree on whether a file changed. Git
> already defines the answer, and Source Sentry asks git rather than
> imitating its conversion rules, which is fragile.

**Only files that git tracks count.** A new file counts once it is added
with `git add`, even before it is committed.

> **Why.** A file that exists on one machine and not in the repository is
> absent from CI. Counting it locally would make the two disagree.

**What cannot be compared is an error, never a guess.**

- A file in **Git LFS** is compared by its pointer, which Source Sentry
  computes itself. It never runs the LFS filter, because that filter writes
  into the repository, and `check` must not.
- A file behind **any other clean filter** cannot be compared. `check`
  reports an error that names the filter, does not judge the documents that
  cite the file, and exits 4; `--rev` evaluates a commit instead, where the
  stored content is known.
- A **submodule** is not supported, and is reported.
- A file whose line endings in the index contradict its attributes is
  reported with a `git add --renormalize` command for that file, because
  hashing and adding would otherwise disagree about its content. If the
  file is in a merge conflict, resolve it and stage the resolution first.
- A file that git still lists as **unmerged** can be compared, but `attest`
  and `review` refuse it until its resolution is staged.
- A **symbolic link** is compared as git stores it and is never followed.
  Declare the file it points to as a source of its own.
- A **directory junction** on Windows is an ordinary directory to git, so the
  tracked files below it are read like any others. Source Sentry never writes
  through one: a change to a lockfile or document below it is refused.

## Clocks and deadlines

A stale document is not yet late. Each changed source has a **clock**, and
the document's schedule turns the clock into a deadline. From the start of
its due day the document is also `due`, and past the deadline it is also
`overdue`.

**Source Sentry dates a change to the commit where the source first
differed from its reviewed version.** It walks the history backwards from
the commit being checked. The clock starts no earlier than the commit that
introduced the source or pattern membership.

A reviewed pattern member that stops matching because the pattern was
narrowed starts its clock at the narrowing commit if it was still fresh.
An already-drifted member keeps its earlier clock.

> **Why.** Dating from history gives the same answer on a laptop and in CI,
> today and next month. A date taken from the machine that runs the check
> would depend on who asks, and when.

**Later changes never restart a clock.** Neither does reviewing another
source, nor rereading the document. Each source has its own clock, and the
document takes the earliest deadline still outstanding.

> **Why.** Otherwise a document could stay late forever without ever being
> overdue, simply because its source keeps being edited.

**History is followed along first parents.** A change made on a branch
counts from the commit that merged it.

> **Why.** What matters is when the change landed on the line being
> checked, not when it was first written elsewhere.

**A new obligation starts no earlier than the commit that introduced it:**
a newly declared source, a file that newly matches a pattern, a newly
tracked document.

**An uncommitted change has no clock yet.** The document is stale at once,
but its deadline starts counting when the change is committed. Uncommitted
edits never reset a clock that is already running.

**Whether it is due is decided by a provisional clock,** as if the change
were committed at the instant of the check. The provisional deadline is
reported as such, and moves when the change is committed. It never makes a
document `overdue`.

> **Why.** Without it, a document that must follow its sources at once
> would only be a notice until the change is committed, and an agent that
> checks before it commits could not tell that document from one that may
> wait for its review day.

**A clock's date is the earliest committer date from its commit through to
the commit being checked.**

> **Why.** A commit cannot have landed later than a commit that follows it.
> So a commit carrying a wrong date in the future is corrected by the next
> commit that is dated properly, and the deadline does not move with it.

**A clock up to 24 hours after the evaluation is accepted. One further
ahead is an error** (`future-dated`, exit 4), which the next correctly dated
commit resolves.

> **Why.** Clocks drift, and the machine that runs the check may lag behind
> the one that made the commit. A day of tolerance absorbs that. Beyond a
> day, drift no longer explains it, and silently moving the date would
> postpone a deadline on the word of a wrong clock.

A clock dated after the check, within that day, counts from the instant of
the check when deciding whether the document is due. When it becomes overdue
does not change.

> **Why.** A commit can be dated a few hours ahead of the CI runner, for
> example when the committer's clock runs fast or the runner's lags.
> Otherwise a document with no schedule would only become due when that
> future date arrives: the pull request that made the change would get a
> notice and pass, and the warning would land later on an unrelated pull
> request.

**When the reviewed version is nowhere in the history, the change cannot be
dated.** The document is `timing-unknown`, and also `stale`, `due` and
`overdue`, with no grace. This happens, for example, when a source is reviewed and then
changed again before either version is committed.

> **Why.** The only other date available is that of the review, and a
> review can arrive months after the change it reviews. Being late at once
> warns early, and it gives the same answer before and after the commit.

**`check` never fetches.** When a clock needs history that a shallow clone
lacks, it stops with exit 4 and says how to fetch it.

**A document keeps its clocks when it moves.** History is followed through
its earlier tracking places, and `rename` records where a document came
from, so that neither a move nor a rename restarts a clock: the document's
own, or that of a document that cites it, even after the renamed document
is retired.

> **Why.** The earlier path is recorded rather than inferred, because
> inference from the lockfile's history can be misled by a hand edit, or by
> two changes in one commit. And when an old declaration cannot be read,
> it may only bring a deadline earlier: uncertainty never grants credit.

**Commits are read as stored.** Replacement refs made with `git replace`
are not applied, as with `git --no-replace-objects`.

> **Why.** Replacement refs belong to one clone and are not fetched by
> default. Applying them would make the result depend on the clone.

All of this assumes that the history can be trusted.

## Schedules

**A document is due on the first cadence date on or after its change's date
plus its grace.** Without a cadence it is due when the grace ends; with no
grace and no cadence it is due at once. Grace is a whole number of calendar
days, and a deadline falls at the end of its day in the project's time zone.

> **Why.** Some documents must follow the code immediately. Others, such as
> a marketing analysis, are produced later and in batches. Grace alone
> scatters deadlines over arbitrary dates; a cadence alone can demand work
> the day after a change. Together they say "on the next review day that is
> at least this far away".

**A document is `due` from the first instant of its due day,** and
`overdue` from the first instant of the day after. With no grace and no
cadence, it is due and overdue as soon as its clock starts.

**A cadence batches reviews.** Every change made before a review day waits
for that day, and one review covers them all: `diff` shows each source's
changes since its last review, however many commits they span.

> **Why.** A document that describes the behaviour of a whole component
> depends on almost all of it, so nearly every change makes it stale, and a
> review after each change mostly confirms that nothing needs to change.
> Telling harmless changes from meaningful ones would need an understanding
> of the code that no reliable rule provides. A cadence reduces the reviews
> without hiding any change.

**Before its due day, a stale document is a notice, not a warning,** under
the built-in default context. Grace without a cadence is therefore a period
of notices. With a cadence, give at least one day of grace: a change that
lands on a review day is otherwise due that same day.

**A cadence is a date-only recurrence rule (RFC 5545) with a start date.**

> **Why.** Cron cannot cleanly say "the first Monday of the month": it
> combines the day of the month and the day of the week with "or".

**The start date must itself be a date of the rule.**

> **Why.** It fixes how intervals are aligned, and makes the first due date
> a real due date.

**Time zones are IANA names, and UTC by default.**

> **Why.** A fixed offset is wrong for half the year wherever clocks change
> for daylight saving.

**Every date and time that people read is in the project's time zone and
names it,** as in `2026-11-07 19:00 CET`, or `review by 2026-11-20 CET` for
a date alone. That covers the reports, the previews of commands that write,
`review`, and messages about a clock or a review. A zone without an
abbreviation is named by its offset, such as `UTC-03`. The header of `check`
and `explain` adds the zone's IANA name once, as in `2026-11-07 19:00 CET
(Europe/Berlin)`, because an abbreviation such as `CST` stands for several
zones. A document of another project is dated in the zone of its own project.

> **Why.** A contributor elsewhere who reads "3:00" takes it for their own
> local time, although the project is in Germany. The project's zone is also
> the one that decides when its deadlines fall.

Two things stay as they are: instants in lockfiles, frontmatter and JSON
reports are in UTC, and a date that someone wrote, such as `dtstart` or the
version of a series entry, is quoted as written.

**Every written schedule is validated, used or not.**

> **Why.** Whether a configuration is valid must not depend on which
> document happens to use a setting.

**A schedule belongs to a document, a directory, a preset or a series,
never to a context.**

> **Why.** When work is due must not depend on who asks.

`cadence: null` removes an inherited cadence without cutting the rest of
the inheritance. The supported rules have limits: no time of day, no count
or end date, no list mixing plain and numbered weekdays, and numbered weekdays
from -4 to 5 in a monthly rule and from -52 to 53 in a yearly one.
`INTERVAL` can be at most 65,535. Each search for the next occurrence
looks up to 400 years ahead.

## Reread schedules

**A reread schedule asks for the whole document to be reread on its
dates.** `schedule.reread` is written as `cadence` is, with `dtstart` and
`rrule`, follows the same rules and is validated in the same way. It may be
set wherever a schedule may: in a document's declaration, in the project
config, a directory config, a preset or a remote owner's config. It is
inherited, and `reread: null` removes an inherited one, as `cadence: null`
does.

> **Why.** A document without sources, such as one describing a host that
> can only be checked over SSH, has no source that can change. A cadence
> only batches the reviews of source changes, so it never makes such a
> document due: a document reread in August would still pass in November.
> The reread claim already exists and, for such a document, already means
> "I checked it again"; only a deadline on it was missing. The setting
> bears the name of the claim it asks for.

**It is a setting of its own, never a meaning of `cadence`.**

> **Why.** If a cadence asked for rereads of a document without sources,
> adding a source later would silently change what the setting means.

A source that holds a snapshot of what the document describes, produced by
a script and committed, can still be added beside the schedule, to detect
drift between rereads.

**A document is due on the first date of its reread schedule after its last
reread, and overdue from the next day.** The last reread is the time stored
in the document's `reviewed`, read as a local date in the project's time
zone, so a reread on one of the schedule's dates is due again at the next
one. Grace does not apply.

> **Why.** Grace gives time after a change that arrives unannounced, while
> a reread schedule's dates are known in advance and are themselves the
> deadlines. The stored time is used rather than the commit that recorded
> it, since relying on history for it would only invite it to break later.

**A reread schedule keeps no windows.** A date that passes without a
reread is not `missed`, and one reread answers every date before it.

> **Why.** A series is a promise of time, while a reread schedule is a
> promise of recency rather than a track record. Windows would also need
> every earlier reread, read from history, where this rule needs only the
> one recorded.

**Only a reread of the whole document resets it:** `attest --reread`, or an
answer in `review` that records one. Reviewing a source does not.

> **Why.** The record keeps "checked against this change" and "read the
> whole document again" apart; see [Reviews](#reviews).

**A document never reread counts from its declaration,** from the commit
that introduced it, as the clock of an unattested document does: it is due
on the first date of its schedule after it was tracked. A schedule's dates
begin at its `dtstart`, so a `dtstart` after that is itself the first due
date. A declaration not yet committed counts from the instant of the check,
provisionally, as a change not yet committed does. Its first due date is
then after the day of the check, so the document is not yet `reread-due`.

> **Why.** A document tracked later still gets a full interval, and a
> future `dtstart` gives existing documents time when the setting is
> adopted.

**A reread dated after the instant of the check is a configuration
error,** `future-reread`, on a document with a reread schedule.

> **Why.** A stored date could otherwise be written in the future to
> postpone the deadline.

**It applies to every live document:** local and remote documents, and the
living entry of a series. It does not apply to a sealed record, nor to a
superseded series entry awaiting its seal.

> **Why.** A sealed record never changes, and `awaiting-seal` already flags
> an entry awaiting its seal.

**A series' own schedule cannot set `reread`;** set it in the schedule of
the config itself, which applies to the documents of its directory, the
series' living entry included.

> **Why.** A series' cadence already asks for a new entry each window. A
> `reread` that the series ignored would be a setting that silently does
> nothing.

## Facts, contexts and outcomes

| Fact | Meaning |
|---|---|
| `fresh` | Every source is as it was reviewed, and nothing else asks for a review or a reread; an entry awaiting its seal can still be fresh. A tracked document that is missing, or has a source that is missing or cannot be hashed, has no fact at all, since an error already says why |
| `stale` | A source changed since its review, or was never reviewed |
| `due` | A deadline has arrived: its due day has begun |
| `overdue` | A deadline has passed |
| `reread-due` | A reread deadline has arrived: its due day has begun |
| `reread-overdue` | A reread deadline has passed |
| `unattested` | Nothing about the document was ever reviewed |
| `upstream-stale` | A document it uses as a source needs review |
| `upstream-due` | A document it uses as a source is due |
| `timing-unknown` | A change could not be dated |
| `unclaimed` | An eligible file in a documentation root that nothing tracks |
| `awaiting-seal` | A superseded entry of a series that is not sealed yet |
| `missed` | A window of a series closed without its work |

**Facts are independent, not stages.** An overdue document is still due and
stale.

> **Why.** If becoming overdue replaced being stale, a document could
> escape a rule written for stale documents at the very moment it became
> more urgent.

**A due reread has facts of its own, which never spread.** A
[reread schedule](#reread-schedules) makes a document `reread-due` from its
due day, and `reread-overdue`, which is also `reread-due`, from the day
after. Neither makes it `due`, `overdue` or `stale`, and a document that
cites it as a source gains neither `upstream-due` nor `upstream-stale`.

> **Why.** A due reread says nothing about a change in content. Each fact
> has its own outcome, with the rule behind it, so that `explain` can
> account for every fact separately; a `due` that spread or not depending
> on its cause would break that. A pair, mirroring `due` and `overdue`,
> lets a context warn on one and fail on the other.

**Each fact is judged on its own, and the document takes the most severe
outcome.** A fact can therefore make a document more severe, never less.
That is why `due` marks the urgent case rather than the waiting one: a fact
meaning "stale, but it may wait" could never lower the outcome of `stale`.

> **Why.** Rules that matched combinations of facts would make one fact's
> outcome depend on the others, and `explain` could no longer give each
> fact's outcome with the rule behind it.

**A context maps facts, and optionally classes, to outcomes.** The most
severe matching outcome wins, and a context's fallback applies where no
rule matches. A document's **classes**, such as `privacy`, let rules treat
kinds of document differently.

> **Why.** What staleness means depends on what is being built. An internal
> staging build can tolerate a privacy policy that lags; a production
> deploy cannot.

**`notice` sits between passing and warning.**

> **Why.** It shows work that is approaching without painting every
> unrelated pull request red, which would teach people to ignore red.

**`fresh` always passes, and no rule can target it.** A context need not
say so.

**Errors are never downgraded.** A context decides about facts. It cannot
soften a configuration error, an integrity error such as a broken seal, or
a failure to evaluate.

> **Why.** A broken configuration must never look like an ordinary warning.

**The built-in `default` context** passes `fresh`; gives `stale`,
`upstream-stale` and `missed` a notice; and warns on everything else,
`due`, `upstream-due`, `overdue`, `reread-due` and `reread-overdue`
included. A stale document is thus a
notice until it is due, and a warning from its due day. A document without a
schedule is due as soon as it is stale, so it warns at once.

> **Why.** If being stale were a warning, every change would turn CI red at
> once, people would review at once to clear it, and a cadence would batch
> nothing.

A project that declares its own `default` replaces it entirely, and keeps
none of its rules. A fact that none of its rules names takes its fallback,
as `reread-due` and `reread-overdue` do in a context written before they
existed, until rules are added for them.

> **Why.** Full replacement is what makes gradual adoption possible: a
> project can give `unattested` a notice while it works through documents
> that existed before the tool did.

`unclaimed` is called so because "untracked" already means something else
in git.

## Gates

`check --fail-on warn|fail` sets the threshold. CI runs it twice, as two
gates:

- the **report gate** stops on a warning or a failure. It answers "is
  anything wrong?";
- the **continue gate** stops only on a failure. It answers "may the build
  go on?".

> **Why.** Most CI systems cannot show a warning: a job is green or red. A
> red report prompts the work, while the continue gate still lets a build
> through that nothing has failed.

| Exit | Meaning |
|---|---|
| 0 | Nothing reaches the threshold |
| 1 | A warning, at the `warn` threshold |
| 2 | A failure |
| 3 | A configuration or integrity error |
| 4 | The evaluation could not complete |
| 64 | Invalid usage |

> **Why.** An error has its own codes so that a script cannot mistake it
> for a document that is merely late, and "could not evaluate" is kept
> apart from "evaluated and found a problem".

**Both gates judge the same instant.** The recipe captures the time once
and passes it to both with `--at`, so that a deadline which passes between
the two runs cannot make them disagree.

**A scheduled run catches deadlines that pass without a commit.** Its report
gate stops on warnings too, so the review day prompts someone.

> **Why.** Under the built-in default, being due is a warning, not a
> failure. A scheduled run that stopped only on failures would let a review
> day pass unnoticed, and the only prompt left would be unrelated pull
> requests turning red.

**`check` is the only gate.** A stale or failing document does not change
the exit code of `changes`, `diff`, `explain`, `impact` or `review`.

**Source Sentry sends no notifications.** CI and the forge do that already,
and doing it here would mean credentials, retries and code for each
service.

## Where declarations live

**A document is declared in a lockfile or in its own frontmatter, never
both.** Two declarations for one document are an error (`double-claim`).

> **Why.** A lockfile keeps metadata out of the document; frontmatter keeps
> it beside the content. Both are useful, but if one could silently shadow
> the other, nobody could tell which one is in force.

**Lockfiles are per directory.** A `source-sentry.lock` governs its
directory and everything below it, down to the next lockfile.

> **Why.** One central file would be a merge conflict waiting for every
> pull request that touches documentation.

**Lockfiles are written by the commands, as sorted JSON with one value per
line.** They are not meant to be edited.

> **Why.** Machine-written, sorted output makes a small, predictable diff
> in review, and two people's changes rarely touch the same lines. When a
> merge does conflict, keep both sides and run `check`: conflicts are never
> settled by picking the newer timestamp.

**A PDF is tracked through a lockfile.** How a format is read is set by its
**adapter**: `md-utf8` reads and writes frontmatter, `opaque` does not.

> **Why.** A PDF is usually replaced wholesale by a fresh export, which
> would erase anything embedded in it. A lockfile survives the export.

**A document used as a source by another must be tracked in a lockfile.**

> **Why.** Recording a review in frontmatter rewrites the document itself.
> If that document were a source, every review of it would make the
> documents that depend on it stale.

**Staleness passes downstream** as `upstream-stale`, and dependency cycles
are errors.

> **Why.** Without it, a decision could look fresh while the findings it
> rests on are stale.

**So does being due,** as `upstream-due`: a document is treated as its
upstream document is, a notice while that document waits for its review
day, and a warning once it is due. The human `check` report names the
immediate citations and each upstream document that is itself due, with
its deadline when known. A due document reached by several citation paths
is named once in the dependant's details.

> **Why.** Otherwise the documents that depend on a scheduled document
> would turn CI red while it waits, and the batching would be lost for the
> whole chain.

**A lockfile-tracked document is still read for a declaration of its own.**

> **Why.** Otherwise a competing declaration in its frontmatter would go
> unnoticed.

Updating a declaration in frontmatter leaves every other key, the text and
the line endings exactly as they were.

**A declaration in frontmatter is typed as strictly as a config:** a bare
number or boolean where text belongs, such as `owners: [123]` or the old
Boolean spelling in `owners: [on]`, is an error. A quoted number where a
number belongs, such as `grace: '2'`, is also an error. A supported
explicit YAML tag sets the scalar's type, so `owners: [!!str 123]` and
`grace: !!int '2'` are valid. An explicit `!!null` tag requires one of
the [null spellings below](#configuration).

## Paths

In a declaration, a bare path starts beside the document, `/` at the
document's project root, and `:/` at the repository root. On the command
line, relative paths start in the current directory, and `-C` changes it.

> **Why.** A leading slash makes root-relative paths explicit, and `:/`
> and `-C` mean what they mean in git, which users already know.

**The repository is the one git would use** from the effective starting
directory, with the same environment: Source Sentry asks git, so `GIT_DIR`,
`GIT_WORK_TREE`, `GIT_INDEX_FILE` and git's other repository variables
apply as they do for git, and a printed `git` command reaches the same
repository. When the starting directory lies outside the working tree,
which `GIT_WORK_TREE` allows, relative paths start at the working tree's
root and are shown from it, as git takes them.
[`cli.md`](cli.md#the-repository) lists the variables.

A source may lie outside its document's project, but never outside the
repository.

> **Why.** Naming a source claims no authority over it, so there is no
> reason to confine sources to a project.

Paths are stored in one canonical spelling, with `/` separators.

> **Why.** If `a/../b` and `b` were different names, one document could be
> declared twice without the double claim being seen, and results could
> differ between machines.

Paths are matched with globs, and series versions with regular expressions.
Source patterns allow `{a,b}` alternation. The spelling of the declaration
chooses the base directory before braces are interpreted. Each arm matches
as it would on its own from that base, so `input/{**,a}/leaf.rs` also
matches `input/leaf.rs` because `**` can match zero directories. An empty
arm can omit part of the pattern. For example, `{,a}b.txt` matches `b.txt`
and `ab.txt`. Empty and `.` components are skipped in each arm. For
example, `{/a,./b}` beside
`docs/guide.md` matches `docs/a` and `docs/b`. Each arm resolves `..`
against its preceding component, so `/input/{a/..,b}/leaf.rs` matches
`input/leaf.rs` and `input/b/leaf.rs` from the project root. An invalid
arm makes the entire pattern invalid. This includes an empty pattern
body, as in `{,leaf.txt}` or `/{,leaf.txt}`, or an arm that resolves to
the repository root, as in `/{.,leaf.txt}` in the root project. An arm
is also invalid if it goes above the repository root or uses `..` to
remove a wildcard component. Config patterns such as `documents.ignore`
use `.gitignore` syntax, in which braces are literal.

> **Why.** Globs are what `.gitignore` taught everyone, and the punctuation
> and anchoring of regular expressions are error-prone for paths. Parsing a
> version needs a capture group, which only a regular expression has.

## Patterns

**A pattern expands into files that are each reviewed at their own
version.** A file that newly matches is a source that was never reviewed; a
file that no longer matches is a change too.

A source pattern cannot end with `/`, including after substituting any
brace alternative. For example, `dir/{,leaf.txt}` is invalid because its
empty arm leaves `dir/`. An empty arm can still omit an interior
component, so `dir/{,sub}/leaf.txt` matches both `dir/leaf.txt` and
`dir/sub/leaf.txt`.
Remove a trailing slash to name a file, or use a glob such as `dir/**` for
the files beneath a directory.

> **Why.** Patterns give finer control than naming a directory, and new
> files are picked up without anyone remembering to declare them.

**A pattern is reviewed as a whole.** `attest --source` selects whole
sources, never single files of a pattern. Within a selected pattern, only
new and changed files receive a new review, and removed files are dropped.
The pattern's own review is renewed when a file joins, changes or leaves,
even when the last file leaves. `--reconfirm` renews the pattern and all
its files.

**A pattern that matches nothing is only a warning** (`empty-pattern`).
`track` refuses a new pattern that matches nothing, and `attest` one that
was never reviewed, but a reviewed pattern whose last file was deleted is an
ordinary change to acknowledge.

> **Why.** If an empty pattern were an error, the removal of its last file
> could never be reviewed.

A pattern that matches nothing and was never reviewed is still a source
that was never reviewed: it makes a reviewed document `stale`, counted from
the pattern's declaration. `attest` refuses it, so correct the pattern or
remove it with `untrack`. It has no file to list, so `check --format json`
names it under the document's `unattested-patterns` instead of its `sources`.

A broad pattern makes many reviews for small changes, and reviews that come
too often stop being read. Prefer the narrowest pattern that covers what
the document describes. When a document truly describes a whole component,
give it a cadence instead, so that its reviews come in batches; see
[Schedules](#schedules).

## Records, seals and retirement

**A record is sealed explicitly.** `seal` stores the record's content
version; from then on, any difference is an integrity error
(`broken-seal`). `attest` can never seal, nor seal again.

> **Why.** If an ordinary review could set the seal, the routine answer to
> "this changed" would overwrite the very protection that reports it.

**A record is never corrected in place.** Restore it from git. If it is
wrong, write a new record that supersedes it.

**A sealed record's sources are frozen.** They say what it was based on, and
are no longer checked.

**Removing a document is explicit.** `retire` replaces its lockfile entry
with a tombstone that keeps its seal. A record deleted without one is an
integrity error. You can retire a record if its seal is broken or if the
seal could not be checked. The retirement plan shows the sealed and current
object IDs when they differ, or reports why the record could not be
compared with its seal, including in a dry run.
A local tombstone also keeps the document's rename history, so its series
credit and the drift clocks of documents that cite it survive a rename and
retirement committed together.

> **Why.** The removal of a record should be as visible as the record was.
> Tombstones sit in their own section, so a path can be used again later.

A document declared in its own frontmatter is not retired: deleting the key
or the file ends its tracking.

## Series

A **series** groups versioned files, such as `audit-2026-03-01.md`, by a
pattern that captures the version: a whole number, a dotted number or a
date.

**Versions are compared as values, not as text.**

> **Why.** As text, `v0.0.10` sorts before `v0.0.9`. And `v0.3` equals
> `v0.3.0`, so that a duplicate cannot hide behind a trailing zero.

**A series is `living` or `records-only`.** In a living series the newest
entry is documentation and its predecessors are records. In a records-only
series every entry is a record, as for recurring audits.

**A superseded entry waits for its seal** (`awaiting-seal`) until someone
seals it, and a sealed predecessor never becomes live again, even if its
successor is deleted. While the newest entry of a living series is missing,
the series is not judged and does not count as passing: `check` reports the
error `missing-head` in place of its facts.

**A new entry is registered with `track`,** which copies its predecessor's
declaration without any review. `check` points to the command but never
registers anything itself.

**A cadence on a series asks for one completed entry per window.** An entry
completes once. A record completes when its seal is committed. A living
entry completes when the first review that leaves all its sources attested
is committed.
Removing a source can complete the entry if its remaining sources are all
attested. A pattern that matches nothing still needs its own review. The
newest window that closed without a completion is `overdue`. When a later
entry completes, that window becomes `missed`, as every older window without
a completion already is.

> **Why.** Counting completions accepts work finished early, refuses to
> count a file that merely exists, and keeps later changes from rewriting
> what was done on time. `missed` is kept apart from `overdue` so that
> skipped work is neither forgotten nor a permanent block.

**The living entry follows a [reread schedule](#reread-schedules) as any
live document does.** A series' own schedule cannot set one.

## Discovery

**A directory with a lockfile is a documentation root,** unless its config
says `root: false`, and so is one whose config says `root: true`. In a root, an eligible file that nothing
tracks is `unclaimed`. By default the eligible files are `.md`, `.txt` and
`.pdf`.

**A declaration in a document counts only in UTF-8 text.** One in UTF-16 or
UTF-32 text is not read, and the document gets an `unread-declaration`
warning unless a lockfile tracks it.

> **Why.** It catches the new page nobody declared, the new version of a
> series, and the declaration deleted by accident.

## Configuration

**Configuration is strict YAML.** Unknown keys, duplicate keys, several
documents in one file, merge keys, unsupported tags, the old booleans
such as `yes` and `no`, a bare number or boolean where text belongs, such
as `owners: [123]`, and a quoted one where a number or boolean belongs,
such as `grace: '2'`, are errors, each naming the file, the setting and
the correction. A supported explicit YAML tag sets the scalar's type before
the field is checked. For example, `!!str 123` is text, `!!int '2'` is an
integer, and `!!bool 'true'` is a boolean. An explicit `!!null` tag accepts
`null`, `Null`, `NULL`, `~`, or an empty value. Other values under that
tag are errors in configs, presets and declarations.

> **Why.** YAML was chosen to match frontmatter, and its loose corners are
> where a policy file silently means something other than what was
> written. Merge keys would also be a second way to combine settings beside
> imports.

**Settings resolve from the outside in:** the built-in defaults, the
project's config and its imports, each directory config down to the
document, then the document's own declaration. `inherit: false` cuts the
directory configs above.

> **Why.** Settings are inherited so that they are written once. The cut
> exists so that a directory can start clean without having to remember
> and override every choice above it.

**Presets hold settings shared by documents of one nature,** and are
brought in by name with `imports`. Presets may import presets, nested at
most 32 deep, and one config's imports may expand to at most 4,096 presets,
each repeated import counted every time; passing either limit is a
configuration error.

**Declare classes and contexts in the project's config or in a preset it
imports directly.** Directory configs, paired configs and other presets
cannot import a preset that declares classes or contexts. Repeated imports of
the same preset count each written definition once. Definitions of the same
class or context in two files are a configuration error.

> **Why.** The project's config shows where all of its class and context
> definitions come from, including definitions shared across projects.

**A document's declaration can set its classes, owners and schedule.** The
classes or owners that it names replace the inherited ones as a whole.
Classes and contexts are defined in project configuration. `explain` shows
where each effective setting comes from.

## Projects

**A directory with a tracked `.source-sentry/source-sentry.yaml` is a
project,** and the repository root always is one. Projects nest, and a path
belongs to its nearest project.

**A project inherits nothing from the project around it.** Projects share
settings only by importing a preset by name.

> **Why.** Nothing arrives unannounced, and a project taken out of its
> repository cannot silently lose a setting it never named.

**`check` covers one project by default.** `check --all-projects` and
`review` also visit every nested project.

> **Why.** Each project should get the same judgement it would receive
> on its own. A combined check runs each project's gate at the same instant
> and returns the highest exit code. A requested context must exist in
> every project. Interactive review can announce a fallback to a project's
> default and let the reviewer decide how to proceed.

**A document belongs to the project its path lies in,** and its declaration
lives there. When a source is a document of another project, only that
document's freshness and dependencies are evaluated. The other project's
contexts and scoped rules are ignored, so errors in them stay with that
project. The citing report includes errors in the rest of that project's
configuration, the errors met
while hashing the cited document's own sources, and an unreadable lockfile
in the cited document's directory or one above it in that project, which
could hold its declaration. A fault in an unrelated document of that
project, or an unreadable lockfile elsewhere in it, is not reported and does
not stop the check.

> **Why.** Freshness is a fact and depends on no policy, so it can cross a
> project boundary. Outcomes are policy, and stay inside. Evaluating the
> whole other project would search more than the citation needs.

## Remote documents

A document need not be a file in the repository. A **remote document** is
tracked by identity:

- `abstract:<name>` for anything at all, such as a tutorial video, under a
  name chosen in the repository;
- `google-drive:<id>`, `canva:<id>` or `miro:<id>` for a file on a
  supported service.

> **Why.** A video can depend on code without Source Sentry understanding
> video. The identity is a stable id rather than a URL, because one file
> has many URLs.

Remote documents are kept in one lockfile per **owner**, under
`.source-sentry/remotes/`. The owner's name is the lockfile's name without
`.lock`. A valid name starts with an ASCII letter, digit, `-` or `_`, and
can also contain `.` after the first character. A name that Windows reserves
for a device is not valid: `con`, `prn`, `aux`, `nul`, `com1` to `com9` or
`lpt1` to `lpt9`, in any case, alone or before a `.`. A file named just
`.lock` or `.yaml` in that directory is an owner file with an invalid empty name.
`check` and `migrate` report the invalid name.

> **Why.** Conflicts follow the people who edit, not the services that
> host, and a file per owner lets `CODEOWNERS` protect, for example, the
> legal team's reviews.

Keep a remote identity's live entry and all its tombstones in one owner
lockfile across the repository. A remote document may move between owners
within or across projects, carrying its tombstones. `check` reports a
double claim when two owner lockfiles have a live entry for the same
identity, and a retirement conflict when an identity's tombstones and
other entries span owner lockfiles. It reports the conflict in each
project concerned, and `track` refuses to create it.

Source Sentry does not contact the services. Whether a remote document
still exists is unknown to it, and a remote document cannot be a record or
a member of a series, nor be renamed. Owner names are labels for reports, not identities.

## What changes files

**`check` changes nothing.** It writes no file, does not touch the index,
creates no git object and fetches nothing.

> **Why.** A check that rewrote lockfiles would leave CI with a dirty
> tree, and a gate must be safe to run anywhere, any number of times.

**A command that changes files prints its plan and asks.** `--yes` answers
the question, `--dry-run` prints the plan only, and without a terminal or
`--yes` the command refuses.

> **Why.** Nothing should change silently, least of all in CI.

**A change is applied completely or not at all,** and a refusal says what is
wrong and what to do. `--yes` never overrides a refusal.

**A lockfile deleted only from the working tree is not started anew.** While
git's index still holds entries that a new lockfile would lose, the command
refuses and suggests `git restore`. So does one that would declare a document of
those entries in another place, without its earlier reviews.

**Creating a file or restoring a deleted file requires a free path.** If
another program creates something there before placement, the command
leaves it in place and reports a stale plan (exit 4). During rollback the
error also names the backup so you can recover the deleted file. Both
placements require hard-link support on the volume. Source Sentry refuses
the placement if hard linking fails.

**A file that a command creates is marked intent-to-add,** and the command
says so. This is the only change Source Sentry ever makes to the index.

> **Why.** Only tracked files count, so a new lockfile that git did not
> know would be invisible to the next `check`. Staging its content would
> stage something the user did not ask to stage; intent-to-add records the
> path and leaves the content to them.

There is no cache. `--no-cache` is accepted and reserved.

The command has no short alias: `ss` is already a networking tool.

## Trust

Source Sentry's guarantees hold as long as its policy is protected by
review. The policy is every file that decides what is checked and how
strictly: lockfiles, configs and presets, declarations in frontmatter, and
the CI workflow that chooses the context and the threshold. Protect them
with code owners and branch protection;
[`../recipes/`](../recipes/README.md#protected-policy-surfaces) shows how.

Within that boundary:

- a recorded review means that someone ran `attest`, or answered `review`,
  against those exact versions. It does not prove who, nor that they read
  carefully;
- reviewer and owner names are labels;
- the repository's history is taken as true.

Weakening the policy makes a check pass without making the documentation
right. Lowering a threshold, widening a grace period, adding a cadence,
removing a source or retiring a document are policy changes, to be made on
purpose and reviewed as such.

## What is not supported

- Submodules, and files behind a clean filter other than Git LFS.
- A bare repository without `GIT_WORK_TREE`, and a `GIT_COMMON_DIR` other
  than the common directory that the git directory names itself.
- A repository that stores its refs as `reftable`, rather than in git's
  default `files` storage.
- Git LFS pointers that use extensions.
- Paths that are not valid UTF-8. A commit that holds such a path cannot be
  checked, and such a name in an older commit's `.source-sentry/remotes` is
  not read as a lockfile.
- Paths that contain a control character, such as a tab or a line break. A
  snapshot that holds one cannot be checked either.
- Checking whether a remote document exists.
- Pre-release ordering of versions in a series.
- Signed or notarised binaries.
