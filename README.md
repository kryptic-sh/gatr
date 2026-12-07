# gatr

One machine-wide readers/writer lock between heavy agent work and performance
measurements.

[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`gatr` (said "gator": it gates heavy work) lets any number of heavy jobs
(builds, test suites, fuzzers, GPU work) share the machine, while a performance
measurement takes the lock exclusively: new jobs wait, running ones drain, the
measurement runs alone. Every agent harness running under one user's home
(Claude Code, Codex, opencode, ...) shares the same lock. A low compute
("gaming") mode caps agent work while the user needs the machine. Part of the
[kryptic.sh](https://kryptic.sh) suite.

## Usage

```
gatr job  [--what TEXT] [--] COMMAND...
gatr perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...
gatr perf-acquire [--what TEXT] [--expires MIN] [--drain MIN]   (prints the id)
gatr perf-extend ID [--expires MIN]
gatr perf-release ID
gatr status [--json]
gatr clean
gatr mode [normal | low-compute | gaming]
```

Options stop at `--` or at the first word that is not an option, so
`gatr job cargo test --release` passes `--release` to `cargo`. `--expires` and
`--drain` take whole minutes. `gaming` is another name for `low-compute`.

- **`job`** runs heavy work. Any number of jobs run at once; a job waits while a
  measurement holds the lock, and then runs.
- **`perf`** runs a measurement: it takes the lock (new jobs wait), waits for
  the running jobs to finish, runs the command alone, and releases the lock. It
  gives up after `--drain` minutes (30 by default) with jobs still running,
  naming them, and exits 4 having measured nothing. The lock holds for
  `--expires` minutes (60 by default), counted from the end of that wait.
- **`perf-acquire`** takes the lock the same way for a measurement that spans
  several commands, and prints its id once it holds it. A detached process keeps
  the lock after `perf-acquire` exits. Run the commands to measure with
  `GATR_PERF_ID=<id>` set, so that `gatr job` calls inside them run directly.
- **`perf-extend ID`** moves the lock's expiry to `--expires` minutes from now.
- **`perf-release ID`** releases it, and returns once the lock is free. If the
  holder has not let go within 30 seconds (it is stopped or hung), it says so
  and exits 2; the holder lets go when it next looks.
- **`status`** shows the mode, who holds the measurement lock, and the running
  jobs; `--json` prints the same as one JSON object.
- **`clean`** removes what processes that ended left behind. Nothing else ever
  needs it: the kernel frees a dead process's locks at once, and the next
  measurement removes what it finds ended.
- **`mode`** prints `normal` or `low-compute`; `mode low-compute` (or `gaming`)
  and `mode normal` switch it (see below).

Locks are the operating system's own file locks, which the kernel releases when
their holder exits, however it exits: a killed measurement never holds anyone
up, and a running job is never mistaken for a dead one. A measurement still held
30 minutes past its expiry (or past the end of its drain) is taken to be stuck:
jobs stop waiting for it, and it exits 3 when it notices. A second measurement
still waits until the first one has exited.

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
`GATR_SESSION` name the agent and session `status` shows, when the harness's own
cannot be found. `GATR_POLL` sets the seconds between looks while waiting (1 by
default).

`gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
`gatr --man` write shell completions and the man page to stdout.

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

## Exit statuses

| Status        | Meaning                                                                     |
| ------------- | --------------------------------------------------------------------------- |
| command's own | `job`, `perf`: the wrapped command's status (128+N for a signal on Unix)    |
| 126, 127      | `job`, `perf`: the command could not be started (127: not found)            |
| 2             | usage error, or a gatr failure                                              |
| 3             | the measurement's lock lapsed before it was released, or `ID` holds no lock |
| 4             | `perf`/`perf-acquire` gave up waiting for jobs; nothing measured            |
| 5             | `perf`/`perf-acquire` refused or gave up: low compute mode is on            |

## Installation

Install channels (crates.io, Homebrew, Scoop, AUR and pre-built archives) arrive
with the first release. Until then, build from source:

```sh
cargo install --git https://github.com/kryptic-sh/gatr
```

## License

MIT — see [LICENSE](LICENSE).
