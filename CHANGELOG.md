# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Breaking

- `gatr job --slots K` is gone, replaced by `gatr job --size small|medium|large`
  (see Added). `--slots` is a usage error that names it.
- `gatr limit jobs N|off` is gone, replaced by `gatr limit medium N|off` and
  `gatr limit large N|off`, and is a usage error that names them. A job budget
  set with gatr 0.2.0 is ignored: set the new limits instead. `gatr clean`
  removes the old `budget` file.
- The default limit on jobs has changed. It was `CPUs / 2` jobs of any kind; now
  medium and large jobs have one each, 7 and 3 on 32 CPUs with enough memory
  ([Sizes and priority](docs/sizes-and-priority.md) says how they are counted),
  so fewer run at once except on a machine with few CPUs. A job without `--size`
  is medium.
- `gatr status` shows a `medium:` and a `large:` line in place of `budget:`, and
  `--json` a `lanes` object in place of `budget`. Each entry of `jobs` and
  `queue` has a `size`, null for a measurement or a nested job. A job's record
  has `size` in place of `slots`, and one started inside another job that it has
  left has `nested_in`, that job's id.
- The text of `gatr status` is laid out anew: one line for each running job and
  each waiter in place of three, without their pid, host and command line, long
  text cut, and entries whose job ended only counted
  (`jobs: N running, M stale`). A lane's line ends with how many wait. `--json`
  has everything, and its fields keep their names; its `jobs` list has the
  caller's session first, and `waiting_on` of a job no longer names a
  measurement that has lapsed, which no job waits for.
- Waiting jobs and measurements go by priority, then in turns or by arrival,
  where they went by arrival alone. A measurement lets only the queued jobs that
  go before it start first, and takes the lock while the others still wait.
- `--drain` bounds only a measurement's wait for the running jobs, counted from
  when no queued job goes before it any more. It used to count its wait behind
  queued jobs too, so behind a backlog longer than the drain it gave up every
  time.
- Upgrade every `gatr` on a machine together: 0.2.0 still keeps the lock beside
  this version, but knows nothing of sizes and their limits. It also still moves
  this version's running jobs to other CPUs whenever one of its own starts or
  ends, with the risk of a crash described under Fixed. Let the jobs 0.2.0
  started finish before upgrading: on Linux, `gatr mode` of this version does
  not move one that shares the CPUs with others, and only lowers its priority. A
  job or measurement of 0.2.0 that still waits goes by arrival: `gatr priority`
  refuses it, and one of this version of the same kind does not wait behind it.

### Added

- `gatr job --size small|medium|large` says what a job costs. Medium and large
  jobs each have a limit and a queue of their own, so queued test suites hold up
  no linter; any number of small jobs run, each with its build tools held to a
  parallelism of 1. Without `--size` a job is medium and names the choices on
  stderr.
- `--priority high|normal|low` on `job`, `perf` and `perf-acquire`, normal
  without it, says how soon the work is needed. `gatr priority ID LEVEL` changes
  that of one that still waits, and records who did when it was another session.
  Waiting raises a priority by one level an hour, up to high.
- Waiting jobs of the same size and priority take turns by session (by
  repository where there is no session id), so a session's first job no longer
  waits behind the whole backlog of another. A session's jobs for each graphics
  card, and those without one, count apart. When each session was last served is
  kept in `last-served.json` in the state directory.
- `gatr job --gpu` marks GPU work: no two such jobs run at once, whatever their
  sizes. `--gpu=NAME` takes one graphics card, and runs beside jobs that take
  others. A name is 1 to 64 ASCII letters, digits, `.`, `_`, `-` or `:`,
  compared without regard to case. The names are for the sessions of a machine
  to agree on. Jobs wait for a card by priority, in turns and by arrival, across
  all sizes; one that waits for a card holds up no other job of its size. Inside
  a job that does not hold the card, `--gpu` is a usage error. Low compute mode
  refuses GPU jobs and makes waiting ones give up (exit 5), and
  `gatr mode low-compute` names those that go on.
- `gatr status` begins with whether a new small, medium, large and GPU job of
  the caller's session would start now, and if not, why. Inside a job or a
  measurement it answers for a job there, which is part of it. `--json` has it
  as `new_job`, with that job or measurement as `inside`, and gains `now`,
  `waiting` and `unreadable` (running jobs whose entry cannot be read) for each
  lane, `yours` for each job and waiter, and `position`, `effective_priority`,
  `waits_for` and `jobs_ahead` for each waiter.
- A waiting job says how many waiting jobs go before it, and once, how to see
  the queue and change its priority.
- While GPU jobs run or wait, `gatr status` has a line for every graphics card
  together and one for each card a job names, with who holds it and for how
  long, who waits for it, and whether a job for it would start now; `--json` has
  the list `gpu`. The record of a running job has `admitted`, when it was let
  start, and of a GPU job `gpu`.
