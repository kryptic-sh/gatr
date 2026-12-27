# Waiting for a busy disk

Builds share a disk as well as the CPUs, and when it can no longer keep up, each
further build slows down all of them. `gatr` can hold jobs back then: a medium
or large job that could start now waits for a while if its disk is busy and
another medium or large job runs.

**This is off by default**, as it held no job in the
[one measurement](design.md#why-the-hold-is-off-by-default) made so far, with
builds started a few seconds apart. `gatr limit disk on`
[turns it on](#turning-it-on). It may help where jobs arrive over a longer time,
while the disk is already busy, which nobody has measured yet.

It works on Linux and Windows. On macOS `gatr` shows
[the time of a request alone](platforms.md#the-disk-on-macos), which does not
say whether a disk is busy, so no job waits there yet.

Whether it is on or off, `gatr status` shows the load, a job
[says when little space is left](#low-space), and a measurement
[says how busy its disks are](#measurements). No job ever waits for free space,
and no measurement for a disk.

The next three sections are about what happens while it is on.

## Which jobs wait

- **Medium and large jobs** wait, but only while another medium or large job
  runs. If none does, the next one starts, however busy the disk is.
- **Small jobs**, jobs [inside a job](locking.md#jobs-inside-jobs) and work
  inside a measurement never wait for the disk.
- **A job that a queued measurement waits for** does not wait for it either:
  several of them could hold up the measurement one after the other. That is one
  that the measurement lets go first, and any that wants the same limit or a
  graphics card too, as it may stand in the way of one.

A job that waits for the disk keeps its place in the queue and its claim on a
[graphics card](gpu-lock.md). Later jobs of its size do not pass it, even if
theirs is another disk. The rule is the same in
[low compute mode](low-compute-mode.md), where it also keeps the disk usable for
you.

## When a disk is busy

`gatr` goes by the disk of the job's working directory, and by those of the
directories that `CARGO_TARGET_DIR` and `TMPDIR` name, if they are set, on
Windows those of `TMP` and `TEMP` too ([why](platforms.md#the-disk-on-windows)).
A directory that does not exist yet counts as the one above it. If any of these
disks is busy, the job waits.

Two directories on one disk count once, under the first of them in that order.
On Windows `TMP` and `TEMP` are nearly always set and mostly on the system
drive, so with a checkout on another drive a job waits for the system drive as
well.

A disk is busy while both of these are over their threshold:

|                         | SSD  | Spinning disk |
| ----------------------- | ---- | ------------- |
| mean time of a request  | 5 ms | 75 ms         |
| mean requests in flight | 2    | 2             |

- The means are those of the job's own looks in the last 10 seconds, or of as
  many as it has. So a short spike costs a job a few seconds, and a free disk
  only the first look, a tenth of a second. Jobs that arrive together look one
  after the other.
- On Linux no disk is busy for a job if in less than 10% of the last 10 seconds
  at least one task on the machine waited for a disk (`some avg10` in
  `/proc/pressure/io`). Windows has no such figure, so there the two in the
  table decide alone.
- A disk that the system does not call an SSD counts as spinning.
- If no request finished between the two looks, those that were in flight have
  taken as long as the looks are apart, at least. That time counts then, so a
  disk that has stalled is busy.

These figures are first guesses. The constants are in `src/disk.rs`.

## How long

- **5 minutes at most.** So a load from outside `gatr` blocks nobody for good.
  The time runs from when the job first had to wait for the disk, or first stood
  in the queue behind a job that did, for the same limit or graphics card. It
  runs on whatever the job waits for afterwards.
- **Then one at a time.** If the disk is still busy, a job whose 5 minutes are
  over starts once every medium or large job that still runs has done so for 10
  seconds, so that its load shows first. It waits for that for 30 seconds at
  most. A job that has ended does not count, so short jobs can follow each other
  much faster.

So the disk keeps one job waiting for 5 minutes and 30 seconds at most in all,
not counting what else it waits for in between. And the wait does not add up
along a queue: that stands for at most 5 minutes, then starts about one job
every 10 seconds, or more if they are short. A job that joins the queue later,
or goes ahead of others in it, brings 5 minutes of its own.

A job says once that it waits, for which directory's disk and how long at most.
`gatr status` shows that time under `WAITS FOR`:

```
gatr: waiting: the disk of the working directory is busy (20.00 ms a request, 8.0 in flight); this job waits for it for 5m30s at most; no waiting job goes before this one
```

## Turning it on

`gatr limit disk on` turns the rule on for the whole machine, and
`gatr limit disk off` turns it off again: jobs that it holds then start. While
it is off, a job does not look at how busy its disk is, so that costs it no
time, and `gatr status` says `limit off` in its `disk` line.

If the file that keeps this is damaged, the rule is on until you set it again,
and `gatr status` says so. There is such a file only once somebody has set it,
and damage is not to lift a limit.

On macOS no job waits for a busy disk yet, whatever is set. `gatr limit disk`
says so when it is on, and so does `gatr status`.

## Measurements

The writes of a job can go on for minutes after it has ended, and slow down what
is measured then. So `gatr perf` says what the load of its disks is, once the
running jobs have finished and just before it starts the command, and again when
the command has ended:

```
gatr: disk at the start: 20.00 ms a request, 8.0 in flight (the working directory); the disk of the working directory is busy, so the numbers may suffer
gatr: disk at the end: 0.10 ms a request, 0.0 in flight (the working directory)
```

- The disks are those of the same directories as for a job, each once, with the
  first directory that is on it. One whose load is not measured is left out, and
  if none is measured, `gatr` says nothing.
- The remark comes only at the start, if both figures of a disk are over
  [their threshold](#when-a-disk-is-busy). So it never comes on macOS, which
  does not tell how many requests are in flight. Other than for a job, it does
  not matter how many tasks wait for a disk: with the jobs ended there can be
  hardly any, while the writes that they left behind still slow the command
  down.
- The start is the mean of five looks and takes half a second, which the
  `--expires` time includes. The end is one look, a tenth of a second, and thus
  noisier. No job starts before this look is over, so what it shows is often the
  command's own writes.
- It only informs: the command runs whatever the disk is like, and its exit
  status stays. To measure on a quiet disk, wait a while and run it again.
- At the end it says so however the command ended, by a signal too. If the
  measurement [lost its lock](locking.md#a-measurement-that-takes-too-long), it
  says only that: its numbers are no use anyway.
- `gatr perf-acquire` says the same at the start. `gatr perf-release` says
  nothing of the disk, and neither does a `gatr perf` inside a measurement.

`gatr limit disk` does not change this.

## Low space

A medium or large job says so if little space is left as it starts, for its
working directory or for
[the other directories it goes by](#when-a-disk-is-busy). It names the first of
them that is low, and runs all the same:

```
gatr: low disk space: 32.3 GiB left for CARGO_TARGET_DIR; delete build output and temporary files that you no longer need
```

Space is low when less than 50 GiB is free, or less than 5% of the filesystem if
that is lower, as it is on one under 1000 GiB. That is early on purpose: one
build from scratch can take tens of GiB, and several sessions fill a disk within
hours. What counts is the space that you may still use. Nothing is said where
that is not known, or of a filesystem that is mounted read-only, which `gatr`
cannot tell on Windows. Small jobs, jobs
[inside a job](locking.md#jobs-inside-jobs) and measurements say nothing either.
This works on every system, and `gatr limit disk` does not change it.

`gatr status` says `which is low` in its `disk` line, for the directory it runs
in.

## A mount that does not answer

A medium or large job looks at the working directory and at
[the others it goes by](#when-a-disk-is-busy): for the space left as it starts,
and with `gatr limit disk on` also to find their disks while another such job
runs. `gatr status` does so on every call. If one of them is on a network mount
whose server is gone, that look can hang until the mount answers. It holds no
lock then that every job needs, so other jobs go on. One that hangs while it
waits loses its place once it
[counts as stopped](locking.md#a-waiting-process-that-is-stopped). One that
hangs as it starts counts as running, as it would if its command hung there. A
measurement finds its disks before it queues, so one that hangs there holds
nobody up.
