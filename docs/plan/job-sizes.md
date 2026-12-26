# Job sizes and queue priority

Planned 2026-12-26 with the owner. It goes before the [refactor](refactor.md) by
the owner's decision, and takes over the former plan for priorities. Released as
v0.3.0.

## Why

Many agents share the machine without talking to each other. Today every job is
the same to `gatr`: a prettier run and a full test suite take the same slot and
wait in the same line, and nothing says that one job is more urgent than
another. The size says what a job costs, the priority says how soon it is
needed, and `gatr status` shows an agent both for everyone else's work, so that
it can place its own.

## Decided by the owner

- Three sizes besides measurements. Small: prettier, docs changes and the like;
  all small jobs share 2 CPUs and any number may run. Medium: lints and the
  like. Large: full test suites and the like. Each size has its own CPU affinity
  and priority. A measurement waits for the queue to drain, then runs alone.
- A job without `--size` is medium.
- A formatter over a whole repository is small, `cargo fmt` too, since it
  compiles nothing. One over just the files an agent touched runs outside
  `gatr`.
- `--slots` and `gatr limit jobs` go; `gatr limit medium N|off` and
  `gatr limit large N|off` replace them.
- Each job has a priority, waiting jobs run in priority order, and an agent can
  raise its job's priority for urgent work, such as a security fix.
- The sessions share one machine, so the queue is fair between them.
- Jobs leave 5 to 10% of the machine free, so that the desktop does not lag or
  freeze while agents work.
- The GPU lock ([plan](gpu-lock.md)) ships in the same release.

## Sizes

`gatr job --size small|medium|large`, recorded in the job's entry and ticket.

|                          | Small                 | Medium           | Large            |
| ------------------------ | --------------------- | ---------------- | ---------------- |
| CPUs                     | the 2 highest, shared | the shared CPUs  | the shared CPUs  |
| At once                  | no limit              | its lane's limit | its lane's limit |
| Share weight             | none                  | 1                | 2                |
| Niceness (Unix)          | unchanged             | 5                | 10               |
| Priority class (Windows) | unchanged             | below normal     | idle             |
| Parallelism variables    | 1                     | its CPU share    | its CPU share    |

- **Lanes.** Medium and large each have a limit and a queue of their own, and
  neither waits for the other's slots, so a queue of test suites holds up no
  lint. The default limit is half the shared CPUs over the size's least CPUs, at
  least 1: 7 medium and 3 large on 32 CPUs.
- **Headroom.** The desktop keeps CPUs / 16 (rounded down, at least 1) that no
  job is pinned to: 2 of 32. A lone job leaves them free too. A measurement does
  not: it runs alone and needs the whole machine.
- **Shared CPUs** are what is left after the headroom and the small jobs' 2: 28
  of 32. Where fewer than 6 would be left, nothing is set aside: small jobs
  still run on the 2 highest, and the others may use every CPU.
- **Memory** lowers the default limits: half the machine's memory over 4 GiB for
  medium and over 8 GiB for large, at least 1. A 15 GiB machine gets 1 and 1, a
  60 GiB one keeps 7 and 3. The figures are a first guess; measure real jobs
  before the release. A limit the user sets is taken as it is.
- **A job's CPUs are set once, before its command starts, and never changed
  while it runs.** Small jobs get their 2, medium and large ones all the shared
  CPUs, a lone job no more than that. The kernel's scheduler divides them, with
  the niceness per size. v0.2.0 gave each job a slice of its own and resized it
  as others started and ended. That can crash a program that asks for its CPUs
  more than once: rust-lld sizes its per-thread memory from one answer and its
  thread pool from a later one, and writes out of bounds when the set grew in
  between (reproduced by the crcbl session on 2026-12-26: 12 of 12 links crash,
  none with a fixed set). `limit::rebalance_normal` goes.
- **The parallelism variables** hold a medium or large job to its share as it
  starts: the shared CPUs by weight among the jobs then running, at least its
  size's least CPUs.
- **Switching the mode** still moves running jobs: onto the 2 CPUs, and back to
  the CPUs of their size when it is turned off. Growing the set there keeps the
  same small risk, once per switch, since a job left on 2 CPUs would crawl to
  its end. The README says so.
- **Low compute mode:** every size runs on the same 2 CPUs with parallelism 1
  and the mode's limits, at most 1 medium and 1 large at a time.
- **Measurements** wait for the jobs of every size, and jobs of every size wait
  while one runs. A waiting job says how long the hold can still last (its
  expiry, an upper bound).
- **A nested job** is part of the outer one: its own `--size` and `--priority`
  are ignored, and it says so. One that left its parent and has to queue takes
  no turn among the jobs, and goes before every queued measurement.
- No `--size`: medium, with one line on stderr naming the choices.
- `--slots` and `limit jobs` are usage errors that name the replacement. A
  `budget` file left by v0.2.0 is ignored, and `clean` removes it.
- macOS has no affinity: limits, niceness and the parallelism variables only.

## Priority

`--priority high|normal|low` on `job`, `perf` and `perf-acquire`; normal without
it. `gatr priority ID LEVEL` changes that of a waiting job or measurement.

