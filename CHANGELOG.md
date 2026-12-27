# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- On macOS `gatr status` and `gatr perf` show the mean time of a request to the
  disk too (`latency_ms` in `--json`), where its driver counts that. macOS does
  not tell how many requests are in flight, so `requests_in_flight` stays null
  there, no disk is called busy, and no job waits for one. For this both now
  watch the disk on macOS as well: `gatr status` takes a tenth of a second
  longer, `gatr perf` about 0.6 seconds and `gatr perf-acquire` half a second.

### Changed

- `gatr limit disk on` now works on Windows too: a medium or large job waits for
  a while when its disk is busy, by the same rule as on Linux. It is still off
  by default, but takes effect with this upgrade where it was set to `on`
  before. Windows does not tell how many tasks wait for a disk, which on Linux
  can let a job start early, so the time of a request and the number in flight
  decide alone. `busy` in the `disk` of `gatr status --json` now names a
  directory there too. Jobs started by an older copy of `gatr` do not wait for
  the disk, so upgrade every copy on the machine.
- On Windows `gatr` now looks at the directories in `TMP` and `TEMP` too, where
  programs there put their temporary files, beside the working directory,
  `CARGO_TARGET_DIR` and `TMPDIR`. So the warning of low space, the figures of
  `gatr perf` and `gatr perf-acquire`, the wait for a busy disk and `busy` in
  `gatr status --json` can name `TMP` or `TEMP`: mostly the system drive, when
  the checkout is on another. Directories on one disk still count once, under
  the first of them.

## [0.4.0] - 2026-12-27

### Added

- `gatr status` shows the disk of the directory it runs in, and `--json` has it
  as `disk`: the mean time of a request (`latency_ms`), how many requests are in
  flight (`requests_in_flight`), the free space (`free_bytes`) and the size of
  the filesystem (`size_bytes`). The first two are measured on Linux and
  Windows, where it watches the disk for a tenth of a second and takes that much
  longer. macOS shows the free space and the size.
