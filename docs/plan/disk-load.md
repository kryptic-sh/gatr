# Watch the disk

2026-12-27. The owner made this high priority: it goes before the refactor and
the other planned features, in v0.4.0.

## Why

`gatr` limits jobs by number and CPU, but builds also share a disk. On
2026-12-26 five debug builds linked at once under v0.3.0, inside its limits: the
SSD was 100% busy at about 30 MB/s, every job crawled, and more were let in.

## What was found

Research of 2026-12-27, with two one-minute samples of a saturated NVMe disk:

- **Pressure (`/proc/pressure/io`) and utilisation are poor alarms**
  ([why](../design.md#a-busy-disk)). Low pressure does show that hardly any task
  waits for the disk.
- **Latency and queue depth** say most: the mean time of the requests that
  finished between two looks at the disk's counters, and how many are in flight,
  as the mean of the two looks. The depth cannot be worked out from the times
  ([why](../platforms.md#the-disk)), so one pair of looks is noisy.
- **I/O priority is no way out:** an NVMe disk usually has the scheduler `none`,
  which ignores it, and `io.max` needs a controller that systemd did not
  delegate to the user on the Arch machine checked (2026-12-24).
- **A disk stays busy after its jobs:** 7.4 GB waited to be written at 35 MB/s.

| System  | Source                                    | Open                                                                            |
| ------- | ----------------------------------------- | ------------------------------------------------------------------------------- |
| Linux   | `/proc/diskstats`, by the path's disk     | btrfs and stacked devices; none on tmpfs or a network filesystem                |
| Windows | `IOCTL_DISK_PERFORMANCE`                  | [drives not tried](../backlog/windows-unchecked.md#the-load-of-a-disk)          |
| macOS   | IOKit, `IOBlockStorageDriver` total times | [the check on a real Mac](../backlog/macos-unchecked.md); no requests in flight |

No new dependency: macOS needs a few declarations of our own in
`src/sys/macos/disk.rs`.

## Rules

- **Never hold on a guess.** Without a reading, `gatr` says "not measured" and
  holds nobody.
- **The disk is that of the job:** of its working directory, and of
  `CARGO_TARGET_DIR` and `TMPDIR` where they are set, each by its nearest
  existing parent.
- **Who is held:** a medium or large job that would start now, while another
  medium or large job runs. Small jobs, nested jobs and work inside a
  measurement never are. With no medium or large job running, the next one
  always starts.
- **When:** a job that could start now, and that the rule above may hold, reads
  the disk first. It is held while the disk is busy: the mean latency and the
  mean depth of its looks, over the last 10 s or as many as it has, are both
  over their thresholds. So it starts at once on a free disk, and a short spike
  costs it a few seconds. First values: 5 ms and 2 requests on an SSD, 75 ms and
  2 on a spinning disk (`queue/rotational`).
- **Low pressure lets it start:** where the system tells `io some avg10` and it
  is under 10%, hardly anybody waits for the disk, whatever its latency.
- **For how long:** 5 minutes at most, whatever the disk does, so that a load
  from outside `gatr` blocks nobody. The time that a job is queued behind a held
  one, in its lane or for its card, counts towards its own 5 minutes, so that
  they do not add up along a lane.
- **Then apart:** a job whose 5 minutes are used up waits on a busy disk only
  until the last medium or large job let in that still runs has done so for 10
  s, so that its load shows first, and for that 30 s at most. Short jobs thus
  follow each other faster.
- **Measurements:** a job that a queued measurement lets go first is not held,
  nor is one that wants the same lane as such a job, or a card too, or several
  of them would delay the measurement one after the other.
- **The order stands:** a held job keeps its place in its lane and its claim on
  a card, and later ones do not pass it.
- **A missing look** (a counter that wrapped, a disk that vanished) counts for
  nothing. Without any look in the window the job starts.
- **A switch:** `gatr limit disk on` and `off`, beside the other limits; off by
  default.
- **No daemon, and no lock held:** a waiter keeps its own readings. No reading
  is taken while `gate` or `budget.lock` is held, nor by a job that has to wait
  for something else anyway.

## Slices

1. **Read and show, Linux:** done. `gatr status` and `--json` show the latency,
   the depth and the free space of the disk it is asked on (`src/disk.rs`): the
   whole disk, as swap on another partition slows a job too.
   ([What the reading leaves out](../platforms.md#the-disk).)
2. **Hold, Linux:** done ([how it works](../busy-disk.md)), and off by default
   ([why](../design.md#why-the-hold-is-off-by-default)).
3. **Free space, every system:** done ([low space](../busy-disk.md#low-space)).
4. **Measurements:** done ([what they say](../busy-disk.md#measurements)).
5. **The other systems**, each checked on a real machine before it may hold a
   job:
   - **Windows** measures and shows the load
     ([how](../platforms.md#the-disk-on-windows)), and it was right on a real
     PC. Left: once `scripts/disk-load.ps1` has passed in CI as a standard user,
     take Windows out of `ONLY_SHOWN_ON` in `src/disk.rs`, and out of what the
     docs say of "only shown".
   - **macOS** measures and shows the time of a request
     ([how](../platforms.md#the-disk-on-macos)). It does not tell how many are
     in flight, so it cannot hold a job by the rules above. Left:
     [the check](../backlog/macos-unchecked.md), and the owner's decision
     [whether it ever should](../backlog/macos-disk-hold.md).

## Tests

- The verdict is a pure function of readings and time: both thresholds, the
  window, the end of a hold, a counter that wraps or goes back, a disk that
  vanishes.
- The binary reads its figures from a test variable (`GATR_TEST_…`), so that a
  case can make the disk busy and free: a large job is held and then starts, a
  small one is not, the only job is not, a hold ends by time, a measurement
  behind a held job goes on.
- Unknown sources: every one of them ends in "not measured" and no hold.

## Weakest point

That a fixed latency separates "saturated" from "busy but fine". On a slow disk
the hold could let builds run nearly one at a time
([why it is off by default](../design.md#why-the-hold-is-off-by-default)).
