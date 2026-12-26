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
```

- `gatr`'s own options end at `--`, or at the first word that is not an option:
  `gatr job cargo test --release` passes `--release` to `cargo`.
- `LEVEL` is `high`, `normal` or `low`. `MIN` is a whole number of minutes.
- `--what` is a short description that others see in `gatr status`.
- What `gatr` itself has to say goes to stderr, each line starting with `gatr:`.

## `gatr job`

Runs a command as heavy work, and exits with the command's status. The job waits
for its turn first, if it has to.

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

Build what you want to compare before you measure, under `gatr job`. The lock
holds back what runs under `gatr`, not the desktop's own programs.

## `gatr perf-acquire`, `perf-extend`, `perf-release`

For a measurement of several commands. `perf-acquire` takes the lock as `perf`
does, prints an id once it has it, and exits; a process in the background keeps
the lock.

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

Shows the mode, who holds the measurement lock, the jobs that run, how many
medium and large ones may, who holds each graphics card, and the queue in the
order it stands in now. Each start of a job can change that order. It changes
nothing itself.

<!-- TODO before v0.3.0: sample output of `gatr status`, and the fields of `--json`, once the new layout is in. -->

`--json` prints it as one JSON object, for scripts and agents. Text that jobs
recorded about themselves (`--what`, the command) is cleaned of control
characters for the terminal; `--json` has it as it was recorded.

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
