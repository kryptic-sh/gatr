# Sizes and priority

What `--size` decides for a job, how many jobs run at once, and which waiting
job goes next.

## Which size

A size says what a job costs the machine:

- **`small`:** usually a formatter, also over a whole repository, or a docs
  change.
- **`medium`:** usually a linter, or a build or the tests of one package. This
  is what a job without `--size` is.
- **`large`:** usually a full test suite or a workspace build.

Go by the cost, not by the tool's name or how long it takes. The test suite of a
small repository can be medium, and a linter that has to compile a whole
workspace first is as heavy as a build. Count everything the command starts: a
`gatr job` [inside a job](locking.md#jobs-inside-jobs) is part of it.

## The limits

- **Small** jobs run in any number.
- **Medium** and **large** jobs each have a limit and a queue of their own.
  Neither waits for the other, so a queue of test suites holds up no linter.

The default limits follow from the machine:

|        | From the CPUs                                     | From the memory    |
| ------ | ------------------------------------------------- | ------------------ |
| medium | half of the [shared CPUs](#cpus-and-priority) / 2 | half of it / 4 GiB |
| large  | half of the shared CPUs / 4                       | half of it / 8 GiB |

The lower of the two counts, rounded down, but at least 1. A machine with 32
CPUs runs up to 7 medium and 3 large jobs, if it has 56 GiB of memory or more.
One sold with 16 GB reports a little less than 16 GiB, and runs 1 of each.

`gatr limit medium N` and `gatr limit large N` set a limit of your own, which is
taken as it is, and `off` goes back to the default.
[Low compute mode](low-compute-mode.md) allows 1 of each, whatever is set.

If a limit's file is damaged, the limit is 1 until you set it again, and
`gatr status` says so. A running job whose record is damaged fills both limits.
So damage never lets more jobs run than before.

With `gatr limit disk on`, a medium or large job that has its place can still
wait for a while if [its disk is busy](busy-disk.md).

## CPUs and priority

A job's size also decides where it runs and how the system ranks it against
other programs:

|                          | Small         | Medium          | Large           |
| ------------------------ | ------------- | --------------- | --------------- |
| CPUs (Linux, Windows)    | the 2 highest | the shared CPUs | the shared CPUs |
| Niceness (Linux, macOS)  | unchanged     | 5               | 10              |
| Priority class (Windows) | unchanged     | Below normal    | Idle            |

- **The desktop's CPUs:** one in 16, at least one, on which no job runs, so that
  the machine stays usable. They are the lowest-numbered ones, whole cores
  first.
- **The shared CPUs** are the others, without the 2 for the small jobs: 28
  of 32. All medium and large jobs run on them together.
- **With 8 CPUs or fewer** nothing is set aside: medium and large jobs may use
  every CPU.

"CPUs" are always the logical ones that `gatr` itself may use. macOS cannot keep
a program to some of the CPUs, so there jobs run on all of them.

All this is set before the command starts and stays while it runs; only
`gatr mode` changes it. A niceness that is higher already is kept. If the system
refuses a limit, in a container say, the job runs without it and says so. A
measurement gets no limits at all.

Two things to know:

- On a processor with fast and slow cores, which cores the shared CPUs are can
  change how fast a job runs.
- Work that a job hands to a container daemon, such as `docker build`, runs
  outside the job. None of the limits reach it.

## Parallelism

Build tools start as many threads as there are CPUs, unless told otherwise. So
`gatr` lowers the variables they read: `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`,
`RAYON_NUM_THREADS`, `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`, and `-j` in
`MAKEFLAGS`.

- A small job gets 1.
- A medium or large job gets its share of the shared CPUs among the medium and
  large jobs that run as it starts, where a large one counts twice. It is at
  least 2 for a medium and 4 for a large job, if there are that many.

On 32 CPUs that is 28 for a job alone, 14 for a medium job beside another, and
18 for a large job beside a medium one. The number stays while the job runs. A
lower one that you set is kept. A tool that reads none of these variables has to
be told itself.

As it starts, a job says what it got:

```
gatr: medium job: 1 of 7 running, parallelism 28, niceness 5, pinned to CPUs 1-15,17-29
```

## Whose turn it is

A medium or large job waits while its limit is full, and a job of any size while
a measurement holds the lock or [its graphics card](gpu-lock.md) is taken. Each
size has its order, and each graphics card one across all sizes.

Turns are counted apart for each size and each card: a session's jobs of one
size that take the same card, every card or none take turns as if they were a
session of their own. So a session's linters do not push back its own waiting
GPU job.

The next job is chosen like this:

1. **The highest priority**, `high` before `normal` before `low`. Waiting raises
   it by one level an hour, up to `high`. The hours count from when the job
   arrived, or from when its session last got a job of that size and card
   started, if that is later.
2. **Then the sessions take turns.** A session that got no job started within
   the last hour goes before one that did. Among those that did, the one with
   the fewest jobs running goes first, then the one whose last start is longest
   ago.
3. **Then the longest wait.** Among a session's own jobs of one size and card,
   one that was given a higher priority still goes before one that only rose to
   it.

So the first job of one session does not wait behind ten of another. One that
queues jobs with and without a card, or for several cards, gets a turn for each.
If nobody else waits, a session may use everything. Nothing that runs is ever
stopped or slowed for a job that waits.

Which session a job belongs to is what `GATR_SESSION` or the agent's own session
id names ([variables](commands.md#environment-variables)). Jobs without one take
turns by repository.

Because waiting raises the priority, no session can keep another one out for
good. The price is that an urgent job can still wait behind jobs of other
sessions that have waited for more than an hour, usually one of each. These can
also be jobs of the same agent with another size or card. Only behind more
urgent work of its own session, size and card can a job wait without end.

Priorities are on trust, as is the whole lock. `gatr status` shows them, and who
changed one if that was another session. Card names are on trust too: a session
that made up a name for each job would count as new each time, and go ahead of
its turn.

### Measurements

Measurements go among themselves by priority, which rises as they wait, then by
arrival. Before a measurement takes the lock, it lets these waiting jobs start:

- those of a higher priority, and those of the same one that have waited longer,
  counted as in step 1 above;
- those started from inside a running job, which that job may be waiting for.

The other waiting jobs stay behind it. So a measurement whose priority has risen
to `high` waits for one more job, at most, of each size and card from each
session that got no such job started since it arrived. No job waits for a
measurement that is itself still in the queue, only for one that has taken the
lock.

### If the turns cannot be saved

`last-served.json` in the state directory notes when each session last got a job
of each size and card started. Without it, or if it is damaged, all sessions
start equal. A job that cannot write it runs, and says so: until that is fixed,
sessions that keep queueing urgent jobs can hold up a measurement.
