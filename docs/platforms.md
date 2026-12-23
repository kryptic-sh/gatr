# Platforms

What the per-OS code (`src/sys/`, `src/limit.rs`) rests on and does not say
itself. The user's view is
[README.md](../README.md#platform--privilege-limitations). A Linux build
compiles neither the Windows nor the macOS arms: only CI checks them.

## Linux

- Job membership is read from the `lock:` lines of `/proc/<pid>/fdinfo`, which
  list the locks taken through that descriptor's open file description, with
  their `MAJOR:MINOR:INODE`. The `ino:` line (Linux 5.14+) is not needed. A
  kernel without `lock:` lines finds no members, and `gatr mode` then logs a
  WARNING for each running job.
- Listing `/proc/<pid>/task` while other threads exit can skip entries, so no
  unit test asserts that a thread is listed: one was flaky under the parallel
  test runner. `limit` looks again while a look still changes something.
- Which threads `gatr mode` and the rebalancing move is decided by their CPUs
  alone (`limit::is_gatr_affinity`), not by who set them, so
  [a thread that chose a run of CPUs is moved](backlog/chosen-cpu-runs-moved.md).
  A job recorded without `cpus` keeps its CPUs.

## Linux and macOS

- A process forked from one not yet limited, after `gatr mode`'s last look
  (`limit::MAX_LOOKS`), keeps normal limits until it ends. Reasoned, not
  observed.
- `sched_setaffinity`, `setpriority` and `ioprio_set` take ids, not handles (a
  pidfd names a process, but none of them takes one), so the reuse of an id
  between the start-time check and the change cannot be closed off. The check
  after the change reports it.

## macOS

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

## Windows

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
  wrapper closes as it finishes, the wrapper counts itself as live and leaves
  its entry for the next drain or `clean`. Low compute mode's limits on that job
  object apply to the idle wrapper too.
- Lifting low compute mode's limits first sets the processes to the Normal
  priority class on the recorded CPUs through the same limits, on the
  assumption, which Microsoft's documentation does not state, that removing a
  limit leaves each process where the limit put it.
- Considered and not done: exporting the job object handle's value to the
  command (`GATR_JOB_HANDLE`), so that a script could drop out of the job as a
  Unix one does with `GATR_JOB_FD`. No Windows shell can close an inherited
  handle by its value, and a program that closed it would still run in the job
  object.
