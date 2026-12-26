# 15 — Job sizes and queue priority

Planned 2026-12-26 with the owner. It goes before the refactor (plan 14) by the
owner's decision, and takes over the former phase 12 (priorities). Released as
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
  all small jobs share 2 CPUs and any number may run. Medium: lints, formatters
  and the like. Large: full test suites and the like. Each size has its own CPU
  affinity and priority. A measurement waits for the queue to drain, then runs
  alone.
- A job without `--size` is medium.
- `--slots` and `gatr limit jobs` go; `gatr limit medium N|off` and
  `gatr limit large N|off` replace them.
- Each job has a priority, waiting jobs run in priority order, and an agent can
  raise its job's priority for urgent work, such as a security fix.

## Sizes

`gatr job --size small|medium|large`, recorded in the job's entry and ticket.

|                          | Small                 | Medium              | Large               |
| ------------------------ | --------------------- | ------------------- | ------------------- |
| CPUs                     | the 2 highest, shared | a share, 2 at least | a share, 4 at least |
| At once                  | no limit              | its lane's limit    | its lane's limit    |
| Share weight             | none                  | 1                   | 2                   |
| Niceness (Unix)          | unchanged             | 5                   | 10                  |
| Priority class (Windows) | unchanged             | below normal        | idle                |
| Parallelism variables    | 1                     | its CPU share       | its CPU share       |

- **Lanes.** Medium and large each have a limit and a queue of their own, and
  neither waits for the other's slots, so a queue of test suites holds up no
  lint. The default limit is half the shared CPUs over the size's least CPUs, at
  least 1: 7 medium and 3 large on 32 CPUs.
- **Shared CPUs** are all but the small jobs' 2. Where that would leave fewer
  than 6, nothing is set aside: small jobs still run on the 2 highest, and the
  others may use them too.
- **Shares** follow the weights and are redone as jobs start and end, as
  `limit::rebalance_normal` does today; a lone job has every shared CPU. This
  settles the backlog item on slots and CPU slices. A job's parallelism
  variables stay what they were at its start.
- **Low compute mode:** every size runs on the same 2 CPUs with parallelism 1
  and the mode's limits, at most 1 medium and 1 large at a time.
- **Measurements** wait for the jobs of every size, and jobs of every size wait
  while one runs. A waiting job says how long the hold can still last (its
  expiry, an upper bound).
- **A nested job** is part of the outer one: its own `--size` and `--priority`
  are ignored, and it says so.
- No `--size`: medium, with one line on stderr naming the choices.
- `--slots` and `limit jobs` are usage errors that name the replacement. A
  `budget` file left by v0.2.0 is ignored, and `clean` removes it.
- macOS has no affinity: limits, niceness and the parallelism variables only.

## Priority

`--priority high|normal|low` on `job`, `perf` and `perf-acquire`; normal without
it. `gatr priority ID LEVEL` changes that of a waiting job or measurement.

- **Order in a lane:** effective priority first, then arrival. A job starts only
  when no job that ranks before it in its lane still waits. Nothing running is
  stopped or slowed for one that waits.
- **Ageing:** a waiter's effective priority rises one level for every
  `PRIORITY_AGE` it has waited, up to high. An aged waiter arrived before the
  high ones that came later, so it goes before them, and nobody waits forever
  behind a stream of urgent jobs. The interval is a constant, to be set and
  tested here; 20 minutes to start with.
- **Between jobs and measurements** arrival order stays, with one addition: a
  measurement also lets a later job go first when that job's effective priority
  is higher than its own. Ageing bounds how long that can go on, and `--drain`
  still bounds the whole wait. A high measurement goes before other
  measurements, never before a job queued earlier.
- Ranks move with time, so two readers can disagree for an instant. Admissions
  are serialized under `budget.lock`, so the worst case is one job overtaking
  another as it ages; it must never leave both waiting.
- A clock step backwards must not lower or freeze a rank for good.
- Priority is on trust, as the lock itself is: `status` shows who asked for
  what.

## What an agent sees

`gatr status` has to be short enough to read before each job:

- one line per lane: running of limit, and how many wait;
- the queue in the order it will be served, each with size, priority (and the
  effective one where ageing raised it), owner, what it is and how long it has
  waited;
- entries whose job ended as one count, not one block each.

`--json` gains the size, priority, effective priority and position. A job that
has to wait says on stderr its position, what it waits on, and how to raise its
priority.

## Mixed versions

A v0.2.0 entry or ticket has no size or priority: it reads as medium and normal.
A v0.2.0 `gatr` beside a new one keeps the lock but not the lanes, so the new
version says nothing about it and the machines are upgraded in one go.

## Slices

1. Sizes and lanes: `--size`, the two limits, admission, low compute's 1 and 1,
   the usage errors for the old flags.
2. CPUs, niceness and priority class per size, and weighted shares.
3. Priority: ordering, ageing, `gatr priority`, the rule for measurements.
4. `status`, the waiting messages and the README rewrite around all of it.

Then the release, the upgrade of every machine, and last the global agent rules
in the dotfiles repository, drafted with that session on 2026-12-26: rules that
name `--size` break an older `gatr`.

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
- A measurement lets go for the jobs above and no others, and starts in the end.
- An entry and a ticket from v0.2.0 are read as above.

## Open, not part of this

- Holding new large jobs back while the disk is saturated:
  [backlog](../backlog/desktop-session-room.md). Sizes do not cure disk
  contention.
- Hybrid CPUs and SMT: the 2 highest CPUs may be efficiency cores or share a
  physical core with a job's. State it in the README.
