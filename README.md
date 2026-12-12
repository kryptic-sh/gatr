# gatr

One machine-wide readers/writer lock between heavy agent work and performance
measurements.

[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`gatr` (said "gator": it gates heavy work) lets any number of heavy jobs
(builds, test suites, fuzzers, GPU work) share the machine, while a performance
measurement takes the lock exclusively: new jobs wait, running ones drain, the
measurement runs alone. Every agent harness running under one user's home
(Claude Code, Codex, opencode, ...) shares the same lock. A low compute
("gaming") mode caps agent work while the user needs the machine, and a job
budget caps how much of it runs at once. Part of the
[kryptic.sh](https://kryptic.sh) suite.

## Usage

```
gatr job  [--what TEXT] [--slots K] [--] COMMAND...
gatr perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...
gatr perf-acquire [--what TEXT] [--expires MIN] [--drain MIN]   (prints the id)
gatr perf-extend ID [--expires MIN]
gatr perf-release ID
gatr status [--json]
gatr clean
gatr mode [normal | low-compute | gaming]
gatr limit jobs [N | off]
gatr limit memory [SIZE | off]
```

Options stop at `--` or at the first word that is not an option, so
`gatr job cargo test --release` passes `--release` to `cargo`. `--expires` and
`--drain` take whole minutes. `gaming` is another name for `low-compute`.

- **`job`** runs heavy work. Any number of jobs run at once, unless a job budget
  is set (see below); a job waits while a measurement holds the lock, and then
  runs. `--slots K` (1 by default) is the share of the budget it holds.
- **`perf`** runs a measurement: it takes the lock (new jobs wait), waits for
  the running jobs to finish, runs the command alone, and releases the lock.
  `--drain` minutes (30 by default) bound its whole wait for jobs: the jobs
  queued before it that it lets go first, then the running ones. The clock
  starts the first time it waits for jobs, and stops while it waits on another
  measurement instead, to start afresh at its next wait for jobs. When it runs
  out the measurement gives up, naming the jobs still queued or running, and
  exits 4 having measured nothing. The lock holds for `--expires` minutes (60 by
  default), counted from the end of that wait.
- **`perf-acquire`** takes the lock the same way for a measurement that spans
  several commands, and prints its id once it holds it. A detached process keeps
  the lock after `perf-acquire` exits. Run the commands to measure with
  `GATR_PERF_ID=<id>` set, so that `gatr job` calls inside them run directly.
- **`perf-extend ID`** moves the lock's expiry to `--expires` minutes from now.
  While jobs are queued behind the measurement it refuses to move the expiry
  later, naming them, and exits 6; the hold keeps the expiry it had. Shortening
  it, and extending it with no job queued, work as before.
- **`perf-release ID`** releases it, and returns once the lock is free. If the
  holder has not let go within 30 seconds (it is stopped or hung), it says so
  and exits 2; the holder lets go when it next looks.
- **`status`** shows the mode, who holds the measurement lock, the running jobs,
  the job budget and the slots in use, the memory cap, and the queue: each
  waiting job and measurement in turn, with what it waits on and since when.
  `--json` prints the same as one JSON object.
- **`clean`** removes what processes that ended left behind. Nothing else ever
  needs it: the kernel frees a dead process's locks at once, and the next
  measurement removes what it finds ended.
- **`mode`** prints `normal` or `low-compute`; `mode low-compute` (or `gaming`)
  and `mode normal` switch it (see below).
- **`limit jobs`** prints the job budget (a number of slots, or `off`);
  `limit jobs N` sets it and `limit jobs off` removes it (see below).
- **`limit memory`** prints the memory cap for all jobs together (a size, or
  `off`); `limit memory SIZE` sets it and `limit memory off` removes it (see
  below).

On Windows `job` and `perf` find a command the way a shell does: a bare name is
looked up in the directories of `PATH`, in order (not in gatr's own directory,
`System32` or the working directory first), with each `PATHEXT` extension, so
`npm`, `npx` and other `.cmd` shims run. A script runs under Git for Windows'
bash: a path to a file starting with `#!` by the interpreter it names, any other
`.sh` file (by path, or on `PATH` with its extension) as a bash script. So does
a bare `bash`: the first `bash.exe` on `PATH` that is not WSL's launcher (one
under `%SystemRoot%` or in a `WindowsApps` directory), else the `bin\bash.exe`
or `usr\bin\bash.exe` under the install root of the `git.exe` on `PATH`. WSL
runs only when asked for with `wsl ...`. Without a Git Bash, a script exits 126
and `bash` exits 127.

Locks are the operating system's own file locks, which the kernel releases when
their holder exits, however it exits: a killed measurement never holds anyone
up, and a running job is never mistaken for a dead one. A measurement still held
30 minutes past its expiry (or past the end of its drain) is taken to be stuck:
jobs stop waiting for it, and it exits 3 when it notices. A second measurement
still waits until the first one has exited.

Waiters take turns rather than racing for the lock when it is released. Each
takes a ticket in the state directory's `queue/`: a job when it finds a
measurement holding the lock, a measurement before it first tries for it. Jobs
waiting when a measurement releases the lock all start before the next
measurement takes it, so measurements run back to back never starve them, and
need no pause between runs. Measurements take the lock in the order they
arrived. Jobs that queued behind a hold start within a look or two of its
release, so the next measurement waits only for those, then drains them as
usual. A ticket holds others back only while its waiter is alive and still
looking: each waiter restamps its ticket on every look. One that stops (a
stopped process) is stalled once a measurement has itself watched it go several
of its polls without looking (`STALL_LOOKS` in `src/queue.rs`, never less than
`STALL_MIN`), so a clock step stalls no one, nor, with the clocks Rust's
standard library uses today, does a suspend of the machine on Linux or macOS; on
Windows only a suspend longer than the measurement's own allowance is told
apart. A stalled ticket holds nobody back, and `status` marks it, until its
waiter looks again. One a killed waiter left holds nobody back either, and the
next look (or `clean`) removes it.

A job stays registered for as long as its command runs, even when `gatr` itself
is killed. On Unix the command inherits the entry's lock, as a descriptor whose
number is in `GATR_JOB_FD`, and so does everything it starts that keeps
inherited descriptors (rustc under cargo, test binaries): the entry lives until
the last of them exits. On Windows `gatr` and its command run in a job object
(`Local\gatr-job-<id>`, named in the entry), and the entry lives while a process
of the job holding its inherited handle runs. On Unix a daemon that closes
inherited descriptors drops out of the job, as does what a script starts after
closing `GATR_JOB_FD` (`eval "exec ${GATR_JOB_FD}>&-"` in any POSIX shell).
Close it only before starting something that outlives the command, such as a
daemon: work the command waits for must keep it, since a `gatr job` started
without it registers a job of its own, which waits for a measurement that is
waiting for the outer job, until that measurement's `--drain` gives up. On
Windows nothing can leave a job object: a daemon the job starts keeps the entry
alive for as long as it holds the inherited handle (as a program started with
inherited handles does), and there is no way to drop it out short of not
starting it from the job.

Inside a job or a measurement (`GATR_PERF_ID`), `gatr job` runs its command
directly, and `perf` or `perf-acquire` inside a job is refused: it would wait
for that job forever. Being inside a job means being part of it, not carrying
its `GATR_JOB_ID`: on Unix the process holds the descriptor `GATR_JOB_FD` names,
on Windows it runs in the job's job object. A process that has left the job
registers a job of its own, though `perf` and `perf-acquire` are still refused
while the job its `GATR_JOB_ID` names runs.

`job` and `perf` keep their command in their own process group, so a terminal's
Ctrl+C reaches both. While the command runs, gatr outlives SIGINT and SIGQUIT
and passes SIGTERM and SIGHUP on to it (on Windows it outlives Ctrl+C and
Ctrl+Break), then cleans up and exits with the command's status.

The state lives in `GATR_DIR`, by default `~/.cache/gatr`
(`$XDG_CACHE_HOME/gatr` when that is set, on Unix). `GATR_AGENT` and
`GATR_SESSION` name the agent and session `status` shows, in place of the ones
read from the harness. `GATR_POLL` sets the seconds between looks while waiting
(1 by default).

`status` prints what jobs and measurements recorded (`--what`, the command, the
agent, session, repository and host) with control characters and Unicode
direction overrides removed, so a record cannot move the cursor, retitle the
terminal or reorder the line; `status --json` keeps them, escaped.

`gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
`gatr --man` write shell completions and the man page to stdout.

### Network filesystems

Keep the state directory on a local disk. Everything gatr does rests on the
kernel releasing a dead process's file locks at once, and on other processes
seeing those locks at once. On a network filesystem the locks are the server's
or the client's, not the kernel's: NFS holds them in a lock service (NFSv3) or
as leases (NFSv4) that can be lost or outlive their holder across a restart or a
dropped connection; SMB/CIFS maps them onto the server's own locking; and a FUSE
filesystem (sshfs, rclone) that does not implement locking gets locks that hold
on the local machine alone. Two machines sharing a home over the network then do
not see each other's locks, and one machine can find a lock held by a process
that is gone. gatr warns on every call when it finds the state directory on NFS,
SMB/CIFS, FUSE, 9P, Ceph, AFS or Coda (Linux), on a mount macOS does not mark
local, or on a network drive (Windows); set `GATR_DIR` to a local directory.

## Low compute mode

Low compute ("gaming") mode gives the machine back to its user while agents keep
working. It is the file `mode` in the state directory: `gatr mode low-compute`
writes it, `gatr mode normal` removes it. A file holding anything but
`low-compute` still reads as on, with a warning, so a damaged file never hands
the machine back to the agents.

While it is on:

- **Every job that starts** runs at the lowest priority, with the build tools'
  parallelism variables (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`,
  `RAYON_NUM_THREADS`, `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`) capped at 2:
  a lower value already set is kept, anything else becomes 2. `MAKEFLAGS` gets a
  `-j2` after make's own flags and before any ` -- VAR=value` part, unless it
  already holds a count of 2 or less (`-jN`, `-j N`, `--jobs=N`, `--jobs N`); a
  bare `-j` (unlimited) is capped. The limits per OS:
  - **Linux:** pinned to the 2 highest-numbered CPUs it may use (the same 2 for
    every job, so all jobs share them), niceness 19, and the lowest best-effort
    I/O priority (not the idle class, which can starve a build).
  - **macOS:** niceness 19 and the background band (`PRIO_DARWIN_BG`: efficiency
    cores on Apple Silicon, throttled I/O). macOS has no CPU affinity API, so
    jobs are not pinned, and say so.
  - **Windows:** the job's job object holds every process in it to the Idle
    priority class, on the 2 highest CPUs of `gatr`'s affinity mask.

  `gatr` sets these on itself (on Windows, on the job object) just before it
  starts the command, which inherits them; the command is not run behind `nice`
  or `taskset`, so a command is started the same way in either mode. A limit the
  system refuses (in a container, say) is logged, and the job runs without it.
  The job's log line says what was applied and what was not.