- **Order in a lane:** effective priority, then fairness, then arrival. A job
  starts only when no job that ranks before it in its lane still waits. Nothing
  running is stopped or slowed for one that waits.
- **Fair between sessions:** among waiters of the same effective priority, a
  session served in the lane within the last `PRIORITY_AGE` goes after one that
  was not. Among those served, the one with the fewest jobs running in the lane
  goes first, then the one served longest ago. Among the others, running jobs do
  not count, or one job that never ends would hold back its session for good:
  the session whose waiting jobs began to age first goes first. Within a
  session, the priority that was asked for decides, then arrival, so its urgent
  job does not wait behind its own aged backlog. So a session that queues ten
  jobs does not hold up one that queues its first, also where a lane has one
  slot and nobody has a job running as it frees. Work without a session id
  counts by repository. With nobody else waiting, a session may use everything.
- **An urgent job can still wait for one aged job of each other session,** jobs
  that have waited over an hour themselves. Accepted: ranking it before them
  would let a stream of urgent jobs hold them back for good.
- **When a session was last served** is kept per size and graphics card, small
  ones included for GPU jobs, which have no lane, in one small file, written
  under `budget.lock` as a job is admitted. Lines older than a day are dropped
  then, only to keep the file small: they must outlive any job, or a session's
  backlog of long jobs would age from its arrival again and go first every time.
  A missing or damaged file means that nobody was served, and the next admission
  replaces it. A job that cannot write it starts all the same, and says so.
- **Ageing:** a waiter's effective priority rises one level for every
  `PRIORITY_AGE`, up to high, counted from its arrival or from when its session
  was last served in the lane, whichever is later. So a session that gets
  nothing rises until it is served, and the rest of a long backlog does not
  outrank newcomers just by being long. A session that keeps queueing normal
  work can hold back its own jobs of a lower priority, and only those. The
  interval is a constant, 60 minutes: simulated with 20, urgent jobs waited
  behind aged backlogs.
- **Between jobs and measurements** one order holds: effective priority, then
  the time each one ages from. For a measurement that is its arrival, for a job
  its arrival or its session's last service, whichever is later. A measurement
  lets the jobs before it in that order go first, and no others but nested ones:
  a normal one waits for no low job, one that has waited an hour is high, and a
  session that was served after it arrived no longer holds it back with older
  jobs. By the job's arrival alone, a few sessions that each keep an old job
  behind their urgent ones would hold it back for good. Measurements order among
  themselves the same way.
- **An urgent job also waits for each measurement that ranks before it,** so for
  every earlier one that has risen to high. Measurements have no order between
  sessions, as they are few.
- **A waiting measurement changes nothing about the order in a lane,** and no
  job ever waits for one that is still queued, which is what rules out a
  deadlock. Two earlier rules, under which it waited for every job queued before
  it, or put those first in their lane, let one session's stream of urgent jobs,
  or a long backlog, hold up everybody.
- **`--drain` bounds only the wait for running jobs,** from when no queued job
  goes before the measurement any more. Counted from its arrival, as v0.2.0
  does, a measurement behind a backlog longer than the drain gives up every
  time, and loses its place. Its wait in the queue stops no job: they keep
  starting until it takes the lock.
- Ranks move with time, so two readers can disagree for an instant. Admissions
  are serialized under `budget.lock`, so the worst case is one job overtaking
  another as it ages; it must never leave both waiting.
- After a clock step backwards, a waiter that finds its own arrival in the
  future sets it to now, and a last-served time in the future counts as now.
- Priority is on trust, as the lock itself is: `status` shows it, and who
  changed it when that was another session.

## What an agent sees

`gatr status` has to be short enough to read before each job:

- first, whether a small, a medium and a large job would start now, and if not,
  what each would wait on; `--json` has the same;
- a measurement's holder and the latest time its hold ends;
- one line per lane: running of limit, and how many wait;
- one line per running job: size, session, repository, what it is, how long it
  has run and how long it waited before that; the caller's own first and marked,
  long text cut (`--json` has it whole);
- the queue in the order it stands in now, each with size, priority (and the
  effective one where ageing raised it), owner, what it is and how long it has
  waited;
- entries whose job ended as one count, not one block each.

`--json` gains the size, priority, effective priority and position. A job that
has to wait says on stderr its position, what it waits on, and how to raise its
priority.

## Mixed versions

A v0.2.0 entry or ticket has no size or priority: it reads as medium and normal,
or as nested if it records 0 slots. An older `gatr` beside a new one keeps the
lock but not the lanes, and the new version says nothing about it, so a machine
is upgraded in one go. One machine is still on v0.1.1.

A waiter of v0.2.0 waits behind every ticket of its kind that arrived before it,
whatever is written into its own. A new one waits by rank, so the two could wait
for each other with the lane or the lock free, until ageing ends it hours later.
So a new waiter never waits behind an old one of its kind, not even one that
arrived earlier: leaving out only the later ones allows a circle through a third
waiter. A ticket without a priority is an old one, and `gatr priority` refuses
it. A new measurement still lets the old jobs go first that rank before it, as
no job waits for a queued measurement.

