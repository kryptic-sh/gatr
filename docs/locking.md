# Locking

How long a job or a measurement counts, what happens to one inside another, and
where the lock does not reach. How the code does it is the module doc of
`src/gate.rs`, and why in [Design](design.md#locking).

`gatr` has no server. It keeps locked files in the state directory
([`GATR_DIR`](commands.md#environment-variables)), and the operating system
frees the locks of a process when it ends, however it ends. So a killed
measurement holds nobody up, and a running job is never taken for a dead one.

## How long a job counts

A job counts for as long as its command runs, even if `gatr` itself is killed.

**On Linux and macOS** the command inherits an open file that keeps the job
registered, and passes it on to what it starts, such as the compilers under
`cargo`. The job ends with the last process that has it. A daemon that closes
the files it inherited is no longer part of the job. A script can do the same
before it starts something that is to outlive the job:

```sh
eval "exec ${GATR_JOB_FD}>&-"
```

Do this only for what the job does not wait for. A `gatr job` started without
the file can end up waiting for a measurement that waits for the outer job,
until that measurement's `--drain` is over.

**On Windows** the command runs in a job object, which nothing can leave. A
daemon that the job starts keeps it registered for as long as the daemon has the
inherited handle.

## Jobs inside jobs

A script that runs under `gatr job` may call `gatr` again:

- **`gatr job` inside a job or a measurement** runs its command at once, as part
  of the outer one. Its `--size` and `--priority` are ignored, and it says so.
  For `--gpu`, see [GPU lock](gpu-lock.md#inside-a-job-or-a-measurement).
- **`gatr perf` inside a measurement** runs its command at once. `perf-acquire`
  there is refused with 2.
- **`gatr perf` or `perf-acquire` inside a job** is refused with 2: it would
  wait for that job forever.

A process can lose the inherited file and still have the outer job's
`GATR_JOB_ID`: Python's `subprocess` closes such files. A `gatr job` from there
says that it is nested. It counts in no limit and waits for none, as the outer
job has the place already, but it does wait for a measurement. `gatr perf` and
`perf-acquire` are refused there too, for as long as the outer job runs.

## Stopping a job

The command runs in the same process group as `gatr`, so Ctrl+C in a terminal
reaches both. `gatr` waits for the command to end, cleans up, and exits with its
status. On Linux and macOS it passes SIGTERM and SIGHUP on to the command.

## A measurement that takes too long

A measurement has a time by which it should be done: its `--expires`, or its
`--drain` while it still waits for the running jobs. Thirty minutes after that,
it is taken to be stuck:

- Jobs no longer wait for it, GPU jobs included. So they can run beside it, and
  beside the commands inside it.
- It exits with 3 when it notices, as its numbers may come from a busy machine.
- Another measurement still waits until it has ended.

## A waiting process that is stopped

A job or measurement keeps its place in the queue only while its `gatr` runs and
looks at the queue. If it is killed, its place is gone. If it is stopped
(Ctrl+Z, say), those behind it notice after about 10 looks, or 5 seconds if that
is longer, and go past it; `gatr status` marks it as stalled. A job that starts
to wait after that has to notice for itself first. When it goes on, it has its
old place again.

Setting the clock, or suspending the machine, does not make anyone lose their
place. The exception is
[a short suspend on Windows](backlog/windows-queue-suspend.md), with an unusual
[`GATR_POLL`](commands.md#environment-variables).

For contributors: the figures are `STALL_LOOKS` and `STALL_MIN` in
`src/queue.rs`, and `STALE_MARGIN_MIN` in `src/state.rs`.

## Where the lock does not reach

There is one lock for each home directory. WSL, a virtual machine, a container
with a home of its own and another user of the machine each have their own, and
do not see yours. To have heavy work there count, start it from the outside:

```sh
gatr job --size large --what "build in WSL" -- wsl -d Ubuntu -- ./build.sh
```

It counts for as long as that command runs. A command started without `gatr`
never counts.

## Network filesystems

Keep the state directory on a local disk. `gatr` relies on the system to free
the locks of an ended process at once, and to show them to every other process
at once. Network filesystems do not promise that:

- **NFS** keeps locks in a service or as leases, which can be lost, or outlive
  their holder, after a restart or a broken connection.
- **SMB/CIFS** uses the locking of the server.
- **FUSE** filesystems such as sshfs and rclone may only lock on the local
  machine.

Two machines that share a home directory would then not see each other's locks,
or one would wait for a process that is gone.

`gatr` warns on every call if it finds the state directory on such a filesystem:
NFS, SMB/CIFS, FUSE, 9P, Ceph, AFS or Coda on Linux, any that macOS does not
call local, or a network drive on Windows. Set `GATR_DIR` to a local directory
then.
