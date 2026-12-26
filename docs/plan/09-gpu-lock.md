# 09 — A GPU lock

Built as a slice of [phase 15](15-job-sizes.md) and released with it in v0.3.0,
by the owner's decision (2026-12-26): agents need it urgently.

## Why

Two GPU jobs at once (model runs, GPU tests) can run a card out of memory, fail
each other or skew each other's results, and nothing keeps them apart. "No GPU
work in low compute mode" is an honour rule. Job sizes make it worse: GPU work
often uses little CPU, so it looks small, and any number of small jobs run at
once.

## What to build

- **`gatr job --gpu`** marks a job as GPU work. One such job runs at a time on
  the machine, whatever its size. The flag goes beside `--size` and
  `--priority`: with the lock, a GPU job may be small.
- **One lock per machine**, not one per card, to start with: `gatr` cannot check
  which card a command uses, integrated and discrete cards share memory and
  power, and some jobs use every card. One lock per named card can come later
  without changing what a bare `--gpu` means: all of them.
- **No lock file of its own.** The flag is recorded in the job's entry, and
  admission, serialized under `budget.lock`, admits a GPU job only while no live
  entry has it. So the job takes its lane's slot and the GPU together or
  neither, and cannot hold one while it waits for the other. The entry's own
  lock frees the GPU when the job ends, however it ends. A live entry that
  cannot be read counts as holding the GPU.
- **Order:** GPU jobs go among themselves by the queue's rank, across lanes. One
  that waits only for the GPU holds up no other job in its lane.
- **Measurements** already run alone, so they need no flag, and wait for a
  running GPU job as for any other.
- **Low compute mode refuses GPU jobs** with `exit::LOW_COMPUTE`, and one still
  waiting gives up when the mode comes on, as a measurement does. A running one
  is not stopped; `gatr mode` and `status` name it.
- **Nested:** inside a GPU job or a measurement, `--gpu` is already covered.
  Inside a job without it, `gatr job --gpu` is a usage error that says to put
  the flag on the outer job: running it anyway would break the lock, and waiting
  could deadlock two such jobs. The same goes for a job that left its parent.
- `status` and `--json` show who holds the GPU, who waits for it, and whether a
  GPU job would start now.

The lock covers what is started through `gatr job --gpu`. The desktop, a game or
a command run bare still uses the card, and the README says so.

## Tests

- Two `--gpu` jobs of different sizes never run at once, also when they start
  together; the second starts when the first ends or is killed.
- While a GPU job waits for the GPU, a later job of its lane without the flag
  starts, and the waiting job holds no slot.
- The next GPU job is the highest ranked across lanes.
- Low compute mode refuses a GPU job and makes a waiting one give up; a running
  one goes on.
- Nested as above, in each case.
- An entry without the flag (v0.2.0) does not hold the GPU; an unreadable one
  does.
- `status` and `--json` show the holder and the waiters.

## Docs

README, CHANGELOG, and the global agent rules: every command that uses the GPU
runs under `gatr job --gpu`, and low compute mode refuses it.

## Not part of this

A GPU scheduling priority during a game. Windows
`D3DKMTSetProcessSchedulingPriorityClass` and Linux's DRM scheduler priorities
need research first: when the phase closes, record it in the backlog, or as
declined.
