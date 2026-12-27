# Platforms

What the per-OS code (`src/sys/`, `src/limit.rs`) rests on and does not say
itself. The user's view is in
[Sizes and priority](sizes-and-priority.md#cpus-and-priority),
[Low compute mode](low-compute-mode.md) and
[Commands on Windows](windows-commands.md). A Linux build compiles neither the
Windows nor the macOS arms: only CI checks them.

## Linux

- Job membership is read from the `lock:` lines of `/proc/<pid>/fdinfo`, which
  list the locks taken through that descriptor's open file description, with
  their `MAJOR:MINOR:INODE`. The `ino:` line (Linux 5.14+) is not needed. A
  kernel without `lock:` lines finds no members, and `gatr mode` then logs a
  WARNING for each running job.
- A job's processes are those members and everything they started. A thread's
  CPUs, niceness and I/O priority are its own, so a switch changes each thread.
- Listing `/proc/<pid>/task` while other threads exit can skip entries, so no
  unit test asserts that a thread is listed: one was flaky under the parallel
  test runner. `limit` looks again while a look still changes something.
- Which threads `gatr mode` moves is decided by their CPUs alone
  (`limit::change_thread`), not by who set them: those on exactly the set `gatr`
  gives. A thread that chose that very set cannot be told apart, so one that
  chose the 2 highest CPUs itself is moved to its job's by `gatr mode normal`. A
  job recorded without `cpus` keeps its CPUs.
- The kernel leaves an offline CPU out of the affinity it reports, so a switch
  does not move a job whose recorded CPUs include one that went offline since it
  started: the sets differ. In low compute mode it still gets the lowest
  priority. Reasoned, not run.
- Niceness only weighs a process against others in its own cgroup (where the cpu
  controller is on) or autogroup, so where a desktop runs each app in a scope of
  its own, a job's niceness may do little for them. The CPUs kept free of jobs
  do not depend on it.
- `sys::linux::core_siblings` reads which logical CPUs are one core from
  `/sys/devices/system/cpu/cpu*/topology/thread_siblings_list`. Where that is
  missing, the desktop keeps the lowest CPUs without regard to cores.

### The disk

`gatr status` shows the load of the disk it runs on, and
[measurements say](busy-disk.md#measurements) how busy theirs are. With
`gatr limit disk on`, [jobs wait](busy-disk.md) for a busy one. The load is read
from `/proc/diskstats` (`sys::linux::Disk`). Which fields it reads is said at
`parse_diskstats`.

- For a filesystem on a partition, the figures are those of the whole disk, as
  requests to its other partitions, such as swap, slow it down as much. The disk
  is the parent directory of the partition in sysfs; without sysfs, the
  partition's own figures are used.
- A device-mapper or md device (LVM, LUKS, RAID) has figures of its own, which
  leave out other requests to the disks below it.
- btrfs has no device number of its own, so its device is the source of its
  mount. Of a btrfs over several devices that is one, and the others are not
  seen. The lookup needs Linux 5.8 (`STATX_MNT_ID`).
- ZFS, overlay, tmpfs and network filesystems name no block device as their
  source, so their load is not measured.
- A disk whose statistics are turned off (`queue/iostats` in sysfs) would look
  idle, so its load is not measured.
- The kernel prints the milliseconds as 32 bits, so those counters wrap: about
  once a day on a disk with 50 requests in flight. The one reading across that
  is not measured. They are whole milliseconds, so the latency can be off by up
  to about 1 ms when only a few requests finished.
- The requests in flight are the mean of the counts at the two looks, which is
  noisy on a light load. The time that the finished requests took, over the time
  between the looks, is no substitute, as requests can take longer than the
  looks are apart. Against counts taken every 2 ms, over 250 windows of a tenth
  of a second on a busy NVMe disk (2026-12-27), the mean of two looks was off by
  3.3 requests on average and that quotient by 19.7: it gave 226 where 8 were in
  flight, and 65 where 236 were.
- The looks are a tenth of a second apart (`LOOKS_APART` in `src/disk.rs`). On
  the same disk, latencies over a second were spread about as widely.
- Whether a disk spins is its `queue/rotational` in sysfs. Where that cannot be
  read, as for a partition judged by itself, it is taken to, as the higher
  threshold holds fewer jobs back.
- The pressure is `some avg10` of `/proc/pressure/io`, which covers the whole
  system, not one disk. A kernel without it gives none, and the load alone
  decides.

## Linux and macOS

- The free space is what `statvfs` says an unprivileged user may use, and the
  size counts all blocks. A filesystem that gives no size, such as `/proc`, has
  neither. On macOS they are what `statfs` says, as `statvfs` there counts
  blocks in 32 bits.
- A child counts as part of a job only if it started no earlier than its parent
  (`limit::job_members`), so a parent's pid that is reused during the look does
  not adopt the children of another process.
- A process forked from one not yet limited, after `gatr mode`'s last look
  (`limit::MAX_LOOKS`), keeps normal limits until it ends. Reasoned, not
  observed.
- `sched_setaffinity`, `setpriority` and `ioprio_set` take ids, not handles (a
  pidfd names a process, but none of them takes one), so the reuse of an id
  between the start-time check and the change cannot be closed off. The check
  after the change reports it.

## macOS

- The load of a disk [is measured](#the-disk-on-macos) but for the requests in
  flight, and holds no job back.
- A job's processes are its `gatr job`, every process that holds its entry lock
  through a descriptor that survives `exec`, and everything they started. So a
  process outside the job that opened the entry's lock file without
  close-on-exec is changed too, with its descendants.
- Start times are wall-clock times. A clock set back between the start of a
  job's process and that of its child can leave the child out of the job: it
  misses the limits, and nothing outside the job is changed for it.
- From the XNU source: `setpriority(PRIO_DARWIN_PROCESS)` (`do_background_proc`
  in `bsd/kern/kern_resource.c`) sets the internal darwinbg policy when a
  process targets itself, and the external one when it targets another pid.
  `getpriority` reads only the caller's own internal one (`get_background_proc`
  reads `current_task()` whatever the target). `task_policy_create` copies both
  to a child, so `gatr` setting it on itself before spawning reaches the
  command. `proc_pidinfo(PROC_PIDTBSDINFO)` reports both in `pbi_flags`, which
  `sys::macos::in_background` reads. Asserted on CI's macOS runner only.
- The recorded `gatr job` pid counts if it holds the entry lock open and its
  process started no later than the record's `started` second. A process given
  that pid within the same second, with the file open, passes, and
  `gatr mode low-compute` changes it.

### The disk on macOS

`sys::macos::disk` reads what the disk's driver, an `IOBlockStorageDriver`, has
counted, from IOKit's registry. It is only shown (`ONLY_SHOWN_ON` in
`src/disk.rs`), and has not been checked on a real Mac yet
([what to check](backlog/macos-unchecked.md)). What follows is from Apple's
headers and published sources where they are linked, else reasoned.

- **No requests in flight.** The
  [statistics of the driver](https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOBlockStorageDriver.h)
  are operations, bytes, times, errors and retries, and nothing else there tells
  how many requests are waiting. They cannot be worked out from the times
  ([why](#the-disk)). So `gatr` shows the time of a request alone, and as a disk
  is busy only if both figures are high, none is on macOS: no job could wait for
  one, and `gatr perf` never remarks on one. If no request finished between the
  looks, `gatr` cannot tell whether the disk is idle or stalls, and says
  `no request finished`.
- **The times are in nanoseconds,** by the same header, and include the time in
  the driver's queue:
  [the driver](https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOBlockStorageDriver.cpp)
  takes the time as it prepares a request (`prepareRequest`) and as that
  completes, and converts the difference. The keys to use are `Total Time (…)`,
  as it always adds 0 to `Latency Time (…)`.
  [psutil](https://github.com/giampaolo/psutil/blob/master/psutil/arch/osx/disk.c)
  reads the same keys and unit. Apple's
  [`iostat`](https://github.com/apple-oss-distributions/system_cmds/blob/main/iostat/iostat.c)
  works its `msps` out from the `Latency Time` keys, so it is nothing to compare
  with. `gatr` counts whole milliseconds, so the latency can be off as on Linux.
- **From a path to its disk:** the device that `statfs` says the filesystem is
  mounted from, such as `/dev/disk3s5`, is found in the registry by its BSD name
  (`IOBSDNameMatching`). From there `gatr` goes up through every parent to the
  first driver. An APFS volume is on a disk made up for its container, whose
  parent is the partition that holds the container, so that leads to the real
  disk.
- **A volume with more than one driver above it,** as APFS on a Fusion Drive
  should have, is not measured, nor is one with none: network filesystems, RAM
  disks of `tmpfs`, and a snapshot that is not mounted from a device.
- **A disk image** has a driver of its own, whose counters it shows if it keeps
  any, a RAM disk made as an image too. The requests of others to the disk that
  holds the image are not seen.
- **A driver that has counted no request, or requests without a time,** is not
  measured, as its disk would look idle. Whether that of Apple Silicon's own SSD
  counts is not known yet; nor is whether that of a virtual machine does, as
  CI's Macs are.
- CI's macOS job writes to its disk for some seconds and compares three figures
  (`scripts/macos-disk-load.py`): what `gatr` shows, the driver's counters by
  `ioreg`, and the time that the writes took by the clock. The last one shows
  whether they are nanoseconds. Where the driver does not count, the job says
  `NOT CHECKED`.
- The functions of IOKit and CoreFoundation are declared in that module, so that
  it takes no dependency.

## Windows

- The free space of a disk and the size are what `GetDiskFreeSpaceExW` gives for
  the user, so a quota counts. Its load [is measured](#the-disk-on-windows) too.
- A `LockFileEx` lock is freed when the process that took it dies, though a
  child still holds an inherited handle
  (`a_lock_outlives_its_taker_only_on_unix`), which is why a job runs in a job
  object. It is also freed, as far as CI has shown, when that process closes any
  handle to the same file object: the spike's first run had the locker hand its
  child the file as standard input, std closed the locker's copy after spawning,
  and the locker no longer held its lock. The `LockFileEx` documentation does
  not state this. No code in `src/` outside tests duplicates the handle of a
  locked file.
- The handle is inheritable on the assumption, which Microsoft's page does not
  state and no test observes, that a job object's name goes once the last handle
  to it is closed, even with processes running in it. A process a job starts
  without inheriting handles (`bInheritHandles` false, or a handle list) stays
  in the job object but stops keeping the entry alive once every process holding
  the handle has exited.
- The `gatr job` wrapper is a member of its own job object
  (`sys::windows::JobObject` says why). When the name outlives the handle the
  wrapper closes as it finishes, as it also does for the instant in which
  another `gatr` looks at the job, the wrapper counts itself as live. It looks
  again for a moment (`gate::look_until_ended`), then leaves its entry for the
  next drain or `clean`. The limits on that job object apply to the idle wrapper
  too.
- Every thread of a job runs within the job object's affinity. No process in the
  job can change that (Microsoft's `JOBOBJECT_BASIC_LIMIT_INFORMATION` page),
  and a thread can only pick some of those CPUs, so unlike on Linux a switch
  overrides a thread's own choice.
- A small job has no priority class of its own, so `gatr mode normal` lifts the
  limit on it, and first sets its processes to the Normal class through that
  same limit, on the assumption, which Microsoft's documentation does not state,
  that removing a limit leaves each process where the limit put it.
- The desktop's CPUs (`share::cpus_of`) are the lowest without asking for the
  topology, on the assumption that Windows numbers the logical CPUs of a core
  one after another. Not checked on a machine.
- Considered and not done: exporting the job object handle's value to the
  command (`GATR_JOB_HANDLE`), so that a script could drop out of the job as a
  Unix one does with `GATR_JOB_FD`. No Windows shell can close an inherited
  handle by its value, and a program that closed it would still run in the job
  object.

### The disk on Windows

`sys::windows::disk` reads the counters of the whole physical disk, with
`IOCTL_DISK_PERFORMANCE` on `\\.\PhysicalDriveN`. They are used as
[on Linux](#the-disk): shown, said by measurements and, with
`gatr limit disk on`, waited for by jobs. What follows is from Microsoft's
documentation where it is linked, else reasoned, but for the measurement
([what is still open](backlog/windows-unchecked.md#the-load-of-a-disk)).

- **Measured** on one PC with an NVMe SSD (Windows 11 26H2, 2026-12-27, not
  elevated), against `Avg. Disk sec/Transfer` and `Current Disk Queue Length`.
  With one writer of 1 MiB blocks, write-through, once the SSD had slowed down:
  7.58 ms a request and 1.18 in flight by `gatr`, 7.56 ms and 0.93 by Windows.
  While it was fast: 0.38 ms and 0.58, against 0.38 ms and 0.50. Idle, `gatr`
  said 0.10 ms and Windows 0.21 ms, as few requests of less than a millisecond
  are lost in whole ones. A `SUBST` drive showed the load of the disk below it.
  The number of the disk and that it does not spin were those that
  `Get-Partition` and `Get-PhysicalDisk` give.
- **CI's Windows job** makes the same comparison with `scripts/disk-load.ps1`,
  with `gatr` run by a standard user, and fails if the means are too far apart.
  With 8 writers of 16 KiB each on a runner (2026-12-27): 0.44 ms a request and
  7.57 in flight by `gatr` over 63 looks, 0.44 ms and 7.60 by Windows over 20
  samples.
- **From a path to its disk:** the path's volume by its GUID
  (`GetFinalPathNameByHandleW`), which sees through links, folders that a volume
  is mounted in and `SUBST` drives; then the volume's disk
  (`IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`).
- **No administrator needed:** the handles have no access right, which
  [`CreateFileW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew#physical-disks-and-volumes)
  allows "for reading statistics", and the control codes used ask for none
  (`FILE_ANY_ACCESS`).
- **The times are in units of 100 ns.** The page for programs does not say so,
  but that
  [for drivers](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntdddisk/ns-ntdddisk-_disk_performance)
  does. [psutil](https://github.com/giampaolo/psutil/issues/1012) settled on the
  same by comparing them with `perfmon`, and
  [gopsutil](https://github.com/shirou/gopsutil/blob/master/disk/disk_windows.go)
  converts them so. `gatr` counts them in whole milliseconds, so the latency can
  be off as on Linux. A look in which less than one was counted shows 0.00 ms.
  That makes a disk look less busy, never more, so it can only let a job start.
- **The requests in flight** are `QueueDepth`, a snapshot by the same page, and
  again the mean of two looks. In Microsoft's old sample driver for these
  counters
  ([a copy](https://github.com/uri247/wdk80/blob/master/DiskPerf%20Storage%20Filter%20Driver/Solution/src/diskperf.c))
  it counts reads and writes alone, the same requests that are counted as they
  finish. If today's Windows does the same, which is not documented, one that is
  in flight while none finishes is a request that has taken as long, and
  [a stalled disk is busy](busy-disk.md#when-a-disk-is-busy) as it should be.
- **The counters can be off.** The call
  [turns them on](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntdddisk/ni-ntdddisk-ioctl_disk_performance)
  where it may. Each call adds a reference that `gatr` never gives back, so they
  stay on, as with psutil and gopsutil. gopsutil notes that it is refused on
  Windows Server 2016 unless `EnableCounterForIoctl` is set for the partition
  manager in the registry, which `gatr` does not touch. Then the load is not
  measured, nor is that of a disk that has never counted a request, as it would
  look idle.
- **The requests are counted in 32 bits,** so that counter wraps. The one
  reading across that is not measured.
- **A volume on several disks** (spanned, striped or mirrored) is not measured,
  as no one disk's load is its own. One of Storage Spaces is on a virtual disk,
  which has counters of its own, as an md device has on Linux. So is one in a
  virtual disk file, as a Dev Drive can be: requests to the disk below that come
  from elsewhere are not seen.
- **Not measured** either: network drives, and drives that the mount manager
  does not know, as those of some RAM disks.
- **A disk spins** unless it says that it has no seek penalty
  (`StorageDeviceSeekPenaltyProperty`).
- **There is no pressure** as on Linux, so nothing lets a job start on a disk
  whose load is high though hardly anybody waits for it. A Linux kernel without
  it does the same.
- **The directories for temporary files** are those that `TMPDIR`, `TMP` and
  `TEMP` name, each if it is set. On other systems only `TMPDIR` counts. Windows
  programs do not agree on one:
  [`GetTempPath2`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-gettemppath2w),
  and so Rust's `env::temp_dir`, takes `TMP`, then `TEMP`;
  [Node.js](https://nodejs.org/api/os.html#ostmpdir) takes `TEMP`, then `TMP`;
  and
  [Python](https://docs.python.org/3/library/tempfile.html#tempfile.gettempdir)
  takes `TMPDIR` first, then `TEMP` and `TMP`, so `TMPDIR` counts on Windows
  too. Mostly `TMP` and `TEMP` name one directory, which is looked at once, as
  `TMP`. A second disk adds a few calls and no time, as all are watched in the
  same tenth of a second. Only where the load of the working directory's disk is
  not measured, as on a network drive, does that time come on top.
- **Without any of the three** no directory for temporary files is looked at,
  though Windows then falls back to the user's profile. Nor is the one that it
  gives to a process that runs as SYSTEM, whatever the three say.
