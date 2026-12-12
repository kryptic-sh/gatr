# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- A memory cap for all jobs together: `gatr limit memory SIZE` (with a `K`, `M`,
  `G` or `T` suffix for powers of 1024, at least `64M`) sets it, as the file
  `memory` in the state directory; `gatr limit memory off` removes it, and
  `gatr limit memory` prints it. Every job started while it is set joins one
  group per state directory, and its entry records whether the cap applies to it
  (`memory_capped`). On Linux the group is a systemd user slice with `MemoryMax`
  at the cap and `MemorySwapMax=0`, each job in a scope of its own that the user
  manager moves it into, so past the cap the OOM killer kills the largest
  process in the jobs; a job then says how many of its processes were killed for
  lack of memory. A job started from a login session then runs under the user
  manager, which ends it at logout unless linger is on; the job warns when it is
  off. On Windows the group is a job object with a job memory limit on committed
  memory, which every job's own job object nests in, joined only from a `gatr`
  that runs in no job object. On macOS, or where the group cannot be joined,
  each job says the cap does not apply. Changing the cap applies it to the
  running jobs' group too, and lowering it below what they use kills them
  (Linux) or fails their allocations (Windows) at once. Work run inside a
  measurement is not capped. `gatr clean` stops a Linux slice left with no cap
  and no job. `status` shows the cap, what the group uses (Linux) and, per job,
  whether it applies; `status --json` adds a `memory` object (`cap`, `in_use`,
  `damaged`).
- A fair queue between waiters, in a new `queue/` directory of the state
  directory: a `gatr job` that finds a measurement holding the lock, and every
  `gatr perf` or `perf-acquire` before it first tries for it, takes a ticket
  there (`queue/<id>.<kind>.lock`, held while it waits, and
  `queue/<id>.<kind>.json`, `<kind>` being `job` or `measurement`). A ticket
  holds others back only while its waiter is alive and still looking: one whose
  waiter is stopped is stalled once a measurement has watched it miss several of
  its polls, and holds nobody back until it looks again; a clock step stalls no
  one, nor, with the clocks Rust's standard library uses today, does a suspend
  on Linux or macOS (on Windows, only a suspend longer than the measurement's
  own allowance is told apart). A killed waiter's ticket is removed by the next
  look at the queue or by `clean`.
- `status` lists the queue in arrival order (`queue: N waiting`): each waiter's
  kind, owner, what it runs, what it waits on (the holder's id, or the
  measurement queued ahead of it) and since when. `status --json` adds a `queue`
  array with `id`, `kind`, `stalled`, `waiting_on`, `since` and `record`.
  Waiting jobs are not counted as running.
- A job budget: `gatr limit jobs N` sets a machine-wide number of job slots (the
  file `budget` in the state directory), `gatr limit jobs off` removes it, and
  `gatr limit jobs` prints it. With no budget, nothing changes.
  `gatr job --slots K` (1 by default) declares the slots a job holds, recorded
  in its entry as `slots`. Under a budget a job starts only while the running
  jobs' slots plus its own fit; otherwise it waits in the queue in arrival
  order, so a narrow job never overtakes a wide one queued before it, and a job
  wider than the whole budget runs alone once nothing else runs. Admission is
  serialized by a new `budget.lock` mutex in the state directory, so jobs
  started together never exceed the budget. A damaged budget file reads as 1
  slot, with a warning. Setting or lowering the budget stops no running job.
  Under a budget, jobs and measurements go in arrival order: a measurement lets
  every job queued before it go first, fitting or not, so every job queued
  during a hold starts before the next measurement takes the lock, and a job
  queued after it waits for it. A running job whose entry cannot be read holds
  the whole budget. A `gatr job` started from inside a running job it has left
  (`GATR_JOB_FD` closed) registers holding no slots and waits for none, rather
  than wait for the slot its parent holds. `--drain` bounds a measurement's
  whole wait for jobs, the jobs queued before it included: one clock starts the
  first time it waits for jobs and runs on through the drain, stopping only
  while it waits on another measurement, and when it runs out the measurement
  exits 4 naming the jobs still queued or running.
- Under a job budget, a job's build-tool parallelism variables
  (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `GOMAXPROCS`,
  `CMAKE_BUILD_PARALLEL_LEVEL`, and `-j` in `MAKEFLAGS`) are capped at its share
  of the CPUs it may run on, `CPUs × K / N` (at least 1); in low compute mode
  the lower of that and low compute mode's cap applies.
- `status` shows the job budget and the slots in use, and says when the running
  jobs hold more than the budget; `status --json` adds a `budget` object with
  `slots`, `in_use`, `over` and `damaged` (a budget file that reads as 1 slot
  because it is damaged). A job waiting for slots is listed in the queue as
  waiting for job slots, or on the job queued before it.
- Exit status 6 (`exit::QUEUED`): `perf-extend` refuses to move a hold's expiry
  later while jobs are queued behind it, naming them, and the hold keeps the
  expiry it had. Shortening it, and extending it with no job queued, work as
  before.

### Changed

