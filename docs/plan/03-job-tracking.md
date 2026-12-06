# 03 — Job tracking: the real command, not the wrapper

Status: **planned**.

## Goal

A registered job stays registered as long as its command (and what it spawned)
runs, even if the `gatr` wrapper is SIGKILLed or `TerminateProcess`ed. Fixes the
bash backlog item "a SIGKILLed wrapper frees its entry while its command runs
on".

## Unix (Linux, macOS)

The entry lock is an open file description; `flock` locks belong to the
description and every process holding it keeps it locked. gatr clears
`FD_CLOEXEC` on the `jobs/<id>.lock` descriptor for the child only, so the
command, and everything it forks that keeps inherited descriptors (rustc under
cargo, test binaries), keeps the entry alive. The lock is released when the last
of them exits. Daemons that close inherited descriptors (sccache server, gradle
daemon) drop out, which is wanted: they are not the job.

Trap from phase 02: `Job`'s drop explicitly unlocks the entry lock (needed on
Windows, which frees a closed handle's lock late). Once the descriptor is shared
with the command, that unlock would free the entry for every grandchild still
holding it, so on Unix the drop must only close its copy, never unlock.

The fd number is passed in `GATR_JOB_FD` so a nested `gatr job` recognises its
ancestor even after the wrapper died. Signal forwarding goes to the child's
process group when the command was started in one.

## Windows

`LockFileEx` locks belong to the process that took them and are released when it
exits, even if a child inherited the handle (to be confirmed by a spike test
first thing in the phase). So on Windows the child is assigned to a **named Job
Object** (`Local\gatr-job-<id>`, recorded in the entry), without
`KILL_ON_JOB_CLOSE`; a job object lives while any process in it runs, so a drain
also treats an entry as alive while its job object can be opened and reports
`ActiveProcesses > 0`. Ctrl+C forwarding uses the console as today;
`GenerateConsoleCtrlEvent` is not needed.

The same job object is what phase 04 uses for CPU affinity and priority, so it
is built once here.

## Tests

- Kill the wrapper with SIGKILL / `TerminateProcess` while its command runs: a
  measurement keeps waiting until the command exits, then runs.
- A grandchild that keeps the descriptor keeps the job alive; one that closes it
  does not.
- Nested `gatr job` in a job whose wrapper died runs directly.

## Done when

Both tests pass on all three OSes in CI, and the spike result on Windows lock
inheritance is written into this file's successor notes in the backlog.
