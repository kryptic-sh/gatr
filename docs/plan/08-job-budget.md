# 08 — A machine budget for jobs, and a memory cap

Depends on phase 07: jobs over the budget wait in its queue.

## Why

In normal mode `gatr job` admits any number of jobs, each at full width. Several
agents each running a workspace build or test suite oversubscribe the CPUs and,
worse, the memory: parallel `rustc` and link steps push the machine into swap or
the OOM killer, which kills whichever process it picks, often another agent's.
Low compute mode is the only limit gatr has today, and it is for the user's
benefit, not for jobs against each other.

## What to build

**A job budget, as machine state beside the mode.** `gatr limit jobs N` sets the
number of job slots; `gatr limit jobs off` removes it. Unset (the default) means
no limit, so nothing changes until the user opts in. The setting lives in the
state directory like `mode`, written atomically, and `gatr status` shows it.

- `gatr job --slots K` (default 1) declares a job's weight. A job starts only
  while the running jobs' slots plus its own fit in the budget; otherwise it
  takes a queue ticket (phase 07) and waits in arrival order. A job wider than
  the whole budget runs alone once nothing else runs, rather than never.
- Arrival order holds among jobs, so a wide job is not starved by narrow ones
  arriving after it (the next job in order waits until it fits).
- **Decided (2026-12-12, in review of the first slice): under a budget, jobs and
  measurements go in arrival order across both kinds.** A measurement that has
  taken `gate` lets go for every live, non-stalled job ticket older than its
  own, whether or not that job fits yet, and not for a job queued after it.
  Letting go only for the first queued job, and only while it fits, broke phase
  07's guarantee: with a budget of 1 and back-to-back measurements, jobs queued
  during one hold went out one per hold. With this rule every job queued during
  a hold registers before the next measurement stores its deadline, and jobs
  arriving later cannot starve a measurement, since they queue after it. The
  measurement waits outside `gate` while those older jobs get their slots, which
  its drain would have waited for anyway. `status` names what each waiter waits
  on to match.
- **Decided (2026-12-12, in review of the first slice): `--drain` bounds the
  whole wait for jobs.** Under the arrival-order rule a measurement waits
  outside `gate` for every job queued before it, which without a bound could
  last as long as a long build holds the slots. One drain clock per acquisition
  starts the first time the measurement lets queued jobs go first, and runs on
  through the drain proper, whose `drain_until` uses the same start. The clock
  stops only while the measurement waits on another measurement (`gate` held
  exclusive, or a measurement ticket ahead), never when `gate` is held shared
  (jobs registering). When it runs out while jobs go first, the measurement
  exits 4 naming the queued jobs, as a drain that runs out does.
- **Parallelism follows the budget.** With a budget of N slots, a job of K slots
  gets the build tools' parallelism variables capped at its share of the CPUs
  (CPUs × K / N, at least 1), through the same `capped_env` mechanism low
  compute mode uses. Low compute mode's own cap still wins when it is lower.
- Jobs already running when the budget is set or changed keep running; the
  budget applies to admissions from then on. Say so in `status` when the running
  slots exceed the budget.
- A job running inside a measurement (`GATR_PERF_ID`) is not counted: the
  measurement is the only work then.

**A memory cap for all jobs together**, set with `gatr limit memory SIZE` /
`off`, default off.

- **Linux:** every job runs in one shared cgroup (v2) with `memory.max` set to
  the cap, so agent work as a whole is held under it and the OOM killer acts
  inside that group, never on the user's desktop. Research first how to get a
  delegated cgroup without root: a systemd user scope
  (`systemd-run --user --scope -p MemoryMax=`) or the user's delegated subtree.
  Where neither is available, say so on every job (as macOS affinity does),
  never silently.
- **Windows:** a machine-wide named job object as the parent of every job's job
  object (nested job objects, Windows 8+), with a job memory limit.
- **macOS:** no per-process-group memory limit exists; each job says so.
- Record on each job's entry whether the cap applies to it, and show that in
  `status`.

## Tests

- Over the budget, the next job waits with a ticket, shown in `status`, and
  starts as soon as slots free; arrival order holds; a too-wide job runs alone.
- The parallelism variables a job sees match its share, and low compute mode's
  cap wins when lower.
- The memory cap: on Linux CI, a job that allocates past the cap is killed
  inside the group while gatr reports it; on Windows, the same through the job
  object. A platform without it says so.

## Docs

README, CHANGELOG, `status` docs, and the global agent rules' "Performance
measurements" section (how to size `--slots`).
