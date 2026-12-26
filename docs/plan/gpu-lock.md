# A GPU lock

Built as a slice of the [job sizes plan](job-sizes.md) and released with it in
v0.3.0, by the owner's decision (2026-12-26): agents need it urgently.

## Why

Two GPU jobs at once (model runs, GPU tests) can run a card out of memory, fail
each other or skew each other's results, and nothing keeps them apart. "No GPU
work in low compute mode" is an honour rule. Job sizes make it worse: GPU work
often uses little CPU, so it looks small, and any number of small jobs run at
once.

## What to build

- **`gatr job --gpu`** marks a job as GPU work that takes every card: no other
  GPU job runs beside it, whatever its size. The safe default, and right for a
  job that uses several cards. The flag goes beside `--size` and `--priority`:
  with the lock, a GPU job may be small.
- **`gatr job --gpu=NAME`** takes one card. It keeps out jobs with the same name
  and jobs that take every card, and runs beside other names. The infr session
  runs its suites on two cards side by side most working days, so one lock for
  all of them would double hours of tests.
- **The name is short plain ASCII** (`CardName`), compared without regard to
  case; `gatr` cannot check which card a command uses. Two names for one card
  (`Vulkan0` and `card1`) do not keep each other out, so the sessions of a
  machine must agree on the names, and the README and the agent rules say to
  leave the name out when unsure. The value needs the `=`, so that
  `--gpu cargo test` is not read as a card named `cargo`. An empty name is a
  usage error.
- **No lock file of its own.** The card is recorded in the job's entry, and
  admission, serialized under `budget.lock`, admits a GPU job only while no live
  entry conflicts with it. So the job takes its lane's slot and the GPU together
  or neither, and cannot hold one while it waits for the other. The entry's own
  lock frees the GPU when the job ends, however it ends. A live entry that
  cannot be read counts as holding every card.
- **Order:** GPU jobs go among themselves by the queue's rank, across lanes. One
  does not start while a conflicting GPU job that ranks before it waits for its
  card, so a job that needs every card is not passed forever by jobs that need
  one. One that waits only for the GPU holds up no other job in its lane. One
  that waits for a lane slot holds up no card, unless it is the first in its
  lane: then it holds back lower-ranked jobs that want its card, or two streams
  of jobs could take the slot and the card in turns and starve it.
- **Measurements** already run alone, so they need no flag, and wait for a
  running GPU job as for any other.
- **Low compute mode refuses GPU jobs** with `exit::LOW_COMPUTE`, and one still
  waiting gives up when the mode comes on, as a measurement does. A running one
  is not stopped; `gatr mode` and `status` name it.
- **Nested:** inside a measurement, or a job that holds every card or the same
  one, `--gpu` is already covered. Inside any other job it is a usage error that
  says to put the flag on the outer job: running it anyway would break the lock,
  and waiting could deadlock two such jobs. The same goes for a job that left
  its parent.
- `status` and `--json` show, per card, who holds it and for how long, who waits
  for it, and whether a GPU job would start now.

The lock covers what is started through `gatr job --gpu`. The desktop, a game or
a command run bare still uses the card, and the README says so.

## Tests

- Two `--gpu` jobs of different sizes never run at once, also when they start
  together; the second starts when the first ends or is killed.
- Two names run side by side; the same name, also in another case, does not; a
  job for every card runs beside neither, and starts before named jobs that
  queued after it.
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
