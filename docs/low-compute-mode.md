# Low compute mode

Low compute mode gives the machine back to you while the agents keep working,
for a game or a call, say. You turn it on and off for the whole machine:

```sh
gatr mode gaming    # or: gatr mode low-compute
gatr mode normal
```

`gatr mode` alone prints the mode, and so does the `mode:` line of
`gatr status`.

## While it is on

- **Few jobs run:** at most 1 medium and 1 large one at a time, whatever
  `gatr limit` has set. The others wait in the queue. Any number of small ones
  still run.
- **They run slowly:** every job runs at the lowest priority, on Linux and
  Windows all on the same 2 CPUs, and
  [build tools are held](sizes-and-priority.md#parallelism) to 1 thread or
  process each.
- **No measurements:** `gatr perf` and `perf-acquire` exit with 5. One that
  still waits, for its turn or for the jobs to finish, gives up with 5 too. One
  that measures already goes on.
- **No GPU jobs:** `gatr job --gpu` exits with 5, and one that still waits gives
  up with 5. One that runs already goes on, with what it starts;
  `gatr mode low-compute` and `gatr status` name it.

It does not stop a running job, and it does not see work that was started
without `gatr`, or GPU work without `--gpu`.

What "slowly" means on each system:

|          | Linux                               | macOS                                              | Windows             |
| -------- | ----------------------------------- | -------------------------------------------------- | ------------------- |
| CPUs     | the 2 highest                       | not limited                                        | the 2 highest       |
| Priority | niceness 19                         | niceness 19                                        | Idle priority class |
| Disk     | the lowest best-effort I/O priority | throttled                                          | not limited         |
| Besides  |                                     | background band: efficiency cores on Apple Silicon |                     |

## Jobs that run already

Turning the mode on puts the same limits on every process of every running job.
Two things cannot follow:

- The number of threads or processes that a build tool was started with stays,
  as no running program's environment can be changed.
- On Linux, a thread that chose its own CPUs keeps them. On Windows it is moved
  too.

## Turning it off

`gatr mode normal` puts running jobs back on the CPUs of their size on Linux and
Windows, and on Windows also back to its priority class. The rest stays until
the job ends:

- **Linux and macOS:** niceness 19, and on Linux the I/O priority. A program
  without `root` rights may lower its own priority but not raise it again, and
  `gatr` [never asks for `root`](design.md#cpus-and-priority).
- **macOS:** the background band, as the process may have
  [chosen it itself](backlog/macos-background-band.md).
- **Everywhere:** the parallelism the job started with.

To get full speed, stop such a job and start it again.

Turning the mode off gives running jobs more CPUs, the one time that `gatr` does
so. A program that asks for its CPUs twice, just before and just after, can
misbehave: the linker `rust-lld` has been
[seen to crash](design.md#cpus-and-priority) on such a change.

## If something goes wrong

- **A switch was interrupted:** set the same mode again. The running jobs follow
  it again.
- **Another switch is stuck:** a second one waits 10 seconds, then exits with 2
  and changes nothing. Jobs and measurements do not wait for a switch to finish
  with the running jobs.
- **The file `mode` in the state directory is damaged:** the mode counts as on,
  with a warning, so that damage never gives the machine to the agents.
