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
- A queued job that fits goes before a measurement as phase 07's rules say;
  arrival order holds among jobs, so a wide job is not starved by narrow ones
  arriving after it (the next job in order waits until it fits).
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
