# Commands

Every command of `gatr`, the environment variables it reads and the exit
statuses it returns. `gatr <command> --help` has the short version.

```
gatr job  [--size small|medium|large] [--priority LEVEL] [--gpu[=NAME]] [--what TEXT] [--] COMMAND...
gatr perf [--priority LEVEL] [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...
gatr perf-acquire [--priority LEVEL] [--what TEXT] [--expires MIN] [--drain MIN]
gatr perf-extend ID [--expires MIN]
gatr perf-release ID
gatr priority ID LEVEL
gatr status [--json]
gatr clean
gatr mode [normal | low-compute | gaming]
gatr limit medium [N | off]
gatr limit large [N | off]
gatr limit disk [on | off]
```

- `gatr`'s own options end at `--`, or at the first word that is not an option:
  `gatr job cargo test --release` passes `--release` to `cargo`.
- `LEVEL` is `high`, `normal` or `low`. `MIN` is a whole number of minutes.
- `--what` is a short description that others see in `gatr status`.
- What `gatr` itself has to say goes to stderr, each line starting with `gatr:`.

## `gatr job`

Runs a command as heavy work, and exits with the command's status. The job waits
for its turn first, if it has to. Then it says what it waits for and how many
waiting jobs go before it, and once how to change its
[priority](#gatr-priority). It speaks again when it waits for something else, or
becomes or stops being the next one for a graphics card in use, but not each
time the queue before it moves: `gatr status` shows that. A medium or large job
also says as it starts if [little disk space is left](busy-disk.md#low-space).

- `--size` says what the job costs the machine. Without it the job is medium,
  and says so.
- `--priority` says how soon it is needed, `normal` without it.
- `--gpu` marks a job that uses the graphics card.

What a size limits and whose turn it is are in
[Sizes and priority](sizes-and-priority.md), and `--gpu` in
[GPU lock](gpu-lock.md). A job inside another job, or inside a measurement, is
part of it and [does not wait](locking.md#jobs-inside-jobs).

## `gatr perf`

Runs a command as a measurement, such as a benchmark or a profile, with no job
beside it. It

1. waits in the queue for the jobs and measurements
   [that go before it](sizes-and-priority.md#measurements);
2. takes the lock, so that no new job starts, and waits for the running jobs to
   finish;
3. runs the command, releases the lock, and exits with the command's status.

`--drain` limits step 2, to 30 minutes unless you say otherwise. When the time
is up, `gatr` names the jobs that still run and exits with 4, having measured
nothing. Step 1 has no limit, and holds up no job.

`--expires` says by when the measurement should be done: 60 minutes after the
end of step 2, unless you say otherwise. Nothing stops it then, and jobs still
wait for a while, but one that takes
[much longer](locking.md#a-measurement-that-takes-too-long) no longer keeps them
out.

It also says how busy the disk is, just before the command starts and when it
has ended, as the writes of earlier jobs can go on long after them. On macOS
that is only [the mean time of a request](platforms.md#the-disk-on-macos). It
does not wait for the disk ([what it says](busy-disk.md#measurements)).

Build what you want to compare before you measure, under `gatr job`. The lock
holds back what runs under `gatr`, not the desktop's own programs.

## `gatr perf-acquire`, `perf-extend`, `perf-release`

For a measurement of several commands. `perf-acquire` takes the lock as `perf`
does, says how busy the disk is at the start, prints an id, and exits; a process
in the background keeps the lock. `perf-release` says nothing of the disk.

```sh
id=$(gatr perf-acquire --what "startup, A vs B" --expires 30)
GATR_PERF_ID=$id ./bench-a.sh
GATR_PERF_ID=$id ./bench-b.sh
gatr perf-release "$id"
```

Set `GATR_PERF_ID` for each command of the measurement. Without it, a `gatr job`
inside them would wait for the measurement it is part of.

- **`perf-extend ID`** sets that time anew, to `--expires` minutes from now (60
  without it). While jobs are queued behind the measurement, it can only be
  moved earlier: a later time is refused with 6, naming the jobs, and the lock
  keeps the time it had. It works for a `gatr perf` too, whose id its command
  finds in `GATR_PERF_ID`.
- **`perf-release ID`** gives the lock back, and returns once it is free. If the
  process that keeps it does not react within 30 seconds, because it is stopped
  say, `perf-release` exits with 2, and the lock is freed when that process
  looks again. The lock of a `gatr perf` is refused: that ends with its command.

## `gatr priority`

Changes the priority of a job or measurement that still waits, for work that has
become urgent. `gatr status` shows the ids. If it belongs to another session,
its record says who changed it.

It is refused with 2 if nobody waits under that id, if the job has started
already, if it is [part of another job](locking.md#jobs-inside-jobs), or if a
`gatr` of version 0.2.0 or older queued it.

## `gatr status`

Shows whether a new job would start now, what runs, and who waits for what. It
changes nothing itself.

```
Would a new job of yours start now, at normal priority?
  small:  yes
  medium: yes
  large:  no, 2 waiting job(s) go before it
  gpu:    no, a running job holds a graphics card
mode: normal
perf: free
medium: 1 of 7 running (default), 0 waiting
large: 1 of 1 running, 2 waiting
gpu, every card: a job would wait; held for 36s by codex (session 8ab3e617) in acme/api
gpu, card card0: a job would wait; held for 36s by codex (session 8ab3e617) in acme/api
disk: 12.73 ms a request, 5.9 in flight, 218.9 GiB free
jobs: 3 running, 0 stale
  YOURS  SIZE    PRIORITY  GPU         RUNS  WAITED  AGENT   SESSION   REPO      WHAT
  yes    large   normal    -           1m    0s      claude  5f0c91d2  acme/web  full test suite
  -      medium  normal    -           37s   0s      codex   8ab3e617  acme/api  clippy
  -      small   normal    card card0  36s   0s      codex   8ab3e617  acme/api  render tests
queue: 3 waiting, the next first (`gatr priority ID high|normal|low` moves one)
  #  YOURS  SIZE         PRIORITY  GPU  WAITED  WAITS FOR      AGENT   SESSION   REPO      ID                                        WHAT
  1  -      large        high      -    23s     a large place  codex   8ab3e617  acme/api  20261226T111128Z-devbox-3900326-1a1ecefd  security fix: full tests
  2  yes    large        normal    -    35s     #1             claude  5f0c91d2  acme/web  20261226T111116Z-devbox-3895779-eed865ba  release build
  3  yes    measurement  normal    -    14s     #2             claude  5f0c91d2  acme/web  20261226T111137Z-devbox-3903365-ec2fb4ff  startup, A vs B
```

From the top:

- **Would a new job start now:** the answer for a job of each size, and for a
  small one with `--gpu`, and if it is no, why. They are for a job of the
  session that asks, started where `gatr status` runs. Inside a job or a
  measurement the first line names that: a job there is part of it and starts at
  once, but with `--gpu` only if
  [the outer job holds the card](gpu-lock.md#inside-a-job-or-a-measurement).
- **`mode`**, and **`perf`**: who holds the measurement lock, and until when at
  most.
- **`medium`** and **`large`**: how many jobs of that size run, how many may,
  and how many wait. `(default)` means that no limit is set.
- **`gpu`**: only while a GPU job runs or waits. Whether a small job for that
  card would start now, who holds it, and who waits for it.
- **`disk`**: the disk of the directory where `gatr status` runs, with all its
  partitions: the mean time that a read or write took, how many requests were in
  flight, and the space that you may still use on the filesystem there, with
  `which is low` if [little is left](busy-disk.md#low-space). The disk is looked
  at twice, a tenth of a second apart, which is most of the time that
  `gatr status` takes. The time is that of the requests which finished between
  the looks, and can be off by up to about 1 ms when only a few did; the number
  in flight is the mean of the two looks. Both vary from call to call. They are
  measured on [Linux](platforms.md#the-disk),
  [Windows](platforms.md#the-disk-on-windows) and
  [macOS](platforms.md#the-disk-on-macos), which does not tell the number in
  flight, so the line leaves that out there. On a filesystem without a disk of
  its own it says `load not measured`. It also says if
  [`gatr limit disk`](#gatr-limit) is off, as it is by default, so that a busy
  disk holds no job back. With it on, the line says on macOS that the load is
  only shown and holds no job back yet. A job can also wait for the disk of
  `CARGO_TARGET_DIR` or `TMPDIR`, or on Windows `TMP` or `TEMP`, which this line
  does not show: the answers at the top name the directory whose disk is busy.
- **`jobs`**: one line for each running job, those of the session that asks
  first. `stale` counts what ended jobs left behind, which holds up nobody;
  [`gatr clean`](#gatr-clean) removes it.
- **`queue`**: the waiting jobs and measurements, in the order they stand in
  now. Each start of a job can change that order. `#1` under `WAITS FOR` is the
  waiter at that place, `a large place` means that it is next for its limit,
  `its disk, 4m58s at most` that [its disk is busy](busy-disk.md) and how long
  it waits for that at most, and a priority that waiting has raised shows as
  `low (now normal)`.

Long text is cut, and a job without `--what` shows its command. Control
characters are removed from what jobs recorded about themselves.

`gatr status --json` prints one JSON object, for scripts, with everything whole:
control characters are escaped, not removed. Times are Unix seconds, `now` among
them.

| Field     | What it holds                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| --------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `new_job` | `small`, `medium`, `large` and `gpu`, each with `starts_now`, `waits_for`, `waiting_on` and `jobs_ahead`; and `inside`: null, or the job or measurement it would be part of, with `kind`, `id` and `left` (the caller has left that job: a new one still waits for measurements)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `mode`    | `normal` or `low-compute`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `perf`    | `state` (`free` when nobody holds the lock), `deadline` (when jobs stop waiting for it) and the holder's `record`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `lanes`   | `medium` and `large`, each with its `limit`, the limit `set` or null, `running`, `waiting`, `over` (more run than it allows), `damaged` (its file), and `unreadable` (running jobs whose entry cannot be read; each counts in `running` as many times as the limit)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `gpu`     | a list, every card first: `card` (null for every card), `starts_now`, `waits_for`, `held_by` (`id` and `since`) and `waiting` (ids)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `disk`    | the disk of the directory it runs in: `latency_ms` (the mean time a read or write took, which can be off by up to about 1 ms when few finished; null too if none did), `requests_in_flight` (the mean of two looks, and always null on macOS), `free_bytes` (that this user may still use) and `size_bytes` (of the whole filesystem), each a number, or null if not measured; `low` (whether [little space is left](busy-disk.md#low-space), null if not known); `busy` (`working-directory`, `CARGO_TARGET_DIR` or `TMPDIR`, on Windows also `TMP` or `TEMP`: the directory whose disk a new job would find [busy](busy-disk.md) if it looked, whatever `limit` is, null for none, and always on macOS); and `limit` (`on` or `off`, see `gatr limit disk`) and `damaged` (its file) |
| `jobs`    | a list: `id`, `state` (`running`, `stale` or `unknown`), `yours`, `size`, `priority` and `record`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `queue`   | a list: `id`, `position`, `kind` (`job` or `measurement`), `yours`, `stalled`, `waits_for`, `waiting_on`, `jobs_ahead`, `size`, `priority`, `effective_priority` (as waiting raised it), `since`, `held_until` (when it stops waiting for its disk at the latest, null if it does not wait for that) and `record`                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |

`waiting_on` is the id of what is in the way, if it has one. `jobs_ahead` counts
the waiting jobs that go first. `waits_for` is null if nothing is in the way, or
if `record` is null too, as the waiter has not written it yet, else one of
these:

| `waits_for`    | Waits for                                                                            |
| -------------- | ------------------------------------------------------------------------------------ |
| `perf-lock`    | the measurement that holds the lock                                                  |
| `jobs`         | waiting jobs that go before it                                                       |
| `place`        | a running job of its size to end; it is next                                         |
| `card-held`    | a graphics card that a running job holds                                             |
| `card-awaited` | a graphics card for which waiting jobs go before it                                  |
| `disk`         | its disk, which is [busy](busy-disk.md), for a limited time                          |
| `measurement`  | for a measurement: another one that goes before it                                   |
| `normal-mode`  | for a new job: low compute mode refuses GPU jobs                                     |
| `outer-gpu`    | for a new job: refused, as the job it would be part of is not known to hold the card |

## `gatr mode`

`gatr mode` prints `normal` or `low-compute`. `gatr mode low-compute` turns
[low compute mode](low-compute-mode.md) on, and `gatr mode normal` turns it off.
`gaming` is another name for `low-compute`.

## `gatr limit`

`gatr limit medium` and `gatr limit large` print the limit that is set on jobs
of that size, or `off` if the [default](sizes-and-priority.md#the-limits)
applies. With a number they set it, and with `off` they go back to the default.
A limit stops no running job: if more run than it allows, `gatr` says so, and no
job of that size starts until fewer do.

`gatr limit disk` prints `on` or `off`: whether medium and large jobs wait for a
while [when their disk is busy](busy-disk.md). With `on` or `off` it sets that.
It is off unless you turn it on. On macOS no job waits for its disk yet, even
with `on`, and the command says so on stderr.

## `gatr clean`

Removes the files that ended processes left in the state directory, and the job
budget that `gatr` 0.2.0 kept there. You rarely need it: the locks of a process
are free as soon as it ends, and the next measurement removes such files too.

## Completions and man pages

`gatr --completions SHELL`, `gatr --man` and `gatr --man-dir DIR` are described
in [Installation](installation.md#shell-completions-and-man-pages).

## Environment variables

You can set these:

| Variable       | What it does                                                                                                                                                                                |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GATR_DIR`     | The state directory. Without it, `~/.cache/gatr`, or `$XDG_CACHE_HOME/gatr` on Linux and macOS if that is an absolute path. It has to be on a [local disk](locking.md#network-filesystems). |
| `GATR_AGENT`   | The agent's name in `gatr status`. Without it, `gatr` tells Claude Code, Gemini CLI and opencode by themselves, else takes the user's name.                                                 |
| `GATR_SESSION` | The session's id, by which waiting jobs [take turns](sizes-and-priority.md#whose-turn-it-is). Without it, that of Claude Code or Gemini CLI, else none.                                     |
| `GATR_POLL`    | Seconds between two looks while waiting, 1 without it. Fractions are allowed.                                                                                                               |
| `GATR_PERF_ID` | The id that `perf-acquire` printed: the command is part of that measurement.                                                                                                                |

`gatr` sets these for the commands it runs:

| Variable       | What it says                                                                                                    |
| -------------- | --------------------------------------------------------------------------------------------------------------- |
| `GATR_JOB_ID`  | The id of the job the command runs in.                                                                          |
| `GATR_JOB_FD`  | Linux and macOS: the number of the open file that [keeps the job registered](locking.md#how-long-a-job-counts). |
| `GATR_PERF_ID` | The id of the measurement the command runs in.                                                                  |

It also lowers the
[parallelism variables of build tools](sizes-and-priority.md#parallelism).

## Exit statuses

| Status        | Meaning                                                                                                |
| ------------- | ------------------------------------------------------------------------------------------------------ |
| command's own | `job`, `perf`: what the command returned (on Linux and macOS 128+N if signal N ended it)               |
| 126, 127      | `job`, `perf`: the command could not be started (127: not found)                                       |
| 2             | wrong usage, or `gatr` itself failed                                                                   |
| 3             | the measurement lost its lock before it was done, or `ID` holds no lock: do not trust what it measured |
| 4             | `perf`, `perf-acquire`: the running jobs did not finish in time; nothing was measured                  |
| 5             | `perf`, `perf-acquire`, `job --gpu`: refused, or given up while waiting, as low compute mode is on     |
| 6             | `perf-extend`: not extended, as jobs are queued behind the measurement                                 |

A command can return one of these numbers itself. When it was `gatr`, a line on
stderr that starts with `gatr:` says why, or for wrong usage one with `error:`.