- `gatr status` shows the priority of every job and measurement and lists the
  queue in the order it stands in now, not by arrival. `--json` has a `priority`
  for each entry of `jobs` and `queue`, null for a nested job, and records have
  `priority`, and `priority_set_by` where another session set it.

### Changed

- A job's size decides its CPUs (Linux, Windows) and its priority. Small jobs
  run on the 2 highest CPUs; medium and large ones share the rest, except
  `CPUs / 16` (at least 1) that no job runs on, so that the desktop does not
  lag. These are of the CPUs `gatr` itself may use. Where fewer than 6 would be
  left, nothing is set aside. Medium jobs run at niceness 5 and large ones at
  10, on Windows in the Below normal and Idle priority classes. A measurement
  still has every CPU, at normal priority.
- The parallelism of a medium or large job is its share of those shared CPUs
  among the jobs running as it starts, a large job counting twice, whether or
  not a limit is set: 28 for a job alone on 32 CPUs, where it was 32.
- `gatr mode normal` puts running jobs back on the CPUs, and on Windows at the
  priority class, of their size.
- On Linux, `gatr mode` moves only threads that are on exactly the CPUs `gatr`
  gave the job. Before, it also moved a thread that had chosen a run of two or
  more CPUs itself.
- The default limits also follow the machine's memory: at most half of it over 4
  GiB medium and over 8 GiB large jobs. A limit you set is taken as it is.
- Low compute mode runs at most 1 medium and 1 large job at a time, in place of
  2 job slots, and does not limit how many small ones run.

### Fixed

- Two `gatr mode` commands at once can no longer leave running jobs in the mode
  that was set first. A switch now holds the new `mode.lock` in the state
  directory until the jobs follow it. One that finds another stopped there gives
  up after 10 seconds, changing nothing (exit 2).
- `gatr mode` with the mode that is on already has the running jobs follow it
  again, so that it repairs what a killed switch left undone.
- A running job's CPUs no longer change as other jobs start and end, on Linux
  and Windows. Changing them could crash a program that asks for its CPUs more
  than once: `rust-lld` wrote out of bounds, so that builds failed at the link.
  Only `gatr mode` still changes them.
- A damaged record of a running job (`jobs/<id>.json`) that still parses no
  longer breaks other commands. On Linux a CPU number out of range in it could
  make another `gatr job` panic before its command started, or lose that
  command's exit status, and could make `gatr mode` and `gatr limit jobs` panic
  after saving; on Windows, release builds wrapped the number onto another CPU.
  Such a job's recorded CPUs are now ignored, as if it had none. On macOS a huge
  start time in it no longer overflows in `gatr mode low-compute`. Nothing to
  do.
- `gatr status --json` escapes every control character.

## [0.2.0] - 2026-12-23

### Added

- `gatr --man-dir <DIR>` writes `gatr.1` and a man page for each subcommand
  (`gatr-job.1`, `gatr-limit-jobs.1` and the rest) into an existing directory.

### Changed

- The `.deb`, `.rpm`, AUR, Alpine and Homebrew packages install a man page for
  each subcommand beside `gatr.1`, and the completions and man page tarball
  carries them all.
- The package description is now "Machine-wide lock that keeps heavy agent work
  out of performance runs" in `gatr --help`, on crates.io, Homebrew, Scoop,
  Alpine and the `.deb` and `.rpm` packages, and that text followed by " (binary
  release)" on the AUR, all read from `Cargo.toml`. The `.deb` package's long
  description is reworded so that it no longer repeats it.
- The AUR, Homebrew, Scoop and Alpine packages name
  <https://www.kryptic.sh/projects/gatr/> as their homepage, in place of the
  GitHub repository.
- The AUR package's maintainer changed from
  `kryptic.sh <hello at kryptic dot sh>` to `mxaddict <mxaddict@kryptic.sh>`,
  and the AUR repository's `LICENSE` is now the 0BSD license that Arch puts AUR
  package sources under, in place of a copy of gatr's MIT license; gatr itself
  is still MIT.

### Removed

- Intel macOS (`x86_64-apple-darwin`): no release archive is built for it any
  more, and the Homebrew formula installs on Apple Silicon only
  (`depends_on arch: :arm64`). macOS releases are Apple Silicon only from this
  release. On an Intel Mac, `cargo install gatr` still builds it from source,
  though CI no longer builds or tests that target.

### Fixed

- `gatr --man` no longer lists a `gatr-help(1)` page, which does not exist.
- Shell completions no longer offer the internal `__hold` subcommand.

## [0.1.2] - 2026-12-16