- `gatr limit disk on` makes jobs wait for a busy disk. It is off by default, as
  it held no job in the one measurement made so far, and works on Linux only: on
  Windows and macOS no job waits yet, and the command says so. With it on, a
  medium or large job that could start waits while its disk is busy and another
  medium or large job runs, for 5 minutes and 30 seconds at most. It says so,
  and so does `gatr status`; in `--json` its `waits_for` is `disk`, with
  `held_until`. On or off, `disk` there has the `limit`, and on Linux says which
  directory's disk is `busy`. Jobs started by an older copy of `gatr` do not
  wait for the disk, so upgrade every copy on the machine. How it decides is in
  [Waiting for a busy disk](https://github.com/kryptic-sh/gatr/blob/v0.4.0/docs/busy-disk.md).
- A medium or large job says when it starts with little disk space left, for its
  working directory, `CARGO_TARGET_DIR` or `TMPDIR`: less than 50 GiB, or less
  than 5% of the filesystem if that is lower. It runs all the same.
  `gatr status` marks low space too, and `--json` has it as `low` in `disk`.
- `gatr perf` says on stderr how busy its disks are (Linux and Windows), just
  before it starts the command and when that has ended, and remarks at the start
  if one is so busy that the numbers may suffer. The writes of earlier jobs can
  go on for minutes after them. It does not wait for the disk, and the exit
  status is still the command's, but where the load is measured each `gatr perf`
  takes about 0.6 seconds longer. `gatr perf-acquire` says it at the start too,
  and takes half a second longer there.

### Changed

- `gatr status`, medium and large jobs, `gatr perf` and `gatr perf-acquire` now
  look at the working directory and at the directories in `CARGO_TARGET_DIR` and
  `TMPDIR`. If one of them is on a network mount whose server does not answer,
  they can hang until it does. A job that hangs there as it starts counts as
  running, so it keeps its place
  ([A mount that does not answer](https://github.com/kryptic-sh/gatr/blob/v0.4.0/docs/busy-disk.md#a-mount-that-does-not-answer)).

## [0.3.1] - 2026-12-27

### Fixed

- A job that ended while another `gatr` looked at the running jobs
  (`gatr status`, or a job waiting in the queue) could leave its entry behind,
  until the next measurement or `gatr clean` removed it. Such entries held
  nobody up, but added to the `stale` count in `gatr status`. To be rid of them,
  upgrade every copy of `gatr` on the machine: jobs of an older one can leave
  entries behind as before, and while one runs, jobs of this version can too,
  though rarely.

## [0.3.0] - 2026-12-26

Jobs now have a size and a priority, sessions take turns, and GPU jobs keep out
of each other's way.

**To upgrade:** let the jobs and measurements that 0.2.0 runs or has queued
finish first (`gatr status` lists them), then upgrade every copy of `gatr` on
the machine together. The two versions respect each other's measurements, but
0.2.0 knows no sizes, and may move running jobs of 0.3.0 to other CPUs, which
can crash a build (see Fixed). Then replace `--slots` and `gatr limit jobs` in
scripts and in your agents' instructions: until then, both fail with exit status
2 and run nothing. The README has
[rules to paste](https://github.com/kryptic-sh/gatr/blob/v0.3.0/README.md#rules-for-your-agents).

### Breaking

- `gatr job --slots K` is gone. Say what the job costs with
  `--size small|medium|large` instead. A job without `--size` is medium.
- `gatr limit jobs N|off` is gone. Use `gatr limit medium N|off` and
  `gatr limit large N|off` instead. A job budget set with 0.2.0 is ignored, and
  `gatr clean` removes its file.
- Fewer jobs run at once by default on most machines. With 32 CPUs and enough
  memory it is 7 medium and 3 large jobs, where it was 16 of any kind; any
  number of small ones run. The limits follow from the CPUs and now also from
  the memory
  ([how](https://github.com/kryptic-sh/gatr/blob/v0.3.0/docs/sizes-and-priority.md#the-limits)).
  Set your own with `gatr limit`.
- The queue no longer goes by arrival alone. Jobs go by priority, then sessions
  take turns, then by arrival. Measurements go by priority, then by arrival, and
  no longer wait for every job queued before them, only for those that go first
  in this order. Use `--priority high` for work that cannot wait.
- `--drain` of `perf` and `perf-acquire` now limits only the wait for running
  jobs, once the measurement's turn has come. The wait in the queue before that
  has no limit. It used to count too, so behind a long queue a measurement gave
  up with exit status 4.
- `gatr status` prints a different text: one line for each running job and each
  waiter, without pid, host and full command line. Scripts should read
  `gatr status --json`, which has them all.
- `gatr status --json` has changed too:
  - `lanes`, with `medium` and `large`, replaces `budget`.
  - A job's `record` has `size` in place of `slots`. A job started from inside
    another one that it has left, which had `slots: 0`, has `nested_in` instead,
    the id of that other job.
  - `queue` is in the order the waiters stand in now, not by arrival, and `jobs`
    begins with those of your own session.
  - `waiting_on` of a job no longer names a measurement that is so far past its
    time that jobs ignore it.

### Added

- Job sizes: `gatr job --size small|medium|large`. Medium and large jobs each
  have a limit and a queue of their own, so waiting test suites no longer hold
  up a linter.
- Priorities: `--priority high|normal|low` for `job`, `perf` and `perf-acquire`,
  and `gatr priority ID LEVEL` to change that of one that still waits. Waiting
  raises a priority by one level an hour, so low ones get their turn too.
- Turns: among waiting jobs of the same size and priority, the sessions take
  turns, so one agent's first job does not wait behind another's whole backlog.
  `gatr` knows the sessions of Claude Code and Gemini CLI; set `GATR_SESSION`
  for others, or their jobs take turns by repository.
- A GPU lock: `gatr job --gpu` runs beside no other GPU job, whatever their
  sizes. `--gpu=NAME` takes only the card of that name, which the sessions of a
  machine have to agree on
  ([GPU lock](https://github.com/kryptic-sh/gatr/blob/v0.3.0/docs/gpu-lock.md)).
  Low compute mode refuses GPU jobs with exit status 5, also those that already
  wait; one that runs goes on.
- `gatr status` begins with whether a new job of each size, and a GPU job, would
  start now, and if not, why. It also shows sizes, priorities, what each waiter
  waits for, and who holds a graphics card.
- `gatr status --json` has the same in new fields, among them `new_job`, `gpu`,
  and `position`, `waits_for` and `jobs_ahead` for each waiter
  ([all fields](https://github.com/kryptic-sh/gatr/blob/v0.3.0/docs/commands.md#gatr-status)).
- A waiting job says how many jobs go before it, and how to change its priority.

### Changed

- On Linux and Windows a job's size decides its CPUs. Small jobs share the 2
  highest ones, medium and large jobs share the others, and at least one CPU
  stays free of jobs so that the desktop stays usable. With 8 CPUs or fewer,
  medium and large jobs may use them all.
- Medium and large jobs run at a lower priority than your other programs:
  niceness 5 and 10 on Linux and macOS, the Below normal and Idle classes on
  Windows.
- Build tools get a parallelism to match: 1 in a small job, and in a medium or
  large one its share of the CPUs those sizes have in common, where a large job
  counts twice. A job alone on 32 CPUs gets 28, where it got 32. A limit you set
  no longer changes this: with `gatr limit jobs 4`, a job of one slot got 8
  there. To hold a job to fewer, set the tool's own variable, such as
  `CARGO_BUILD_JOBS`; `gatr` keeps a lower value.
- Low compute mode runs 1 medium and 1 large job at a time, in place of 2 job
  slots, and any number of small ones.

### Fixed

- Builds no longer crash because other jobs start or end. On Linux and Windows,
  `gatr` used to move running jobs to other CPUs each time, unless a job budget
  was set. That could make the linker `rust-lld` write out of bounds. Now only
  `gatr mode` changes a running job's CPUs.
- Two `gatr mode` commands at once no longer leave running jobs in the wrong
  mode. The second waits for the first, and gives up after 10 seconds with exit
  status 2, changing nothing.
- `gatr mode` with the mode that is on already now repairs what an interrupted
  switch left undone. It used to do nothing.
- On Linux, `gatr mode` no longer moves a thread that has chosen several
  neighbouring CPUs for itself.
- A damaged record of a running job no longer makes other `gatr` commands panic,
  or lose the exit status of their command. On Windows it could move that job to
  the wrong CPU.
- `gatr status --json` now also escapes the control characters that JSON lets
  through, such as those that override the direction of text. The parsed values
  are the same.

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

[Unreleased]: https://github.com/kryptic-sh/gatr/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/kryptic-sh/gatr/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/kryptic-sh/gatr/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/kryptic-sh/gatr/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/kryptic-sh/gatr/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/kryptic-sh/gatr/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/kryptic-sh/gatr/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kryptic-sh/gatr/releases/tag/v0.1.0
