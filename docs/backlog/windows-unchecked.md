# Check on a Windows machine what CI's tests do not

2026-12-07

CI's tests do not settle these on Windows:

- How quickly `status` lists a new job. `gatr job` registers its entry
  (`gate::enter_job`) before it spawns the command, so it should be at once; the
  global agent rules say it is unmeasured.
- The console control handler (`sys::windows::SignalGuard`): no test sends a
  Ctrl+C.
- Whether a harness that runs commands in a job object with `KILL_ON_JOB_CLOSE`
  kills the detached `perf-acquire` holder when its command ends.
- Whether a job object's `ActiveProcesses` can still count a process whose wait
  has returned, for longer than the moment an ending job looks again
  (`gate::look_until_ended`), which would leave ended entries behind.
- Whether two processes that remove an ended job's entry at once (the job itself
  and a measurement that drains) can log a `cannot remove`: the second may be
  refused while the file is being deleted.
- That a job object's name goes with its last handle while processes still run
  in it ([platforms](../platforms.md#windows)): no test starts a process that
  does not inherit the handle.
- That the lowest CPUs are whole cores ([platforms](../platforms.md#windows)),
  so that the desktop keeps one.
- A job on a machine where CPUs are set aside: CI's runners have too few, so
  there medium and large jobs always have every CPU.
- Whether the job object's priority class works without administrator rights, as
  it goes to Below normal or Idle and back up to Normal: CI's runners are
  elevated.
- Whether affinity and the Idle priority class are enough in low compute mode
  while gaming. If not, a CPU rate cap on the job object
  (`JobObjectCpuRateControlInformation`) is next.