- `perf --drain` and `perf-acquire --drain` now bound a measurement's whole wait
  for jobs, not only the drain after it takes the lock. One clock starts the
  first time the measurement waits for jobs (it lets the jobs queued before it
  register first) and runs on through the drain, so the record's `drain_until`
  counts from that start. The clock stops while the measurement waits on another
  measurement, and starts afresh at its next wait for jobs. When it runs out the
  measurement exits 4, naming the jobs still queued or running. A measurement
  that finds the lock held shared (jobs registering) now says so once.
- Jobs waiting when a measurement releases the lock now all start before the
  next measurement takes it. Before, whoever looked first after the release won,
  so a `gatr perf` started right after another one (a benchmark sweep) took the
  lock again and starved waiting jobs without bound. Measurements now take the
  lock in the order they started waiting, not by whoever looks first.

## [0.1.1] - 2026-12-07

### Fixed

- On Windows, `gatr job` and `gatr perf` now find their command the way a shell
  does: a bare name is looked up in the directories of `PATH` in order, with
  each `PATHEXT` extension (`.COM;.EXE;.BAT;.CMD` when unset), rather than in
  gatr's own directory, `System32` and the Windows directory first and with
  `.exe` only. `.cmd` and `.bat` shims such as `npm`, `npx`, `pnpm` and `yarn`
  now run, through cmd.exe (an argument that cannot be passed to it safely, one
  with a line break, exits 126), and a command on `PATH` is no longer shadowed
  by `System32`'s `bash`, `tar`, `curl`, `sort` or `find`, or by a scoop shim
  beside gatr.
- On Windows, a script now runs under Git for Windows' bash instead of failing
  with exit 126: a path to a file starting with `#!` (`./bench`), by the
  interpreter that line names, or to a `.sh` file without one, as a bash script;
  a file on `PATH` named with its extension runs the same way, a `.sh` file or
  any file starting with `#!` (`bench.sh`, `tool.py`). A bare `bash` means Git
  Bash too: the first `bash.exe` on `PATH` that is not WSL's launcher (one under
  `%SystemRoot%` or in a `WindowsApps` directory), else the `bin\bash.exe` or
  `usr\bin\bash.exe` under the install root of the `git.exe` on `PATH`. WSL runs
  only through `wsl ...` or an explicit path to its launcher. Git Bash's
  arguments are quoted for its own command-line parsing, so they arrive
  unglobbed and whole; one that is not valid Unicode exits 126. With no Git Bash
  found, a script exits 126 and `bash` exits 127, each saying so.

## [0.1.0] - 2026-12-07

First release. `gatr` replaces the bash `agent-lock` script and its PowerShell
wrapper `agent-lock.ps1` with one native binary for Linux, macOS and Windows.

### Added

- The `gatr` command surface: `job [--what TEXT] [--] COMMAND...`,
  `perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...`,
  `perf-acquire`, `perf-extend ID [--expires MIN]`, `perf-release ID`,
  `status [--json]`, `clean` and `mode [normal | low-compute | gaming]`. Options
  stop at `--` or at the first non-option word, `--expires` and `--drain` take
  whole minutes, and an unknown option is a usage error (exit 2).
- The lock protocol on the operating system's file locks (`flock`,
  `LockFileEx`), released by the kernel when their holder exits however it
  exits: a killed measurement frees the lock at once, and a running job is never
  removed, whatever its pid or start time. State lives in `GATR_DIR` (default
  `~/.cache/gatr`, or `$XDG_CACHE_HOME/gatr` on Unix) as JSON records. A
  measurement also holds `perf/<id>.lock` for as long as it holds the lock, so a
  process a killed measurement left running is never taken for one inside the
  next measurement, and keeps its deadline in the `gate` file's modification
  time, so one whose `perf.json` is missing or damaged holds jobs back only
  until then; `status` shows it as held, owner unknown. A damaged or truncated
  record never stops `gatr`, and `clean` removes the `perf/<id>.lock` files of
  killed measurements.
- `gatr` warns when the state directory is on a network filesystem (NFS,
  SMB/CIFS, FUSE, 9P, Ceph, AFS or Coda on Linux; a mount not marked local on
  macOS; a network drive on Windows), where its file locks are not dependable.
- A job stays registered while its command runs, even when the `gatr job`
  wrapper is killed (SIGKILL, `TerminateProcess`), so a measurement waits for
  the command rather than the wrapper. On Unix the command inherits the entry's
  lock descriptor, numbered in `GATR_JOB_FD`, and the entry lives until every
  process holding it has exited or closed it; on Windows the job runs in a job
  object (`Local\gatr-job-<id>`, recorded as `job_object` in the entry) and
  lives while a process of the job holding its inherited handle runs. A
  `gatr job` nested in it runs directly, after the wrapper died too, when it is
  part of the job (on Unix it holds that descriptor, on Windows it runs in the
  job object); one that only carries `GATR_JOB_ID` registers a job of its own.
- A measurement held 30 minutes past its expiry, or past the end of its drain (a
  hung benchmark, a stopped process, a forgotten `perf-acquire`), stops holding
  jobs back: they go past it, and it exits 3 (`LOST`) when it notices. A second
  measurement still waits for it to exit.
