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

## Linux and macOS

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