### Added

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
- A job budget: `gatr limit jobs N` sets an explicit machine-wide number of job
  slots (the file `budget` in the state directory), `gatr limit jobs off`
  removes the override (returning to normal mode's default dynamic budget, or
  low compute mode's 2-slot cap; see Changed below), and `gatr limit jobs`
  prints it. `gatr job --slots K` (1 by default) declares the slots a job holds,
  recorded in its entry as `slots`. Under a budget a job starts only while the
  running jobs' slots plus its own fit; otherwise it waits in the queue in
  arrival order, so a narrow job never overtakes a wide one queued before it,
  and a job wider than the whole budget runs alone once nothing else runs.
  Admission is serialized by a new `budget.lock` mutex in the state directory,
  so jobs started together never exceed the budget. A damaged budget file reads
  as 1 slot, with a warning. Setting or lowering the budget stops no running
  job. Under a budget, jobs and measurements go in arrival order: a measurement
  lets every job queued before it go first, fitting or not, so every job queued
  during a hold starts before the next measurement takes the lock, and a job
  queued after it waits for it. A running job whose entry cannot be read holds
  the whole budget. A `gatr job` started from inside a running job it has left
  (`GATR_JOB_FD` closed) registers holding no slots and waits for none, rather
  than wait for the slot its parent holds.
- Under an explicit job budget (`gatr limit jobs N`), a job's build-tool
  parallelism variables (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`,
  `RAYON_NUM_THREADS`, `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`, and `-j` in
  `MAKEFLAGS`) are capped at its share of the CPUs it may run on, `CPUs × K / N`
  (at least 1); under normal mode's default dynamic budget, they are capped
  dynamically at `CPUs × K / active_slots` (clamped to `[min(2, CPUs), CPUs]`);
  in low compute mode, low compute mode's cap of 1 per job applies.
- `status` shows the effective job budget and the slots in use, noting when
  normal mode uses the default `(dynamic)` budget or when low compute mode sets
  or caps it, and says when the running jobs hold more than the budget;
  `status --json` adds a `budget` object with `slots`, `in_use`, `over` and
  `damaged` (a budget file that reads as 1 slot because it is damaged). A job
  waiting for slots is listed in the queue as waiting for job slots, or on the
  job queued before it.
- Exit status 6 (`exit::QUEUED`): `perf-extend` refuses to move a hold's expiry
  later while jobs are queued behind it, naming them, and the hold keeps the
  expiry it had. Shortening it, and extending it with no job queued, work as
  before.

### Changed

- Normal mode now enforces a default dynamic job budget of `CPUs / 2` job slots
  (at least 1, reserving at least 2 logical CPUs per job) when no explicit
  `gatr limit jobs N` override is set. Starting jobs cap build-tool parallelism
  variables dynamically at `CPUs × slots / active_slots` (clamped to
  `[min(2, CPUs), CPUs]`) and, on Linux and Windows, running jobs are
  dynamically partitioned into disjoint contiguous CPU slices as jobs start and
  widened back as jobs exit (on Linux, threads that chose their own custom
  affinity are left untouched; macOS keeps dynamic env parallelism only).
  `gatr limit jobs N` still sets an explicit fixed budget, `gatr limit jobs off`
  returns to the dynamic default, `gatr status` annotates the default budget as
  `(dynamic)`, and `gatr perf` / `perf-acquire` continue to stall new regular
  jobs and drain running ones in arrival order.
- Low compute mode now limits concurrent jobs to an effective job budget of 2
  slots (`min(configured, 2)` when `gatr limit jobs N` is set, or 2 slots when
  unset) and caps each job's build-tool parallelism variables
  (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `GOMAXPROCS`,
  `CMAKE_BUILD_PARALLEL_LEVEL`, and `-j` in `MAKEFLAGS`) at 1 instead of 2,
  while continuing to pin jobs to the 2 highest logical CPUs on Linux and
  Windows. Jobs beyond the 2-slot cap queue in arrival order until slots free.
- A prerelease tag no longer publishes to the AUR, the Homebrew tap or the Scoop
  bucket. makepkg rejects a hyphenated version, and the stable tap and bucket
  should not hold a prerelease. The GitHub Release and crates.io are unchanged.
- The Homebrew formula's `desc` is shorter ("Machine-wide readers/writer lock
  for heavy agent work and perf measurements"), to fit the 80-character limit
  `brew style` checks.
- A release's notes are the changelog's section for the tag, not GitHub's
  generated list of commits. The release carries the same files as before: the
  archives, packages and `.sha256` files, the completions and man page tarball,
  and the Alpine `.apk`.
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

[Unreleased]: https://github.com/kryptic-sh/gatr/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/kryptic-sh/gatr/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/kryptic-sh/gatr/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/kryptic-sh/gatr/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kryptic-sh/gatr/releases/tag/v0.1.0
