# Waiting for a busy disk

Builds share a disk as well as the CPUs. When it can no longer keep up, each
further build slows down all of them. So a medium or large job that could start
now waits for a while if its disk is busy and another medium or large job runs.
The load of a disk is [measured on Linux only](platforms.md#the-disk) so far;
where it is not measured, no job waits for it.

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
directories that `CARGO_TARGET_DIR` and `TMPDIR` name, if they are set. A
directory that does not exist yet counts as the one above it. If any of these
disks is busy, the job waits.

A disk is busy while both of these are over their threshold:

|                         | SSD  | Spinning disk |
| ----------------------- | ---- | ------------- |
| mean time of a request  | 5 ms | 75 ms         |
| mean requests in flight | 2    | 2             |

- The means are those of the job's own looks in the last 10 seconds, or of as
  many as it has. So a short spike costs a job a few seconds, and a free disk
  only the first look, a tenth of a second. Jobs that arrive together look one
  after the other.
- No disk is busy if in less than 10% of the last 10 seconds at least one task
  on the machine waited for a disk (`some avg10` in `/proc/pressure/io`).
- A disk that Linux does not call an SSD counts as spinning.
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

## Turning it off

`gatr limit disk off` turns the rule off for the whole machine, and
`gatr limit disk on` turns it on again. Without either it is on. If the file
that keeps this is damaged, it is on, and `gatr status` says so.

## A mount that does not answer

To find the disk, a medium or large job that starts beside another one looks at
the working directory and at the directories in `CARGO_TARGET_DIR` and `TMPDIR`,
and `gatr status` does so on every call. If one of them is on a network mount
whose server is gone, that look can hang until the mount answers. It holds no
lock then, so other jobs go on: a job that hangs loses its place once it
[counts as stopped](locking.md#a-waiting-process-that-is-stopped).
