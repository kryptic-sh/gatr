# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The `gatr` command surface: `job [--what TEXT] [--] COMMAND...`,
  `perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...`,
  `perf-acquire`, `perf-extend ID [--expires MIN]`, `perf-release ID`,
  `status [--json]`, `clean` and `mode [normal | low-compute | gaming]`. Options
  stop at `--` or at the first non-option word, `--expires` and `--drain` take
  whole minutes, and an unknown option is a usage error (exit 2). Unlike
  `agent-lock`, `job` takes no `--expires`: a job holds its place for as long as
  it runs.
- The lock protocol on the operating system's file locks (`flock`,
  `LockFileEx`), released by the kernel when their holder exits however it
  exits: a killed measurement frees the lock at once, and a running job is never
  removed, whatever its pid or start time. State lives in `GATR_DIR` (default
  `~/.cache/gatr`, or `$XDG_CACHE_HOME/gatr` on Unix) as JSON records; nothing
  reads `~/.cache/agent-locks`. A measurement also holds `perf/<id>.lock` for as
  long as it holds the lock, so a process a killed measurement left running is
  never taken for one inside the next measurement, and keeps its deadline in the
  `gate` file's modification time, so one whose `perf.json` is missing or
  damaged holds jobs back only until then; `status` shows it as held, owner
  unknown. A damaged or truncated record never stops `gatr`, and `clean` removes
  the `perf/<id>.lock` files of killed measurements.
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
  needs no `nice` or `taskset` wrapper and can be anything a job can run. Unlike
  `agent-lock`, jobs already running follow the mode: turning it on limits them,
  and turning it off puts threads it pinned back on the job's CPUs (Linux; a
  thread that chose its own CPUs keeps them) and restores the Normal priority
  class (Windows). `perf` and `perf-acquire` are refused with exit 5, and one
  still waiting for the lock or the drain gives up with 5.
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
