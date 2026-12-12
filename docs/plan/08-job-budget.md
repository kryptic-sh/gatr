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
- **Decided (2026-12-12, building the memory cap): Linux uses a systemd user
  slice, joined through the user manager.** A process in a login session's scope
  (`session-N.scope`) cannot move itself into the user manager's delegated
  subtree: cgroup v2 asks for write access to the common ancestor
  (`user-UID.slice`, root's). The user manager can, and does it for
  `StartTransientUnit` with `PIDs` set to the caller (checked on Arch, systemd
  262, from a session scope). So `gatr job` asks it with `busctl --user` (no
  D-Bus crate) for a scope of its own in `gatr_<id>.slice`, waits until
  `/proc/self/cgroup` shows the move, and spawns its command there, as Windows
  joins the job object before spawning.
  `systemctl --user set-property --runtime` sets the slice's `MemoryMax`; each
  job applies it again as it joins, so a reboot (which clears `/run`) loses
  nothing, and `limit memory off` reverts the slice. The job checks the slice's
  `memory.max` after joining, so a manager without the memory controller reads
  as not applied. Before asking, the job checks that the cgroup v2 hierarchy is
  mounted alone (not v1 or hybrid) and that it runs in one of the user's session
  scopes or under its manager; from a system service or a container the manager
  cannot move it, so the job says the cap does not apply without asking.
  `systemctl`, `busctl` and `loginctl` calls are killed after a timeout.
- **Decided (2026-12-13, in review): moving a job changes how long it lives.** A
  job started from an SSH or TTY session runs under the user manager once it has
  joined, so the manager ends it at the user's last logout unless linger is on;
  the job warns when `loginctl show-user` says linger is off. A job started from
  a user service leaves that service's cgroup. Both are documented in the
  README.
- **Decided: `MemorySwapMax=0` beside `MemoryMax`.** Without it a job past the
  cap is swapped out, not killed (checked: a 200 MiB allocation under a 64 MiB
  `MemoryMax` completed, the excess in swap), which slows the whole machine, the
  thing the cap is for. Its consequences, documented in the README: page cache
  and the tmpfs and shared memory pages jobs write count toward the cap, and a
  tmpfs page outlives the job that wrote it, so later jobs start with less
  (`status` shows the slice's `memory.current` beside the cap); the cap holds
  the jobs, not the machine, which can still run out of memory; and
  `systemd-oomd`, where it manages `user@.service`, may kill a whole job scope
  (not verified).
- **Decided (2026-12-13, in review): a cap of at least 64 MiB (`MIN_CAP`), with
  a unit.** `gatr job` runs under the cap itself and peaks at about 6 MiB
  resident (a debug build, read from `VmHWM`), as does a shell; 64 MiB leaves
  room for both and a small command several times over. A smaller cap, or `16`
  typed for `16G` and read as 16 bytes, would have the kernel kill `gatr` and
  every job, so sizes without a unit are refused, and a `memory` file below the
  minimum reads as damaged. Lowering the cap below what the running jobs use
  kills them (Linux) or fails their allocations (Windows) at once; the README
  says so.
- **Decided (2026-12-13, in review): `gatr clean` stops an empty slice.**
  systemd keeps an empty slice loaded. `limit memory off` stops it when no job
  is in it; when jobs still are, `clean` stops it once they have ended (both
  under `memory.lock`, which every join takes, so none joins in between).
  `clean` asks systemd only when no cap is set and the slice's cgroup exists
  under `user@UID.service`, and `status` reads the slice's `memory.current` from
  that cgroup too, so neither waits on a user bus that does not answer.
- **Decided: `OOMPolicy=continue` on each job's scope**, so that one process
  killed for memory does not make systemd stop the scope, and `gatr` with it,
  before it can report. Retried without it for a manager older than the property
  on scopes, which never stops one then.
- **Decided: one group per state directory**, named by a stable hash of its path
  (FNV-1a), as the budget is per state directory; a test's own `GATR_DIR` never
  caps the user's jobs.
- **Decided: a damaged `memory` file is no cap, not the smallest one.** Unlike
  the budget, failing closed would kill every job; each job says the cap does
  not apply instead.
- **Decided: the Windows group is in the session's namespace**
  (`Local\gatr-memory-<id>`), as every job's job object is: creating a `Global\`
  object takes a privilege users do not have. So each logon session has a group
  and a cap of its own. The limit (`JOB_OBJECT_LIMIT_JOB_MEMORY`) counts
  committed memory, not resident memory.
- **Decided (2026-12-13, in review): on Windows only a `gatr` in no job object
  joins the group.** The first process to join makes the group a child of the
  job it is in (a terminal, an IDE, a harness, a CI runner, or a job started
  while no cap was set); every later job would then be a member of that foreign
  job, take on its limits, end with it, and count in its liveness. A `gatr` in a
  job object (`IsProcessInJob` with no job) says the cap does not apply, unless
  it is in the group already.
- **Decided: work inside a measurement is not capped**, as it holds no slots; a
  nested job that left its parent stays in the parent's group if that joined one
  (a process cannot leave its cgroup's subtree or its job object), and joins on
  its own otherwise.
- **Decided (2026-12-13, in review): Linux CI runs the memory tests under the
  user manager.** The tests probe for what `gatr` needs without it (cgroup v2, a
  cgroup the manager can move a job from, the manager, `busctl`, the memory
  controller and swap accounting delegated), check that a job said the cap does
  not apply when something is missing, and with `GATR_TEST_REQUIRE_MEMORY_CAP`
  set fail rather than skip. The runner's steps run in a system service, which
  the manager cannot move a job from, so the ubuntu leg enables linger for the
  runner user and runs the memory tests again in a transient user service
  (`systemd-run --user`), with `GATR_TEST_REQUIRE_MEMORY_CAP=1` there only.
  Whether the hosted runner delegates the memory controller to the user manager
  is unverified until that step runs. On Windows nextest may run each test in a
  job object, where the tests skip, so the windows leg runs them again with
  plain `cargo test`, `GATR_TEST_REQUIRE_MEMORY_CAP=1` on that step only; if the
  step's own process is in a job object too, it fails, and CI says so. Both
  steps check the `2 passed` line, so a renamed test cannot make the filter pass
  having run nothing.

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