- **Jobs already running follow the mode** when it changes (switching to the
  mode already on does nothing). `gatr mode low-compute` puts the same limits on
  every process of every registered job; `gatr mode normal` lifts what can be
  lifted:
  - **Linux:** a job's processes are those holding its entry lock through the
    open file description its `gatr job` locked (the one the command and what it
    starts inherit), and everything they started; each of their threads gets
    niceness 19 and the I/O priority, and, if it is still on the CPUs the job
    started with, is pinned to the 2 highest of them. `gatr mode normal` puts
    threads still on those 2 back on the job's CPUs. A thread that chose its own
    CPUs keeps them either way.
  - **macOS:** a job's processes are its `gatr job` and every process holding
    its entry lock through a descriptor that survives `exec`, and everything
    they started; each gets niceness 19 and the background band.
    `gatr mode normal` leaves the band, since a process may have chosen it
    itself. Start times there are wall-clock times, so a clock stepped back
    between a job process's start and its child's can leave that child out of
    the job: it then misses the limits, and no process outside the job is
    changed for it.
  - **Windows:** the job object's limits change in place; `gatr mode normal`
    restores the Normal priority class on the CPUs the job's `gatr` recorded as
    it started (the caller's own CPUs only for an entry that recorded none).

  A Unix process cannot lower its niceness again without privilege, so running
  jobs stay at niceness 19 until they end, and no running process's environment
  can change, so they keep the parallelism caps; `gatr mode normal` says so.
  Each process is checked to be the one found (its start time) just before it is
  changed, and a child is followed only if it started no earlier than its
  parent, so a parent's pid reused during the look does not adopt another
  process's children. What can still be changed outside a job: on macOS a
  process that opened a job's entry lock file without close-on-exec, and
  descendants of it; and on any Unix a process whose pid or thread id is given
  up and reused in the instant between that check and the change, which
  `gatr mode` reports when it notices afterwards.

- **Measurements are refused:** `perf` and `perf-acquire` exit 5. One still
  waiting for the lock or for the jobs to drain when the mode comes on gives up
  with 5 and releases what it holds. A measurement already running goes on, and
  `perf-extend` and `perf-release` still serve it.

`status` shows the mode first (`mode:` in text, `"mode"` in `--json`).

GPU use is not limited: low compute mode does nothing about GPU work.

## Job budget

By default any number of jobs run at once, each at full width: several agents
each running a workspace build or test suite oversubscribe the CPUs and the
memory. `gatr limit jobs N` sets a budget of `N` job slots for the machine,
shared by every job; `gatr limit jobs off` removes it. It is the file `budget`
in the state directory. With no budget, nothing changes. A file holding anything
but a positive count reads as a budget of 1 slot, with a warning (and `status`
marks it damaged), so a damaged file never lifts the budget it held.

- **Each job holds `--slots K`** (1 by default), recorded in its entry. A job
  starts only while the running jobs' slots plus its own fit in the budget.
  Otherwise it takes a ticket in the queue and waits, in arrival order: a narrow
  job that would fit does not start ahead of a wider one queued before it. A job
  wider than the whole budget runs once no other job does, alone. A running job
  whose entry cannot be read holds the whole budget, so a damaged entry never
  lets more jobs in.
- **Admission is race-free.** Every job decides and registers holding the
  `budget.lock` mutex in the state directory, from its look at the budget to its
  entry being in place, and `limit jobs` changes the budget under the same
  mutex. So jobs started at the same instant are admitted one after another,
  each seeing the entries of those before it, and never hold more than the
  budget between them.
- **Parallelism follows the budget.** A job of `K` slots under a budget of `N`
  gets the build tools' parallelism variables (the ones low compute mode caps,
  below) capped at its share of the CPUs: `CPUs × K / N`, rounded down, at least
  1, counting the CPUs its `gatr` may run on (all logical CPUs on macOS). The
  job's log line says so: `job budget: K of N slot(s), parallelism P`. In low
  compute mode the lower of its share and low compute mode's cap wins, and the
  low compute line's parallelism says which:
  `parallelism 2 (low compute mode's cap; the share of K of N job slot(s) is P)`,
  or
  `parallelism P (the share of K of N job slot(s), below low compute mode's cap)`.