- `perf-acquire` keeps the lock in a detached holder process; `perf-release`
  returns once the lock is free, and killing `perf-acquire` before it prints the
  id releases the lock.
- Low compute ("gaming") mode: `gatr mode low-compute` (or `gaming`) and
  `gatr mode normal` switch it, `gatr mode` prints it, and a mode file holding
  anything but `low-compute` reads as on, with a warning. Jobs that start while
  it is on run with `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`,
  `RAYON_NUM_THREADS`, `GOMAXPROCS` and `CMAKE_BUILD_PARALLEL_LEVEL` capped at 2
  (a lower value is kept) and a `-j2` placed in `MAKEFLAGS` before any
  ` -- VAR=value` part; on Linux pinned to the 2 highest CPUs at niceness 19 and
  the lowest best-effort I/O priority, on macOS at niceness 19 in the background
  band, on Windows at the Idle priority class on 2 CPUs through the job's job
  object. `gatr` sets them on itself before starting the command, so the command
  needs no `nice` or `taskset` wrapper and can be anything a job can run. Jobs
  already running follow the mode: turning it on limits them, and turning it off
  puts them back on the job's CPUs (on Linux, a thread that chose its own CPUs
  keeps them) and, on Windows, at the Normal priority class. `perf` and
  `perf-acquire` are refused with exit 5, and one still waiting for the lock or
  the drain gives up with 5.
- `status` shows `mode:`, `perf:` and `jobs:` sections, with times in UTC ISO
  8601, and strips control characters and Unicode direction overrides from what
  the records hold (`--what`, the command, agent, session, repository and host),
  so a record cannot drive the terminal (messages that name a job or a
  measurement do the same); `status --json` prints the same as one JSON object,
  with every string as recorded.
- `job` and `perf` pass SIGTERM and SIGHUP on to their command and outlive
  SIGINT and SIGQUIT (Ctrl+C and Ctrl+Break on Windows) while it runs, then
  clean up and exit with its status; a command that cannot be started exits 127
  (not found) or 126.
- `gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
  `gatr --man` write shell completions and the roff man page to stdout.
- Release channels: `cargo install gatr` (crates.io), the Homebrew formula
  `kryptic-sh/tap/gatr` (macOS), the Scoop manifest `kryptic-sh/gatr` (Windows
  `x86_64` and `aarch64`), the AUR package `gatr-bin` (`x86_64`, `aarch64`), and
  GitHub release assets: `.tar.gz` archives for Linux (`x86_64`, `aarch64`, gnu
  and musl) and macOS (Apple Silicon, Intel), `.zip` archives for Windows
  (`x86_64`, `aarch64`), `.deb` and `.rpm` packages (`x86_64`, `aarch64`), an
  Alpine `.apk` (`x86_64`), and a tarball of the shell completions and man page.
  The `.deb`, `.rpm`, `.apk`, AUR and Homebrew packages install the bash, zsh
  and fish completions and the man page.
- Minimum supported Rust: 1.89 (`rust-version` in `Cargo.toml`).
- Differences from `agent-lock` that a migration has to account for:
  - `job` takes no `--expires`: passing it is a usage error (exit 2). As under
    `agent-lock`, a running job is never removed.
  - A lapsed measurement is bypassed, not removed: once its deadline has passed
    (above), jobs go ahead past it while it still holds the lock, and a second
    measurement waits until it exits. `agent-lock` instead removed a perf lock
    held too long, so another measurement could take it.
  - `perf-acquire` starts a detached holder process (`gatr` again) that keeps
    the lock until `perf-release`, its deadline or its death. Under `agent-lock`
    the lock was files left on disk, which only its expiry freed.
  - The state moved: `GATR_DIR`, default `~/.cache/gatr` (or
    `$XDG_CACHE_HOME/gatr` on Unix, above), holds JSON records and the low
    compute mode file, and nothing reads `AGENT_LOCK_DIR` or
    `~/.cache/agent-locks`. The two tools share neither jobs, measurements nor
    the mode: low compute mode switched with one does not throttle jobs started
    by the other.
  - Environment variables renamed from `AGENT_LOCK_*` to `GATR_*`: `GATR_DIR`,
    `GATR_JOB_ID`, `GATR_PERF_ID`, `GATR_AGENT`, `GATR_SESSION` and `GATR_POLL`.
    `GATR_POLL` takes seconds, fractions allowed, and defaults to 1 second
    (`POLL_SECS`) where `agent-lock` polled every 15.
  - No `.ps1` wrapper: on Windows `gatr` runs natively, without Git for Windows'
    bash.
  - Jobs already running follow low compute mode when it is switched on (above);
    under `agent-lock` they kept what they started with. Switching it off puts
    them back on the CPUs their job started with and, on Windows, at the Normal
    priority class. On Linux, a thread that chose its own CPUs keeps them. They
    keep niceness 19 (Unix), the background band (macOS) and the parallelism
    caps already in their environment until they end.

[Unreleased]: https://github.com/kryptic-sh/gatr/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/kryptic-sh/gatr/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kryptic-sh/gatr/releases/tag/v0.1.0
