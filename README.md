# gatr

Machine-wide lock that keeps heavy agent work out of performance runs.

[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`gatr` (pronounced "gator": it gates heavy work) coordinates heavy jobs —
builds, test suites, fuzzers, and benchmarks — across every agent harness
running under one user's home directory (Claude Code, Codex, opencode, Cursor,
and plain shells). Instead of letting parallel agents fight over the same cores
or corrupt benchmark numbers, `gatr` limits how many heavy jobs run, isolates
performance measurements on a quiet machine, and lets you throttle background
work with a single command. Part of the [kryptic.sh](https://kryptic.sh) suite.

## Why gatr?

- **Parallel agent work without thrashing:** Multiple coding agents running
  builds and tests at the same time share the machine: each job says whether it
  is small, medium or large, medium and large ones each have a limit and a queue
  of their own, each job runs on the CPUs and at the priority of its size, and
  some CPUs are left to the desktop — instead of oversubscribing cores or
  triggering OOMs.
- **Clean performance measurements:** `gatr perf` takes an exclusive lock,
  stalls new jobs, and drains running ones so benchmarks and profiles run on a
  quiet machine.
- **Gaming / low compute mode:** `gatr mode low-compute` (or `gatr mode gaming`)
  gives the machine back to you — running at most 1 medium and 1 large job at a
  time beside any number of small ones, 1 thread each, pinned to 2 CPUs at
  lowest priority, and refusing `perf` runs — without stopping or killing your
  agents.

## Quick start

See [Installation](#installation) to install `gatr`, then wrap heavy commands:

```sh
# Run a full test suite, a linter and a formatter, each as what it costs
gatr job --size large --what "cargo test" -- cargo test
gatr job --size medium --what "clippy" -- cargo clippy
gatr job --size small --what "prettier" -- npx prettier --check .

# Run GPU work, which never shares a graphics card with another GPU job
gatr job --size small --gpu --what "model run" -- ./infer.sh

# Take an exclusive lock to run a benchmark on a quiet machine
gatr perf --what "bench A vs B" --expires 30 -- ./bench.sh

# Give the machine back to yourself without stopping background agents
gatr mode gaming

# Return to full capacity when you're done
gatr mode normal

# Inspect the current mode, running jobs, limits, and queue
gatr status
gatr status --json

# Set how many medium or large jobs may run at once (or restore the default)
gatr limit medium 4
gatr limit large off
```

## Using `gatr` with AI agents & harnesses

Because every harness running under the same user shares one lock directory, you
can keep Claude Code, Codex, opencode, Cursor, and terminal sessions from
stepping on each other by adding a short rule block to your global or project
agent instructions (`AGENTS.md`, `CLAUDE.md`, `.cursorrules`, or equivalent):

```markdown
## Heavy commands (`gatr`)

- Wrap heavy commands (builds, test suites, workspace clippy/lints, fuzzers,
  large downloads) in
  `gatr job --size <size> --what "<short description>" -- <cmd>`: `small` for a
  formatter or a docs change, `medium` for a linter or one package's build,
  `large` for a full test suite or a workspace build.
- Add `--gpu` to every command that uses the GPU, whatever its size. Add a name,
  `--gpu=<card>`, only for a command that uses that one card, and only if every
  session on the machine calls it the same; leave it out when unsure.
- Run lightweight commands (file reads/edits, `git`, formatters on a few files)
  directly without `gatr`.
- Run benchmarks and profiles under
  `gatr perf --what "<short description>" -- <cmd>`, or bracket multi-command
  runs with `gatr perf-acquire` / `gatr perf-release` and `GATR_PERF_ID=<id>`.
- Check `gatr mode` before starting heavy work. When `low-compute` is on: do not
  run GPU work (`--gpu` is refused), do not run `gatr perf`, and avoid heavy
  local full suites; never switch `low-compute` mode off yourself.
- Inspect active or queued work with `gatr status` (or `gatr status --json`)
  rather than polling process names.
```

## Platform & privilege limitations

`gatr` runs on Linux, macOS, and Windows, using each operating system's native
locking and scheduling primitives. Two design boundaries are worth knowing up
front:

- **macOS (no hard CPU affinity):** XNU does not expose a hard CPU affinity mask
  API (even as `root`), so `gatr` cannot keep jobs to some of the CPUs on macOS.
  Instead, macOS enforces the job limits, each size's niceness, startup
  parallelism environment caps (`CARGO_BUILD_JOBS`, `MAKEFLAGS`, etc.), and in
  low compute mode sets `niceness 19` plus `PRIO_DARWIN_BG` (routing work to
  efficiency cores on Apple Silicon and throttling I/O).
- **Unprivileged by design (Linux, macOS, Windows):** `gatr` intentionally runs
  without `root` or Administrator privileges so non-interactive agent workflows
  never hit `sudo` or UAC prompts and never leave root-owned build artifacts. On
  Unix (Linux and macOS), an unprivileged process cannot lower its niceness back
  from `19` to that of its size when switching from `low-compute` back to
  `normal` mode, so already running jobs remain at niceness `19` until they
  exit.

| Capability                                | Linux                                                       | macOS                                                  | Windows                            |
| :---------------------------------------- | :---------------------------------------------------------- | :----------------------------------------------------- | :--------------------------------- |
| Limits on medium & large jobs             | Yes                                                         | Yes                                                    | Yes                                |
| Build-tool parallelism env caps           | Yes                                                         | Yes                                                    | Yes                                |
| CPUs by job size, fixed while it runs     | Yes (affinity masks)                                        | No (XNU has no affinity API)                           | Yes (job object affinity)          |
| Priority by job size                      | niceness                                                    | niceness                                               | Priority class                     |
| Priority & I/O throttling (`low-compute`) | `nice 19` + lowest best-effort I/O                          | `nice 19` + `PRIO_DARWIN_BG` (E-cores & throttled I/O) | Idle priority class                |
| Restoring priority on `mode normal`       | CPU mask restored; `nice 19` & I/O priority stay until exit | `PRIO_DARWIN_BG` & `nice 19` stay until exit           | Priority class & CPU mask restored |
| Runs unprivileged (no `sudo` / UAC)       | Yes                                                         | Yes                                                    | Yes                                |

## Usage

```
gatr job  [--size small|medium|large] [--priority LEVEL] [--gpu[=CARD]] [--what TEXT] [--] COMMAND...
gatr perf [--priority LEVEL] [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...
gatr perf-acquire [--priority LEVEL] [--what TEXT] [--expires MIN] [--drain MIN]   (prints the id)
gatr perf-extend ID [--expires MIN]
gatr perf-release ID
gatr priority ID LEVEL
gatr status [--json]
gatr clean
gatr mode [normal | low-compute | gaming]
gatr limit medium [N | off]
gatr limit large [N | off]
```

Options stop at `--` or at the first word that is not an option, so
`gatr job cargo test --release` passes `--release` to `cargo`. `--expires` and
`--drain` take whole minutes. `gaming` is another name for `low-compute`.
`LEVEL` is `high`, `normal` or `low`.

- **`job`** runs heavy work. `--size` says what it costs the machine; without it
  the job is medium, and says so. Medium and large jobs each wait their turn
  under a limit of their own, and any number of small ones run (see
  [Job sizes](#job-sizes)). A job of any size waits while a measurement holds
  the lock, and then runs. `--priority` says how soon it is needed, `normal`
  without it (see [Whose turn it is](#whose-turn-it-is)). `--gpu` marks GPU
  work, which shares no graphics card (see [GPU jobs](#gpu-jobs)).
- **`perf`** runs a measurement: it takes the lock (new jobs wait), waits for
  the running jobs to finish, runs the command alone, and releases the lock.
  `--drain` minutes (30 by default) bound the wait for the running jobs, counted
  from when no queued job goes before the measurement any more. When they run
  out it gives up, naming the jobs still running, and exits 4 having measured
  nothing. Its wait in the queue before that has no limit, and holds up no job;
  later measurements wait for it. The lock holds for `--expires` minutes (60 by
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
- **`priority ID LEVEL`** changes the priority of a job or measurement that
  still waits, for work that has become urgent; `status` shows the ids. When it
  belongs to another session, its record says who changed it. An id that nobody
  waits under, one that has started already, a job that is part of another and a
  waiter of gatr 0.2.0, which goes by arrival, are refused with 2.
- **`status`** shows the mode, who holds the measurement lock, the running jobs,
  how many medium and large jobs run of how many may, who holds each graphics
  card and who waits for it, and the queue: each waiting job and measurement in
  the order they stand in now (each start can change it), with its size,
  priority, what it waits on and since when. `--json` prints the same as one
  JSON object.
- **`clean`** removes what processes that ended left behind. Nothing else ever
  needs it: the kernel frees a dead process's locks at once, and the next
  measurement removes what it finds ended.
- **`mode`** prints `normal` or `low-compute`; `mode low-compute` (or `gaming`)
  and `mode normal` switch it (see below).
- **`limit medium`** and **`limit large`** print the limit set on jobs of that
  size (a number of jobs, or `off` when the default applies); with `N` they set
  it, and with `off` they return to the default (see [Job sizes](#job-sizes)).

### Command resolution on Windows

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

### Locking, queuing, and process lifecycle

Locks are the operating system's own file locks, which the kernel releases when
their holder exits, however it exits: a killed measurement never holds anyone
up, and a running job is never mistaken for a dead one. A measurement still held
30 minutes past its expiry (or past the end of its drain) is taken to be stuck:
jobs stop waiting for it, and it exits 3 when it notices. A second measurement
still waits until the first one has exited.

Waiters take turns rather than racing for the lock when it is released. Each
takes a ticket in the state directory's `queue/`: a job when it first has to
wait, a measurement before it first tries for the lock.
[Whose turn it is](#whose-turn-it-is) follows from their priorities and how long
they have waited, so neither jobs nor measurements that keep arriving starve the
other, and measurements need no pause between runs. A ticket holds others back
only while its waiter is alive and still looking: each waiter restamps its
ticket on every look. One that stops (a stopped process) is stalled once the
waiter behind it, a job or a measurement, has itself watched it go several of
its polls without looking (`STALL_LOOKS` in `src/queue.rs`, never less than
`STALL_MIN`), so a clock step stalls no one, nor, with the clocks Rust's
standard library uses today, does a suspend of the machine on Linux or macOS; on
Windows only a suspend longer than the watching waiter's own allowance is told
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

`status` prints what jobs and measurements recorded (`--what`, the command, the
agent, session, repository and host) with control characters and Unicode
direction overrides removed, so a record cannot move the cursor, retitle the
terminal or reorder the line; `status --json` keeps them, escaped.

`gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
`gatr --man` write shell completions and the man page to stdout.
`gatr --man-dir DIR` writes `gatr.1` and a man page for each subcommand into an
existing directory.

### Whose turn it is

- **Priority first,** `high` before `normal` before `low`. Waiting raises it by
  one level an hour, up to `high`, counted for a job from when its session was
  last served if that is later. So work waits for good only behind more urgent
  work of its own session. Nothing that runs is stopped or slowed for one that
  waits.
- **Then the sessions take turns.** Of the jobs of one size and priority, one of
  a session that was not served within the last hour goes first; among those
  that were, the session with the fewest running, then the one served longest
  ago. So the first job of a session does not wait behind ten of another. A
  session is what `GATR_SESSION` or the harness names; without one, the jobs of
  a repository count together. Jobs that take another graphics card, or none,
  count apart.
- **Then arrival.** Within a session, the priority a job was given decides
  before that.
- **A measurement lets the queued jobs that go before it start first,** those of
  a higher priority and those of its own that have waited longer, counted the
  same way, and those started from inside a running job, which may be waiting
  for them. It takes the lock while the rest still wait. No job waits for a
  measurement that is itself still queued. Measurements go among themselves by
  priority, then arrival.

`last-served.json` in the state directory notes when each session was last
served. Without it, or if it is damaged, nobody counts as served, and the next
job writes it anew. A job that cannot write it runs, and says so: while that
lasts, sessions that keep queueing urgent jobs can hold a measurement back.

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

- **At most 1 medium and 1 large job run at once**, whatever `gatr limit` has
  set, beside any number of small jobs. The other medium and large ones wait
  their turn in the queue, as under any limit (see [Job sizes](#job-sizes)).
  Turning low compute mode on stops no running job.

- **Every job that starts,** of any size, runs at the lowest priority, with the
  build tools' parallelism variables (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`,
  `RAYON_NUM_THREADS`, `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`) capped at 1:
  anything other than 1 becomes 1. `MAKEFLAGS` gets a `-j1` after make's own
  flags and before any ` -- VAR=value` part, unless it already holds a count of
  1 (`-j1`, `-j 1`, `--jobs=1`, `--jobs 1`); a bare `-j` (unlimited) is capped.
  The limits per OS:
  - **Linux:** pinned to the 2 highest-numbered CPUs it may use (the same 2 for
    every job, so the running jobs share them, each at parallelism 1), niceness
    19, and the lowest best-effort I/O priority (not the idle class, which can
    starve a build).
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

- **Jobs already running follow the mode** when it changes.
  `gatr mode low-compute` puts the same limits on every process of every
  registered job; `gatr mode normal` lifts what can be lifted:
  - **Linux:** a job's processes are those holding its entry lock through the
    open file description its `gatr job` locked (the one the command and what it
    starts inherit), and everything they started; each of their threads gets
    niceness 19 and the I/O priority, and is pinned to the 2 highest CPUs if it
    is on exactly the CPUs of the job's size. `gatr mode normal` puts threads on
    exactly those 2 back on the CPUs of the job's size. A thread on any other
    set chose it, and keeps it.
  - **macOS:** a job's processes are its `gatr job` and every process holding
    its entry lock through a descriptor that survives `exec`, and everything
    they started; each gets niceness 19 and the background band.
    `gatr mode normal` leaves the band, since a process may have chosen it
    itself. Start times there are wall-clock times, so a clock stepped back
    between a job process's start and its child's can leave that child out of
    the job: it then misses the limits, and no process outside the job is
    changed for it.
  - **Windows:** the job object's limits change in place; `gatr mode normal`
    restores the priority class (Normal for a small job) and the CPUs of the
    job's size. A process in a job object cannot choose CPUs or a priority class
    against it, so a switch also moves threads that chose their CPUs.

  A Unix process cannot lower its niceness again without privilege, so running
  jobs stay at niceness 19 until they end, and no running process's environment
  can change, so they keep the parallelism caps; `gatr mode normal` says so.
  Turning the mode off gives running jobs more CPUs, the one time `gatr` does: a
  program that asks for its CPUs twice, and gets the two answers around the
  switch, may misbehave (see [Job sizes](#job-sizes)). Each process is checked
  to be the one found (its start time) just before it is changed, and a child is
  followed only if it started no earlier than its parent, so a parent's pid
  reused during the look does not adopt another process's children. Setting the
  mode that is on already has the running jobs follow it again, which repairs
  what a switch killed on its way left undone. Two switches at once take turns
  (the file `mode.lock` in the state directory); one that waits 10 seconds for
  another, stopped on its way, gives up with status 2 and changes nothing. Jobs
  and measurements do not wait for a switch to finish with the running jobs.
  What can still be changed outside a job: on macOS a process that opened a
  job's entry lock file without close-on-exec, and descendants of it; and on any
  Unix a process whose pid or thread id is given up and reused in the instant
  between that check and the change, which `gatr mode` reports when it notices
  afterwards.

- **Measurements are refused:** `perf` and `perf-acquire` exit 5. One still
  waiting for the lock or for the jobs to drain when the mode comes on gives up
  with 5 and releases what it holds. A measurement already running goes on, and
  `perf-extend` and `perf-release` still serve it.

- **GPU jobs are refused:** `gatr job --gpu` exits 5, and one still waiting when
  the mode comes on gives up with 5, having run nothing. A running one goes on;
  `gatr mode low-compute` and `status` name it. GPU work started without `--gpu`
  is not noticed.

`status` shows the mode first (`mode:` in text, `"mode"` in `--json`).

## Job sizes

`gatr job --size` says what a job costs the machine, and so what it waits for:

- **`small`:** usually a formatter or a docs change. Any number run at once.
  They wait only for measurements, and for a graphics card if they take one.
- **`medium`:** usually a linter or a build of one package. This is what a job
  without `--size` is; it says so on stderr, naming the choices.
- **`large`:** usually a full test suite or a workspace build.

Go by the cost, not by the tool's name: the test suite of a small repository can
be medium, and a lint that compiles a whole workspace from nothing is as heavy
as its test build.

**Medium and large jobs each have a limit and a queue of their own,** served in
turn (see [Whose turn it is](#whose-turn-it-is)). Neither waits for the other's,
so a queue of test suites holds up no linter. By default the limits follow from
the CPUs and the memory:

- Of the CPUs `gatr` itself may use, medium and large jobs share those left
  after the desktop's (`CPUs / 16`, at least 1) and 2 for the small jobs. Where
  fewer than 6 would be left, nothing is set aside, and they share them all.
- Half of the shared CPUs over 2 is the medium limit, and half of it over 4 the
  large one, each rounded down and at least 1. On 32 CPUs that is 28 shared, and
  at most 7 medium and 3 large jobs at once.
- Less memory lowers them: to half of the machine's over 4 GiB for medium jobs
  and over 8 GiB for large ones, at least 1.

`gatr limit medium N` and `gatr limit large N` set a limit (the files
`medium-limit` and `large-limit` in the state directory), and `off` returns to
the default. A file holding anything but a positive count reads as a limit of 1,
with a warning (and `status` marks it damaged), so a damaged file never lifts
the limit it held. Low compute mode allows 1 of each, whatever is set.

- **Which jobs count:** those running, by the size in their entry; an entry
  without one, as gatr 0.2.0 wrote them, is medium, or in no lane if that one
  marked it as nested. A running job whose entry cannot be read fills both
  limits, so a damaged entry never lets more medium or large jobs in. Ended jobs
  count nowhere, and neither does work run inside a measurement (`GATR_PERF_ID`)
  or inside another job, which runs directly: a `--size` given there is ignored,
  and it says so. A `gatr job` started from inside a running job it is no longer
  part of (one that closed `GATR_JOB_FD`, as Python's `subprocess` does with
  `close_fds`) registers, but as part of its parent: it has no size, counts
  nowhere and waits for no limit, and says that it is nested. Its parent holds
  the place, and waiting for one could wait for itself. So size a job by
  everything its process tree runs.
- **Admission is race-free.** Every job decides and registers holding the
  `budget.lock` mutex in the state directory, from its look at the limits to its
  entry being in place, and `gatr limit` changes a limit under the same mutex.
  So jobs started at the same instant are admitted one after another, each
  seeing the entries of those before it, and never exceed a limit together.
- **CPUs and priority:** a job's size also decides where and how it runs. Both
  are set once, before its command starts, and stay the same while it runs,
  however many jobs start and end beside it; only `gatr mode` changes them. (Up
  to 0.2.0 running jobs were given fewer or more CPUs as others came and went,
  which could crash a program that asks for its CPUs twice, such as the linker
  `rust-lld`.)

  |                          | Small         | Medium          | Large           |
  | ------------------------ | ------------- | --------------- | --------------- |
  | CPUs (Linux, Windows)    | the 2 highest | the shared CPUs | the shared CPUs |
  | Niceness (Linux, macOS)  | unchanged     | 5               | 10              |
  | Priority class (Windows) | unchanged     | Below normal    | Idle            |
  | Parallelism              | 1             | its share       | its share       |

  Where CPUs are set aside (see above), no job runs on the desktop's, not even
  one running alone; a measurement has every CPU, at normal priority. The
  desktop's are the lowest-numbered, with both logical CPUs of a core before the
  next core's: CPUs 0 and 16 where those are one core of 32 CPUs. A niceness
  already higher is kept. Which cores the shared CPUs are can matter on a
  processor with cores of different speeds.

- **Parallelism:** a job's build tools' parallelism variables
  (`CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `GOMAXPROCS`,
  `CMAKE_BUILD_PARALLEL_LEVEL`, and `-j` in `MAKEFLAGS`) are capped as it
  starts, and stay what they were then. A medium or large job gets its share of
  the shared CPUs among the jobs running at that moment, a large one counting
  twice, rounded down and at least 2 for a medium and 4 for a large job where
  there are as many: on 32 CPUs, 28 for a job alone, 14 each for two medium
  ones, and 18 for a large job started beside a medium one. A lower count
  already set is kept.
- **What a job was given** is in its log line, with any limit the system
  refused, which the job then runs without:
  `medium job: 1 of 7 running, parallelism 28, niceness 5, pinned to CPUs 1-15,17-29`.
  A job inside another has the limits of the outer one. Work a job hands to a
  container daemon runs outside it, so none of this reaches it.
- **Setting or lowering a limit stops nothing:** it applies to the jobs that
  start from then on. While more run than it allows, `gatr limit` and `status`
  say so, and no job of that size starts until fewer do.
- **Measurements:** `gatr perf` and `perf-acquire` let the queued jobs that go
  before them start first, whatever their size, even those still waiting for
  their limit, and wait (without the lock) until they have. Any other job starts
  meanwhile if its own limit has room. Then jobs of every size wait, and the
  running ones drain, for `--drain` minutes at most.

`status` shows a line for each limit, `medium: R of N running`, noting
`(default)` when none is set, and `(low compute mode)` or
`(low compute mode; set: N)` while that mode decides; and each job's size and
priority. A job waiting for its limit is
`waiting for a place in the medium lane` (or the large one), or `waiting on` the
job of its size that goes before it, or on the measurement holding the lock
while one does. One that takes a graphics card is `waiting on` the running job
that holds it, or the job that goes before it for it. A measurement waits on the
measurement that goes before it, else the one holding the lock, else the last
job that goes before it. `status --json` has a `lanes` object with `medium` and
`large`, each with its `limit`, the limit `set` (or null), `running`, `over` and
`damaged`, and gives each job and waiter its `size` and `priority`.

## GPU jobs

Two jobs on one graphics card can run it out of memory, or spoil each other's
results. `gatr job --gpu` keeps them apart, whatever their sizes:

- **`--gpu`** takes every card: no other GPU job runs beside it. Use it when in
  doubt, and for a job that uses several cards.
- **`--gpu=NAME`** takes one card. It runs beside jobs that take other names,
  and beside none that takes the same name or every card. The value needs the
  `=`: `gatr job --gpu cargo test` runs `cargo test` with every card.

The name is up to 64 ASCII letters, digits, `.`, `_`, `-` and `:`, in upper or
lower case alike (`status` shows it in lower case). `gatr` cannot check which
card a command uses, nor that two names mean one card: `Vulkan0` and `card1` do
not keep each other out. So the sessions of a machine have to agree on the
names, and leave the name out when unsure.

- **It covers only what is started through `gatr job --gpu`.** The desktop, a
  game, or a command run without the flag still uses the card.
- **Size and card together:** a GPU job also has a size, and waits for its place
  like any other job of that size, a small one for none. It gets the place and
  the card at once or neither. While it waits for a card, later jobs of its size
  go past it.
- **The order for a card** is that of [Whose turn it is](#whose-turn-it-is),
  across all sizes. A job that waits for every card is not passed by later ones
  that want one. One that is next in line for a place of its size holds its card
  back from later jobs meanwhile, so the card can stand idle until a job of that
  size ends; one further back does not.
- **The card is free** once the job has ended, however it ended: when the last
  process that keeps its entry has exited. A running job whose entry cannot be
  read counts as holding every card.
- **A measurement** runs alone, so it needs no flag. The exception is one held
  30 minutes past its expiry, which jobs no longer wait for: a GPU job can then
  run beside it, and beside a `--gpu` job started inside it.
- **Inside another job,** `--gpu` runs directly if that job holds the card, or
  every card, and is refused with 2 otherwise, naming the flag to start the
  outer job with: waiting there could wait for itself. The same goes for a job
  that has left its parent. Inside a measurement it always runs.
- **Low compute mode** refuses GPU jobs with 5 (see
  [Low compute mode](#low-compute-mode)).

`status` has a line for every card together, and one for each card that a
running or waiting job names:
`gpu, card vulkan0: a job would wait; held by ID since TIME; waiting: ID`. It
says whether a small job of normal priority for that card would start now, which
running jobs stand in its way, and which waiting jobs want the card. `--json`
has them as the list `gpu`, each with `card` (null for every card),
`starts_now`, `held_by` (`id` and `since`) and `waiting`.

## Environment variables

| Variable       | Purpose                                                                                                                      |
| :------------- | :--------------------------------------------------------------------------------------------------------------------------- |
| `GATR_DIR`     | State directory path. Defaults to `~/.cache/gatr` (`$XDG_CACHE_HOME/gatr` when set, on Unix). Must be on a local filesystem. |
| `GATR_AGENT`   | Overrides the agent name recorded in job/measurement entries and shown by `status`.                                          |
| `GATR_SESSION` | Overrides the session identifier recorded in job/measurement entries and shown by `status`; waiting jobs take turns by it.   |
| `GATR_POLL`    | Seconds between polls while waiting for a lock or for a job's turn (default: `1`).                                           |
| `GATR_PERF_ID` | Set to the ID returned by `perf-acquire` so nested `gatr job` calls run directly under the measurement.                      |
| `GATR_JOB_ID`  | Set automatically inside a running `gatr job` to identify the enclosing job (refuses nested `perf` / `perf-acquire`).        |
| `GATR_JOB_FD`  | Set automatically on Unix to the inherited lock file descriptor number held by a running `gatr job`.                         |

## Exit statuses

| Status        | Meaning                                                                        |
| ------------- | ------------------------------------------------------------------------------ |
| command's own | `job`, `perf`: the wrapped command's status (128+N for a signal on Unix)       |
| 126, 127      | `job`, `perf`: the command could not be started (127: not found)               |
| 2             | usage error, or a gatr failure                                                 |
| 3             | the measurement's lock lapsed before it was released, or `ID` holds no lock    |
| 4             | `perf`/`perf-acquire` gave up waiting for jobs; nothing measured               |
| 5             | `perf`, `perf-acquire`, `job --gpu` refused or gave up: low compute mode is on |
| 6             | `perf-extend` refused to extend the lock: jobs are queued behind it            |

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

## Installation

### Cargo (crates.io)

```sh
cargo install gatr
```

### Homebrew (macOS, Apple Silicon)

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
(`x86_64`, `aarch64`, gnu and musl), macOS (Apple Silicon), and Windows
(`x86_64`, `aarch64`) are published on
[GitHub Releases](https://github.com/kryptic-sh/gatr/releases).

## License

MIT — see [LICENSE](LICENSE).
