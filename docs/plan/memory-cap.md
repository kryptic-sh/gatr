# A memory cap for all jobs together

The first half of this phase, a job budget, shipped in v0.1.2 and became the
limits per job size in v0.3.0 ([sizes](../sizes-and-priority.md)):
`src/budget.rs` and [design.md](../design.md#locking). The second half, below,
is [backlog work](../backlog/memory-cap-parked.md).

## Why

Several agents each running a workspace build or test suite can push the machine
into swap or the OOM killer, which kills whichever process it picks, often
another agent's. The limits per size bound how many jobs run, not how much
memory they use.

## What to build

**A memory cap for all jobs together**, set with `gatr limit memory SIZE` /
`off`, default off.

- **Linux:** every job runs in one shared cgroup (v2) with `memory.max` set to
  the cap, so agent work as a whole is held under it and the OOM killer acts
  inside that group, never on the user's desktop. Research first how to get a
  delegated cgroup without root: a systemd user scope
  (`systemd-run --user --scope -p MemoryMax=`) or the user's delegated subtree.
  Where neither is available, say so on every job (as macOS affinity does),
  never silently.
- **Windows:** a named job object as the parent of every job's job object
  (nested job objects, Windows 8+), with a job memory limit. It is one per
  Windows session, not machine-wide: all processes of a job must run in the same
  session (Microsoft's `CreateJobObjectW` page).
- **macOS:** no per-process-group memory limit exists; each job says so.
- Record on each job's entry whether the cap applies to it, and show that in
  `status`.

## Tests

- The memory cap: on Linux CI, a job that allocates past the cap is killed
  inside the group while gatr reports it; on Windows, the same through the job
  object. A platform without it says so.

## Docs

README, CHANGELOG, `status` docs, and the global agent rules' "Performance
measurements" section.
