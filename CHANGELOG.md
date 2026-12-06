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
  it runs. `mode` reports that it is not implemented in this build and exits 2.
- The lock protocol on the operating system's file locks (`flock`,
  `LockFileEx`), released by the kernel when their holder exits however it
  exits: a killed job or measurement frees the lock at once, and a running one
  is never removed, whatever its pid or start time. State lives in `GATR_DIR`
  (default `~/.cache/gatr`, or `$XDG_CACHE_HOME/gatr` on Unix) as JSON records;
  nothing reads `~/.cache/agent-locks`.
- A measurement held 30 minutes past its expiry, or past the end of its drain (a
  hung benchmark, a stopped process, a forgotten `perf-acquire`), stops holding
  jobs back: they go past it, and it exits 3 (`LOST`) when it notices. A second
  measurement still waits for it to exit.
- `perf-acquire` keeps the lock in a detached holder process; `perf-release`
  returns once the lock is free, and killing `perf-acquire` before it prints the
  id releases the lock.
- `status` shows `mode:`, `perf:` and `jobs:` sections, with times in UTC ISO
  8601; `status --json` prints the same as one JSON object.
- `job` and `perf` pass SIGTERM and SIGHUP on to their command and outlive
  SIGINT and SIGQUIT (Ctrl+C and Ctrl+Break on Windows) while it runs, then
  clean up and exit with its status; a command that cannot be started exits 127
  (not found) or 126.
- `gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
  `gatr --man` write shell completions and the roff man page to stdout.