- **Setting or lowering the budget stops nothing:** it applies to the jobs that
  start from then on. While the running jobs hold more than the budget,
  `limit jobs` and `status` say so, and no job starts until they fit.
- **Ended jobs hold nothing**, and neither does work run inside a measurement
  (`GATR_PERF_ID`) or inside another job, which runs directly. A `gatr job`
  started from inside a running job it is no longer part of (one that closed
  `GATR_JOB_FD`, as Python's `subprocess` does with `close_fds`) registers, but
  holds no slots and waits for none, saying it is nested: its parent holds them,
  and waiting for them would wait for itself.
- **Measurements:** jobs and measurements go in arrival order. A measurement
  lets every job queued before it go first, whether or not it fits yet, and
  waits (without the lock) while they get their slots; a job queued after it
  waits for it. So every job queued during one hold starts before the next
  measurement takes the lock, however many turns of the slots that takes, and
  jobs that keep arriving cannot hold a measurement back. It then drains the
  running jobs as usual. `--drain` bounds the whole of that, waiting for the
  jobs queued before it included: behind a job that cannot get its slots in time
  (a long build holds them), it gives up and exits 4, naming the queued jobs.

`status` shows `budget: U of N job slot(s) in use` (or `budget: off`), each
job's slots under a budget, and a job waiting for slots as
`waiting for job slots` or `waiting on` the job queued before it (or on the
measurement holding the lock, while one does). A measurement under a budget
waits on the measurement queued before it, else the one holding the lock, else
the job queued just before it. `status --json` adds a `budget` object (`slots`,
`in_use`, `over`, `damaged`), and each job's record its `slots`.

**Sizing `--slots`:** count a job by how much of the machine it uses at full
width. A build or test suite that runs one process per CPU (`cargo build`,
`cargo test`, `make -j`) is the unit, 1 slot under a budget sized to how many of
those the machine takes at once (its memory is usually the limit: a budget of 4
on a machine that runs four workspace builds without swapping). Give a job that
is heavier than a typical build more slots, such as a release build with
link-time optimization or one that is memory-hungry, so that it runs beside
fewer others and gets a wider share of the CPUs; a job wider than the whole
budget gets the machine to itself. A light job (a formatter, a single test)
still holds 1 slot; run it bare if it is not heavy work at all. A job's slots
must cover everything its process tree runs, including any `gatr job` started
inside it that has left it (closed `GATR_JOB_FD`): those run without slots of
their own.

## Memory cap

`gatr limit memory SIZE` holds every job to one memory cap together, so that
agent work as a whole cannot push the machine into swap or the OOM killer, which
picks its victim anywhere, often outside the jobs. `gatr limit memory off`
removes it, and `gatr limit memory` prints it. `SIZE` is a number followed by
`K`, `M`, `G` or `T` for that power of 1024 (`512M`, `16G`), at least `64M`: the
unit is required, since `16` read as 16 bytes would kill every job, and the
floor leaves room for `gatr` itself, which runs under the cap, and a small
command. It is the file `memory` in the state directory, a number of bytes,
written under the `budget.lock` mutex as the budget is. With no cap, nothing
changes. A file holding anything but a count of at least `64M` is no cap: each
job says the cap does not apply, and `status` marks it damaged.

Every job started while a cap is set joins one group per state directory, which
holds the jobs in it to the cap together; its log says so, or says that the cap
does not apply and why. Each job's entry records which (`memory_capped`).

- **Linux:** the group is a systemd user slice, `gatr_<id>.slice`, with
  `MemoryMax` at the cap and `MemorySwapMax=0`. Each job moves itself into a
  scope of its own in the slice through the user manager (with
  `OOMPolicy=continue`), so its command and everything that starts are in it.
  Past the cap the kernel's OOM killer kills the largest process in the slice.
  Once the command exits the job says how many of its processes were killed for
  lack of memory, and under what cap:
  `memory cap: N process(es) of this job were killed for lack of memory ...`.
  The slice's settings are runtime ones
  (`systemctl --user set-property --runtime`), applied again by each job as it
  joins. It needs the cgroup v2 hierarchy and a systemd user manager
  (`systemctl --user`, `busctl`) with the memory controller; without them, each
  job says the cap does not apply. No root is needed, and gatr does not need to
  run inside the user manager's own subtree: the manager moves it from one of
  the user's login sessions too. From anywhere else (a system service, a
  container) it cannot, and the job says the cap does not apply.
  - **What counts:** everything the kernel charges to the slice, the jobs' page
    cache and the tmpfs and shared memory pages they write (files in `/tmp` or
    `/dev/shm`, on most distributions) included. Such pages stay charged to the
    slice after the job that wrote them ends, so later jobs start with less, and
    can be killed with nothing left to free; `status` shows what the slice uses
    beside the cap. With `MemorySwapMax=0` none of it may be swapped out.
  - **What it does not prevent:** the cap holds the jobs, not the machine. The
    rest of the machine can still run out of memory and wake the kernel's OOM
    killer anywhere. On distributions that run `systemd-oomd` with
    `ManagedOOMMemoryPressure` on `user@.service`, oomd may kill a whole job's
    scope under memory pressure (not verified).
  - **Where the job runs:** a job moves out of the cgroup it started in. One
    started from an SSH or TTY session now runs under the user manager, which
    ends it when the user's last session ends unless linger is on
    (`loginctl enable-linger`); the job warns when linger is off. One started
    from a user service leaves that service's cgroup, and its limits and
    accounting.