## Slices

1. Sizes and lanes: `--size`, the two limits, admission, low compute's 1 and 1,
   the usage errors for the old flags.
2. CPUs, niceness and priority class per size, fixed for the job's run, and the
   headroom.
3. Priority: ordering, ageing, `gatr priority`, the rule for measurements.
4. Fairness between sessions and the memory limit.
5. The GPU lock ([plan](gpu-lock.md)).
6. `status` and the waiting messages. Each slice keeps the README true as it
   goes.
7. The README and the docs, below: a move first, then the rewrite. Before the
   release, since crates.io shows the README of the published version.

Then the release, the upgrade of every machine, the website page, and last the
global agent rules in the dotfiles repository, drafted with that session on
2026-12-26: rules that name `--size` break an older `gatr`.

## README, docs and website

Asked for by the owner on 2026-12-26, with infr's README (`af6abd916` there) as
the model: a short landing page, with the reference in `docs/`.

- **README**, about 200 lines instead of 570: what `gatr` is in two sentences, a
  line of links, a quick start (install, then a job of each size, `--priority`,
  `--gpu`, `perf`, `status`, `mode`), highlights that each link to their doc,
  the table of sizes, the rules to paste for an agent, the limits per platform
  in brief, a few benchmark figures, a list of the docs, the license.
- **Reference moved out**, one topic per file, listed in `docs/README.md`: the
  commands with the environment variables and exit statuses; sizes, limits,
  priority and fairness; low compute mode; the GPU lock; running commands on
  Windows; installation; benchmarks. What `docs/design.md` and
  `docs/platforms.md` already own stays there and is linked. `AGENTS.md` names
  where the exit statuses and the variables are tabled, so it follows the move.
- Every statement is checked against the code of the release, and every example
  is run. Benchmark figures are measured again under `gatr perf` or keep the
  version they were taken with.
- **The organisation rules** in `AGENTS.md` ("Backlog and plans", "Docs",
  "Naming") bind all of it, and the reviewer checks the result against them.
  Checked on 2026-12-26, what has to change: `tests/protocol.rs` cites plan
  phases, which only the backlog and open plans may; the backlog item
  `desktop-session-room.md` is 66 lines, partly settled by this phase, and is
  cut to what stays open; `AGENTS.md` gains a line for each new topic doc that
  says when to read it. `AGENTS.md` itself is one rule behind the template, the
  dev build profile, which lands with the first code push.
- **Closing the phases:** what this plan, the GPU lock and the job budget
  established goes to the topic docs, their files go and `docs/plan/README.md`
  marks them done, except that the [memory cap](memory-cap.md) stays open.
  Backlog items they settle are deleted with their lines, and the rest are
  checked against the tree.
- **Website**, `content/gatr.html` in the `kryptic-sh.github.io` repository,
  once v0.3.0 is out. It predates the job budget: it says that any number of
  jobs run at once and that low compute pins them to 2 CPUs, and knows neither
  the queue nor the limits. Bring the example, the cards, the commands, the exit
  statuses and the install section up to v0.3.0, and gatr's line on the home
  page if it no longer fits. Then check the live page.

## Tests

- Any number of small jobs run beside full lanes; a medium job starts while the
  large lane is full and queued, and the reverse; a stream of one size never
  starves the other.
- Each limit holds under concurrent starts, and is reached.
- The CPUs, niceness and class a command really has, per size and OS, alone and
  as others come and go; and back from low compute mode.
- High before normal before low within a lane and among measurements; raising a
  waiting job; an aged low job starts before later high ones, and a stream of
  high jobs cannot hold it back past the bound.
- In lanes of one slot and of several: a session's first job goes before the
  backlog of another, and a high one before a backlog that has waited for hours;
  a session that is served nothing starts within a stated bound.
- A measurement gets its turn while later jobs of a higher rank than a waiting
  low one keep arriving.
- No job of any size runs on the headroom CPUs, alone or among others, and a
  measurement may.
- A measurement lets go for the jobs above, nested ones and no others, and
  starts in the end.
- An entry and a ticket from v0.2.0 are read as above.

## What a size means

By cost, not by the tool's name or how long it takes: a test suite of a small
repository can be medium, and a lint that compiles a whole workspace from
nothing is as heavy as its test build. The README and the agent rules say so,
with the owner's examples as the usual case.

## Not part of this

- **Holding jobs back while the disk is busy.** Checked on 2026-12-26: Linux's
  `io full` pressure stayed near 60% with the disk 100% busy, while one stray
  `find /` was blocked on it in every sample. A single process can hold that
  figure up, so it cannot say whether another job fits. Left in the
  [backlog](../backlog/desktop-session-room.md).
- From the sessions' input (2026-12-26), for later: a group whose jobs run one
  at a time, for steps that share a build directory; pausing a session's own
  queue; `gatr stop ID` for one's own job, as stopping the script around a
  `gatr job` leaves the job running.
- Hybrid CPUs and SMT: which cores a share lands on can change a job's speed.
  State it in the README.
- Work in a container daemon is outside the job's process tree, so CPU limits do
  not reach it. State it in the README.