- **Windows:** the group is a job object, `Local\gatr-memory-<id>`, with a job
  memory limit of the cap; every job's own job object nests in it. The limit
  counts committed memory, not resident memory, and an allocation that would
  take the jobs past it fails. Like every job's job object, its name is in the
  logon session's namespace, so each logon session has a group and a cap of its
  own. Only a `gatr job` that runs in no job object joins it: one inside a job
  object (many terminals, IDEs, agent harnesses and CI runners run their
  processes in one; tools built on Node.js may too, since its libuv starts child
  processes in a job object, which is not verified here) would make the group,
  and so every later job, part of that job object, so it says the cap does not
  apply instead.
- **macOS** has no memory limit for a group of processes: each job says the cap
  does not apply.

`<id>` is a hash of the state directory's path, so two state directories never
share a group.

- **Changing the cap holds the running jobs too:** `limit memory` applies the
  new cap to the group in place, and says how that went. A cap lowered below
  what the running jobs use takes effect at once: on Linux the kernel kills
  their processes until they fit, on Windows their next allocations fail. On
  Linux `off` reverts the slice's settings and stops the slice when no job is in
  it; when jobs still run in it, `gatr clean` stops it once they have ended. On
  Windows the job object's limit changes while a job runs in it. A job that
  started while no cap was set is not in the group, and stays outside it.
- **Work that does not join:** a job inside another job is in that job's group
  already. Work run inside a measurement (`GATR_PERF_ID`) is not capped, as it
  holds no job slots: the measurement is the only work then, and a cap would
  change what it measures. It says so when a cap is set.

`status` shows `memory cap: SIZE for all jobs together` (or `memory cap: off`),
with what the group uses on Linux (`, U in use`), and for each running job
whether the cap applies to it. `status --json` adds a `memory` object (`cap` in
bytes, `in_use` in bytes or `null`, `damaged`), and each job's record its
`memory_capped`.

## Benchmarks

Wall time per call, measured with
[hyperfine](https://github.com/sharkdp/hyperfine) by `scripts/bench.sh` against
the bash `agent-lock` it replaces, each in a state directory of its own. Every
scenario ran twice, the order of the two tools swapped between rounds. Both
rounds are shown as hyperfine printed them.

- Machine: AMD Ryzen 9 9950X3D 16-Core Processor
- OS: Arch Linux, kernel 7.3.7-arch1-1 (x86_64)
- Date: 2026-12-07T01:30:17Z
- Load average (1, 5, 15 min): 12.65 9.70 5.24 at the start, 6.64 8.53 5.05 at
  the end. The perf lock had just waited for two builds to finish, which the
  load average still counted as the run began.
- Taken under the machine's perf lock (`agent-lock perf`), so no other agent's
  heavy job ran meanwhile; the lock does not hold back desktop applications or
  the OS.
- Release build of `gatr` 0.1.0.

Windows and macOS have not been measured yet.

### `job -- true`

| Command                  | Mean Wall Time [µs] |  Change | Factor        |
| :----------------------- | ------------------: | ------: | :------------ |
| `gatr job -- true`       |        709.1 ± 82.8 |         |               |
| `agent-lock job -- true` |      3288.3 ± 214.5 | +363.7% | (4.6x slower) |

| Command                  | Mean Wall Time [ms] | Change | Factor        |
| :----------------------- | ------------------: | -----: | :------------ |
| `agent-lock job -- true` |           3.3 ± 0.2 |        |               |
| `gatr job -- true`       |           0.6 ± 0.1 | -82.2% | (5.6x faster) |

### `status`, no jobs

| Command             | Mean Wall Time [µs] |  Change | Factor        |
| :------------------ | ------------------: | ------: | :------------ |
| `gatr status`       |        285.4 ± 41.6 |         |               |
| `agent-lock status` |      1583.3 ± 155.2 | +454.8% | (5.5x slower) |

| Command             | Mean Wall Time [ms] | Change | Factor        |
| :------------------ | ------------------: | -----: | :------------ |
| `agent-lock status` |           1.6 ± 0.2 |        |               |
| `gatr status`       |           0.3 ± 0.0 | -82.0% | (5.5x faster) |

### `perf -- true`, no jobs

| Command                   | Mean Wall Time [µs] |  Change | Factor         |
| :------------------------ | ------------------: | ------: | :------------- |
| `gatr perf -- true`       |       636.8 ± 214.7 |         |                |
| `agent-lock perf -- true` |      7002.1 ± 362.3 | +999.6% | (11.0x slower) |

| Command                   | Mean Wall Time [ms] | Change | Factor         |
| :------------------------ | ------------------: | -----: | :------------- |
| `agent-lock perf -- true` |           7.2 ± 1.5 |        |                |
| `gatr perf -- true`       |           0.6 ± 0.1 | -91.3% | (11.5x faster) |

### `status`, 50 running jobs

| Command             | Mean Wall Time [µs] |   Change | Factor         |
| :------------------ | ------------------: | -------: | :------------- |
| `gatr status`       |        500.0 ± 70.8 |          |                |
| `agent-lock status` |     12728.6 ± 457.9 | +2445.9% | (25.5x slower) |

| Command             | Mean Wall Time [ms] | Change | Factor         |
| :------------------ | ------------------: | -----: | :------------- |
| `agent-lock status` |          12.7 ± 0.4 |        |                |
| `gatr status`       |           0.5 ± 0.1 | -96.1% | (25.5x faster) |

## Exit statuses

| Status        | Meaning                                                                     |
| ------------- | --------------------------------------------------------------------------- |
| command's own | `job`, `perf`: the wrapped command's status (128+N for a signal on Unix)    |
| 126, 127      | `job`, `perf`: the command could not be started (127: not found)            |
| 2             | usage error, or a gatr failure                                              |
| 3             | the measurement's lock lapsed before it was released, or `ID` holds no lock |
| 4             | `perf`/`perf-acquire` gave up waiting for jobs; nothing measured            |
| 5             | `perf`/`perf-acquire` refused or gave up: low compute mode is on            |
| 6             | `perf-extend` refused to extend the lock: jobs are queued behind it         |

## Installation

### Cargo (crates.io)

```sh
cargo install gatr
```

### Homebrew (macOS)

```sh
brew install kryptic-sh/tap/gatr
```

### Scoop (Windows)

```powershell
scoop bucket add kryptic-sh https://github.com/kryptic-sh/scoop-bucket
scoop install kryptic-sh/gatr
```

### Arch Linux (AUR)

```sh
paru -S gatr-bin
# or
yay -S gatr-bin
```

Pre-built archives (`.tar.gz`, `.zip`, `.deb`, `.rpm`, `.apk`) for Linux
(`x86_64`, `aarch64`, gnu and musl), macOS (Apple Silicon and Intel), and
Windows (`x86_64`, `aarch64`) are published on
[GitHub Releases](https://github.com/kryptic-sh/gatr/releases).

## License

MIT — see [LICENSE](LICENSE).
